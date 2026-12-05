use super::repository::{fresh_card_snapshot, load_event_page};
use super::*;
#[allow(unused_imports)]
use super::{
    cards::*, cleanup::*, environment::*, github_delivery::*, local_delivery::*,
    scripted_delivery::*, sync::*,
};
use crate::superthread::SuperthreadService;

#[tauri::command]
pub fn kanban_cards() -> Result<BoardSnapshot, crate::app_error::AppError> { crate::app_error::string_result((|| {
    kanban_cards_operation()

    })())
    .map_err(crate::app_error::AppError::from) }

#[tauri::command]
pub fn kanban_card_snapshot(id: String) -> Result<CardSnapshot, crate::app_error::AppError> { crate::app_error::string_result((|| {
    kanban_card_snapshot_operation(id)

    })())
    .map_err(crate::app_error::AppError::from) }

#[tauri::command]
pub fn kanban_card_events(id: String, cursor: Option<CardEventCursor>, limit: Option<usize>) -> Result<CardEventPage, crate::app_error::AppError> { crate::app_error::string_result((|| {
    with_read_connection(|connection| load_event_page(connection, &id, cursor, limit.unwrap_or(25)))

    })())
    .map_err(crate::app_error::AppError::from) }

#[tauri::command]
pub async fn kanban_environment_health(
    app: tauri::AppHandle,
    card_ids: Vec<String>,
) -> Result<Vec<CardEnvironmentHealth>, crate::app_error::AppError> { crate::app_error::string_result(async {
    use tauri::Manager;
    let pi = app.state::<Mutex<PiRpcRegistry>>();
    let live_generations = card_ids
        .iter()
        .map(|card_id| {
            (
                card_id.clone(),
                crate::pi_rpc::card_pi_live_generations(pi.inner(), card_id).unwrap_or_default(),
            )
        })
        .collect();
    kanban_environment_health_operation(live_generations, card_ids).await

    }.await) .map_err(crate::app_error::AppError::from) }

#[tauri::command]
pub fn kanban_create_local_card(
    project_id: String,
    title: String,
    content: String,
    parent_id: Option<String>,
) -> Result<CardSnapshot, crate::app_error::AppError> { crate::app_error::string_result((|| {
    kanban_create_local_card_operation(project_id, title, content, parent_id)

    })())
    .map_err(crate::app_error::AppError::from) }

#[tauri::command]
pub fn kanban_update_local_card(
    id: String,
    title: Option<String>,
    content: Option<String>,
    parent_id: Option<String>,
    parent_specified: Option<bool>,
) -> Result<CardSnapshot, crate::app_error::AppError> { crate::app_error::string_result((|| {
    kanban_update_local_card_operation(id, title, content, parent_id, parent_specified)

    })())
    .map_err(crate::app_error::AppError::from) }

#[tauri::command]
pub fn kanban_finish_local_refinement(
    id: String,
    title: Option<String>,
    content: String,
    children: Option<Vec<ApprovedChildSpec>>,
) -> Result<KanbanCard, crate::app_error::AppError> { crate::app_error::string_result((|| {
    kanban_finish_local_refinement_operation(id, title, content, children)

    })())
    .map_err(crate::app_error::AppError::from) }

#[tauri::command]
pub fn kanban_skip_refinement(id: String, expected_revision: i64) -> Result<CardSnapshot, crate::app_error::AppError> { crate::app_error::string_result((|| {
    kanban_skip_refinement_operation(id, expected_revision)

    })())
    .map_err(crate::app_error::AppError::from) }

#[tauri::command]
pub fn kanban_open_card(id: String) -> Result<String, crate::app_error::AppError> { crate::app_error::string_result((|| {
    kanban_open_card_operation(id)

    })())
    .map_err(crate::app_error::AppError::from) }

#[tauri::command]
pub fn kanban_validate_project_deletion(project_id: String) -> Result<(), crate::app_error::AppError> { crate::app_error::string_result((|| {
    kanban_validate_project_deletion_operation(project_id)

    })())
    .map_err(crate::app_error::AppError::from) }

#[tauri::command]
pub fn kanban_delete_project_records(project_id: String) -> Result<(), crate::app_error::AppError> { crate::app_error::string_result((|| {
    kanban_delete_project_records_operation(project_id)

    })())
    .map_err(crate::app_error::AppError::from) }

#[tauri::command]
pub fn kanban_preview_done_cleanup() -> Result<DoneCleanupPreview, crate::app_error::AppError> { crate::app_error::string_result((|| {
    with_read_connection(|connection| super::done_retention::preview(connection, super::health::unix_timestamp()))

    })())
    .map_err(crate::app_error::AppError::from) }

