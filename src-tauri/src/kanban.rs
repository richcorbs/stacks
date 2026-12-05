use crate::{
    fs_paths::{app_data_dir, app_data_file},
    pi_rpc::{delete_pi_session_impl, PiRpcRegistry},
    pty::kill_ptys,
    pty_cwd::PtyRegistry,
    repository_coordinator,
    workspace_setup::{run_workspace_setup_durable, WorkspaceSetupState},
};
use rusqlite::{params, Connection, OptionalExtension};
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, HashMap, HashSet},
    fs,
    path::{Path, PathBuf},
    process::Command,
    sync::{atomic::AtomicBool, Mutex, OnceLock},
    time::{SystemTime, UNIX_EPOCH},
};
use tauri::{AppHandle, Emitter, Manager, State};
use workflow::{
    AgentFailureClass, CardStatus, CompletionOutcome, DeliveryWorkflow, EnvironmentLifecycle,
    PiLifecycleIntent, PiThread, PullRequestState, WorkflowAction, WorkflowActor,
    WorkflowCapability, WorkflowContext, WorkflowEventOutcome,
};

static BOARD_OPERATION_LOCK: OnceLock<Mutex<()>> = OnceLock::new();
static APP_HANDLE: OnceLock<AppHandle> = OnceLock::new();

pub(crate) fn set_app_handle(app: AppHandle) {
    let _ = APP_HANDLE.set(app);
}

mod cards;
mod cleanup;
mod commands;
mod domain;
mod done_retention;
pub(crate) use done_retention::{CARD_RESOURCE_START_LOCK, ensure_not_retiring as ensure_card_not_retiring};
pub use done_retention::{DoneCleanupCandidate, DoneCleanupPreview, DoneCleanupResult};
mod environment;
mod gate;
mod git_effects;
#[cfg(test)]
mod policy_tests;
#[cfg(test)]
mod test_support;
mod github_delivery;
mod health;
mod hygiene;
mod local_delivery;
mod operations;
mod parent_reconciliation;
mod provider_sync;
mod repository;
mod query_diagnostics;
mod retirement;
mod scripted_delivery;
mod superthread_identity;
mod superthread_refinement;
mod sync;
pub(crate) mod workflow;

pub(crate) use cards::{
    card_directory, card_pi_owner, card_pi_session, card_project_id, card_terminal_owner,
    create_local_card_for_project, project_pi_lifecycle_event, register_pi_lifecycle_generation,
    validate_card_pi_start, validate_card_terminal_start,
};
pub use commands::*;
pub use domain::*;
pub use hygiene::{kanban_board_health, kanban_board_health_cleanup_environment};
pub use parent_reconciliation::{kanban_parent_state_preflight, kanban_repair_parent_state};
#[allow(unused_imports)]
pub use environment::{EnvironmentStartPreflight, WorkflowOperationResult};
#[allow(unused_imports)]
pub use local_delivery::TargetMergePrepareResult;
pub(crate) use operations::ensure_card_delete_trigger;
pub(crate) use provider_sync::{
    executing_for_project, run_pending_once, supersede_for_mapping_change, unresolved_for_project,
};
#[cfg(test)]
pub(crate) use repository::{
    initialize_connection, initialize_database_in, initialize_once, migrate, DatabaseState,
};
pub(crate) use repository::{
    affect_project_cards, initialize_database, migrate_done_retention,
    reset_database_initialization, with_board_mutation, with_read_connection, with_write_connection,
    CURRENT_SCHEMA_MIGRATION,
};
pub(crate) use hygiene::startup_board_health_report;
pub(crate) use superthread_refinement::finish_superthread_refinement;

#[cfg(test)]
mod operations_tests;
#[cfg(test)]
mod tests;
#[cfg(test)]
mod tracking_tests;
