//! Schema migrations. Moved out of `repository.rs` unchanged: the DDL is the largest and
//! least-churning part of that file, and it has nothing to do with building card
//! projections. `CURRENT_SCHEMA_MIGRATION` and the `schema_migrations` pairing are
//! enforced by tests in `repository.rs`.

use super::{
    db_error, migrate_done_retention, migrate_done_status, migrate_refinement_statuses, operations,
    provider_sync,
};
use rusqlite::Connection;

pub(crate) fn migrate(connection: &Connection) -> Result<(), String> {
    connection.execute_batch(
        "CREATE TABLE IF NOT EXISTS schema_migrations (
            version INTEGER PRIMARY KEY,
            applied_at INTEGER NOT NULL
         );
         CREATE TABLE IF NOT EXISTS kanban_cards (
            id TEXT PRIMARY KEY,
            external_provider TEXT NOT NULL,
            external_id TEXT NOT NULL,
            title TEXT NOT NULL,
            content TEXT NOT NULL DEFAULT '',
            board_id TEXT NOT NULL DEFAULT '',
            board_title TEXT NOT NULL DEFAULT '',
            list_id TEXT NOT NULL DEFAULT '',
            list_title TEXT NOT NULL DEFAULT '',
            card_url TEXT NOT NULL DEFAULT '',
            assignee_names TEXT NOT NULL DEFAULT '[]',
            status TEXT NOT NULL DEFAULT 'needs_refinement'
                CHECK(status IN ('needs_refinement', 'refining', 'needs_refinement_input', 'ready', 'agent_working', 'needs_human', 'approved', 'done')),
            completion_outcome TEXT CHECK(completion_outcome IN ('merged', 'closed')),
            feature_environment INTEGER NOT NULL DEFAULT 0,
            delivery_operation_stage TEXT,
            delivery_error TEXT,
            runtime_cleanup_status TEXT CHECK(runtime_cleanup_status IN ('pending', 'complete', 'failed')),
            runtime_cleanup_error TEXT,
            workflow_revision INTEGER NOT NULL DEFAULT 1,
            record_revision INTEGER NOT NULL DEFAULT 1,
            project_id TEXT,
            workspace_id TEXT,
            parent_id TEXT,
            hierarchy_finalized INTEGER NOT NULL DEFAULT 0,
            provider_child_count INTEGER NOT NULL DEFAULT 0,
            provider_parent_title TEXT,
            created_at INTEGER NOT NULL,
            updated_at INTEGER NOT NULL,
            sort_order INTEGER NOT NULL DEFAULT 0,
            in_scope INTEGER NOT NULL DEFAULT 1,
            scope_suspended INTEGER NOT NULL DEFAULT 0,
            scope_prior_status TEXT,
            UNIQUE(external_provider, external_id)
         );
         CREATE INDEX IF NOT EXISTS kanban_cards_status_idx ON kanban_cards(status, updated_at);
         CREATE TABLE IF NOT EXISTS kanban_board_metadata (
            singleton INTEGER PRIMARY KEY CHECK(singleton = 1),
            board_revision INTEGER NOT NULL DEFAULT 0
         );
         INSERT OR IGNORE INTO kanban_board_metadata(singleton, board_revision) VALUES (1, 0);
         CREATE TABLE IF NOT EXISTS card_pull_requests (
            card_id TEXT PRIMARY KEY REFERENCES kanban_cards(id) ON DELETE CASCADE,
            repository TEXT NOT NULL,
            number INTEGER NOT NULL,
            title TEXT NOT NULL,
            url TEXT NOT NULL,
            state TEXT NOT NULL CHECK(state IN ('open', 'closed', 'merged')),
            draft INTEGER NOT NULL DEFAULT 0,
            ci_status TEXT NOT NULL DEFAULT 'unknown',
            review_state TEXT NOT NULL DEFAULT 'unknown',
            has_conflicts INTEGER NOT NULL DEFAULT 0,
            mergeable INTEGER NOT NULL DEFAULT 0,
            head_revision TEXT,
            updated_at INTEGER NOT NULL,
            UNIQUE(repository, number)
         );
         CREATE TABLE IF NOT EXISTS kanban_project_sequences (
            project_id TEXT PRIMARY KEY,
            next_number INTEGER NOT NULL
         );
         CREATE TABLE IF NOT EXISTS card_environments (
            id TEXT PRIMARY KEY,
            card_id TEXT NOT NULL UNIQUE REFERENCES kanban_cards(id) ON DELETE CASCADE,
            project_id TEXT NOT NULL,
            worktree_path TEXT NOT NULL,
            branch TEXT NOT NULL DEFAULT '',
            repository_id TEXT,
            target_checkout_path TEXT,
            target_branch TEXT,
            source_revision TEXT,
            target_revision TEXT,
            lifecycle_state TEXT NOT NULL DEFAULT 'ready' CHECK(lifecycle_state IN ('creating', 'ready', 'cleanup_pending', 'cleanup_failed')),
            revision INTEGER NOT NULL DEFAULT 1,
            created_at INTEGER NOT NULL,
            updated_at INTEGER NOT NULL
         );
         CREATE TABLE IF NOT EXISTS environment_creation_operations (
            id TEXT PRIMARY KEY,
            card_id TEXT NOT NULL UNIQUE REFERENCES kanban_cards(id) ON DELETE CASCADE,
            project_id TEXT NOT NULL,
            repository_id TEXT NOT NULL,
            expected_workflow_revision INTEGER NOT NULL,
            target_checkout_path TEXT NOT NULL,
            target_branch TEXT NOT NULL,
            observed_target_revision TEXT NOT NULL,
            setup_command TEXT NOT NULL,
            custom_command INTEGER NOT NULL DEFAULT 0,
            phase TEXT NOT NULL CHECK(phase IN ('prepared','setup_running','setup_complete','attaching','compensation_pending','recovery_required')),
            attempt_token TEXT,
            result_path TEXT NOT NULL,
            pre_worktrees TEXT NOT NULL,
            pre_branches TEXT NOT NULL,
            post_worktrees TEXT,
            post_branches TEXT,
            setup_result_cwd TEXT,
            setup_output TEXT,
            source_path TEXT,
            source_branch TEXT,
            source_revision TEXT,
            source_worktree_new INTEGER NOT NULL DEFAULT 0,
            source_branch_new INTEGER NOT NULL DEFAULT 0,
            worktree_removed INTEGER NOT NULL DEFAULT 0,
            error TEXT,
            cleanup_available INTEGER NOT NULL DEFAULT 0,
            revision INTEGER NOT NULL DEFAULT 1,
            created_at INTEGER NOT NULL,
            updated_at INTEGER NOT NULL
         );
         CREATE TABLE IF NOT EXISTS card_target_merge_operations (
            id TEXT PRIMARY KEY,
            card_id TEXT NOT NULL UNIQUE REFERENCES kanban_cards(id) ON DELETE CASCADE,
            environment_id TEXT NOT NULL,
            workflow_revision INTEGER NOT NULL,
            environment_revision INTEGER NOT NULL,
            initial_status TEXT NOT NULL CHECK(initial_status IN ('needs_human','approved')),
            repository_id TEXT NOT NULL,
            source_path TEXT NOT NULL,
            source_branch TEXT NOT NULL,
            target_checkout_path TEXT NOT NULL,
            target_branch TEXT NOT NULL,
            upstream_remote TEXT NOT NULL,
            upstream_merge_ref TEXT NOT NULL,
            source_revision TEXT NOT NULL,
            initial_target_revision TEXT NOT NULL,
            target_revision TEXT NOT NULL,
            remote_revision TEXT,
            pushed_target_revision TEXT,
            push_attempts INTEGER NOT NULL DEFAULT 0,
            phase TEXT NOT NULL CHECK(phase IN ('target_sync','target_conflicted','pushed','source_conflicted','source_merged')),
            conflict_paths TEXT NOT NULL DEFAULT '[]',
            created_at INTEGER NOT NULL,
            updated_at INTEGER NOT NULL
         );
         CREATE TABLE IF NOT EXISTS scripted_delivery_operations (
            card_id TEXT PRIMARY KEY REFERENCES kanban_cards(id) ON DELETE CASCADE,
            project_id TEXT NOT NULL,
            environment_id TEXT NOT NULL,
            repository_id TEXT NOT NULL,
            primary_checkout_path TEXT NOT NULL,
            target_branch TEXT NOT NULL,
            source_revision TEXT NOT NULL,
            merge_revision TEXT NOT NULL,
            verified_push_revision TEXT,
            deployed_revision TEXT,
            upstream_remote TEXT,
            upstream_ref TEXT,
            stage TEXT NOT NULL CHECK(stage IN ('merged','pushing','push_failed','pushed','deploying','deployment_failed','cancelled','uncertain','deployed')),
            attempt INTEGER NOT NULL DEFAULT 0,
            attempt_token TEXT,
            failure_class TEXT,
            summary TEXT,
            started_at INTEGER NOT NULL,
            updated_at INTEGER NOT NULL,
            completed_at INTEGER,
            revision INTEGER NOT NULL DEFAULT 1
         );
         CREATE TABLE IF NOT EXISTS card_cleanup_operations (
            card_id TEXT PRIMARY KEY REFERENCES kanban_cards(id) ON DELETE CASCADE,
            environment_id TEXT NOT NULL,
            workflow_revision INTEGER NOT NULL,
            environment_revision INTEGER NOT NULL,
            status TEXT NOT NULL CHECK(status IN ('pending', 'failed', 'completed')),
            phase TEXT NOT NULL,
            completion_outcome TEXT NOT NULL CHECK(completion_outcome IN ('merged', 'closed')),
            repository_id TEXT NOT NULL,
            source_path TEXT NOT NULL,
            target_path TEXT NOT NULL,
            source_branch TEXT NOT NULL,
            target_branch TEXT NOT NULL,
            source_revision TEXT NOT NULL,
            target_revision TEXT,
            delete_local_branch INTEGER NOT NULL,
            delete_remote_branch INTEGER NOT NULL,
            merged_pr_repository TEXT,
            merged_pr_number INTEGER,
            merged_pr_head_revision TEXT,
            pane_ids TEXT NOT NULL DEFAULT '[]',
            override_authorized INTEGER NOT NULL DEFAULT 0,
            registration_validated INTEGER NOT NULL DEFAULT 0,
            validation_completed_at INTEGER,
            error_code TEXT,
            error_detail TEXT,
            started_at INTEGER NOT NULL,
            updated_at INTEGER NOT NULL,
            completed_at INTEGER
         );
         CREATE TABLE IF NOT EXISTS card_panes (
            id TEXT PRIMARY KEY,
            environment_id TEXT NOT NULL REFERENCES card_environments(id) ON DELETE CASCADE,
            role TEXT NOT NULL,
            kind TEXT NOT NULL CHECK(kind IN ('terminal', 'pi')),
            command TEXT,
            sort_order INTEGER NOT NULL DEFAULT 0
         );
         CREATE TABLE IF NOT EXISTS card_layouts (
            environment_id TEXT PRIMARY KEY REFERENCES card_environments(id) ON DELETE CASCADE,
            split_layout TEXT NOT NULL,
            focused_pane_id TEXT,
            layout_revision INTEGER NOT NULL DEFAULT 1,
            updated_at INTEGER NOT NULL
         );
         CREATE TABLE IF NOT EXISTS card_events (
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            card_id TEXT NOT NULL REFERENCES kanban_cards(id) ON DELETE CASCADE,
            created_at INTEGER NOT NULL,
            actor TEXT NOT NULL,
            event_type TEXT NOT NULL,
            outcome TEXT NOT NULL,
            from_status TEXT,
            to_status TEXT,
            summary TEXT,
            error_code TEXT,
            error_detail TEXT
         );
         CREATE INDEX IF NOT EXISTS card_events_card_idx ON card_events(card_id, created_at DESC);
         CREATE TABLE IF NOT EXISTS card_pi_lifecycle (
            card_id TEXT NOT NULL REFERENCES kanban_cards(id) ON DELETE CASCADE,
            thread TEXT NOT NULL CHECK(thread IN ('planning','work')),
            generation TEXT NOT NULL,
            latest_event_order INTEGER NOT NULL DEFAULT -1,
            latest_event_id TEXT NOT NULL DEFAULT '',
            PRIMARY KEY(card_id, thread)
         );
         CREATE TABLE IF NOT EXISTS card_pi_lifecycle_events (
            card_id TEXT NOT NULL,
            thread TEXT NOT NULL,
            generation TEXT NOT NULL,
            event_id TEXT NOT NULL,
            PRIMARY KEY(card_id, thread, generation, event_id),
            FOREIGN KEY(card_id, thread) REFERENCES card_pi_lifecycle(card_id, thread) ON DELETE CASCADE
         );
         CREATE TRIGGER IF NOT EXISTS card_events_bound AFTER INSERT ON card_events BEGIN
            DELETE FROM card_events WHERE card_id = NEW.card_id AND id NOT IN (
              SELECT id FROM card_events WHERE card_id = NEW.card_id ORDER BY created_at DESC, id DESC LIMIT 200
            );
         END;
         INSERT OR IGNORE INTO schema_migrations(version, applied_at) VALUES (1, unixepoch());"
    ).map_err(db_error)?;
    // A deploying row cannot still have a supervised child after process restart.
    // Preserve the ambiguity rather than rerunning a potentially non-idempotent command.
    let has_delivery_columns = connection
        .prepare("PRAGMA table_info(kanban_cards)")
        .map_err(db_error)?
        .query_map([], |row| row.get::<_, String>(1))
        .map_err(db_error)?
        .collect::<Result<Vec<_>, _>>()
        .map_err(db_error)?
        .iter()
        .any(|column| column == "delivery_operation_stage");
    if has_delivery_columns {
        connection.execute("UPDATE scripted_delivery_operations SET stage='uncertain',failure_class='interrupted',summary='Stacks restarted before the deployment outcome was recorded',updated_at=unixepoch(),revision=revision+1 WHERE stage='deploying'", []).map_err(db_error)?;
        connection.execute("UPDATE kanban_cards SET delivery_operation_stage='uncertain',delivery_error='Deployment outcome is uncertain after restart.' WHERE id IN (SELECT card_id FROM scripted_delivery_operations WHERE stage='uncertain')", []).map_err(db_error)?;
    }
    connection.execute_batch("DROP TABLE IF EXISTS kanban_cleaned_cards; INSERT OR IGNORE INTO schema_migrations(version, applied_at) VALUES (66, unixepoch());").map_err(db_error)?;
    // Card #351 runs the server and console commands as terminal panes; the
    // per-card service definition table has no reader left.
    connection.execute_batch("DROP TABLE IF EXISTS card_service_definitions; INSERT OR IGNORE INTO schema_migrations(version, applied_at) VALUES (89, unixepoch());").map_err(db_error)?;
    migrate_done_status(connection)?;
    migrate_refinement_statuses(connection)?;
    let columns = connection
        .prepare("PRAGMA table_info(kanban_cards)")
        .map_err(db_error)?
        .query_map([], |row| row.get::<_, String>(1))
        .map_err(db_error)?
        .collect::<Result<Vec<_>, _>>()
        .map_err(db_error)?;
    if !columns.iter().any(|column| column == "sort_order") {
        connection
            .execute(
                "ALTER TABLE kanban_cards ADD COLUMN sort_order INTEGER NOT NULL DEFAULT 0",
                [],
            )
            .map_err(db_error)?;
    }
    if !columns.iter().any(|column| column == "assignee_names") {
        connection
            .execute(
                "ALTER TABLE kanban_cards ADD COLUMN assignee_names TEXT NOT NULL DEFAULT '[]'",
                [],
            )
            .map_err(db_error)?;
    }
    if !columns.iter().any(|column| column == "in_scope") {
        connection
            .execute(
                "ALTER TABLE kanban_cards ADD COLUMN in_scope INTEGER NOT NULL DEFAULT 1",
                [],
            )
            .map_err(db_error)?;
    }
    if !columns.iter().any(|column| column == "workflow_revision") {
        connection
            .execute(
                "ALTER TABLE kanban_cards ADD COLUMN workflow_revision INTEGER NOT NULL DEFAULT 1",
                [],
            )
            .map_err(db_error)?;
    }
    if !columns.iter().any(|column| column == "record_revision") {
        connection
            .execute(
                "ALTER TABLE kanban_cards ADD COLUMN record_revision INTEGER NOT NULL DEFAULT 1",
                [],
            )
            .map_err(db_error)?;
    }
    for (name, sql) in [
        (
            "runtime_cleanup_status",
            "ALTER TABLE kanban_cards ADD COLUMN runtime_cleanup_status TEXT CHECK(runtime_cleanup_status IN ('pending', 'complete', 'failed'))",
        ),
        (
            "runtime_cleanup_error",
            "ALTER TABLE kanban_cards ADD COLUMN runtime_cleanup_error TEXT",
        ),
        (
            "parent_id",
            "ALTER TABLE kanban_cards ADD COLUMN parent_id TEXT",
        ),
        (
            "hierarchy_finalized",
            "ALTER TABLE kanban_cards ADD COLUMN hierarchy_finalized INTEGER NOT NULL DEFAULT 0",
        ),
        (
            "provider_child_count",
            "ALTER TABLE kanban_cards ADD COLUMN provider_child_count INTEGER NOT NULL DEFAULT 0",
        ),
        (
            "provider_parent_title",
            "ALTER TABLE kanban_cards ADD COLUMN provider_parent_title TEXT",
        ),
        (
            "scope_suspended",
            "ALTER TABLE kanban_cards ADD COLUMN scope_suspended INTEGER NOT NULL DEFAULT 0",
        ),
        (
            "scope_prior_status",
            "ALTER TABLE kanban_cards ADD COLUMN scope_prior_status TEXT",
        ),
    ] {
        if !columns.iter().any(|column| column == name) {
            connection.execute(sql, []).map_err(db_error)?;
        }
    }
    connection
        .execute_batch(
            "CREATE INDEX IF NOT EXISTS kanban_cards_parent_idx ON kanban_cards(parent_id);
         INSERT OR IGNORE INTO schema_migrations(version, applied_at) VALUES (51, unixepoch());",
        )
        .map_err(db_error)?;
    let environment_columns = connection
        .prepare("PRAGMA table_info(card_environments)")
        .map_err(db_error)?
        .query_map([], |row| row.get::<_, String>(1))
        .map_err(db_error)?
        .collect::<Result<Vec<_>, _>>()
        .map_err(db_error)?;
    let layout_columns = connection
        .prepare("PRAGMA table_info(card_layouts)")
        .map_err(db_error)?
        .query_map([], |row| row.get::<_, String>(1))
        .map_err(db_error)?
        .collect::<Result<Vec<_>, _>>()
        .map_err(db_error)?;
    if !layout_columns
        .iter()
        .any(|column| column == "layout_revision")
    {
        connection
            .execute(
                "ALTER TABLE card_layouts ADD COLUMN layout_revision INTEGER NOT NULL DEFAULT 1",
                [],
            )
            .map_err(db_error)?;
    }
    connection
        .execute(
            "INSERT OR IGNORE INTO schema_migrations(version, applied_at) VALUES (52, unixepoch())",
            [],
        )
        .map_err(db_error)?;
    connection.execute_batch(
        "CREATE TABLE IF NOT EXISTS card_cleanup_operations (
            card_id TEXT PRIMARY KEY REFERENCES kanban_cards(id) ON DELETE CASCADE,
            environment_id TEXT NOT NULL, workflow_revision INTEGER NOT NULL, environment_revision INTEGER NOT NULL,
            status TEXT NOT NULL CHECK(status IN ('pending','failed','completed')), phase TEXT NOT NULL,
            completion_outcome TEXT NOT NULL CHECK(completion_outcome IN ('merged','closed')),
            repository_id TEXT NOT NULL, source_path TEXT NOT NULL, target_path TEXT NOT NULL,
            source_branch TEXT NOT NULL, target_branch TEXT NOT NULL, source_revision TEXT NOT NULL, target_revision TEXT,
            delete_local_branch INTEGER NOT NULL, delete_remote_branch INTEGER NOT NULL,
            merged_pr_repository TEXT, merged_pr_number INTEGER, merged_pr_head_revision TEXT,
            pane_ids TEXT NOT NULL DEFAULT '[]', override_authorized INTEGER NOT NULL DEFAULT 0,
            registration_validated INTEGER NOT NULL DEFAULT 0,
            validation_completed_at INTEGER, error_code TEXT, error_detail TEXT,
            started_at INTEGER NOT NULL, updated_at INTEGER NOT NULL, completed_at INTEGER
         );
         INSERT OR IGNORE INTO schema_migrations(version, applied_at) VALUES (53, unixepoch());"
    ).map_err(db_error)?;
    for (name, sql) in [
        (
            "repository_id",
            "ALTER TABLE card_environments ADD COLUMN repository_id TEXT",
        ),
        (
            "target_checkout_path",
            "ALTER TABLE card_environments ADD COLUMN target_checkout_path TEXT",
        ),
        (
            "target_branch",
            "ALTER TABLE card_environments ADD COLUMN target_branch TEXT",
        ),
        (
            "source_revision",
            "ALTER TABLE card_environments ADD COLUMN source_revision TEXT",
        ),
        (
            "target_revision",
            "ALTER TABLE card_environments ADD COLUMN target_revision TEXT",
        ),
    ] {
        if !environment_columns.iter().any(|column| column == name) {
            connection.execute(sql, []).map_err(db_error)?;
        }
    }
    connection
        .execute(
            "INSERT OR IGNORE INTO schema_migrations(version, applied_at) VALUES (70, unixepoch())",
            [],
        )
        .map_err(db_error)?;
    connection.execute_batch(
        "CREATE TABLE IF NOT EXISTS card_target_merge_operations (
            id TEXT PRIMARY KEY, card_id TEXT NOT NULL UNIQUE REFERENCES kanban_cards(id) ON DELETE CASCADE,
            environment_id TEXT NOT NULL, workflow_revision INTEGER NOT NULL, environment_revision INTEGER NOT NULL,
            initial_status TEXT NOT NULL CHECK(initial_status IN ('needs_human','approved')),
            repository_id TEXT NOT NULL, source_path TEXT NOT NULL, source_branch TEXT NOT NULL, target_branch TEXT NOT NULL,
            upstream_remote TEXT NOT NULL, upstream_merge_ref TEXT NOT NULL, source_revision TEXT NOT NULL, target_revision TEXT NOT NULL,
            target_source TEXT NOT NULL DEFAULT 'remote' CHECK(target_source IN ('local','remote')),
            phase TEXT NOT NULL CHECK(phase IN ('conflicted','merged')), conflict_paths TEXT NOT NULL DEFAULT '[]',
            created_at INTEGER NOT NULL, updated_at INTEGER NOT NULL
         );
         INSERT OR IGNORE INTO schema_migrations(version, applied_at) VALUES (71, unixepoch());"
    ).map_err(db_error)?;
    let target_merge_columns = connection
        .prepare("PRAGMA table_info(card_target_merge_operations)")
        .map_err(db_error)?
        .query_map([], |row| row.get::<_, String>(1))
        .map_err(db_error)?
        .collect::<Result<Vec<_>, _>>()
        .map_err(db_error)?;
    if !target_merge_columns
        .iter()
        .any(|column| column == "target_source")
    {
        // Operations created by the old schema only existed after a successful
        // fetch, so their selected target provenance is unambiguously remote.
        connection
            .execute(
                "ALTER TABLE card_target_merge_operations ADD COLUMN target_source TEXT NOT NULL DEFAULT 'remote' CHECK(target_source IN ('local','remote'))",
                [],
            )
            .map_err(db_error)?;
    }
    connection
        .execute(
            "INSERT OR IGNORE INTO schema_migrations(version, applied_at) VALUES (72, unixepoch())",
            [],
        )
        .map_err(db_error)?;
    let target_merge_columns = connection
        .prepare("PRAGMA table_info(card_target_merge_operations)")
        .map_err(db_error)?
        .query_map([], |row| row.get::<_, String>(1))
        .map_err(db_error)?
        .collect::<Result<Vec<_>, _>>()
        .map_err(db_error)?;
    if !target_merge_columns.iter().any(|column| column == "target_checkout_path") {
        // Preserve old pending source-worktree merges. They already selected a
        // fetched target, so treat it as pushed and resume at source verification.
        connection.execute_batch(
            "ALTER TABLE card_target_merge_operations RENAME TO card_target_merge_operations_v72;
             CREATE TABLE card_target_merge_operations (
                id TEXT PRIMARY KEY, card_id TEXT NOT NULL UNIQUE REFERENCES kanban_cards(id) ON DELETE CASCADE,
                environment_id TEXT NOT NULL, workflow_revision INTEGER NOT NULL, environment_revision INTEGER NOT NULL,
                initial_status TEXT NOT NULL CHECK(initial_status IN ('needs_human','approved')),
                repository_id TEXT NOT NULL, source_path TEXT NOT NULL, source_branch TEXT NOT NULL,
                target_checkout_path TEXT NOT NULL, target_branch TEXT NOT NULL,
                upstream_remote TEXT NOT NULL, upstream_merge_ref TEXT NOT NULL,
                source_revision TEXT NOT NULL, initial_target_revision TEXT NOT NULL, target_revision TEXT NOT NULL,
                remote_revision TEXT, pushed_target_revision TEXT, push_attempts INTEGER NOT NULL DEFAULT 0,
                phase TEXT NOT NULL CHECK(phase IN ('target_sync','target_conflicted','pushed','source_conflicted','source_merged')),
                conflict_paths TEXT NOT NULL DEFAULT '[]', created_at INTEGER NOT NULL, updated_at INTEGER NOT NULL
             );
             INSERT INTO card_target_merge_operations
                (id,card_id,environment_id,workflow_revision,environment_revision,initial_status,repository_id,source_path,source_branch,target_checkout_path,target_branch,upstream_remote,upstream_merge_ref,source_revision,initial_target_revision,target_revision,remote_revision,pushed_target_revision,push_attempts,phase,conflict_paths,created_at,updated_at)
             SELECT o.id,o.card_id,o.environment_id,o.workflow_revision,o.environment_revision,o.initial_status,o.repository_id,o.source_path,o.source_branch,COALESCE(e.target_checkout_path,''),o.target_branch,o.upstream_remote,o.upstream_merge_ref,o.source_revision,o.target_revision,o.target_revision,o.target_revision,o.target_revision,1,CASE o.phase WHEN 'conflicted' THEN 'source_conflicted' ELSE 'source_merged' END,o.conflict_paths,o.created_at,o.updated_at
             FROM card_target_merge_operations_v72 o LEFT JOIN card_environments e ON e.id=o.environment_id;
             DROP TABLE card_target_merge_operations_v72;"
        ).map_err(db_error)?;
    }
    connection.execute("INSERT OR IGNORE INTO schema_migrations(version, applied_at) VALUES (74, unixepoch())", []).map_err(db_error)?;
    connection.execute_batch(
        "CREATE TABLE IF NOT EXISTS provider_sync_operations (
            id TEXT PRIMARY KEY, card_id TEXT NOT NULL REFERENCES kanban_cards(id) ON DELETE CASCADE,
            kind TEXT NOT NULL CHECK(kind IN ('start_work','done')), provider TEXT NOT NULL, external_id TEXT NOT NULL,
            board_id TEXT NOT NULL, source_column_id TEXT NOT NULL, source_column_name TEXT NOT NULL,
            destination_column_id TEXT NOT NULL, destination_column_name TEXT NOT NULL,
            workflow_revision INTEGER NOT NULL, integration_revision INTEGER NOT NULL, project_id TEXT NOT NULL,
            api_token_env_var TEXT NOT NULL, state TEXT NOT NULL CHECK(state IN ('pending','running','failed','succeeded','stale','superseded')),
            logical_revision INTEGER NOT NULL DEFAULT 0,
            attempts INTEGER NOT NULL DEFAULT 0, error TEXT, created_at INTEGER NOT NULL, updated_at INTEGER NOT NULL, completed_at INTEGER,
            UNIQUE(card_id,kind,workflow_revision,integration_revision,logical_revision)
         );
         CREATE TABLE IF NOT EXISTS provider_sync_attempts (
            id INTEGER PRIMARY KEY AUTOINCREMENT, operation_id TEXT NOT NULL REFERENCES provider_sync_operations(id) ON DELETE CASCADE,
            attempt_number INTEGER NOT NULL, started_at INTEGER NOT NULL, finished_at INTEGER, outcome TEXT, error TEXT,
            UNIQUE(operation_id,attempt_number)
         );
         INSERT OR IGNORE INTO schema_migrations(version, applied_at) VALUES (73, unixepoch());"
    ).map_err(db_error)?;
    // The index belongs to the physical journal only; a retired journal is a view.
    if operations::is_physical_table(connection, "provider_sync_operations")? {
        connection.execute(
            "CREATE INDEX IF NOT EXISTS provider_sync_pending_idx ON provider_sync_operations(state,created_at)",
            [],
        ).map_err(db_error)?;
    }
    connection.execute_batch(
        "CREATE TABLE IF NOT EXISTS card_cleanup_evidence (
            card_id TEXT PRIMARY KEY REFERENCES card_cleanup_operations(card_id) ON DELETE CASCADE,
            recorded_target_path TEXT, recorded_target_branch TEXT, reconciled_target_path TEXT NOT NULL,
            reconciled_target_branch TEXT NOT NULL, merge_proof_type TEXT NOT NULL, merge_proof_detail TEXT NOT NULL,
            local_branch_disposition TEXT NOT NULL, remote_branch_disposition TEXT NOT NULL,
            remote_name TEXT, remote_tip TEXT, runtime_inventory TEXT NOT NULL, metadata_inventory TEXT NOT NULL,
            captured_at INTEGER NOT NULL
         );
         CREATE TABLE IF NOT EXISTS card_cleanup_phase_outcomes (
            card_id TEXT NOT NULL REFERENCES card_cleanup_operations(card_id) ON DELETE CASCADE,
            phase TEXT NOT NULL, outcome TEXT NOT NULL, detail TEXT, completed_at INTEGER NOT NULL,
            PRIMARY KEY(card_id,phase)
         );
         INSERT OR IGNORE INTO schema_migrations(version,applied_at) VALUES (75,unixepoch());"
    ).map_err(db_error)?;
    let cleanup_columns = connection
        .prepare("PRAGMA table_info(card_cleanup_operations)").map_err(db_error)?
        .query_map([], |row| row.get::<_, String>(1)).map_err(db_error)?
        .collect::<Result<Vec<_>, _>>().map_err(db_error)?;
    if !cleanup_columns.iter().any(|column| column == "override_authorized") {
        connection.execute("ALTER TABLE card_cleanup_operations ADD COLUMN override_authorized INTEGER NOT NULL DEFAULT 0", []).map_err(db_error)?;
    }
    connection.execute("INSERT OR IGNORE INTO schema_migrations(version,applied_at) VALUES (76,unixepoch())", []).map_err(db_error)?;
    // A stored count of zero is not an authoritative hierarchy read. Older
    // databases may have been partially hydrated; only verified provider detail
    // (sync/refinement) may restore leaf eligibility.
    connection.execute("INSERT OR IGNORE INTO schema_migrations(version,applied_at) VALUES (77,unixepoch())", []).map_err(db_error)?;
    migrate_done_retention(connection)?;
    // Older target-merge tables could be rebuilt without the provenance column by the
    // v74 step; the journal payload needs it for every write.
    let target_merge_columns = connection
        .prepare("PRAGMA table_info(card_target_merge_operations)")
        .map_err(db_error)?
        .query_map([], |row| row.get::<_, String>(1))
        .map_err(db_error)?
        .collect::<Result<Vec<_>, _>>()
        .map_err(db_error)?;
    if !target_merge_columns.iter().any(|column| column == "target_source") {
        connection
            .execute(
                "ALTER TABLE card_target_merge_operations ADD COLUMN target_source TEXT NOT NULL DEFAULT 'remote' CHECK(target_source IN ('local','remote'))",
                [],
            )
            .map_err(db_error)?;
    }
    operations::install(connection)?;
    operations::retire_legacy_journals(connection)?;
    connection.execute_batch("CREATE TABLE IF NOT EXISTS card_retirements (
        card_id TEXT PRIMARY KEY REFERENCES kanban_cards(id) ON DELETE CASCADE,
        done_entered_at INTEGER NOT NULL, identity TEXT NOT NULL, resources TEXT, evidence TEXT,
        phase TEXT NOT NULL DEFAULT 'runtime', error TEXT
    );
    CREATE TABLE IF NOT EXISTS retired_provider_cards (
        binding_id TEXT NOT NULL, external_id TEXT NOT NULL, retired_at INTEGER NOT NULL,
        PRIMARY KEY(binding_id,external_id)
    );
    INSERT OR IGNORE INTO schema_migrations(version,applied_at) VALUES (80,unixepoch());").map_err(db_error)?;
    provider_sync::recover_interrupted(connection)?;
    retire_release_journals(connection)?;
    for issue in operations::unreadable_operations(connection) {
        eprintln!("Operation journal row is not resumable: {issue}");
    }
    Ok(())
}

