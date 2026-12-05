use std::sync::Mutex;
use tauri::{AppHandle, Manager};
use uuid::Uuid;

mod app_error;
mod app_events;
mod app_idle;
mod automation;
mod database_backup;
mod degrade;
pub mod dev_seed;
mod failure;
mod fs_paths;
mod git;
mod github;
mod global_terminal;
mod kanban;
mod logging;
mod menu;
mod open;
mod pi_paths;
mod pi_rpc;
mod process;
mod process_group;
mod project_direct;
mod pty;
mod pty_command;
mod pty_cwd;
mod release;
mod repository_coordinator;
mod settings;
mod settings_model;
mod split_tree;
mod store;
mod superthread;
mod workspace_setup;
use app_events::{handle_menu_event, setup_main_window};
use dev_seed::startup_card_recovery_allowed;
use automation::AutomationState;
use git::{
    cleanup_git_worktree, git_change_summary, git_diff_files, git_file_diff, git_info,
    remove_git_worktree,
};
use github::{
    github_action_runs, github_current_pull_request, github_merge_pull_request,
    github_pull_requests,
};
use global_terminal::{global_terminal_load_or_create, global_terminal_save};
use kanban::{
    kanban_abort_target_merge, kanban_apply_card_repair, kanban_apply_pi_lifecycle_intent, kanban_apply_workflow_action,
    kanban_approve_and_commit, kanban_board_health, kanban_board_health_cleanup_environment,
    kanban_cancel_scripted_deployment, kanban_card_events,
    kanban_card_snapshot, kanban_cards, kanban_cleanup_environment, kanban_cleanup_environment_creation,
    kanban_cleanup_inventory, kanban_cleanup_preflight,
    kanban_close_card, kanban_confirm_scripted_deployed, kanban_create_local_card,
    kanban_create_pull_request, kanban_delete_card, kanban_delete_project_records,
    kanban_preview_done_cleanup, kanban_clean_up_done_cards,
    kanban_environment_health, kanban_environment_start_preflight, kanban_finalize_target_merge,
    kanban_finish_local_refinement, kanban_merge_card, kanban_merge_pull_request, kanban_open_card,
    kanban_parent_state_preflight, kanban_repair_parent_state, kanban_prepare_target_merge, kanban_record_agent_launch_failure,
    kanban_record_agent_retry, kanban_record_refinement_launch_failure, kanban_refresh_pull_request,
    kanban_reorder_cards, kanban_retry_provider_sync, kanban_retry_runtime_cleanup,
    kanban_save_environment_layout, kanban_scripted_deploy, kanban_scripted_push,
    kanban_set_merge_target, kanban_set_project, kanban_start_environment,
    kanban_start_refinement_launch, kanban_skip_refinement, kanban_status_metadata,
    kanban_sync_superthread_cards, kanban_update_local_card, kanban_validate_project_deletion,
};
use menu::app_menu;
use open::{open_path_in_editor, open_url};
use pi_paths::discover_pi_paths;
use pi_rpc::{
    delete_pi_session, pi_mcp_local_status, pi_project_trusted, pi_session_exists, pi_session_mcp_enabled, pi_session_mcp_env_names, send_pi_rpc, set_pi_project_trusted,
    start_pi_session, stop_pi_session, PiRpcRegistry,
};
use project_direct::{
    project_direct_delete, project_direct_load_or_create, project_direct_save_layout,
};
use pty::{kill_pty, resize_pty, spawn_pty, write_pty};
use pty_cwd::{pty_cwd, PtyRegistry};
use release::{release_setup, release_command, release_latest, release_state};
use settings::{
    load_settings, patch_app_settings, reset_settings, save_app_settings,
    save_current_window_state, save_window_state,
};
use store::{
    create_project, delete_project, load_project_notes, load_store, save_project_notes, save_store,
    update_project_configuration,
};
use superthread::{
    superthread_board_cards, superthread_board_lists, superthread_boards, superthread_boards_for_space, superthread_card,
    superthread_create_card, superthread_test_connection, superthread_test_mapping, SuperthreadService,
};
use workspace_setup::{cancel_workspace_setup, WorkspaceSetupState};