#[tauri::command]
pub async fn kanban_clean_up_done_cards(
    candidates: Vec<DoneCleanupCandidate>,
    app: AppHandle,
) -> Result<DoneCleanupResult, crate::app_error::AppError> { crate::app_error::string_result(async {
    tauri::async_runtime::spawn_blocking(move || {
        super::done_retention::execute(candidates, app.state::<Mutex<PiRpcRegistry>>().inner(), app.state::<Mutex<PtyRegistry>>().inner(), app.state::<WorkspaceSetupState>().inner())
    }).await.map_err(|error| format!("Done cleanup worker failed: {error}"))?

    }.await) .map_err(crate::app_error::AppError::from) }

#[tauri::command]
pub fn kanban_delete_card(id: String) -> Result<BoardChange, crate::app_error::AppError> { crate::app_error::string_result((|| {
    kanban_delete_card_operation(id)

    })())
    .map_err(crate::app_error::AppError::from) }

#[tauri::command]
pub fn kanban_apply_workflow_action(
    id: String,
    action: WorkflowAction,
    expected_revision: i64,
) -> Result<CardSnapshot, crate::app_error::AppError> { crate::app_error::string_result((|| {
    kanban_apply_workflow_action_operation(id, action, expected_revision)

    })())
    .map_err(crate::app_error::AppError::from) }

#[tauri::command]
pub fn kanban_record_agent_retry(
    id: String,
    event_type: String,
    attempt: i64,
    max_attempts: i64,
    next_retry_at: Option<i64>,
) -> Result<CardSnapshot, crate::app_error::AppError> { crate::app_error::string_result((|| {
    kanban_record_agent_retry_operation(id, event_type, attempt, max_attempts, next_retry_at)

    })())
    .map_err(crate::app_error::AppError::from) }

#[tauri::command]
pub fn kanban_apply_pi_lifecycle_intent(
    id: String,
    thread: PiThread,
    intent: PiLifecycleIntent,
    generation: String,
    event_id: String,
    event_order: Option<i64>,
    failure_detail: Option<String>,
) -> Result<CardSnapshot, crate::app_error::AppError> { crate::app_error::string_result((|| {
    kanban_apply_pi_lifecycle_intent_operation(
        id,
        thread,
        intent,
        generation,
        event_id,
        event_order,
        failure_detail,
    )

    })())
    .map_err(crate::app_error::AppError::from) }

#[tauri::command]
pub fn kanban_start_refinement_launch(
    id: String,
    expected_workflow_revision: i64,
    expected_project_id: String,
) -> Result<CardSnapshot, crate::app_error::AppError> { crate::app_error::string_result((|| {
    kanban_start_refinement_launch_operation(id, expected_workflow_revision, expected_project_id)

    })())
    .map_err(crate::app_error::AppError::from) }

#[tauri::command]
pub fn kanban_record_refinement_launch_failure(
    id: String,
    expected_workflow_revision: i64,
    expected_project_id: String,
    error_detail: String,
) -> Result<CardSnapshot, crate::app_error::AppError> { crate::app_error::string_result((|| {
    kanban_record_refinement_launch_failure_operation(
        id,
        expected_workflow_revision,
        expected_project_id,
        error_detail,
    )

    })())
    .map_err(crate::app_error::AppError::from) }

#[tauri::command]
pub fn kanban_record_agent_launch_failure(
    id: String,
    expected_workflow_revision: i64,
    expected_project_id: String,
    error_detail: String,
) -> Result<CardSnapshot, crate::app_error::AppError> { crate::app_error::string_result((|| {
    kanban_record_agent_launch_failure_operation(
        id,
        expected_workflow_revision,
        expected_project_id,
        error_detail,
    )

    })())
    .map_err(crate::app_error::AppError::from) }

#[tauri::command]
pub fn kanban_status_metadata() -> Vec<workflow::StatusMetadata> {
    kanban_status_metadata_operation()
}

#[tauri::command]
pub fn kanban_close_card(
    id: String,
    expected_revision: i64,
    pi_registry: State<'_, Mutex<PiRpcRegistry>>,
    pty_registry: State<'_, Mutex<PtyRegistry>>,
    service: State<'_, SuperthreadService>,
) -> Result<CardRuntimeCleanupResult, crate::app_error::AppError> { crate::app_error::string_result((|| {
    let result =
        kanban_close_card_operation(id.clone(), expected_revision, pi_registry, pty_registry);
    let service = service.inner().clone();
    std::thread::spawn(move || {
        let _ = run_pending_once(service, Some(&id));
    });
    result

    })())
    .map_err(crate::app_error::AppError::from) }

