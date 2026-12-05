//! One retirement path for cards (card #341).
//!
//! A card used to be ended by seven commands, each with its own invariants, guards
//! and resume loop. This module owns the decision and the durable intent:
//!
//! ```text
//! PreserveResources  stop processes, keep the worktree and branch
//! RemoveResources    stop processes, remove worktree and branch, keep the record
//! DeleteRecord       remove the local record after resources are gone
//! ```
//!
//! The invariant checklist below is the single answer to "is it safe to retire this
//! card?" and uses the exact blocker strings the UI already surfaces. Execution still
//! delegates to the feature machinery whose behaviour is covered by the existing
//! tests (close/runtime cleanup, the cleanup phase journal, creation compensation,
//! the Done-retention journal and local deletion), but those are implementation
//! details now: every caller enters through [`retire`].
//!
//! Every retirement writes a `retire_<mode>` row into the unified operations journal
//! (card #340). An interruption therefore leaves a reportable in-flight operation and
//! the next call resumes the same idempotent machinery instead of inventing a second
//! path.

use super::health::{db_error, unix_timestamp};
use super::*;
#[allow(unused_imports)]
use super::{
    cards::*, cleanup::*, domain::*, done_retention::*, environment::*, git_effects::*,
    hygiene::*, local_delivery::*, operations::*, repository::*, sync::*, workflow::*,
};
use rusqlite::{params, Connection, OptionalExtension};

/// Canonical blocker strings, owned by the gate. Re-exported here because the
/// retirement checklist and cleanup inventory have always named them.
pub(in crate::kanban) use super::gate::{
    ACTIVE_GIT_OPERATION, DIRTY_WORKTREE, UNMERGED_REVISION, UNREGISTERED_WORKTREE,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::kanban) enum RetirementMode {
    PreserveResources,
    RemoveResources,
    DeleteRecord,
}

impl RetirementMode {
    pub(in crate::kanban) fn as_str(self) -> &'static str {
        match self {
            RetirementMode::PreserveResources => "preserve_resources",
            RetirementMode::RemoveResources => "remove_resources",
            RetirementMode::DeleteRecord => "delete_record",
        }
    }

    pub(in crate::kanban) fn operation_kind(self) -> OperationKind {
        match self {
            RetirementMode::PreserveResources => OperationKind::RetirePreserve,
            RetirementMode::RemoveResources => OperationKind::RetireRemove,
            RetirementMode::DeleteRecord => OperationKind::RetireDelete,
        }
    }
}

/// Explicit permission to bypass a check. Retention is the documented global discard
/// and passes [`RetirementOverride::discard`]; ordinary UI flows only pass the narrow
/// overrides whose availability the checklist reports.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(in crate::kanban) struct RetirementOverride {
    pub unmerged_discard: bool,
    pub dirty_discard: bool,
    pub unregistered_discard: bool,
    pub open_pull_request_discard: bool,
    pub linked_children_discard: bool,
    pub unresolved_operation_discard: bool,
    pub runtime_discard: bool,
    /// The global Done-retention discard also defers the report-only retention
    /// reasons (owning environment, incomplete cleanup, retained hierarchy).
    pub retention_discard: bool,
}

impl RetirementOverride {
    /// Ordinary "clean up with an explicit override" checkbox.
    pub(in crate::kanban) fn explicit(unmerged: bool) -> Self {
        Self {
            // A checked override already permits a dirty or unregistered worktree in
            // the existing cleanup UI; keep that behavioural contract.
            unmerged_discard: unmerged,
            dirty_discard: unmerged,
            unregistered_discard: unmerged,
            ..Self::default()
        }
    }