/// The recent log, newest last. Diagnostics surfaces paste this instead of asking an
/// operator to describe what happened.
#[tauri::command]
fn diagnostics_tail(lines: Option<usize>) -> Vec<String> {
    logging::tail(lines.unwrap_or(200).min(2_000))
}

#[tauri::command]
fn new_id() -> String {
    Uuid::new_v4().to_string()
}

#[tauri::command]
fn quit_app(app: AppHandle) {
    app.exit(0);
}

#[tauri::command]
fn restart_app(app: AppHandle, window: tauri::Window) -> Result<(), crate::app_error::AppError> { crate::app_error::string_result((|| {
    save_current_window_state(window).map_err(|error| error.message)?;
    app.restart()

    })())
    .map_err(crate::app_error::AppError::from) }

/// Everything that needs a usable database. Runs on the main thread, including when
/// usability comes from a restored snapshot.
fn finish_startup(app: &AppHandle) -> Result<(), Box<dyn std::error::Error>> {
    fs_paths::mark_production_data_copy_verified().map_err(std::io::Error::other)?;
    kanban::set_app_handle(app.clone());
    let provider = app.state::<SuperthreadService>().inner().clone();
    tauri::async_runtime::spawn_blocking(move || {
        if let Err(error) = kanban::run_pending_once(provider, None) {
            eprintln!("Startup Superthread synchronization failed: {error}");
        }
    });
    // Report-only and deliberately after window setup: startup must never repair
    // silently or block the first frame on filesystem/Git inspection.
    tauri::async_runtime::spawn_blocking(move || match kanban::startup_board_health_report() {
        Ok(report) if !report.findings.is_empty() => eprintln!(
            "Board health startup report: {} finding(s); open Settings > Diagnostics to review",
            report.findings.len()
        ),
        Ok(_) => {}
        Err(error) => eprintln!("Board health startup report failed: {error}"),
    });
    setup_main_window(app)?;
    let state = app.state::<AutomationState>().inner().clone();
    if let Err(err) = automation::start_server(app.clone(), state) {
        eprintln!("Stacks automation is unavailable: {err}");
    }
    if let Some(window) = app.get_webview_window("main") {
        let _ = window.show();
        let _ = window.set_focus();
    }
    Ok(())
}

/// Database recovery on a worker thread: `blocking_show` must never run on the main thread.
fn schedule_database_recovery(app: AppHandle, error: String) {
    std::thread::spawn(move || {
        let snapshot = match database_backup::run_recovery_dialog(&app, &error) {
            database_backup::RecoveryAction::Restore(snapshot) => snapshot,
            database_backup::RecoveryAction::Quit => {
                app.exit(1);
                return;
            }
        };
        if let Err(error) = database_backup::restore_snapshot(&snapshot) {
            database_backup::show_fatal_error(&app, &error);
            app.exit(1);
            return;
        }
        // A failed initialization must not be terminal: reset it and retry in this process.
        kanban::reset_database_initialization();
        if let Err(error) = kanban::initialize_database() {
            database_backup::show_fatal_error(&app, &error);
            app.exit(1);
            return;
        }
        let handle = app.clone();
        if let Err(error) = app.run_on_main_thread(move || {
            if let Err(error) = finish_startup(&handle) {
                eprintln!("Stacks failed to finish startup after restoring a snapshot: {error}");
                handle.exit(1);
            }
        }) {
            eprintln!("Could not resume startup after restoring a snapshot: {error}");
            app.exit(1);
        }
    });
}