#[tauri::command]
pub fn kanban_retry_runtime_cleanup(
    id: String,
    pi_registry: State<'_, Mutex<PiRpcRegistry>>,
    pty_registry: State<'_, Mutex<PtyRegistry>>,
) -> Result<CardRuntimeCleanupResult, crate::app_error::AppError> { crate::app_error::string_result((|| {
    kanban_retry_runtime_cleanup_operation(id, pi_registry, pty_registry)

    })())
    .map_err(crate::app_error::AppError::from) }

#[tauri::command]
pub fn kanban_reorder_cards(
    status: CardStatus,
    expected_card_ids: Vec<String>,
    card_ids: Vec<String>,
) -> Result<BoardChange, crate::app_error::AppError> { crate::app_error::string_result((|| {
    kanban_reorder_cards_operation(status, expected_card_ids, card_ids)

    })())
    .map_err(crate::app_error::AppError::from) }

#[tauri::command]
pub fn kanban_set_project(id: String, project_id: String) -> Result<CardSnapshot, crate::app_error::AppError> { crate::app_error::string_result((|| {
    kanban_set_project_operation(id, project_id)

    })())
    .map_err(crate::app_error::AppError::from) }

#[tauri::command]
pub async fn kanban_start_environment(
    state: State<'_, WorkspaceSetupState>,
    service: State<'_, SuperthreadService>,
    id: String,
    expected_workflow_revision: i64,
    setup_command: String,
    custom_command: bool,
    explicit_retry: Option<bool>,
) -> Result<KanbanCard, crate::app_error::AppError> { crate::app_error::string_result(async {
    let card_id = id.clone();
    let result = kanban_start_environment_operation(
        state,
        id,
        expected_workflow_revision,
        setup_command,
        custom_command,
        explicit_retry,
    )
    .await;
    if result.is_ok() {
        let service = service.inner().clone();
        let _ =
            tauri::async_runtime::spawn_blocking(move || run_pending_once(service, Some(&card_id)))
                .await;
    }
    result

    }.await) .map_err(crate::app_error::AppError::from) }

#[tauri::command]
pub async fn kanban_cleanup_environment_creation(id: String) -> Result<KanbanCard, crate::app_error::AppError> { crate::app_error::string_result(async {
    kanban_cleanup_environment_creation_operation(id).await

    }.await) .map_err(crate::app_error::AppError::from) }

#[tauri::command]
pub fn kanban_environment_start_preflight(
    id: String,
    expected_workflow_revision: i64,
) -> Result<EnvironmentStartPreflight, crate::app_error::AppError> { crate::app_error::string_result((|| {
    kanban_environment_start_preflight_operation(id, expected_workflow_revision)

    })())
    .map_err(crate::app_error::AppError::from) }

#[tauri::command]
pub fn kanban_save_environment_layout(
    id: String,
    split_layout: serde_json::Value,
    focused_pane_id: Option<String>,
    panes: Vec<CardPane>,
    expected_layout_revision: i64,
) -> Result<KanbanCard, crate::app_error::AppError> { crate::app_error::string_result((|| {
    kanban_save_environment_layout_operation(
        id,
        split_layout,
        focused_pane_id,
        panes,
        expected_layout_revision,
    )

    })())
    .map_err(crate::app_error::AppError::from) }

#[tauri::command]
pub fn kanban_set_merge_target(
    id: String,
    target_checkout_path: String,
    expected_environment_revision: i64,
) -> Result<KanbanCard, crate::app_error::AppError> { crate::app_error::string_result((|| {
    kanban_set_merge_target_operation(id, target_checkout_path, expected_environment_revision)

    })())
    .map_err(crate::app_error::AppError::from) }

#[tauri::command]
pub async fn kanban_approve_and_commit(
    id: String,
    expected_workflow_revision: i64,
    expected_environment_revision: i64,
) -> Result<WorkflowOperationResult, crate::app_error::AppError> { crate::app_error::string_result(async {
    crate::failure::classify_command(
        "approve_and_commit",
        kanban_approve_and_commit_operation(
            id,
            expected_workflow_revision,
            expected_environment_revision,
        )
        .await,
    )

    }.await) .map_err(crate::app_error::AppError::from) }