    /// The explicit global Done-retention discard. Every blocker is a deliberate
    /// exclusion rather than an accidental one.
    pub(in crate::kanban) fn discard() -> Self {
        Self {
            unmerged_discard: true,
            dirty_discard: true,
            unregistered_discard: true,
            open_pull_request_discard: true,
            linked_children_discard: true,
            unresolved_operation_discard: true,
            runtime_discard: true,
            retention_discard: true,
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub(in crate::kanban) struct RetirementBlocker {
    pub code: &'static str,
    pub reason: String,
}

#[derive(Debug, Clone, PartialEq)]
pub(in crate::kanban) struct RetirementChecklist {
    pub card_id: String,
    pub mode: RetirementMode,
    pub status: String,
    pub completion_outcome: Option<String>,
    pub workflow_revision: i64,
    pub project_id: Option<String>,
    pub environment_id: Option<String>,
    pub environment_revision: i64,
    pub worktree_path: Option<String>,
    pub branch: Option<String>,
    pub repository_id: Option<String>,
    pub target_path: Option<String>,
    pub source_revision: Option<String>,
    pub merged: bool,
    pub has_resources: bool,
    pub override_available: bool,
    pub blockers: Vec<RetirementBlocker>,
}

impl RetirementChecklist {
    pub(in crate::kanban) fn blocked(&self) -> bool {
        !self.blockers.is_empty()
    }

    pub(in crate::kanban) fn first_reason(&self) -> Option<String> {
        self.blockers
            .first()
            .map(|blocker| blocker.reason.clone())
    }
}

/// The one invariant checklist, evaluated by the gate. Callers never invent their
/// own guard list; a mode only decides which checks apply and which overrides are
/// authorised.
pub(in crate::kanban) fn evaluate(
    connection: &Connection,
    card_id: &str,
    mode: RetirementMode,
    overrides: RetirementOverride,
    runtime_ids: &[String],
) -> Result<RetirementChecklist, String> {
    let verdict = super::gate::evaluate(
        connection,
        card_id,
        super::gate::GateContext::retire(mode, overrides, runtime_ids),
    )?;
    let facts = verdict.facts;
    Ok(RetirementChecklist {
        card_id: card_id.to_string(),
        mode,
        status: facts.status,
        completion_outcome: facts.completion_outcome,
        workflow_revision: facts.workflow_revision,
        project_id: facts.project_id,
        environment_id: facts.environment_id,
        environment_revision: facts.environment_revision,
        worktree_path: facts.worktree_path,
        branch: facts.branch,
        repository_id: facts.repository_id,
        target_path: facts.target_path,
        source_revision: facts.source_revision,
        merged: facts.merged,
        has_resources: facts.has_resources,
        override_available: facts.override_available,
        blockers: verdict
            .blockers
            .into_iter()
            .map(|blocker| RetirementBlocker {
                code: blocker.code.as_str(),
                reason: blocker.message,
            })
            .collect(),
    })
}

/// Preserve unmerged work before a destructive override. A Git bundle written under
/// the app data directory is the recovery evidence; "we removed it" stays reversible.
pub(in crate::kanban) fn preserve_evidence(
    checklist: &RetirementChecklist,
) -> Result<Option<String>, String> {
    let Some(branch) = checklist
        .branch
        .as_deref()
        .filter(|value| !value.trim().is_empty())
    else {
        return Ok(None);
    };
    let Some(target) = checklist.target_path.as_deref() else {
        return Ok(None);
    };
    if local_ref_tip(target, branch)?.is_none() {
        // The branch is already gone: there is no unmerged work left to preserve.
        return Ok(None);
    }
    let directory = app_data_dir()?.join("retirement-evidence");
    fs::create_dir_all(&directory)
        .map_err(|error| format!("Could not create the retirement evidence directory: {error}"))?;
    let safe_branch = branch
        .chars()
        .map(|character| {
            if character.is_ascii_alphanumeric() || matches!(character, '-' | '_' | '.') {
                character
            } else {
                '-'
            }
        })
        .collect::<String>();
    let path = directory.join(format!(
        "{}-{safe_branch}.bundle",
        safe_card_key(&checklist.card_id)
    ));
    let path_text = path.to_string_lossy().to_string();
    if path.exists() {
        fs::remove_file(&path).map_err(|error| {
            format!("Could not replace the previous retirement evidence bundle: {error}")
        })?;
    }
    let reference = format!("refs/heads/{branch}");
    let output = Command::new("git")
        .args([
            "-C",
            target,
            "bundle",
            "create",
            &path_text,
            &reference,
        ])
        .output()
        .map_err(|error| format!("Could not write retirement evidence: {error}"))?;
    if !output.status.success() {
        return Err(format!(
            "Could not preserve unmerged work before retirement: {}",
            String::from_utf8_lossy(&output.stderr).trim()
        ));
    }
    Ok(Some(path_text))
}

fn record_evidence_event(card_id: &str, path: &str) -> Result<(), String> {
    with_board_mutation(|connection| {
        connection
            .execute(
                "INSERT INTO card_events (card_id,created_at,actor,event_type,outcome,summary)
                 VALUES (?1,?2,'user','retirement_evidence','success',?3)",
                params![
                    card_id,
                    unix_timestamp(),
                    format!("Unmerged work preserved as a Git bundle at {path}")
                ],
            )
            .map(|_| ())
            .map_err(db_error)
    })
}

#[derive(Debug)]
pub(in crate::kanban) enum RetirementOutcome {
    Preserved(CardRuntimeCleanupResult),
    Removed(KanbanCard),
    RemovedResources,
    Deleted(BoardChange),
    Nothing,
}

pub(in crate::kanban) struct RetirementContext<'a> {
    pub pty: Option<&'a Mutex<PtyRegistry>>,
    pub pi: Option<&'a Mutex<PiRpcRegistry>>,
    pub setup: Option<&'a crate::workspace_setup::WorkspaceSetupState>,
}

impl<'a> RetirementContext<'a> {
    pub(in crate::kanban) fn none() -> Self {
        Self {
            pty: None,
            pi: None,
            setup: None,
        }
    }

    fn pty(&self) -> Result<&Mutex<PtyRegistry>, String> {
        self.pty
            .ok_or_else(|| "Retirement requires the terminal registry".to_string())
    }

    fn pi(&self) -> Result<&Mutex<PiRpcRegistry>, String> {
        self.pi
            .ok_or_else(|| "Retirement requires the Pi session registry".to_string())
    }
}

pub(in crate::kanban) enum RetirementRequest {
    Preserve {
        card_id: String,
        expected_revision: Option<i64>,
    },
    RemoveEnvironment {
        card_id: String,
        expected_workflow_revision: i64,
        expected_environment_revision: i64,
        expected_source_revision: Option<String>,
        expected_target_revision: Option<String>,
        expected_repository_id: Option<String>,
        expected_primary_checkout: Option<String>,
        expected_target_branch: Option<String>,
        override_authorized: bool,
    },
    RemoveCreation {
        card_id: String,
    },
    RemoveOrphanedEnvironment {
        card_id: String,
        environment_id: String,
        expected_environment_revision: i64,
        confirmed: bool,
    },
    /// Done retention: remove resources under the global discard authorization.
    DiscardResources(DoneCleanupCandidate),
    /// Done retention: remove the local record and purge its files.
    DiscardRecord(DoneCleanupCandidate),
    DeleteRecord {
        card_id: String,
    },
}

impl RetirementRequest {
    pub(in crate::kanban) fn card_id(&self) -> &str {
        match self {
            RetirementRequest::Preserve { card_id, .. }
            | RetirementRequest::RemoveEnvironment { card_id, .. }
            | RetirementRequest::RemoveCreation { card_id }
            | RetirementRequest::RemoveOrphanedEnvironment { card_id, .. }
            | RetirementRequest::DeleteRecord { card_id } => card_id,
            RetirementRequest::DiscardResources(candidate)
            | RetirementRequest::DiscardRecord(candidate) => &candidate.id,
        }
    }

    pub(in crate::kanban) fn mode(&self) -> RetirementMode {
        match self {
            RetirementRequest::Preserve { .. } => RetirementMode::PreserveResources,
            RetirementRequest::RemoveEnvironment { .. }
            | RetirementRequest::RemoveCreation { .. }
            | RetirementRequest::RemoveOrphanedEnvironment { .. }
            | RetirementRequest::DiscardResources(_) => RetirementMode::RemoveResources,
            RetirementRequest::DiscardRecord(_) | RetirementRequest::DeleteRecord { .. } => {
                RetirementMode::DeleteRecord
            }
        }
    }

    fn overrides(&self) -> RetirementOverride {
        match self {
            RetirementRequest::RemoveEnvironment {
                override_authorized, ..
            } => RetirementOverride::explicit(*override_authorized),
            RetirementRequest::DiscardResources(_) | RetirementRequest::DiscardRecord(_) => {
                RetirementOverride::discard()
            }
            _ => RetirementOverride::default(),
        }
    }
}

/// Sessions that are actually working, not merely open: an idle Pi pane or a shell
/// sitting at its prompt must not hold a retirement back, and cleanup stops both on
/// its way out anyway.
fn runtime_ids_for(context: &RetirementContext<'_>, card_id: &str) -> Vec<String> {
    let mut ids = Vec::new();
    if let Some(pty) = context.pty {
        if let Ok(mut values) = crate::pty::card_pty_busy_ids(pty, card_id) {
            ids.append(&mut values);
        }
    }
    if let Some(pi) = context.pi {
        if let Ok(mut values) = crate::pi_rpc::card_pi_busy_ids(pi, card_id) {
            ids.append(&mut values);
        }
    }
    ids
}

/// The single entry point. Journal the intent, evaluate the invariant checklist once,
/// then apply the mode. A second call with an interrupted operation resumes it.
pub(in crate::kanban) fn retire(
    request: RetirementRequest,
    context: RetirementContext<'_>,
) -> Result<RetirementOutcome, String> {
    let card_id = request.card_id().to_string();
    let mode = request.mode();
    let overrides = request.overrides();
    let runtime_ids = runtime_ids_for(&context, &card_id);

    // Policy evaluation happens before the journal so a refusal is an ordinary error,
    // not an in-flight retirement. The orphaned-environment repair validates against
    // its existing cleanup/retention journals instead.
    let compares_checklist = !matches!(
        request,
        RetirementRequest::RemoveCreation { .. } | RetirementRequest::RemoveOrphanedEnvironment { .. }
    );
    // Clearing stale local state is safe and idempotent, so do it here instead of
    // refusing and sending the operator to another surface to press a repair button
    // and try again. Destructive and network repairs are deliberately excluded.
    // Cleanup always starts from an up-to-date target checkout. The merge happened on the
    // forge; pulling it is bookkeeping, not a decision, and doing it unconditionally is
    // what keeps "pull the target first" out of the operator's day. Best effort: a dirty
    // or diverged checkout is left alone and reported by the gate on its own terms.
    if mode == RetirementMode::RemoveResources {
        let pulled = with_read_connection(|connection| {
            super::gate::sync_target_checkout(connection, &card_id)
        })
        .unwrap_or(false);
        if pulled {
            crate::degrade::best_effort("record the target pull planned before cleanup", with_write_connection(|connection| {
                super::gate::record_target_pull(connection, &card_id)
            }));
        }
    }

    let live_pi_generations = context
        .pi
        .and_then(|registry| crate::pi_rpc::card_pi_live_generations(registry, &card_id).ok());
    apply_self_healing_repairs(&card_id, live_pi_generations.as_deref())?;

    let checklist = if compares_checklist {
        with_read_connection(|connection| {
            evaluate(connection, &card_id, mode, overrides, &runtime_ids)
        })?
    } else {
        with_read_connection(|connection| {
            evaluate(
                connection,
                &card_id,
                mode,
                RetirementOverride::discard(),
                &runtime_ids,
            )
        })?
    };
    if mode != RetirementMode::PreserveResources && checklist.blocked() {
        let override_ok = matches!(
            request,
            RetirementRequest::RemoveEnvironment {
                override_authorized: true,
                ..
            }
        ) && checklist.override_available;
        if !override_ok {
            // Nothing was journalled yet, but the gate's own code is the useful evidence:
            // "blocked by unregistered_source_worktree" is actionable, "failed" is not.
            let specific = checklist
                .blockers
                .first()
                .map(|blocker| blocker.code.to_string())
                .unwrap_or_default();
            return Err(format!(
                "retirement_blocked:{specific}\n{}",
                checklist
                    .first_reason()
                    .unwrap_or_else(|| "Card retirement is blocked".to_string())
            ));
        }
    }

    let operation_kind = mode.operation_kind();
    let payload = OperationPayload::Retirement(RetirementPayload {
        card_id: card_id.clone(),
        mode: mode.as_str().to_string(),
        workflow_revision: checklist.workflow_revision,
        override_authorized: overrides.unmerged_discard,
        evidence_path: None,
    });
    let operation_id = with_board_mutation(|connection| {
        operations::begin(connection, operation_kind, &card_id, "execute", &payload)
    })?;

    let result = apply(request, &checklist, &context);

    match &result {
        Ok(_) => {
            // Completing the journal is the evidence that the retirement finished; losing
            // that write silently is how a card looks stuck after it was actually ended.
            crate::degrade::best_effort(
                "complete the retirement journal",
                with_board_mutation(|connection| {
                    operations::complete(connection, &operation_id, "execute")
                }),
            );
        }
        Err(error) => {
            let (code, detail) = failure_code(error);
            crate::degrade::best_effort(
                "record the retirement failure in the journal",
                with_board_mutation(|connection| {
                    operations::record_failure(connection, &operation_id, "execute", code, detail)
                }),
            );
        }
    }
    result
}

/// Repairs that only clear stale local state. Applying them is what "Automatic"
/// means; `cleanup_orphaned_environment` is excluded because it is itself a
/// retirement, and the network/checkout repairs stay explicit.
/// The repair this verdict can clear on its own: every repair the gate marks Automatic,
/// minus the explicit-only exceptions. Inverting the policy is the point — a whitelist
/// meant every new blocker needed a patch here before a card could end, which is how
/// 2595, 2597, 2591 and 2600 each became a manual chore. Needs-user repairs stay
/// instructions, never silent mutations.
fn self_healing_repair(verdict: &super::gate::GateVerdict) -> Option<&'static str> {
    verdict
        .blockers
        .iter()
        .filter_map(|blocker| super::gate::RepairId::from_str(&blocker.repair.id))
        .find(|id| {
            id.kind() == super::gate::RepairKind::Automatic
                && !super::gate::EXPLICIT_ONLY_REPAIRS.contains(&id.as_str())
        })
        .map(|id| id.as_str())
}

/// The verdict the self-healing loop reads. Health mode is the one that also refuses the
/// workflow action later (`enforce_action`), so the repair must be found there. It gets
/// the same generation knowledge as the repair it triggers: a health verdict that
/// assumes no session exists reports a live projection as stale, and the repair would
/// then find nothing to clear and fail the whole retirement.
fn self_healing_verdict(
    connection: &Connection,
    card_id: &str,
    live_pi_generations: Option<&[String]>,
) -> Result<super::gate::GateVerdict, String> {
    let mut context = super::gate::GateContext::health();
    if let Some(generations) = live_pi_generations {
        context = context.with_live_pi_generations(generations.to_vec());
    }
    super::gate::evaluate(connection, card_id, context)
}

/// Clear every automatic, non-explicit blocker before the operator is shown a verdict.
/// The preflight exists to describe what a human must decide, not to hand back chores the
/// app can finish itself.
pub(in crate::kanban) fn self_heal_before_ending(
    card_id: &str,
    pi: &Mutex<crate::pi_rpc::PiRpcRegistry>,
) -> Result<(), String> {
    let pulled = with_read_connection(|connection| {
        super::gate::sync_target_checkout(connection, card_id)
    })
    .unwrap_or(false);
    if pulled {
        crate::degrade::best_effort(
            "record the target pull planned before cleanup",
            with_write_connection(|connection| super::gate::record_target_pull(connection, card_id)),
        );
    }
    let live = crate::pi_rpc::card_pi_live_generations(pi, card_id).ok();
    apply_self_healing_repairs(card_id, live.as_deref())
}

/// The journal code for a retirement failure, from the class the failure reports. The
/// message stays the explanation; the code is what a UI or an agent can branch on.
fn failure_code(error: &str) -> (&'static str, &str) {
    if let Some((code, message)) = error.split_once('\n') {
        if let Some(specific) = code.strip_prefix("retirement_blocked") {
            let specific = specific.trim_start_matches(':');
            return (
                if specific.is_empty() {
                    "retirement_blocked"
                } else {
                    // Leaked once per distinct blocker code; a handful in practice.
                    Box::leak(format!("retirement_blocked:{specific}").into_boxed_str())
                },
                message,
            );
        }
    }
    let code = match crate::failure::classify(error) {
        crate::failure::FailureKind::Blocked => "retirement_blocked:workflow",
        crate::failure::FailureKind::Conflict => "retirement_conflict",
        crate::failure::FailureKind::Transient => "retirement_transient",
        _ => "retirement_failed",
    };
    (code, error)
}

fn apply_self_healing_repairs(
    card_id: &str,
    live_pi_generations: Option<&[String]>,
) -> Result<(), String> {
    // Bounded: each pass either applies one repair or stops.
    for _ in 0..super::gate::RepairId::ALL.len() + 1 {
        let verdict =
            with_read_connection(|connection| self_healing_verdict(connection, card_id, live_pi_generations))?;
        let Some(repair) = self_healing_repair(&verdict) else { return Ok(()) };
        super::gate::apply_repair(
            card_id,
            repair,
            &super::gate::RepairContext::with_live_pi_generations(
                live_pi_generations.map(|generations| generations.to_vec()),
            ),
        )?;
    }
    Ok(())
}

fn apply(
    request: RetirementRequest,
    checklist: &RetirementChecklist,
    context: &RetirementContext<'_>,
) -> Result<RetirementOutcome, String> {
    match request {
        RetirementRequest::Preserve {
            card_id,
            expected_revision,
        } => preserve(&card_id, expected_revision, context).map(RetirementOutcome::Preserved),
        RetirementRequest::RemoveEnvironment {
            card_id,
            expected_workflow_revision,
            expected_environment_revision,
            expected_source_revision,
            expected_target_revision,
            expected_repository_id,
            expected_primary_checkout,
            expected_target_branch,
            override_authorized,
        } => {
            // Repository identity must match what the user inspected, exactly as the
            // seven former commands each checked. The checklist already ran, so a
            // changed repository is a conflict rather than a new policy decision.
            let contract = cleanup_preflight(&card_id, context.pty()?, context.pi()?)?;
            if contract.source_revision != expected_source_revision
                || contract.target_revision != expected_target_revision
                || contract.repository_id != expected_repository_id
                || contract.primary_checkout != expected_primary_checkout
                || contract.current_target_branch != expected_target_branch
            {
                return Err(
                    "Repository state changed after cleanup preflight; inspect it again".into(),
                );
            }
            let evidence = if override_authorized && !checklist.merged {
                preserve_evidence(checklist)?
            } else {
                None
            };
            if let Some(path) = evidence.as_deref() {
                record_evidence_event(&card_id, path)?;
            }
            let card = run_cleanup(
                &card_id,
                expected_workflow_revision,
                expected_environment_revision,
                expected_source_revision.as_deref().unwrap_or_default(),
                override_authorized,
                evidence.as_deref(),
                context.pty()?,
                context.pi()?,
            )?;
            Ok(RetirementOutcome::Removed(card))
        }
        RetirementRequest::RemoveCreation { card_id } => {
            remove_creation(&card_id).map(RetirementOutcome::Removed)
        }
        RetirementRequest::RemoveOrphanedEnvironment {
            card_id,
            environment_id,
            expected_environment_revision,
            confirmed,
        } => with_board_mutation(|connection| {
            remove_orphaned_environment_in(
                connection,
                &card_id,
                &environment_id,
                expected_environment_revision,
                confirmed,
            )
        })
        .map(|_| RetirementOutcome::RemovedResources),
        RetirementRequest::DiscardResources(candidate) => {
            let setup = context
                .setup
                .ok_or_else(|| "Retention requires supervised setup state".to_string())?;
            done_retention::retire_resources(candidate, context.pi()?, context.pty()?, setup)
                .map(|()| RetirementOutcome::RemovedResources)
        }
        RetirementRequest::DiscardRecord(candidate) => {
            let setup = context
                .setup
                .ok_or_else(|| "Retention requires supervised setup state".to_string())?;
            done_retention::retire_record(candidate, context.pi()?, context.pty()?, setup)
                .map(|_| RetirementOutcome::Nothing)
        }
        RetirementRequest::DeleteRecord { card_id } => {
            delete_record(&card_id).map(RetirementOutcome::Deleted)
        }
    }
}

fn preserve(
    card_id: &str,
    expected_revision: Option<i64>,
    context: &RetirementContext<'_>,
) -> Result<CardRuntimeCleanupResult, String> {
    let pi = context.pi()?;
    let pty = context.pty()?;
    let retry = with_read_connection(|connection| {
        let status = connection
            .query_row(
                "SELECT status,runtime_cleanup_status FROM kanban_cards WHERE id=?1",
                [card_id],
                |row| Ok((row.get::<_, String>(0)?, row.get::<_, Option<String>>(1)?)),
            )
            .optional()
            .map_err(db_error)?;
        Ok::<_, String>(match status {
            None => return Err("Kanban card was not found".to_string()),
            Some((status, runtime)) => {
                status == "done" && matches!(runtime.as_deref(), Some("pending" | "failed"))
            }
        })
    })?;
    let targets = if retry {
        with_board_mutation(|connection| {
            require_structural_capability(connection, card_id, WorkflowAction::RetryRuntimeCleanup)?;
            persisted_runtime_targets(connection, card_id)
        })?
    } else {
        let expected_revision =
            expected_revision.ok_or_else(|| "Card revision is required to close".to_string())?;
        with_board_mutation(|connection| {
            commit_card_close(connection, card_id, expected_revision)
        })?
    };
    finish_runtime_cleanup(card_id, targets, pi, pty)
}

fn remove_creation(card_id: &str) -> Result<KanbanCard, String> {
    coordinate_card_repository(card_id, false, || {
        let mut op = with_read_connection(|connection| {
            require_structural_capability(connection, card_id, WorkflowAction::CleanupCreation)?;
            load_creation_operation_row(connection, card_id)
        })?
        .ok_or_else(|| "No environment creation recovery is pending".to_string())?;
        if op.source_path.is_none() {
            // A failed setup may have created resources before recording its result.
            // Prove ownership once so cleanup targets exactly what it created.
            op = persist_validated_source(&op, None)?;
        }
        if !op.source_worktree_new {
            return Err(
                "Cleanup is unavailable because ownership of the source worktree is not proven"
                    .to_string(),
            );
        }
        update_creation_phase(
            card_id,
            "compensation_pending",
            op.source_path
                .as_ref()
                .map(|_| "User requested recovery cleanup"),
            true,
        )?;
        compensate_creation(&op)
    })
}

fn delete_record(card_id: &str) -> Result<BoardChange, String> {
    // stacks-lock: card files are deleted before the row commit for the same reason as a project deletion
    with_board_mutation(|connection| {
        if !validate_card_deletion(connection, card_id)? {
            return Ok(());
        }
        let directory = card_directory(card_id)?;
        if directory.exists() {
            fs::remove_dir_all(&directory)
                .map_err(|error| format!("Could not remove card directory: {error}"))?;
        }
        let transaction = connection.savepoint().map_err(db_error)?;
        transaction
            .execute("DELETE FROM kanban_cards WHERE id = ?1", [card_id])
            .map_err(db_error)?;
        transaction.commit().map_err(db_error)
    })?;
    with_read_connection(|connection| {
        Ok(BoardChange {
            upserts: Vec::new(),
            removed_ids: vec![card_id.to_string()],
            detail_invalidated_ids: Vec::new(),
            board_revision: board_revision(connection)?,
        })
    })
}

/// Repair for the orphaned-environment finding. Detection stays in `hygiene.rs`; the
/// repair itself is the same RemoveResources operation every other caller uses.
pub(in crate::kanban) fn remove_orphaned_environment_in(
    connection: &mut Connection,
    card_id: &str,
    environment_id: &str,
    expected_environment_revision: i64,
    confirmed: bool,
) -> Result<(), String> {
    if !confirmed {
        return Err("Explicit confirmation is required before cleaning up an environment".into());
    }
    let row = environment_rows(connection)?
        .into_iter()
        .find(|row| row.card_id == card_id && row.id == environment_id)
        .ok_or_else(|| "The environment is already gone; refresh board health.".to_string())?;
    if row.revision != expected_environment_revision {
        return Err("The environment changed after inspection; refresh board health.".into());
    }
    let evidence = inspect_environment(connection, &row)?.ok_or_else(|| {
        "The environment is still present or cannot be treated as orphaned.".to_string()
    })?;
    if !evidence.cleanup_available {
        return Err(format!(
            "Environment cleanup is not available: {}",
            evidence.reasons.join("; ")
        ));
    }
    let target_path = row
        .target_checkout_path
        .as_deref()
        .filter(|value| !value.trim().is_empty())
        .or(row.project_path.as_deref())
        .ok_or_else(|| "The environment has no target checkout to verify.".to_string())?;
    let target_branch = row
        .target_branch
        .as_deref()
        .or(row.project_target_branch.as_deref())
        .unwrap_or("main");
    let mut branch_disposition = "no local branch remained";
    if evidence.branch_exists && row.branch != target_branch {
        let checked_out = worktree_inventory(target_path)?
            .iter()
            .any(|worktree| worktree.branch.as_deref() == Some(row.branch.as_str()));
        if checked_out {
            branch_disposition = "local branch retained: checked out in another worktree";
        } else if branch_is_claimed_elsewhere(connection, &row.id, &row.branch)? {
            branch_disposition = "local branch retained: another resource ledger still claims it";
        } else if let Some(tip) = evidence.branch_tip.as_deref() {
            git_output(
                target_path,
                &[
                    "update-ref",
                    "-d",
                    &format!("refs/heads/{}", row.branch),
                    tip,
                ],
            )?;
            branch_disposition = "local branch deleted with exact-tip merge proof";
        }
    }
    let removed = connection
        .execute(
            "DELETE FROM card_environments WHERE id=?1 AND card_id=?2 AND revision=?3",
            params![row.id, row.card_id, row.revision],
        )
        .map_err(db_error)?;
    if removed != 1 {
        return Err("The environment changed during cleanup; refresh board health.".into());
    }
    connection
        .execute(
            "DELETE FROM card_pi_lifecycle WHERE card_id=?1",
            [&row.card_id],
        )
        .map_err(db_error)?;
    let updated = connection
        .execute(
            "UPDATE kanban_cards SET workflow_revision=workflow_revision+1,updated_at=?1 WHERE id=?2",
            params![unix_timestamp(), row.card_id],
        )
        .map_err(db_error)?;
    if updated != 1 {
        return Err("The card changed during environment cleanup; refresh board health.".into());
    }
    connection
        .execute(
            "INSERT INTO card_events(card_id,created_at,actor,event_type,outcome,summary)
             VALUES (?1,?2,'user','board_hygiene_cleanup_environment','success',?3)",
            params![
                row.card_id,
                unix_timestamp(),
                format!(
                    "Board hygiene removed orphaned environment {} ({branch_disposition})",
                    row.id
                )
            ],
        )
        .map_err(db_error)?;
    Ok(())
}

#[cfg(test)]
#[path = "retirement_tests.rs"]
mod tests;