pub fn run() {
    logging::init();
    if let Some(exit_code) = automation::handle_cli_invocation() {
        std::process::exit(exit_code);
    }
    if automation::activate_existing_instance() {
        return;
    }

    let automation_state = AutomationState::default();
    let run_result = tauri::Builder::default()
        .menu(app_menu)
        .on_menu_event(|app, event| handle_menu_event(app, event.id().as_ref()))
        .plugin(tauri_plugin_clipboard_manager::init())
        .plugin(tauri_plugin_notification::init())
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_process::init())
        .plugin(tauri_plugin_updater::Builder::new().build())
        .manage(Mutex::new(PtyRegistry::default()))
        .manage(Mutex::new(PiRpcRegistry::default()))
        .manage(WorkspaceSetupState::default())
        .manage(automation_state.clone())
        .manage(SuperthreadService::default())
        .invoke_handler(tauri::generate_handler![
            diagnostics_tail,
            load_store,
            save_store,
            create_project,
            update_project_configuration,
            delete_project,
            load_project_notes,
            save_project_notes,
            load_settings,
            save_window_state,
            save_current_window_state,
            save_app_settings,
            patch_app_settings,
            reset_settings,
            startup_card_recovery_allowed,
            new_id,
            quit_app,
            restart_app,
            app_idle::app_idle_snapshot,
            open_path_in_editor,
            open_url,
            spawn_pty,
            write_pty,
            resize_pty,
            kill_pty,
            pty_cwd,
            global_terminal_load_or_create,
            global_terminal_save,
            start_pi_session,
            pi_session_exists,
            pi_project_trusted,
            set_pi_project_trusted,
            send_pi_rpc,
            pi_session_mcp_enabled,
            pi_session_mcp_env_names,
            pi_mcp_local_status,
            discover_pi_paths,
            stop_pi_session,
            delete_pi_session,
            git_info,
            git_change_summary,
            git_diff_files,
            git_file_diff,
            remove_git_worktree,
            cleanup_git_worktree,
            github_pull_requests,
            github_current_pull_request,
            github_action_runs,
            github_merge_pull_request,
            kanban_cards,
            kanban_board_health,
            kanban_board_health_cleanup_environment,
            kanban_card_snapshot,
            kanban_card_events,
            kanban_create_local_card,
            kanban_update_local_card,
            kanban_finish_local_refinement,
            kanban_open_card,
            kanban_delete_card,
            kanban_preview_done_cleanup,
            kanban_clean_up_done_cards,
            kanban_validate_project_deletion,
            kanban_delete_project_records,
            kanban_sync_superthread_cards,
            kanban_apply_workflow_action,
            kanban_apply_pi_lifecycle_intent,
            kanban_record_agent_retry,
            kanban_start_refinement_launch,
            kanban_skip_refinement,
            kanban_record_refinement_launch_failure,
            kanban_record_agent_launch_failure,
            kanban_status_metadata,
            kanban_reorder_cards,
            kanban_set_project,
            kanban_environment_health,
            kanban_environment_start_preflight,
            kanban_start_environment,
            kanban_cleanup_environment_creation,
            kanban_cleanup_preflight,
            kanban_parent_state_preflight,
            kanban_repair_parent_state,
            kanban_cleanup_inventory,
            kanban_cleanup_environment,
            kanban_close_card,
            kanban_retry_provider_sync,
            kanban_apply_card_repair,
            kanban_retry_runtime_cleanup,
            kanban_create_pull_request,
            kanban_refresh_pull_request,
            kanban_merge_pull_request,
            kanban_set_merge_target,
            kanban_approve_and_commit,
            kanban_merge_card,
            kanban_scripted_push,
            kanban_scripted_deploy,
            kanban_cancel_scripted_deployment,
            kanban_confirm_scripted_deployed,
            kanban_prepare_target_merge,
            kanban_finalize_target_merge,
            kanban_abort_target_merge,
            kanban_save_environment_layout,
            project_direct_load_or_create,
            project_direct_save_layout,
            project_direct_delete,
            release_setup,
            release_command,
            release_latest,
            release_state,
            superthread_boards,
            superthread_boards_for_space,
            superthread_test_connection,
            superthread_board_lists,
            superthread_board_cards,
            superthread_card,
            superthread_create_card,
            superthread_test_mapping,
            cancel_workspace_setup,
        ])
        .setup(|app| {
            fs_paths::verify_production_data_copy().map_err(std::io::Error::other)?;
            if let Err(error) = kanban::initialize_database() {
                // Never leave a half-broken UI visible behind the recovery dialog.
                if let Some(window) = app.get_webview_window("main") {
                    let _ = window.hide();
                }
                schedule_database_recovery(app.handle().clone(), error);
                return Ok(());
            }
            finish_startup(app.handle())?;
            Ok(())
        })
        .run(tauri::generate_context!());

    automation::cleanup_server(&automation_state);
    if let Err(error) = run_result {
        eprintln!("Stacks failed to start: {error}");
        std::process::exit(1);
    }
}