#[tauri::command]
pub async fn kanban_scripted_push(id: String) -> Result<ScriptedDeliveryResult, crate::app_error::AppError> { crate::app_error::string_result(async {
    scripted_delivery::push(id).await

    }.await) .map_err(crate::app_error::AppError::from) }

#[tauri::command]
pub async fn kanban_scripted_deploy(
    id: String,
    rerun_uncertain: Option<bool>,
) -> Result<ScriptedDeliveryResult, crate::app_error::AppError> { crate::app_error::string_result(async {
    scripted_delivery::deploy(id, rerun_uncertain.unwrap_or(false)).await

    }.await) .map_err(crate::app_error::AppError::from) }

#[tauri::command]
pub fn kanban_cancel_scripted_deployment(id: String) -> Result<(), crate::app_error::AppError> { crate::app_error::string_result((|| {
    scripted_delivery::cancel(id)

    })())
    .map_err(crate::app_error::AppError::from) }

#[tauri::command]
pub fn kanban_confirm_scripted_deployed(id: String) -> Result<ScriptedDeliveryResult, crate::app_error::AppError> { crate::app_error::string_result((|| {
    scripted_delivery::confirm(id)

    })())
    .map_err(crate::app_error::AppError::from) }

#[tauri::command]
pub async fn kanban_merge_card(
    service: State<'_, SuperthreadService>,
    id: String,
    expected_workflow_revision: i64,
    expected_environment_revision: i64,
) -> Result<WorkflowOperationResult, crate::app_error::AppError> { crate::app_error::string_result(async {
    let card_id = id.clone();
    let result = kanban_merge_card_operation(
        id,
        expected_workflow_revision,
        expected_environment_revision,
    )
    .await;
    if result.is_ok() {
        let service = service.inner().clone();
        let _ =
            tauri::async_runtime::spawn_blocking(move || run_pending_once(service, Some(&card_id)))
                .await;
    }
    result

    }.await) .map_err(crate::app_error::AppError::from) }

#[tauri::command]
pub async fn kanban_prepare_target_merge(
    id: String,
    expected_workflow_revision: i64,
    expected_environment_revision: i64,
) -> Result<TargetMergePrepareResult, crate::app_error::AppError> { crate::app_error::string_result(async {
    kanban_prepare_target_merge_operation(
        id,
        expected_workflow_revision,
        expected_environment_revision,
    )
    .await

    }.await) .map_err(crate::app_error::AppError::from) }

#[tauri::command]
pub async fn kanban_finalize_target_merge(
    id: String,
    operation_id: String,
) -> Result<WorkflowOperationResult, crate::app_error::AppError> { crate::app_error::string_result(async {
    kanban_finalize_target_merge_operation(id, operation_id).await

    }.await) .map_err(crate::app_error::AppError::from) }

#[tauri::command]
pub async fn kanban_abort_target_merge(
    id: String,
    operation_id: String,
) -> Result<KanbanCard, crate::app_error::AppError> { crate::app_error::string_result(async {
    kanban_abort_target_merge_operation(id, operation_id).await

    }.await) .map_err(crate::app_error::AppError::from) }

#[tauri::command]
pub async fn kanban_cleanup_preflight(app: AppHandle, id: String) -> Result<CleanupPreflight, crate::app_error::AppError> { crate::app_error::string_result(async {
    kanban_cleanup_preflight_operation(app, id).await

    }.await) .map_err(crate::app_error::AppError::from) }

#[tauri::command]
pub async fn kanban_cleanup_inventory(app: AppHandle, project_id: Option<String>) -> Result<CleanupInventory, crate::app_error::AppError> { crate::app_error::string_result(async {
    kanban_cleanup_inventory_operation(app, project_id).await

    }.await) .map_err(crate::app_error::AppError::from) }

#[tauri::command]
pub async fn kanban_cleanup_environment(
    app: AppHandle,
    id: String,
    expected_workflow_revision: i64,
    expected_environment_revision: i64,
    expected_source_revision: Option<String>,
    expected_target_revision: Option<String>,
    expected_repository_id: Option<String>,
    expected_primary_checkout: Option<String>,
    expected_target_branch: Option<String>,
    cleanup_anyway: bool,
) -> Result<KanbanCard, crate::app_error::AppError> { crate::app_error::string_result(async {
    crate::failure::classify_command(
        "cleanup_environment",
        kanban_cleanup_environment_operation(
            app,
            id,
            expected_workflow_revision,
            expected_environment_revision,
            expected_source_revision,
            expected_target_revision,
            expected_repository_id,
            expected_primary_checkout,
            expected_target_branch,
            cleanup_anyway,
        )
        .await,
    )

    }.await) .map_err(crate::app_error::AppError::from) }