/// Releases are terminal-driven now: the journal tables written by the removed release
/// engine are neither read nor written, and every row they held was terminal. Drop them,
/// then reclaim the pages they occupied — `auto_vacuum` is off, so the file would keep
/// their space forever. Reclaiming is best effort and never blocks startup.
fn retire_release_journals(connection: &Connection) -> Result<(), String> {
    let retired: i64 = connection
        .query_row(
            "SELECT COUNT(*) FROM sqlite_master WHERE type='table' AND name IN ('release_operations','release_attempts')",
            [],
            |row| row.get(0),
        )
        .map_err(db_error)?;
    connection
        .execute_batch(
            "DROP TABLE IF EXISTS release_attempts;
             DROP TABLE IF EXISTS release_operations;
             INSERT OR IGNORE INTO schema_migrations(version,applied_at) VALUES (79,unixepoch());",
        )
        .map_err(db_error)?;
    // A failed compaction leaves the database correct and still reclaimable, so retry on
    // any later launch which leaves a meaningful share of the file on the freelist.
    if retired == 0 && !mostly_free(connection)? {
        return Ok(());
    }
    if let Err(error) = connection.execute_batch("VACUUM") {
        eprintln!("Retired release tables were dropped, but the database could not be compacted yet: {error}");
        return Ok(());
    }
    if let Err(error) = connection.execute_batch("PRAGMA wal_checkpoint(TRUNCATE)") {
        eprintln!("Retired release tables were dropped, but the write-ahead log could not be truncated: {error}");
    }
    Ok(())
}

/// True when at least a fifth of the file is free pages, which only follows a deliberate
/// purge of a large amount of data.
fn mostly_free(connection: &Connection) -> Result<bool, String> {
    let pages: i64 = connection
        .pragma_query_value(None, "page_count", |row| row.get(0))
        .map_err(db_error)?;
    let free: i64 = connection
        .pragma_query_value(None, "freelist_count", |row| row.get(0))
        .map_err(db_error)?;
    Ok(pages > 0 && free * 5 >= pages)
}

// Triggers cover workflow transitions, provider scope suspension/restoration and
// hierarchy reconciliation alike. Content edits and Done-to-Done syncs do not age cards.