#[tauri::command]
pub async fn kanban_refresh_pull_request(
    id: String,
) -> Result<KanbanPullRequestRefreshResult, crate::app_error::AppError> { crate::app_error::string_result(async {
    crate::failure::classify_command("refresh_pull_request", kanban_refresh_pull_request_operation(id).await)

    }.await) .map_err(crate::app_error::AppError::from) }

#[tauri::command]
pub async fn kanban_create_pull_request(
    id: String,
    expected_workflow_revision: i64,
    feature_environment: bool,
) -> Result<KanbanCard, crate::app_error::AppError> { crate::app_error::string_result(async {
    crate::failure::classify_command(
        "create_pull_request",
        kanban_create_pull_request_operation(id, expected_workflow_revision, feature_environment)
            .await,
    )

    }.await) .map_err(crate::app_error::AppError::from) }

#[tauri::command]
pub async fn kanban_merge_pull_request(
    service: State<'_, SuperthreadService>,
    id: String,
    expected_workflow_revision: i64,
) -> Result<KanbanCard, crate::app_error::AppError> { crate::app_error::string_result(async {
    let card_id = id.clone();
    let result = kanban_merge_pull_request_operation(id, expected_workflow_revision).await;
    if result.is_ok() {
        let service = service.inner().clone();
        let _ =
            tauri::async_runtime::spawn_blocking(move || run_pending_once(service, Some(&card_id)))
                .await;
    }
    result

    }.await) .map_err(crate::app_error::AppError::from) }

#[tauri::command]
pub async fn kanban_sync_superthread_cards(
    service: State<'_, SuperthreadService>,
    owner_project_id: String,
    snapshot: SuperthreadSyncSnapshot,
) -> Result<BoardChange, crate::app_error::AppError> { crate::app_error::string_result(async {
    let result = kanban_sync_superthread_cards_operation(owner_project_id, snapshot)?;
    let provider = service.inner().clone();
    let _ = tauri::async_runtime::spawn_blocking(move || run_pending_once(provider, None)).await;
    Ok(result)

    }.await) .map_err(crate::app_error::AppError::from) }

#[tauri::command]
pub async fn kanban_retry_provider_sync(
    service: State<'_, SuperthreadService>,
    id: String,
) -> Result<CardSnapshot, crate::app_error::AppError> { crate::app_error::string_result(async {
    let provider = service.inner().clone();
    let card_id = id.clone();
    tauri::async_runtime::spawn_blocking(move || run_pending_once(provider, Some(&card_id)))
        .await
        .map_err(|error| format!("Provider synchronization worker failed: {error}"))??;
    fresh_card_snapshot(&id)

    }.await) .map_err(crate::app_error::AppError::from) }

/// One click for every automatic repair, and the explicit instruction for every
/// repair that needs a human. The response is the gate's new verdict, so the banner
/// updates from the same evaluation that blocked the card.
#[tauri::command]
pub async fn kanban_apply_card_repair(
    app: AppHandle,
    service: State<'_, SuperthreadService>,
    card_id: String,
    repair_id: String,
) -> Result<CardEnvironmentHealth, crate::app_error::AppError> { crate::app_error::string_result(async {
    let id = super::gate::RepairId::from_str(&repair_id)
        .ok_or_else(|| format!("Unknown card repair {repair_id:?}"))?;
    if id == super::gate::RepairId::RetryProviderSync {
        let provider = service.inner().clone();
        let target = card_id.clone();
        tauri::async_runtime::spawn_blocking(move || run_pending_once(provider, Some(&target)))
            .await
            .map_err(|error| format!("Provider synchronization worker failed: {error}"))??;
        return with_read_connection(|connection| {
            super::gate::environment_health(connection, &card_id)
        });
    }
    let pi = app.state::<Mutex<PiRpcRegistry>>();
    let live_generations = crate::pi_rpc::card_pi_live_generations(pi.inner(), &card_id)?;
    let target = card_id.clone();
    let verdict = tauri::async_runtime::spawn_blocking(move || {
        super::gate::apply_repair(
            &target,
            &repair_id,
            &super::gate::RepairContext::with_live_pi_generations(Some(live_generations)),
        )
    })
    .await
    .map_err(|error| format!("Card repair worker failed: {error}"))??;
    Ok(verdict.issues(&card_id))

    }.await) .map_err(crate::app_error::AppError::from) }
