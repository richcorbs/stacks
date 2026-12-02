use super::*;
#[allow(unused_imports)]
use super::{
    cards::*, cleanup::*, domain::*, environment::*, git_effects::*, github_delivery::*, health::*,
    local_delivery::*, repository::*, sync::*,
};

use std::sync::atomic::{AtomicUsize, Ordering};

static TRACED_READS: AtomicUsize = AtomicUsize::new(0);

/// Opt-in read-only diagnostic: KANBAN_PROFILE_DB=/path/to/workflow.sqlite3
#[test]
#[ignore]
fn profile_card_first_read() {
    let path = std::env::var("KANBAN_PROFILE_DB").expect("set KANBAN_PROFILE_DB");
    let start = std::time::Instant::now();
    let connection = Connection::open_with_flags(&path, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY).unwrap();
    configure_connection(&connection).unwrap();
    eprintln!("connection: {:?}", start.elapsed());
    let id: String = connection.query_row("SELECT id FROM kanban_cards WHERE external_provider='superthread' ORDER BY length(content) DESC LIMIT 1", [], |row| row.get(0)).unwrap();
    let start = std::time::Instant::now();
    let card = get_card(&connection, &id).unwrap().unwrap();
    eprintln!("cold snapshot {id}: {:?} ({} events)", start.elapsed(), card.events.len());
    let start = std::time::Instant::now();
    get_card(&connection, &id).unwrap();
    eprintln!("warm snapshot: {:?}", start.elapsed());
    let start = std::time::Instant::now();
    let mut board_connection = Connection::open_with_flags(path, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY).unwrap();
    configure_connection(&board_connection).unwrap();
    let board = board_snapshot(&mut board_connection).unwrap();
    eprintln!("board snapshot: {:?} ({} cards)", start.elapsed(), board.cards.len());
}

fn count_traced_reads(sql: &str) {
    let sql = sql.trim_start();
    if sql.starts_with("SELECT") || sql.starts_with("WITH") {
        TRACED_READS.fetch_add(1, Ordering::Relaxed);
    }
}

fn test_project(connection: &Connection, id: &str, source: &str, path: &str) {
    crate::store::migrate_store_schema(connection).unwrap();
    connection.execute(
        "INSERT OR REPLACE INTO projects (id, name, path, kanban_source, superthread_spaces, superthread_board_id, superthread_incoming_columns, sort_order) VALUES (?1, ?1, ?2, ?3, ?4, ?5, ?6, 0)",
        params![id, path, source, (source == "superthread").then_some("Product"), (source == "superthread").then_some("board"), if source == "superthread" { r#"[{"id":"Doing","name":"Doing"}]"# } else { "[]" }],
    ).unwrap();
    if source == "superthread" {
        let binding = format!("test-binding:{id}");
        connection.execute("INSERT OR REPLACE INTO superthread_bindings(id,project_id,workspace_id,workspace_name,space_id,space_name,board_id,board_name,token_env_var,validation_revision,validated_at,state,created_at,updated_at) VALUES (?1,?2,?3,'Test','space','Product','board','Board','ST_TOKEN',1,unixepoch(),'active',unixepoch(),unixepoch())", params![binding,id,format!("workspace:{id}")]).unwrap();
        connection.execute("UPDATE projects SET superthread_binding_id=?1 WHERE id=?2", params![binding,id]).unwrap();
    }
}

fn test_superthread_snapshot(
    cards: Vec<KanbanCardSnapshot>,
    complete: bool,
) -> SuperthreadSyncSnapshot {
    SuperthreadSyncSnapshot {
        cards,
        parent_hydrations: Vec::new(),
        successful_scope_ids: vec!["space".into()],
        successful_board_ids: vec!["board".into()],
        failed_scopes: Vec::new(),
        complete,
    }
}

fn superthread_card(
    id: &str,
    content: Option<&str>,
    board: &str,
    list: &str,
    in_scope: bool,
) -> KanbanCardSnapshot {
    KanbanCardSnapshot {
        id: id.into(),
        title: format!("Card {id}"),
        content: content.map(str::to_string),
        board_id: board.into(),
        board_title: board.into(),
        list_id: list.into(),
        list_title: list.into(),
        card_url: String::new(),
        assignee_names: Vec::new(),
        task_parent_id: None,
        task_parent_title: None,
        parent_relationship_hydrated: false,
        total_task_children: 0,
        in_scope: Some(in_scope),
    }
}

fn local_card(connection: &mut Connection) -> KanbanCard {
    let transaction = connection.transaction().unwrap();
    let now = unix_timestamp();
    transaction.execute(
            "INSERT INTO kanban_cards
             (id, external_provider, external_id, title, content, status, project_id, created_at, updated_at)
             VALUES ('local:test', 'local:project', '1', 'Draft', 'Old description', 'needs_refinement', 'project', ?1, ?1)",
            [now],
        ).unwrap();
    transaction.commit().unwrap();
    get_card(connection, "local:test").unwrap().unwrap()
}

fn insert_ordered_card(
    connection: &Connection,
    id: &str,
    status: &str,
    order: i64,
    updated_at: i64,
) {
    connection.execute(
            "INSERT INTO kanban_cards (id,external_provider,external_id,title,status,created_at,updated_at,sort_order,in_scope)
             VALUES (?1,'local:p',?1,?1,?2,?3,?4,?3,1)",
            params![id, status, order, updated_at],
        ).unwrap();
}

fn ids(values: &[&str]) -> Vec<String> {
    values.iter().map(|value| value.to_string()).collect()
}

#[test]
fn reorder_retry_is_idempotent_and_uses_one_timestamp() {
    let mut connection = Connection::open_in_memory().unwrap();
    migrate(&connection).unwrap();
    crate::store::migrate_store_schema(&connection).unwrap();
    for (index, id) in ["a", "hidden", "b"].iter().enumerate() {
        insert_ordered_card(&connection, id, "ready", index as i64, 10 + index as i64);
    }
    let expected = ids(&["a", "hidden", "b"]);
    let desired = ids(&["b", "hidden", "a"]);
    reorder_cards(&mut connection, "ready", &expected, &desired).unwrap();
    let first = connection
        .prepare("SELECT id,sort_order,updated_at FROM kanban_cards ORDER BY sort_order,id")
        .unwrap()
        .query_map([], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, i64>(1)?,
                row.get::<_, i64>(2)?,
            ))
        })
        .unwrap()
        .collect::<Result<Vec<_>, _>>()
        .unwrap();
    assert_eq!(
        first.iter().map(|row| row.0.as_str()).collect::<Vec<_>>(),
        vec!["b", "hidden", "a"]
    );
    assert!(first.iter().all(|row| row.2 == first[0].2));

    reorder_cards(&mut connection, "ready", &expected, &desired).unwrap();
    let retried = connection
        .prepare("SELECT id,sort_order,updated_at FROM kanban_cards ORDER BY sort_order,id")
        .unwrap()
        .query_map([], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, i64>(1)?,
                row.get::<_, i64>(2)?,
            ))
        })
        .unwrap()
        .collect::<Result<Vec<_>, _>>()
        .unwrap();
    assert_eq!(retried, first);
}

#[test]
fn concurrent_reorder_conflicts_without_overwriting_first_order() {
    let mut connection = Connection::open_in_memory().unwrap();
    migrate(&connection).unwrap();
    crate::store::migrate_store_schema(&connection).unwrap();
    for (index, id) in ["a", "b", "c"].iter().enumerate() {
        insert_ordered_card(&connection, id, "ready", index as i64, 1);
    }
    let expected = ids(&["a", "b", "c"]);
    reorder_cards(&mut connection, "ready", &expected, &ids(&["b", "a", "c"])).unwrap();
    let before_conflict = connection
        .prepare("SELECT id,sort_order,updated_at FROM kanban_cards ORDER BY sort_order,id")
        .unwrap()
        .query_map([], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, i64>(1)?,
                row.get::<_, i64>(2)?,
            ))
        })
        .unwrap()
        .collect::<Result<Vec<_>, _>>()
        .unwrap();
    let error =
        reorder_cards(&mut connection, "ready", &expected, &ids(&["c", "b", "a"])).unwrap_err();
    assert!(error.starts_with(REORDER_CONFLICT_CODE));
    let after_conflict = connection
        .prepare("SELECT id,sort_order,updated_at FROM kanban_cards ORDER BY sort_order,id")
        .unwrap()
        .query_map([], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, i64>(1)?,
                row.get::<_, i64>(2)?,
            ))
        })
        .unwrap()
        .collect::<Result<Vec<_>, _>>()
        .unwrap();
    assert_eq!(after_conflict, before_conflict);
}

#[test]
fn reorder_rejects_invalid_payloads_without_mutation() {
    let mut connection = Connection::open_in_memory().unwrap();
    migrate(&connection).unwrap();
    insert_ordered_card(&connection, "a", "ready", 0, 1);
    insert_ordered_card(&connection, "b", "ready", 1, 2);
    insert_ordered_card(&connection, "other", "approved", 0, 3);
    insert_ordered_card(&connection, "hidden", "ready", 2, 4);
    connection
        .execute("UPDATE kanban_cards SET in_scope=0 WHERE id='hidden'", [])
        .unwrap();
    let original = connection
        .prepare("SELECT id,sort_order,updated_at FROM kanban_cards ORDER BY id")
        .unwrap()
        .query_map([], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, i64>(1)?,
                row.get::<_, i64>(2)?,
            ))
        })
        .unwrap()
        .collect::<Result<Vec<_>, _>>()
        .unwrap();

    let cases = [
        (
            ids(&["a", "a", "b"]),
            ids(&["a", "b"]),
            "expected_card_ids contains duplicate",
        ),
        (
            ids(&["a", "b"]),
            ids(&["a", "a", "b"]),
            "card_ids contains duplicate",
        ),
        (ids(&["a", "b"]), ids(&["a"]), "exactly the same IDs"),
        (ids(&["a"]), ids(&["a"]), "incomplete"),
        (
            ids(&["a", "b", "missing"]),
            ids(&["a", "b", "missing"]),
            "Unknown reordered card ID",
        ),
        (
            ids(&["a", "b", "other"]),
            ids(&["a", "b", "other"]),
            "effective lane approved",
        ),
        (
            ids(&["a", "b", "hidden"]),
            ids(&["a", "b", "hidden"]),
            "not in scope",
        ),
    ];
    for (expected, desired, message) in cases {
        assert!(reorder_cards(&mut connection, "ready", &expected, &desired)
            .unwrap_err()
            .contains(message));
        let unchanged = connection
            .prepare("SELECT id,sort_order,updated_at FROM kanban_cards ORDER BY id")
            .unwrap()
            .query_map([], |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, i64>(1)?,
                    row.get::<_, i64>(2)?,
                ))
            })
            .unwrap()
            .collect::<Result<Vec<_>, _>>()
            .unwrap();
        assert_eq!(unchanged, original);
    }
}

#[test]
fn reorder_uses_aggregate_parents_effective_child_lane() {
    let mut connection = Connection::open_in_memory().unwrap();
    migrate(&connection).unwrap();
    crate::store::migrate_store_schema(&connection).unwrap();
    insert_ordered_card(&connection, "parent", "ready", 0, 1);
    insert_ordered_card(&connection, "child", "needs_human", 1, 1);
    connection
        .execute(
            "UPDATE kanban_cards SET hierarchy_finalized=1 WHERE id='parent'",
            [],
        )
        .unwrap();
    connection
        .execute(
            "UPDATE kanban_cards SET parent_id='parent' WHERE id='child'",
            [],
        )
        .unwrap();

    let error = reorder_cards(
        &mut connection,
        "ready",
        &ids(&["parent"]),
        &ids(&["parent"]),
    )
    .unwrap_err();
    assert!(error.contains("effective lane needs_human"));
    let cards = reorder_cards(
        &mut connection,
        "needs_human",
        &ids(&["parent", "child"]),
        &ids(&["child", "parent"]),
    )
    .unwrap();
    assert_eq!(
        cards
            .iter()
            .filter(|card| card.status == "needs_human")
            .map(|card| card.id.as_str())
            .collect::<Vec<_>>(),
        vec!["child", "parent"]
    );
}

#[test]
fn aggregate_status_recurses_through_nested_children() {
    let mut connection = Connection::open_in_memory().unwrap();
    migrate(&connection).unwrap();
    crate::store::migrate_store_schema(&connection).unwrap();
    for (id, status, order) in [
        ("grandparent", "ready", 0),
        ("middle", "ready", 1),
        ("done-sibling", "done", 2),
        ("approved-leaf", "approved", 3),
        ("done-leaf", "done", 4),
    ] {
        insert_ordered_card(&connection, id, status, order, 1);
    }
    connection.execute(
        "UPDATE kanban_cards SET hierarchy_finalized=1 WHERE id IN ('grandparent','middle')",
        [],
    ).unwrap();
    connection.execute(
        "UPDATE kanban_cards SET parent_id='grandparent' WHERE id IN ('middle','done-sibling')",
        [],
    ).unwrap();
    connection.execute(
        "UPDATE kanban_cards SET parent_id='middle' WHERE id IN ('approved-leaf','done-leaf')",
        [],
    ).unwrap();

    assert_eq!(
        effective_card_status(&connection, "grandparent", "ready", true).unwrap(),
        "approved"
    );
    let cards = list_cards(&mut connection).unwrap();
    let statuses = cards.iter().map(|card| (card.id.as_str(), card.status.as_str())).collect::<HashMap<_, _>>();
    assert_eq!(statuses["middle"], "approved");
    assert_eq!(statuses["grandparent"], "approved");
    let grandparent = cards.iter().find(|card| card.id == "grandparent").unwrap();
    assert_eq!(
        grandparent.children.iter().find(|child| child.id == "middle").unwrap().status,
        CardStatus::Approved
    );
    let targeted = get_card(&mut connection, "grandparent").unwrap().unwrap();
    assert_eq!(targeted.status, CardStatus::Approved);
    assert_eq!(
        targeted.children.iter().find(|child| child.id == "middle").unwrap().status,
        CardStatus::Approved
    );
}

#[test]
fn revision_schema_migrates_existing_cards_and_initializes_board_metadata() {
    let connection = Connection::open_in_memory().unwrap();
    connection.execute_batch("CREATE TABLE kanban_cards (
            id TEXT PRIMARY KEY, external_provider TEXT NOT NULL, external_id TEXT NOT NULL,
            title TEXT NOT NULL, content TEXT NOT NULL DEFAULT '', board_id TEXT NOT NULL DEFAULT '',
            board_title TEXT NOT NULL DEFAULT '', list_id TEXT NOT NULL DEFAULT '', list_title TEXT NOT NULL DEFAULT '',
            card_url TEXT NOT NULL DEFAULT '', assignee_names TEXT NOT NULL DEFAULT '[]',
            status TEXT NOT NULL DEFAULT 'needs_refinement' CHECK(status IN ('needs_refinement','refining','needs_refinement_input','ready','agent_working','needs_human','approved','done')),
            completion_outcome TEXT, feature_environment INTEGER NOT NULL DEFAULT 0, delivery_operation_stage TEXT,
            delivery_error TEXT, workflow_revision INTEGER NOT NULL DEFAULT 1, project_id TEXT, workspace_id TEXT,
            parent_id TEXT, hierarchy_finalized INTEGER NOT NULL DEFAULT 0, provider_child_count INTEGER NOT NULL DEFAULT 0,
            provider_parent_title TEXT, created_at INTEGER NOT NULL, updated_at INTEGER NOT NULL,
            sort_order INTEGER NOT NULL DEFAULT 0, in_scope INTEGER NOT NULL DEFAULT 1,
            UNIQUE(external_provider, external_id));
            INSERT INTO kanban_cards(id,external_provider,external_id,title,created_at,updated_at)
            VALUES ('legacy','local:p','1','Legacy',1,1);") .unwrap();
    migrate(&connection).unwrap();
    let record: i64 = connection
        .query_row(
            "SELECT record_revision FROM kanban_cards WHERE id='legacy'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(record, 1);
    assert_eq!(board_revision(&connection).unwrap(), 0);
}

#[test]
fn revisions_report_deletion_and_card_order_has_stable_id_tie_breaker() {
    let mut connection = Connection::open_in_memory().unwrap();
    migrate(&connection).unwrap();
    crate::store::migrate_store_schema(&connection).unwrap();
    connection.execute_batch("INSERT INTO kanban_cards(id,external_provider,external_id,title,created_at,updated_at,sort_order)
            VALUES ('z','local:p','1','Z',1,1,0), ('a','local:p','2','A',1,1,0);").unwrap();
    assert_eq!(
        list_cards(&mut connection)
            .unwrap()
            .iter()
            .map(|card| card.id.as_str())
            .collect::<Vec<_>>(),
        vec!["a", "z"]
    );
    let (_, change) = execute_board_mutation(&mut connection, |connection| {
        connection.execute("DELETE FROM kanban_cards WHERE id='a'", []).map_err(db_error)?;
        Ok(())
    }).unwrap();
    let change = change.unwrap();
    assert_eq!(change.removed_ids, vec!["a"]);
    assert_eq!(change.board_revision, 1);
}

fn aggregate_test_connection() -> Connection {
    let connection = Connection::open_in_memory().unwrap();
    migrate(&connection).unwrap();
    crate::store::migrate_store_schema(&connection).unwrap();
    test_project(&connection, "one", "local", "/one");
    test_project(&connection, "two", "local", "/two");
    connection
        .execute(
            "UPDATE projects SET require_passing_ci=1, require_approval=1 WHERE id='one'",
            [],
        )
        .unwrap();
    for (id, project, external_id, status, parent_id, finalized, created, order) in [
        ("local:parent", "one", "10", "approved", None, 1, 3, 0),
        (
            "local:child",
            "one",
            "2",
            "needs_human",
            Some("local:parent"),
            0,
            1,
            1,
        ),
        ("local:other", "two", "1", "ready", None, 0, 2, 1),
    ] {
        connection.execute(
                "INSERT INTO kanban_cards (id,external_provider,external_id,title,status,project_id,parent_id,hierarchy_finalized,created_at,updated_at,sort_order)
                 VALUES (?1,?2,?3,?1,?4,?5,?6,?7,?8,?8,?9)",
                params![id, format!("local:{project}"), external_id, status, project, parent_id, finalized, created, order],
            ).unwrap();
    }
    for (card_id, environment_id, project_id) in [
        ("local:child", "environment:child", "one"),
        ("local:other", "environment:other", "two"),
    ] {
        connection.execute(
                "INSERT INTO card_environments (id,card_id,project_id,worktree_path,branch,lifecycle_state,revision,created_at,updated_at)
                 VALUES (?1,?2,?3,?4,'feature','ready',4,1,1)",
                params![environment_id, card_id, project_id, format!("/{project_id}/worktree")],
            ).unwrap();
    }
    connection.execute("INSERT INTO card_layouts (environment_id,split_layout,focused_pane_id,layout_revision,updated_at) VALUES ('environment:child','not-json','pane:second',7,1)", []).unwrap();
    for (id, environment, order) in [
        ("pane:second", "environment:child", 2),
        ("pane:first", "environment:child", 1),
    ] {
        connection.execute("INSERT INTO card_panes (id,environment_id,role,kind,sort_order) VALUES (?1,?2,'shell','terminal',?3)", params![id, environment, order]).unwrap();
    }
    connection.execute(
            "INSERT INTO card_pull_requests (card_id,repository,number,title,url,state,draft,ci_status,review_state,has_conflicts,mergeable,updated_at)
             VALUES ('local:child','org/repo',7,'PR','url','closed',1,'failure','changes_requested',1,0,1)", [],
        ).unwrap();
    connection.execute(
            "INSERT INTO card_pull_requests (card_id,repository,number,title,url,state,draft,ci_status,review_state,has_conflicts,mergeable,updated_at)
             VALUES ('local:other','org/other',8,'PR','url','open',0,'failure','unknown',0,1,1)", [],
        ).unwrap();
    for index in 0..101 {
        for card_id in ["local:child", "local:other"] {
            connection.execute(
                    "INSERT INTO card_events (card_id,created_at,actor,event_type,outcome,summary) VALUES (?1,5,'agent','test','success',?2)",
                    params![card_id, index.to_string()],
                ).unwrap();
        }
    }
    // Keep one card's project metadata absent to exercise pull-request policy defaults.
    connection
        .execute("DELETE FROM projects WHERE id='two'", [])
        .unwrap();
    connection
}

#[test]
fn batched_list_preserves_aggregate_ownership_order_limits_and_defaults() {
    let mut connection = aggregate_test_connection();
    let cards = list_cards(&mut connection).unwrap();
    assert_eq!(
        cards
            .iter()
            .map(|card| card.id.as_str())
            .collect::<Vec<_>>(),
        vec!["local:parent", "local:child", "local:other"]
    );

    let parent = &cards[0];
    assert_eq!(parent.status, "needs_human");
    assert_eq!(parent.child_count, 1);
    assert_eq!(
        parent
            .children
            .iter()
            .map(|child| child.id.as_str())
            .collect::<Vec<_>>(),
        vec!["local:child"]
    );
    assert_eq!(cards[1].parent.as_ref().unwrap().title, "local:parent");

    let child_environment = cards[1].environment.as_ref().unwrap();
    assert_eq!(
        child_environment.split_layout,
        serde_json::json!({"kind":"empty"})
    );
    assert_eq!(child_environment.layout_revision, 7);
    assert_eq!(
        child_environment.focused_pane_id.as_deref(),
        Some("pane:second")
    );
    assert_eq!(
        child_environment
            .panes
            .iter()
            .map(|pane| pane.id.as_str())
            .collect::<Vec<_>>(),
        vec!["pane:first", "pane:second"]
    );
    let other_environment = cards[2].environment.as_ref().unwrap();
    assert_eq!(
        other_environment.split_layout,
        serde_json::json!({"kind":"empty"})
    );
    assert_eq!(other_environment.layout_revision, 1);
    assert_eq!(other_environment.focused_pane_id, None);

    assert_eq!(
        cards[1].pull_request.as_ref().unwrap().blockers,
        vec![
            "Pull request was closed without merging",
            "Pull request is a draft",
            "Pull request has merge conflicts",
            "GitHub merge readiness is unknown or blocked",
            "CI is failing",
            "A reviewer requested changes",
            "A current approval is required",
        ]
    );
    assert_eq!(
        cards[2].pull_request.as_ref().unwrap().blockers,
        vec!["CI is failing"]
    );
    for card in [&cards[1], &cards[2]] {
        assert_eq!(card.events.len(), 100);
        assert!(card
            .events
            .windows(2)
            .all(|events| events[0].id > events[1].id));
    }
}

#[test]
fn pull_request_remains_visible_and_blocks_merge_when_its_head_advances() {
    let mut connection = aggregate_test_connection();
    connection.execute(
        "UPDATE projects SET delivery_workflow='github_pull_request',require_passing_ci=0,require_approval=0 WHERE id='one'",
        [],
    ).unwrap();
    connection.execute("UPDATE kanban_cards SET status='approved' WHERE id='local:child'", []).unwrap();
    connection.execute(
        "UPDATE card_environments SET source_revision='approved' WHERE card_id='local:child'",
        [],
    ).unwrap();
    connection.execute(
        "UPDATE card_pull_requests SET state='open',draft=0,ci_status='no_ci',review_state='pending',has_conflicts=0,mergeable=1,head_revision='advanced' WHERE card_id='local:child'",
        [],
    ).unwrap();

    let card = get_card(&mut connection, "local:child").unwrap().unwrap();
    let pull_request = card.pull_request.as_ref().unwrap();
    assert_eq!(pull_request.number, 7);
    assert_eq!(pull_request.state, PullRequestState::Open);
    assert_eq!(
        pull_request.blockers,
        vec!["Pull request has changes that have not been approved; commit updates before merging"]
    );
    let merge = card
        .capabilities
        .iter()
        .find(|capability| capability.action == WorkflowAction::MergePr)
        .unwrap();
    assert!(!merge.available);
    assert!(merge.disabled_reason.as_deref().unwrap().contains("not been approved"));

    connection.execute(
        "UPDATE card_pull_requests SET head_revision='approved' WHERE card_id='local:child'",
        [],
    ).unwrap();
    let approved = get_card(&mut connection, "local:child").unwrap().unwrap();
    assert!(approved.pull_request.unwrap().blockers.is_empty());
}

#[test]
fn board_profiles_use_safe_identifiers_without_changing_results() {
    let mut connection = aggregate_test_connection();
    let expected = list_card_summaries(&mut connection).unwrap();
    let lines = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    let captured = lines.clone();
    super::query_diagnostics::install(&mut connection, true, std::time::Duration::ZERO, move |line| {
        captured.lock().unwrap().push(line);
    }).unwrap();
    let actual = list_card_summaries(&mut connection).unwrap();
    assert_eq!(serde_json::to_value(actual).unwrap(), serde_json::to_value(expected).unwrap());
    let lines = lines.lock().unwrap();
    assert_eq!(lines.len(), 8);
    for id in ["board.cards", "board.environment_indicators", "board.creation_operations",
        "board.cleanup_operations", "board.pull_requests", "board.agent_state", "board.parents", "board.children"] {
        assert!(lines.iter().any(|line| line.starts_with(&format!("[stacks sqlite] slow_query query={id} elapsed_ms="))), "missing {id}");
    }
}

#[test]
fn list_read_count_is_constant_and_get_card_remains_targeted() {
    let mut connection = aggregate_test_connection();
    connection
        .trace_v2(
            rusqlite::trace::TraceEventCodes::SQLITE_TRACE_STMT,
            Some(|event: rusqlite::trace::TraceEvent<'_>| {
                if let rusqlite::trace::TraceEvent::Stmt(_, sql) = event {
                    count_traced_reads(sql);
                }
            }),
        )
        .unwrap();
    TRACED_READS.store(0, Ordering::Relaxed);
    list_cards(&mut connection).unwrap();
    let initial_reads = TRACED_READS.load(Ordering::Relaxed);
    // Cards, environments/panes, creation, cleanup, Scripted delivery and provider operations, PRs,
    // events, relationships, and workflow capability project context are each loaded in constant-size batches.
    const EXPECTED_BATCHED_READS: usize = 13;
    assert_eq!(initial_reads, EXPECTED_BATCHED_READS);
    for index in 0..25 {
        connection.execute(
                "INSERT INTO kanban_cards (id,external_provider,external_id,title,project_id,created_at,updated_at,sort_order)
                 VALUES (?1,'local:two',?2,?1,'two',10,10,10)",
                params![format!("local:extra:{index}"), (index + 100).to_string()],
            ).unwrap();
    }
    TRACED_READS.store(0, Ordering::Relaxed);
    assert_eq!(list_cards(&mut connection).unwrap().len(), 28);
    assert_eq!(TRACED_READS.load(Ordering::Relaxed), initial_reads);

    let child = get_card(&connection, "local:child").unwrap().unwrap();
    assert_eq!(child.environment.as_ref().unwrap().card_id, "local:child");
    assert_eq!(child.events.len(), 100);
    assert_eq!(child.children.len(), 0);
}

#[test]
fn initialization_builds_all_schemas_and_connection_pragmas_and_is_guarded() {
    let path = std::env::temp_dir().join(format!("stacks-kanban-{}.sqlite3", uuid::Uuid::new_v4()));
    let mut connection = Connection::open(&path).unwrap();
    configure_connection(&connection).unwrap();
    connection
        .pragma_update(None, "journal_mode", "WAL")
        .unwrap();
    initialize_connection(&mut connection).unwrap();
    for table in ["kanban_cards", "projects", "project_direct_work"] {
        assert_eq!(
            connection
                .query_row(
                    "SELECT COUNT(*) FROM sqlite_master WHERE type='table' AND name=?1",
                    [table],
                    |row| row.get::<_, i64>(0)
                )
                .unwrap(),
            1
        );
    }
    assert_eq!(
        connection
            .pragma_query_value(None, "foreign_keys", |row| row.get::<_, i64>(0))
            .unwrap(),
        1
    );
    assert_eq!(
        connection
            .pragma_query_value(None, "busy_timeout", |row| row.get::<_, i64>(0))
            .unwrap(),
        5000
    );
    assert_eq!(
        connection
            .pragma_query_value(None, "journal_mode", |row| row.get::<_, String>(0))
            .unwrap(),
        "wal"
    );
    assert_eq!(
        connection
            .query_row(
                "SELECT COUNT(*) FROM schema_migrations WHERE version=3",
                [],
                |row| row.get::<_, i64>(0)
            )
            .unwrap(),
        1
    );
    drop(connection);
    let _ = std::fs::remove_file(path);

    let state = Mutex::new(DatabaseState::Uninitialized);
    let calls = AtomicUsize::new(0);
    assert!(initialize_once(&state, || {
        calls.fetch_add(1, Ordering::Relaxed);
        Ok(())
    })
    .is_ok());
    assert!(initialize_once(&state, || {
        calls.fetch_add(1, Ordering::Relaxed);
        Ok(())
    })
    .is_ok());
    assert_eq!(calls.load(Ordering::Relaxed), 1);

    // A failed initialization is cached as blocked and is not retried implicitly.
    let calls = AtomicUsize::new(0);
    let failed = Mutex::new(DatabaseState::Uninitialized);
    assert_eq!(
        initialize_once(&failed, || {
            calls.fetch_add(1, Ordering::Relaxed);
            Err("broken migration".into())
        })
        .unwrap_err(),
        "broken migration"
    );
    assert_eq!(
        initialize_once(&failed, || {
            calls.fetch_add(1, Ordering::Relaxed);
            Ok(())
        })
        .unwrap_err(),
        "broken migration"
    );
    assert_eq!(calls.load(Ordering::Relaxed), 1);

    // An explicit reset (after a successful restore) makes initialization retryable.
    *failed.lock().unwrap() = DatabaseState::Uninitialized;
    assert!(initialize_once(&failed, || {
        calls.fetch_add(1, Ordering::Relaxed);
        Ok(())
    })
    .is_ok());
    assert_eq!(calls.load(Ordering::Relaxed), 2);
}

#[test]
fn current_schema_migration_covers_every_migration() {
    let mut connection = Connection::open_in_memory().unwrap();
    migrate(&connection).unwrap();
    initialize_connection(&mut connection).unwrap();
    let version: i64 = connection
        .query_row(
            "SELECT COALESCE(MAX(version), 0) FROM schema_migrations",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(
        version, CURRENT_SCHEMA_MIGRATION,
        "bump CURRENT_SCHEMA_MIGRATION (and insert the matching schema_migrations row) with every DDL change"
    );
}

#[test]
fn pi_lifecycle_is_idempotent_ordered_and_generation_scoped() {
    let mut connection = Connection::open_in_memory().unwrap();
    migrate(&connection).unwrap();
    local_card(&mut connection);
    connection.execute(
            "INSERT INTO card_pi_lifecycle(card_id,thread,generation,latest_event_order,latest_event_id) VALUES ('local:test','planning','generation-2',-1,'')",
            [],
        ).unwrap();

    let started = apply_pi_lifecycle_intent(
        &mut connection,
        "local:test",
        PiThread::Planning,
        PiLifecycleIntent::AgentStarted,
        "generation-2",
        "start-1",
        Some(0),
    )
    .unwrap();
    assert_eq!(started.status, CardStatus::NeedsRefinement);
    assert_eq!(started.workflow_revision, 1);
    apply_workflow_transition(&connection, "local:test", WorkflowActor::User,
        WorkflowAction::OpenRefinement, Some(1), "open_refinement", None).unwrap();
    let replay = apply_pi_lifecycle_intent(
        &mut connection,
        "local:test",
        PiThread::Planning,
        PiLifecycleIntent::AgentStarted,
        "generation-2",
        "start-1",
        Some(0),
    )
    .unwrap();
    assert_eq!(replay.workflow_revision, 2);

    let settled = apply_pi_lifecycle_intent(
        &mut connection,
        "local:test",
        PiThread::Planning,
        PiLifecycleIntent::AgentSettled,
        "generation-2",
        "settled-1",
        Some(2),
    )
    .unwrap();
    assert_eq!(settled.status, CardStatus::NeedsRefinementInput);
    assert_eq!(settled.workflow_revision, 3);
    let reordered = apply_pi_lifecycle_intent(
        &mut connection,
        "local:test",
        PiThread::Planning,
        PiLifecycleIntent::AgentStarted,
        "generation-2",
        "late-start",
        Some(1),
    )
    .unwrap();
    assert_eq!(reordered.status, CardStatus::NeedsRefinementInput);
    assert_eq!(reordered.workflow_revision, 3);
    let stale = apply_pi_lifecycle_intent(
        &mut connection,
        "local:test",
        PiThread::Planning,
        PiLifecycleIntent::AgentStarted,
        "generation-1",
        "stale",
        Some(99),
    )
    .unwrap();
    assert_eq!(stale.workflow_revision, 3);

    let second_turn = apply_pi_lifecycle_intent(
        &mut connection,
        "local:test",
        PiThread::Planning,
        PiLifecycleIntent::AgentStarted,
        "generation-2",
        "start-2",
        Some(3),
    )
    .unwrap();
    assert_eq!(second_turn.status, CardStatus::Refining);
    let requested = apply_pi_lifecycle_intent(
        &mut connection,
        "local:test",
        PiThread::Planning,
        PiLifecycleIntent::UiInputRequested,
        "generation-2",
        "ui:1",
        None,
    )
    .unwrap();
    let duplicate = apply_pi_lifecycle_intent(
        &mut connection,
        "local:test",
        PiThread::Planning,
        PiLifecycleIntent::UiInputRequested,
        "generation-2",
        "ui:1",
        None,
    )
    .unwrap();
    assert_eq!(requested.workflow_revision, duplicate.workflow_revision);
    assert_eq!(duplicate.status, CardStatus::NeedsRefinementInput);
    let history_count: i64 = connection
        .query_row(
            "SELECT COUNT(*) FROM card_events WHERE card_id='local:test'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(history_count, 4);
}

#[test]
fn work_pi_failure_moves_agent_working_to_needs_human_with_durable_detail() {
    let mut connection = Connection::open_in_memory().unwrap();
    migrate(&connection).unwrap();
    local_card(&mut connection);
    connection.execute("UPDATE kanban_cards SET status='agent_working' WHERE id='local:test'", []).unwrap();
    connection.execute(
        "INSERT INTO card_pi_lifecycle(card_id,thread,generation,latest_event_order,latest_event_id) VALUES ('local:test','work','work-generation',-1,'')",
        [],
    ).unwrap();

    let failed = apply_pi_lifecycle_intent_with_detail(
        &mut connection,
        "local:test",
        PiThread::Work,
        PiLifecycleIntent::ProtocolFailed,
        "work-generation",
        "failure-1",
        Some(0),
        Some("invalid RPC response"),
    ).unwrap();
    assert_eq!(failed.status, CardStatus::NeedsHuman);
    let event: (String, String, String) = connection.query_row(
        "SELECT outcome,error_code,error_detail FROM card_events WHERE card_id='local:test' ORDER BY id DESC LIMIT 1",
        [],
        |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
    ).unwrap();
    assert_eq!(event, ("failure".into(), "protocol_failed".into(), "invalid RPC response".into()));
}

#[test]
fn zero_token_agent_error_settles_as_a_classified_failure_and_retry_state_is_projected() {
    let mut connection = Connection::open_in_memory().unwrap();
    migrate(&connection).unwrap();
    local_card(&mut connection);
    connection.execute("UPDATE kanban_cards SET status='agent_working' WHERE id='local:test'", []).unwrap();
    connection.execute(
        "INSERT INTO card_pi_lifecycle(card_id,thread,generation,latest_event_order,latest_event_id) VALUES ('local:test','work','work-generation',-1,'')",
        [],
    ).unwrap();

    let failed = apply_pi_lifecycle_intent_with_detail(
        &mut connection,
        "local:test",
        PiThread::Work,
        PiLifecycleIntent::AgentSettled,
        "work-generation",
        "error-settle-1",
        Some(0),
        Some("429: {\"type\":\"server_error\",\"message\":\"The inference service is overloaded\"}"),
    ).unwrap();
    assert_eq!(failed.status, CardStatus::NeedsHuman);
    let failure = failed.agent_failure.as_ref().unwrap();
    assert_eq!(failure.class, AgentFailureClass::ProviderOverloaded);
    assert!(failure.detail.starts_with("429:"));
    let event: (String, String) = connection.query_row(
        "SELECT outcome,error_code FROM card_events WHERE card_id='local:test' ORDER BY id DESC LIMIT 1",
        [],
        |row| Ok((row.get(0)?, row.get(1)?)),
    ).unwrap();
    assert_eq!(event, ("failure".into(), "provider_overloaded".into()));

    let retry = CardAgentRetry { state: "scheduled".into(), attempt: 1, max_attempts: 3, next_retry_at: Some(unix_timestamp() + 30), created_at: unix_timestamp(), event_id: 0 };
    connection.execute(
        "INSERT INTO card_events(card_id,created_at,actor,event_type,outcome,summary,error_code,error_detail) VALUES (?1,?2,'system','agent_retry_scheduled','success','Retry 1 of 3 scheduled',NULL,?3)",
        params!["local:test", unix_timestamp(), serde_json::to_string(&retry).unwrap()],
    ).unwrap();
    let projected = get_card(&connection, "local:test").unwrap().unwrap();
    assert_eq!(projected.agent_retry.as_ref().unwrap().state, "scheduled");
    assert_eq!(projected.agent_retry.as_ref().unwrap().attempt, 1);
}

#[test]
fn pre_generation_launch_failure_is_recorded_and_retryable() {
    let mut connection = Connection::open_in_memory().unwrap();
    migrate(&connection).unwrap();
    test_project(&connection, "project", "local", "/tmp/project");
    local_card(&mut connection);
    connection.execute("UPDATE kanban_cards SET status='agent_working' WHERE id='local:test'", []).unwrap();
    connection.execute("INSERT INTO card_environments (id,card_id,project_id,worktree_path,branch,lifecycle_state,revision,created_at,updated_at) VALUES ('env','local:test','project','/tmp/worktree','card-99','ready',1,1,1)", []).unwrap();

    record_agent_launch_failure(&mut connection, "local:test", 1, "project", "Pi CLI was not found").unwrap();
    let card = get_card(&connection, "local:test").unwrap().unwrap();
    assert_eq!(card.status, CardStatus::NeedsHuman);
    assert_eq!(card.workflow_revision, 2);
    assert!(card.capabilities.iter().any(|capability| capability.action == WorkflowAction::StartWork && capability.available));
    let event: (String, String, String) = connection.query_row(
        "SELECT event_type,outcome,error_detail FROM card_events WHERE card_id='local:test' ORDER BY id DESC LIMIT 1",
        [],
        |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
    ).unwrap();
    assert_eq!(event, ("agent_launch_failed".into(), "failure".into(), "Pi CLI was not found".into()));
}

#[test]
fn skipping_refinement_preserves_brief_and_rejects_stale_or_linked_cards() {
    let mut connection = Connection::open_in_memory().unwrap();
    migrate(&connection).unwrap();
    test_project(&connection, "project", "local", "/tmp/project");
    local_card(&mut connection);
    assert!(skip_refinement(&mut connection, "local:test", 2).is_err());
    skip_refinement(&mut connection, "local:test", 1).unwrap();
    let card = get_card(&connection, "local:test").unwrap().unwrap();
    assert_eq!(card.status, CardStatus::Ready);
    assert_eq!((card.title.as_str(), card.content.as_str()), ("Draft", "Old description"));
    assert!(skip_refinement(&mut connection, "local:test", 1).is_err());
    connection.execute("UPDATE kanban_cards SET status='needs_refinement', workflow_revision=3 WHERE id='local:test'", []).unwrap();
    connection.execute("INSERT INTO kanban_cards (id,external_provider,external_id,title,status,project_id,parent_id,created_at,updated_at) VALUES ('local:child','local:project','2','Child','needs_refinement','project','local:test',1,1)", []).unwrap();
    assert!(skip_refinement(&mut connection, "local:test", 3).is_err());
}

#[test]
fn guarded_refinement_launch_and_exhausted_failure_preserve_diagnostics() {
    let mut connection = Connection::open_in_memory().unwrap();
    migrate(&connection).unwrap();
    test_project(&connection, "project", "local", "/tmp/project");
    local_card(&mut connection);

    assert!(start_refinement_launch(&mut connection, "local:test", 2, "project").is_err());
    assert!(start_refinement_launch(&mut connection, "local:test", 1, "other").is_err());
    start_refinement_launch(&mut connection, "local:test", 1, "project").unwrap();
    let refining = get_card(&connection, "local:test").unwrap().unwrap();
    assert_eq!(refining.status, CardStatus::Refining);
    assert_eq!(refining.workflow_revision, 2);

    assert!(record_refinement_launch_failure(&mut connection, "local:test", 1, "project", "stale").is_err());
    assert!(record_refinement_launch_failure(&mut connection, "local:test", 2, "other", "reassigned").is_err());
    record_refinement_launch_failure(&mut connection, "local:test", 2, "project", "Pi CLI was not found").unwrap();
    let failed = get_card(&connection, "local:test").unwrap().unwrap();
    assert_eq!(failed.status, CardStatus::NeedsRefinementInput);
    assert_eq!(failed.workflow_revision, 3);
    let event: (String, String, String) = connection.query_row(
        "SELECT event_type,outcome,error_detail FROM card_events WHERE card_id='local:test' ORDER BY id DESC LIMIT 1",
        [],
        |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
    ).unwrap();
    assert_eq!(event, ("refinement_launch_failed".into(), "failure".into(), "Pi CLI was not found".into()));
}

#[test]
fn successful_work_launch_suppresses_retry_after_settling_and_later_failure_restores_it() {
    let mut connection = Connection::open_in_memory().unwrap();
    migrate(&connection).unwrap();
    test_project(&connection, "project", "local", "/tmp/project");
    local_card(&mut connection);
    connection.execute("UPDATE kanban_cards SET status='agent_working' WHERE id='local:test'", []).unwrap();
    connection.execute("INSERT INTO card_environments (id,card_id,project_id,worktree_path,branch,lifecycle_state,revision,created_at,updated_at) VALUES ('env','local:test','project','/tmp/worktree','card-99','ready',1,1,1)", []).unwrap();
    connection.execute(
        "INSERT INTO card_pi_lifecycle(card_id,thread,generation,latest_event_order,latest_event_id) VALUES ('local:test','work','work-generation',-1,'')",
        [],
    ).unwrap();

    let started = apply_pi_lifecycle_intent(
        &mut connection,
        "local:test",
        PiThread::Work,
        PiLifecycleIntent::AgentStarted,
        "work-generation",
        "start-1",
        Some(0),
    ).unwrap();
    assert_eq!(started.status, CardStatus::AgentWorking);
    assert_eq!(started.workflow_revision, 1);

    let settled = apply_pi_lifecycle_intent(
        &mut connection,
        "local:test",
        PiThread::Work,
        PiLifecycleIntent::AgentSettled,
        "work-generation",
        "settled-1",
        Some(1),
    ).unwrap();
    assert_eq!(settled.status, CardStatus::NeedsHuman);
    assert!(!settled.capabilities.iter().any(|capability| capability.action == WorkflowAction::StartWork));

    record_agent_launch_failure(&mut connection, "local:test", 2, "project", "Pi CLI stopped before launch").unwrap();
    let failed = get_card(&connection, "local:test").unwrap().unwrap();
    assert!(failed.capabilities.iter().any(|capability| capability.action == WorkflowAction::StartWork && capability.available));

    let restarted = apply_pi_lifecycle_intent(
        &mut connection,
        "local:test",
        PiThread::Work,
        PiLifecycleIntent::AgentStarted,
        "work-generation",
        "start-2",
        Some(2),
    ).unwrap();
    assert_eq!(restarted.status, CardStatus::AgentWorking);
    let settled_again = apply_pi_lifecycle_intent(
        &mut connection,
        "local:test",
        PiThread::Work,
        PiLifecycleIntent::AgentSettled,
        "work-generation",
        "settled-2",
        Some(3),
    ).unwrap();
    assert_eq!(settled_again.status, CardStatus::NeedsHuman);
    assert!(!settled_again.capabilities.iter().any(|capability| capability.action == WorkflowAction::StartWork));
}

#[test]
fn project_reassignment_allows_only_refinement_statuses_and_renumbers_cards() {
    let mut connection = Connection::open_in_memory().unwrap();
    migrate(&connection).unwrap();

    for (index, status) in ["needs_refinement", "refining", "needs_refinement_input"]
        .iter()
        .enumerate()
    {
        let id = format!("local:source:{}", index + 1);
        connection.execute(
                "INSERT INTO kanban_cards (id,external_provider,external_id,title,status,project_id,created_at,updated_at) VALUES (?1,'local:source',?2,?1,?3,'source',1,1)",
                params![id, (index + 10).to_string(), status],
            ).unwrap();

        let updated = set_card_project(&mut connection, &id, "destination", "Destination").unwrap();
        assert_eq!(updated.status, *status);
        assert_eq!(updated.project_id.as_deref(), Some("destination"));
        assert_eq!(updated.external_id, (index + 1).to_string());
        assert_eq!(updated.board_title, "Destination");
    }
}

#[test]
fn project_reassignment_rejects_ready_and_later_statuses_without_changes() {
    let mut connection = Connection::open_in_memory().unwrap();
    migrate(&connection).unwrap();

    for (index, status) in ["ready", "agent_working", "needs_human", "approved", "done"]
        .iter()
        .enumerate()
    {
        let id = format!("local:source:{status}");
        let original_number = (index + 10).to_string();
        connection.execute(
                "INSERT INTO kanban_cards (id,external_provider,external_id,title,status,project_id,created_at,updated_at) VALUES (?1,'local:source',?2,?1,?3,'source',1,1)",
                params![id, original_number, status],
            ).unwrap();

        let error =
            set_card_project(&mut connection, &id, "destination", "Destination").unwrap_err();
        assert!(error.contains("only be reassigned during refinement"));
        let unchanged = get_card(&connection, &id).unwrap().unwrap();
        assert_eq!(unchanged.status, *status);
        assert_eq!(unchanged.project_id.as_deref(), Some("source"));
        assert_eq!(unchanged.external_id, original_number);
    }
}

#[test]
fn pi_can_update_only_local_card_fields() {
    let mut connection = Connection::open_in_memory().unwrap();
    migrate(&connection).unwrap();
    local_card(&mut connection);

    let updated = update_local_card(
        &connection,
        "local:test",
        Some("Final title"),
        Some("Final description"),
    )
    .unwrap();

    assert_eq!(updated.title, "Final title");
    assert_eq!(updated.content, "Final description");
    assert_eq!(updated.status, "needs_refinement");
    assert!(update_local_card(&connection, "superthread:1", None, Some("No")).is_err());
}

#[test]
fn finishing_refinement_persists_the_brief_and_marks_the_card_ready() {
    let mut connection = Connection::open_in_memory().unwrap();
    migrate(&connection).unwrap();
    local_card(&mut connection);

    let updated = finish_local_refinement(
        &mut connection,
        "local:test",
        Some("Implementation brief"),
        "Outcome and acceptance criteria",
        None,
    )
    .unwrap();

    assert_eq!(updated.title, "Implementation brief");
    assert_eq!(updated.content, "Outcome and acceptance criteria");
    assert_eq!(updated.status, "ready");
}

#[test]
fn refinement_requires_a_nonempty_final_description() {
    let mut connection = Connection::open_in_memory().unwrap();
    migrate(&connection).unwrap();
    local_card(&mut connection);

    assert!(finish_local_refinement(&mut connection, "local:test", None, "  ", None).is_err());
    assert_eq!(
        get_card(&connection, "local:test").unwrap().unwrap().status,
        "needs_refinement"
    );
}

#[test]
fn hierarchy_migration_defaults_are_additive() {
    let connection = Connection::open_in_memory().unwrap();
    migrate(&connection).unwrap();
    connection.execute(
            "INSERT INTO kanban_cards (id,external_provider,external_id,title,created_at,updated_at) VALUES ('legacy','local:p','1','Legacy',1,1)",
            [],
        ).unwrap();
    let values: (Option<String>, i64, i64, Option<String>) = connection.query_row(
            "SELECT parent_id,hierarchy_finalized,provider_child_count,provider_parent_title FROM kanban_cards WHERE id='legacy'",
            [], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
        ).unwrap();
    assert_eq!(values, (None, 0, 0, None));
}

#[test]
fn hierarchy_assignment_enforces_same_project_and_two_levels() {
    let connection = Connection::open_in_memory().unwrap();
    migrate(&connection).unwrap();
    for (id, project) in [("parent", "p1"), ("child", "p1"), ("other", "p2")] {
        connection.execute(
                "INSERT INTO kanban_cards (id,external_provider,external_id,title,status,project_id,created_at,updated_at) VALUES (?1,'local:' || ?2,?1,?1,'needs_refinement',?2,1,1)",
                params![id, project],
            ).unwrap();
    }
    let assigned = set_card_parent(&connection, "child", Some("parent")).unwrap();
    assert_eq!(
        assigned.parent.as_ref().map(|parent| parent.id.as_str()),
        Some("parent")
    );
    assert!(set_card_parent(&connection, "other", Some("parent"))
        .unwrap_err()
        .contains("same project"));
    assert!(set_card_parent(&connection, "parent", Some("child"))
        .unwrap_err()
        .contains("cannot itself have a parent"));
    assert!(set_card_parent(&connection, "child", Some("child"))
        .unwrap_err()
        .contains("own parent"));
    assert!(set_card_parent(&connection, "child", None)
        .unwrap()
        .parent
        .is_none());
}

#[test]
fn breakdown_is_atomic_numbers_children_and_derives_parent_status() {
    let mut connection = Connection::open_in_memory().unwrap();
    migrate(&connection).unwrap();
    test_project(&connection, "p", "local", "/tmp/p");
    let parent = create_local_card(&mut connection, "p", "P", "Parent", "Draft").unwrap();
    let draft = create_local_card(&mut connection, "p", "P", "Draft child", "Draft").unwrap();
    set_card_parent(&connection, &draft.id, Some(&parent.id)).unwrap();
    let specs = vec![
        ApprovedChildSpec {
            id: Some(draft.id.clone()),
            title: "Existing".into(),
            content: "Existing brief".into(),
        },
        ApprovedChildSpec {
            id: None,
            title: "New".into(),
            content: "New brief".into(),
        },
    ];
    let aggregate = finish_local_refinement(
        &mut connection,
        &parent.id,
        Some("Aggregate"),
        "Parent brief",
        Some(&specs),
    )
    .unwrap();
    assert!(aggregate.hierarchy_finalized);
    assert_eq!(aggregate.child_count, 2);
    assert_eq!(aggregate.status, "ready");
    assert!(aggregate
        .children
        .iter()
        .all(|child| child.status == "ready"));
    assert_eq!(
        aggregate
            .children
            .iter()
            .map(|child| child.external_id.as_str())
            .collect::<Vec<_>>(),
        vec!["2", "3"]
    );

    connection
        .execute(
            "UPDATE kanban_cards SET status='done' WHERE parent_id=?1",
            [&parent.id],
        )
        .unwrap();
    assert_eq!(
        get_card(&connection, &parent.id).unwrap().unwrap().status,
        "done"
    );
    connection
        .execute(
            "UPDATE kanban_cards SET status='needs_refinement' WHERE id=?1",
            [&draft.id],
        )
        .unwrap();
    assert_eq!(
        get_card(&connection, &parent.id).unwrap().unwrap().status,
        "needs_refinement"
    );
    assert!(update_local_card(&connection, &parent.id, Some("Unlocked"), None).is_err());
    assert!(validate_card_deletion(&connection, &parent.id)
        .unwrap_err()
        .contains("children"));
}

#[test]
fn invalid_breakdown_rolls_back_parent_and_children() {
    let mut connection = Connection::open_in_memory().unwrap();
    migrate(&connection).unwrap();
    test_project(&connection, "p", "local", "/tmp/p");
    let parent = create_local_card(&mut connection, "p", "P", "Parent", "Original").unwrap();
    let draft = create_local_card(&mut connection, "p", "P", "Draft", "Original child").unwrap();
    set_card_parent(&connection, &draft.id, Some(&parent.id)).unwrap();
    let invalid = vec![ApprovedChildSpec {
        id: None,
        title: "Replacement".into(),
        content: "Brief".into(),
    }];
    assert!(
        finish_local_refinement(&mut connection, &parent.id, None, "Changed", Some(&invalid))
            .is_err()
    );
    let unchanged = get_card(&connection, &parent.id).unwrap().unwrap();
    assert_eq!(unchanged.content, "Original");
    assert!(!unchanged.hierarchy_finalized);
    assert_eq!(
        get_card(&connection, &draft.id).unwrap().unwrap().content,
        "Original child"
    );
}

#[test]
fn sync_preserves_local_workflow_state() {
    let mut connection = Connection::open_in_memory().unwrap();
    migrate(&connection).unwrap();
    test_project(
        &connection,
        "superthread-project",
        "superthread",
        "/tmp/superthread",
    );
    let snapshot = || KanbanCardSnapshot {
        id: "42".into(),
        title: "First title".into(),
        content: Some(String::new()),
        board_id: "b1".into(),
        board_title: "Roadmap".into(),
        list_id: "doing".into(),
        list_title: "Doing".into(),
        card_url: String::new(),
        assignee_names: vec!["Ada".into()],
        task_parent_id: None,
        task_parent_title: None,
        parent_relationship_hydrated: false,
        total_task_children: 0,
        in_scope: Some(true),
    };
    sync_cards(
        &mut connection,
        "superthread-project",
        test_superthread_snapshot(vec![snapshot()], false),
    )
    .unwrap();
    connection
        .execute(
            "UPDATE kanban_cards SET status = 'approved' WHERE id = 'superthread:42'",
            [],
        )
        .unwrap();
    let mut changed = snapshot();
    changed.title = "Updated upstream".into();
    let cards = sync_cards(
        &mut connection,
        "superthread-project",
        test_superthread_snapshot(vec![changed], false),
    )
    .unwrap();
    assert_eq!(cards[0].status, "approved");
    assert_eq!(cards[0].title, "Updated upstream");
    assert_eq!(cards[0].project_id.as_deref(), Some("superthread-project"));
}

#[test]
fn superthread_scope_suspension_is_reversible_and_preserves_active_states() {
    let mut connection = Connection::open_in_memory().unwrap();
    migrate(&connection).unwrap();
    test_project(&connection, "owner", "superthread", "/tmp/owner");
    sync_cards(&mut connection, "owner", test_superthread_snapshot(vec![
        superthread_card("planning", None, "board", "Incoming", true),
        superthread_card("active", None, "board", "Incoming", true),
    ], true)).unwrap();
    connection.execute("UPDATE kanban_cards SET status='ready' WHERE external_id='planning'", []).unwrap();
    connection.execute("UPDATE kanban_cards SET status='agent_working' WHERE external_id='active'", []).unwrap();

    sync_cards(&mut connection, "owner", test_superthread_snapshot(vec![
        superthread_card("planning", None, "board", "Elsewhere", false),
        superthread_card("active", None, "board", "Elsewhere", false),
    ], true)).unwrap();
    let suspended: (String, Option<String>, i64, Option<String>) = connection.query_row(
        "SELECT status,completion_outcome,scope_suspended,scope_prior_status FROM kanban_cards WHERE external_id='planning'", [],
        |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
    ).unwrap();
    assert_eq!(suspended, ("done".into(), Some("closed".into()), 1, Some("ready".into())));
    assert_eq!(connection.query_row("SELECT status FROM kanban_cards WHERE external_id='active'", [], |row| row.get::<_, String>(0)).unwrap(), "done");
    assert_eq!(connection.query_row("SELECT scope_suspended FROM kanban_cards WHERE external_id='active'", [], |row| row.get::<_, i64>(0)).unwrap(), 1);

    sync_cards(&mut connection, "owner", test_superthread_snapshot(vec![
        superthread_card("planning", None, "board", "Incoming", true),
        superthread_card("active", None, "board", "Incoming", true),
    ], true)).unwrap();
    let restored: (String, Option<String>, i64) = connection.query_row(
        "SELECT status,completion_outcome,scope_suspended FROM kanban_cards WHERE external_id='planning'", [],
        |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
    ).unwrap();
    assert_eq!(restored, ("ready".into(), None, 0));
}

#[test]
fn superthread_snapshots_reconcile_only_when_complete_and_restore_retained_rows() {
    let mut connection = Connection::open_in_memory().unwrap();
    migrate(&connection).unwrap();
    test_project(&connection, "owner", "superthread", "/tmp/owner");

    sync_cards(
        &mut connection,
        "owner",
        test_superthread_snapshot(
            vec![
                superthread_card("1", Some("Saved"), "old-board", "Doing", true),
                superthread_card("2", Some("Deleted later"), "old-board", "Doing", true),
            ],
            true,
        ),
    )
    .unwrap();
    connection
        .execute(
            "UPDATE kanban_cards SET status='approved' WHERE external_id='1'",
            [],
        )
        .unwrap();
    connection.execute("INSERT INTO card_events(card_id, created_at, actor, event_type, outcome) VALUES ('superthread:1', 1, 'user', 'test', 'success')", []).unwrap();

    // Partial absence preserves prior rows, while a fetched moved/unmanaged card is authoritative.
    sync_cards(
        &mut connection,
        "owner",
        test_superthread_snapshot(
            vec![superthread_card("1", None, "new-board", "Done", false)],
            false,
        ),
    )
    .unwrap();
    let row: (String, String, i64, String, i64) = connection.query_row(
        "SELECT content, board_id, in_scope, status, (SELECT COUNT(*) FROM card_events WHERE card_id=c.id) FROM kanban_cards c WHERE external_id='1'",
        [], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?, row.get(4)?)),
    ).unwrap();
    assert_eq!(
        row,
        ("Saved".into(), "new-board".into(), 1, "done".into(), 2)
    );
    assert_eq!(
        connection
            .query_row(
                "SELECT in_scope FROM kanban_cards WHERE external_id='2'",
                [],
                |row| row.get::<_, i64>(0)
            )
            .unwrap(),
        1
    );

    // Empty strings clear descriptions and reappearance restores the same row without duplication.
    sync_cards(
        &mut connection,
        "owner",
        test_superthread_snapshot(
            vec![superthread_card("1", Some(""), "new-board", "Doing", true)],
            true,
        ),
    )
    .unwrap();
    assert_eq!(
        connection
            .query_row(
                "SELECT content FROM kanban_cards WHERE external_id='1'",
                [],
                |row| row.get::<_, String>(0)
            )
            .unwrap(),
        ""
    );
    assert_eq!(
        connection
            .query_row(
                "SELECT in_scope FROM kanban_cards WHERE external_id='2'",
                [],
                |row| row.get::<_, i64>(0)
            )
            .unwrap(),
        0
    );
    assert_eq!(connection.query_row("SELECT COUNT(*) FROM kanban_cards WHERE external_provider='superthread' AND external_id='1'", [], |row| row.get::<_, i64>(0)).unwrap(), 1);

    sync_cards(
        &mut connection,
        "owner",
        test_superthread_snapshot(Vec::new(), false),
    )
    .unwrap();
    assert_eq!(
        connection
            .query_row(
                "SELECT in_scope FROM kanban_cards WHERE external_id='1'",
                [],
                |row| row.get::<_, i64>(0)
            )
            .unwrap(),
        1
    );
    sync_cards(
        &mut connection,
        "owner",
        test_superthread_snapshot(Vec::new(), true),
    )
    .unwrap();
    assert_eq!(
        connection
            .query_row(
                "SELECT SUM(in_scope) FROM kanban_cards WHERE external_provider='superthread'",
                [],
                |row| row.get::<_, i64>(0)
            )
            .unwrap(),
        0
    );
}

#[test]
fn superthread_sync_rejects_a_mismatched_explicit_owner() {
    let mut connection = Connection::open_in_memory().unwrap();
    migrate(&connection).unwrap();
    test_project(&connection, "owner", "superthread", "/tmp/owner");
    test_project(&connection, "local", "local", "/tmp/local");
    assert!(sync_cards(
        &mut connection,
        "missing",
        test_superthread_snapshot(Vec::new(), true)
    )
    .unwrap_err()
    .contains("not found"));
    assert!(sync_cards(
        &mut connection,
        "local",
        test_superthread_snapshot(Vec::new(), true)
    )
    .unwrap_err()
    .contains("not the configured"));
    connection
        .execute(
            "UPDATE projects SET superthread_spaces=NULL WHERE id='owner'",
            [],
        )
        .unwrap();
    assert!(sync_cards(
        &mut connection,
        "owner",
        test_superthread_snapshot(Vec::new(), true)
    )
    .unwrap_err()
    .contains("Configure Superthread spaces"));
}

#[test]
fn superthread_detail_relationships_are_authoritative_and_survive_list_syncs() {
    let mut connection = Connection::open_in_memory().unwrap();
    migrate(&connection).unwrap();
    test_project(
        &connection,
        "superthread-project",
        "superthread",
        "/tmp/superthread",
    );
    let snapshot = |id: &str,
                    title: &str,
                    parent: Option<(&str, &str)>,
                    count,
                    hydrated| KanbanCardSnapshot {
        id: id.into(),
        title: title.into(),
        content: Some(String::new()),
        board_id: "b".into(),
        board_title: "Board".into(),
        list_id: "l".into(),
        list_title: "List".into(),
        card_url: String::new(),
        assignee_names: Vec::new(),
        task_parent_id: parent.map(|value| value.0.into()),
        task_parent_title: parent.map(|value| value.1.into()),
        parent_relationship_hydrated: hydrated,
        total_task_children: count,
        in_scope: Some(true),
    };

    // Ordinary list data establishes the cards but has no parent coverage.
    sync_cards(
        &mut connection,
        "superthread-project",
        test_superthread_snapshot(
            vec![
                snapshot("2240", "Parent", None, 1, false),
                snapshot("2242", "Child", None, 0, false),
                snapshot("3000", "Unrelated", None, 0, false),
            ],
            true,
        ),
    )
    .unwrap();

    // Opening the child persists the detailed relationship and enriches both cards.
    let cards = sync_cards(
        &mut connection,
        "superthread-project",
        test_superthread_snapshot(
            vec![snapshot(
                "2242",
                "Child",
                Some(("2240", "Upstream parent title")),
                0,
                true,
            )],
            false,
        ),
    )
    .unwrap();
    let parent = cards.iter().find(|card| card.external_id == "2240").unwrap();
    let child = cards.iter().find(|card| card.external_id == "2242").unwrap();
    assert_eq!(parent.children[0].id, child.id);
    assert_eq!(child.parent.as_ref().map(|value| value.id.as_str()), Some("superthread:2240"));
    // A locally available parent supplies its current title.
    assert_eq!(child.parent.as_ref().map(|value| value.title.as_str()), Some("Parent"));
    let stored: (Option<String>, Option<String>) = connection
        .query_row(
            "SELECT parent_id, provider_parent_title FROM kanban_cards WHERE id='superthread:2242'",
            [],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .unwrap();
    assert_eq!(stored, (Some("superthread:2240".into()), Some("Upstream parent title".into())));

    // A later list snapshot omits task_parent and must preserve hydrated fields.
    sync_cards(
        &mut connection,
        "superthread-project",
        test_superthread_snapshot(vec![snapshot("2242", "Child renamed", None, 0, false)], false),
    )
    .unwrap();
    let preserved: (Option<String>, Option<String>) = connection
        .query_row(
            "SELECT parent_id, provider_parent_title FROM kanban_cards WHERE id='superthread:2242'",
            [],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .unwrap();
    assert_eq!(preserved, stored);

    // An authoritative detailed absence clears the relationship without reconciling
    // unrelated cards or changing their scope.
    let mut no_parent = snapshot("2242", "Child renamed", None, 0, true);
    no_parent.in_scope = None;
    let cards = sync_cards(
        &mut connection,
        "superthread-project",
        test_superthread_snapshot(vec![no_parent], false),
    )
    .unwrap();
    let child = cards.iter().find(|card| card.external_id == "2242").unwrap();
    let unrelated = cards.iter().find(|card| card.external_id == "3000").unwrap();
    assert!(child.parent.is_none());
    assert_eq!(unrelated.title, "Unrelated");
    assert!(unrelated.in_scope);
}

#[test]
fn parent_hydrations_assign_reparent_clear_and_preserve_conflicts_without_importing_children() {
    let mut connection = Connection::open_in_memory().unwrap();
    migrate(&connection).unwrap();
    test_project(&connection, "owner", "superthread", "/tmp/superthread");
    let mut initial = test_superthread_snapshot(
        vec![
            superthread_card("2240", None, "b", "Doing", true),
            superthread_card("3000", None, "b", "Doing", true),
            superthread_card("2242", None, "b", "Doing", true),
            superthread_card("9999", None, "b", "Doing", false),
        ],
        false,
    );
    initial.parent_hydrations = vec![SuperthreadParentHydration {
        parent_id: "2240".into(),
        parent_title: "Parent 2240".into(),
        child_count: Some(3),
        children: vec![
            SuperthreadTaskChildSnapshot { id: "2242".into(), title: "Child".into(), status: "started".into() },
            SuperthreadTaskChildSnapshot { id: "9999".into(), title: "Hidden child".into(), status: "backlog".into() },
            SuperthreadTaskChildSnapshot { id: "not-imported".into(), title: "Unknown".into(), status: "backlog".into() },
        ],
    }];
    let cards = sync_cards(&mut connection, "owner", initial).unwrap();
    assert_eq!(cards.iter().find(|card| card.external_id == "2242").unwrap().parent.as_ref().map(|parent| parent.id.as_str()), Some("superthread:2240"));
    assert_eq!(connection.query_row("SELECT parent_id FROM kanban_cards WHERE external_id='9999'", [], |row| row.get::<_, Option<String>>(0)).unwrap().as_deref(), Some("superthread:2240"));
    assert_eq!(connection.query_row("SELECT COUNT(*) FROM kanban_cards WHERE external_id='not-imported'", [], |row| row.get::<_, i64>(0)).unwrap(), 0);

    let mut reparent = test_superthread_snapshot(Vec::new(), false);
    reparent.parent_hydrations = vec![
        SuperthreadParentHydration { parent_id: "2240".into(), parent_title: "Parent 2240".into(), child_count: Some(0), children: Vec::new() },
        SuperthreadParentHydration { parent_id: "3000".into(), parent_title: "Parent 3000".into(), child_count: Some(1), children: vec![SuperthreadTaskChildSnapshot { id: "2242".into(), title: "Child".into(), status: "started".into() }] },
    ];
    sync_cards(&mut connection, "owner", reparent).unwrap();
    assert_eq!(connection.query_row("SELECT parent_id FROM kanban_cards WHERE external_id='2242'", [], |row| row.get::<_, Option<String>>(0)).unwrap().as_deref(), Some("superthread:3000"));
    assert_eq!(connection.query_row("SELECT parent_id FROM kanban_cards WHERE external_id='9999'", [], |row| row.get::<_, Option<String>>(0)).unwrap(), None);

    // Conflicting authoritative records are both omitted, preserving the prior edge.
    let mut conflict = test_superthread_snapshot(Vec::new(), false);
    let claimed_child = || SuperthreadTaskChildSnapshot { id: "2242".into(), title: "Child".into(), status: "started".into() };
    conflict.parent_hydrations = vec![
        SuperthreadParentHydration { parent_id: "2240".into(), parent_title: "Parent 2240".into(), child_count: Some(1), children: vec![claimed_child()] },
        SuperthreadParentHydration { parent_id: "3000".into(), parent_title: "Parent 3000".into(), child_count: Some(1), children: vec![claimed_child()] },
    ];
    sync_cards(&mut connection, "owner", conflict).unwrap();
    assert_eq!(connection.query_row("SELECT parent_id FROM kanban_cards WHERE external_id='2242'", [], |row| row.get::<_, Option<String>>(0)).unwrap().as_deref(), Some("superthread:3000"));

    let mut clear = test_superthread_snapshot(Vec::new(), false);
    clear.parent_hydrations = vec![SuperthreadParentHydration { parent_id: "3000".into(), parent_title: "Parent 3000".into(), child_count: Some(0), children: Vec::new() }];
    sync_cards(&mut connection, "owner", clear).unwrap();
    assert_eq!(connection.query_row("SELECT parent_id FROM kanban_cards WHERE external_id='2242'", [], |row| row.get::<_, Option<String>>(0)).unwrap(), None);
}

#[test]
fn migration_does_not_treat_a_stale_zero_count_as_verified_absence() {
    let db = Connection::open_in_memory().unwrap();
    migrate(&db).unwrap();
    test_project(&db, "owner", "superthread", "/tmp/superthread");
    db.execute("INSERT INTO kanban_cards(id,external_provider,external_id,title,status,project_id,hierarchy_finalized,provider_child_count,created_at,updated_at) VALUES ('superthread:parent','superthread','parent','Parent','ready','owner',1,0,1,1)", []).unwrap();
    migrate(&db).unwrap();
    assert_eq!(db.query_row("SELECT hierarchy_finalized FROM kanban_cards WHERE id='superthread:parent'", [], |row| row.get::<_, i64>(0)).unwrap(), 1);
}

#[test]
fn start_work_binding_guard_rejects_rebound_provider_identity() {
    let db = Connection::open_in_memory().unwrap();
    migrate(&db).unwrap();
    test_project(&db, "owner", "superthread", "/tmp/superthread");
    db.execute_batch("INSERT INTO kanban_cards(id,external_provider,external_id,title,status,project_id,binding_id,created_at,updated_at)
        VALUES ('superthread:leaf','superthread','leaf','Leaf','ready','owner','stale-binding',1,1);").unwrap();
    assert!(verify_card_binding(&db, "superthread:leaf").unwrap_err().contains("binding"));
    db.execute("UPDATE kanban_cards SET binding_id='test-binding:owner' WHERE id='superthread:leaf'", []).unwrap();
    assert!(verify_card_binding(&db, "superthread:leaf").is_ok());
    assert!(require_structural_capability(&db, "superthread:leaf", WorkflowAction::StartWork).is_ok());
}

#[test]
fn verified_three_child_parent_never_becomes_a_leaf_after_partial_sync_or_lost_flag() {
    let mut db = Connection::open_in_memory().unwrap();
    migrate(&db).unwrap();
    test_project(&db, "owner", "superthread", "/tmp/superthread");
    let mut initial = test_superthread_snapshot(
        ["parent", "one", "two", "three"].iter().map(|id| superthread_card(id, None, "board", "Doing", true)).collect(), true,
    );
    initial.parent_hydrations = vec![SuperthreadParentHydration {
        parent_id: "parent".into(), parent_title: "Parent".into(), child_count: Some(3),
        children: ["one", "two", "three"].iter().map(|id| SuperthreadTaskChildSnapshot {
            id: (*id).into(), title: (*id).into(), status: "backlog".into(),
        }).collect(),
    }];
    sync_cards(&mut db, "owner", initial).unwrap();
    db.execute("UPDATE kanban_cards SET status='ready',workflow_revision=2 WHERE external_id='parent'", []).unwrap();
    let parent = get_card(&db, "superthread:parent").unwrap().unwrap();
    assert!(parent.hierarchy_finalized);
    assert!(parent.capabilities.is_empty());

    // Reproduce the inconsistent state seen after a lost aggregate flag. A
    // partial list read reporting zero children must not erase verified links.
    db.execute("UPDATE kanban_cards SET hierarchy_finalized=0 WHERE external_id='parent'", []).unwrap();
    let partial = test_superthread_snapshot(vec![superthread_card("parent", None, "board", "Doing", true)], false);
    sync_cards(&mut db, "owner", partial).unwrap();
    let parent = get_card(&db, "superthread:parent").unwrap().unwrap();
    assert_eq!(parent.children.len(), 3);
    assert!(parent.hierarchy_finalized);
    assert!(parent.capabilities.is_empty());
    let issues = environment_health(&db, &parent.id).unwrap().issues;
    assert_eq!(issues.len(), 1);
    assert_eq!(issues[0].code, "parent_state_inconsistent");
    assert!(require_structural_capability(&db, &parent.id, WorkflowAction::StartWork).is_err());
    assert!(apply_workflow_transition(&db, &parent.id, WorkflowActor::User, WorkflowAction::StartWork, Some(2), "test", None).is_err());

    // Incomplete detail cannot remove links, even when it claims zero children.
    let mut incomplete = test_superthread_snapshot(Vec::new(), false);
    incomplete.parent_hydrations = vec![SuperthreadParentHydration {
        parent_id: "parent".into(), parent_title: "Parent".into(), child_count: None, children: vec![],
    }];
    sync_cards(&mut db, "owner", incomplete).unwrap();
    assert_eq!(get_card(&db, "superthread:parent").unwrap().unwrap().children.len(), 3);

    let mut empty = test_superthread_snapshot(Vec::new(), false);
    empty.parent_hydrations = vec![SuperthreadParentHydration {
        parent_id: "parent".into(), parent_title: "Parent".into(), child_count: Some(0), children: vec![],
    }];
    sync_cards(&mut db, "owner", empty).unwrap();
    let leaf = get_card(&db, "superthread:parent").unwrap().unwrap();
    assert!(!leaf.hierarchy_finalized);
    assert_eq!(leaf.child_count, 0);
    assert!(environment_health(&db, &leaf.id).unwrap().issues.is_empty());
    assert!(leaf.capabilities.iter().any(|capability| capability.action == WorkflowAction::StartWork && capability.available));
    assert_eq!(db.query_row("SELECT COUNT(*) FROM kanban_cards WHERE parent_id='superthread:parent'", [], |row| row.get::<_, i64>(0)).unwrap(), 0);
}

#[test]
fn full_sync_retains_children_of_in_scope_authoritative_parents_until_relationship_is_removed() {
    let mut connection = Connection::open_in_memory().unwrap();
    migrate(&connection).unwrap();
    test_project(&connection, "owner", "superthread", "/tmp/superthread");
    let parent_card = || superthread_card("parent", None, "b", "Doing", true);
    let child_card = || superthread_card("child", None, "outside", "Outside", false);

    let mut linked = test_superthread_snapshot(vec![parent_card(), child_card()], true);
    linked.parent_hydrations = vec![SuperthreadParentHydration {
        parent_id: "parent".into(), parent_title: "Parent".into(), child_count: Some(1),
        children: vec![SuperthreadTaskChildSnapshot { id: "child".into(), title: "Child".into(), status: "backlog".into() }],
    }];
    sync_cards(&mut connection, "owner", linked).unwrap();
    assert_eq!(connection.query_row("SELECT in_scope FROM kanban_cards WHERE external_id='child'", [], |row| row.get::<_, i64>(0)).unwrap(), 1);

    // The managed-list snapshot no longer discovers the child, but the hydrated
    // in-scope parent still protects it from ordinary scope reconciliation.
    let mut still_linked = test_superthread_snapshot(vec![parent_card()], true);
    still_linked.parent_hydrations = vec![SuperthreadParentHydration {
        parent_id: "parent".into(), parent_title: "Parent".into(), child_count: Some(1),
        children: vec![SuperthreadTaskChildSnapshot { id: "child".into(), title: "Child".into(), status: "backlog".into() }],
    }];
    sync_cards(&mut connection, "owner", still_linked).unwrap();
    assert_eq!(connection.query_row("SELECT in_scope FROM kanban_cards WHERE external_id='child'", [], |row| row.get::<_, i64>(0)).unwrap(), 1);

    let mut removed = test_superthread_snapshot(vec![parent_card()], true);
    removed.parent_hydrations = vec![SuperthreadParentHydration { parent_id: "parent".into(), parent_title: "Parent".into(), child_count: Some(0), children: Vec::new() }];
    sync_cards(&mut connection, "owner", removed).unwrap();
    assert_eq!(connection.query_row("SELECT in_scope FROM kanban_cards WHERE external_id='child'", [], |row| row.get::<_, i64>(0)).unwrap(), 0);
}

#[test]
fn relationship_enrichment_hides_an_out_of_scope_parent_but_retains_its_edge() {
    let mut connection = Connection::open_in_memory().unwrap();
    migrate(&connection).unwrap();
    test_project(&connection, "owner", "superthread", "/tmp/superthread");
    let mut snapshot = test_superthread_snapshot(
        vec![superthread_card("2240", None, "b", "Doing", true), superthread_card("2242", None, "b", "Doing", true)],
        false,
    );
    snapshot.parent_hydrations = vec![SuperthreadParentHydration {
        parent_id: "2240".into(), parent_title: "Parent".into(), child_count: Some(1),
        children: vec![SuperthreadTaskChildSnapshot { id: "2242".into(), title: "Child".into(), status: "started".into() }],
    }];
    sync_cards(&mut connection, "owner", snapshot).unwrap();
    connection.execute("UPDATE kanban_cards SET in_scope=0 WHERE external_id='2240'", []).unwrap();

    let cards = list_cards(&mut connection).unwrap();
    assert_eq!(cards.len(), 1);
    assert!(cards[0].parent.is_none());
    assert_eq!(connection.query_row("SELECT parent_id FROM kanban_cards WHERE external_id='2242'", [], |row| row.get::<_, Option<String>>(0)).unwrap().as_deref(), Some("superthread:2240"));
    assert!(get_card(&connection, "superthread:2242").unwrap().unwrap().parent.is_none());
}

#[test]
fn finishing_refinement_records_each_actual_in_progress_source() {
    for source in ["needs_refinement", "refining", "needs_refinement_input"] {
        let mut connection = Connection::open_in_memory().unwrap();
        migrate(&connection).unwrap();
        local_card(&mut connection);
        connection
            .execute(
                "UPDATE kanban_cards SET status=?1 WHERE id='local:test'",
                [source],
            )
            .unwrap();

        let updated = finish_local_refinement(
            &mut connection,
            "local:test",
            None,
            "Approved brief",
            None,
        )
        .unwrap();
        assert_eq!(updated.status, "ready");
        let recorded: String = connection.query_row(
            "SELECT from_status FROM card_events WHERE card_id='local:test' ORDER BY id DESC LIMIT 1",
            [],
            |row| row.get(0),
        ).unwrap();
        assert_eq!(recorded, source);
    }
}

#[test]
fn stale_finalized_flag_without_children_keeps_the_leaf_workflow() {
    // A local card whose children were removed (or whose refinement finalized an
    // empty breakdown) keeps hierarchy_finalized=1 in the database. Trusting that
    // flag made every capability disappear and refused every transition, leaving
    // the card inert in the UI with no way to close it.
    let connection = Connection::open_in_memory().unwrap();
    migrate(&connection).unwrap();
    test_project(&connection, "local-owner", "local", "/tmp/local");
    connection.execute(
        "INSERT INTO kanban_cards (id, external_provider, external_id, title, status, project_id, hierarchy_finalized, created_at, updated_at)
         VALUES ('local:zombie', 'local:local-owner', '1', 'Finalized with no children', 'ready', 'local-owner', 1, 1, 1)", [],
    ).unwrap();
    let context = workflow_context_for_card(&connection, &get_card(&connection, "local:zombie").unwrap().unwrap()).unwrap();
    assert!(!context.hierarchy_finalized);
    let actions: Vec<_> = workflow::capabilities(&context).into_iter().map(|capability| capability.action).collect();
    assert!(actions.contains(&WorkflowAction::Close), "close must stay available: {actions:?}");
    assert!(apply_workflow_transition(
        &connection, "local:zombie", WorkflowActor::User, WorkflowAction::Close, Some(1), "close", None,
    ).is_ok());
}

#[test]
fn blocks_project_deletion_while_cards_are_active() {
    let connection = Connection::open_in_memory().unwrap();
    migrate(&connection).unwrap();
    test_project(&connection, "local-owner", "local", "/tmp/local");
    connection.execute(
        "INSERT INTO kanban_cards (id, external_provider, external_id, title, status, project_id, created_at, updated_at) VALUES ('local:active', 'local:local-owner', '1', 'Active', 'ready', 'local-owner', 1, 1)", [],
    ).unwrap();
    assert!(validate_project_deletion(&connection, "local-owner").unwrap_err().contains("active card"));
    connection.execute(
        "UPDATE kanban_cards SET status='done', completion_outcome='merged' WHERE id='local:active'", [],
    ).unwrap();
    assert_eq!(validate_project_deletion(&connection, "local-owner").unwrap(), vec!["local:active"]);
}

#[test]
fn retires_the_removed_release_journals_once() {
    let connection = Connection::open_in_memory().unwrap();
    connection
        .execute_batch(
            "CREATE TABLE release_operations (
                id TEXT PRIMARY KEY, project_id TEXT NOT NULL, repository_identity TEXT NOT NULL,
                status TEXT NOT NULL, revision INTEGER NOT NULL, state_json TEXT NOT NULL,
                created_at INTEGER NOT NULL, updated_at INTEGER NOT NULL);
             CREATE TABLE release_attempts (
                token TEXT PRIMARY KEY, operation_id TEXT NOT NULL, stage_id TEXT NOT NULL,
                kind TEXT NOT NULL, status TEXT NOT NULL, pid INTEGER, log_path TEXT NOT NULL,
                started_at INTEGER NOT NULL, completed_at INTEGER);
             INSERT INTO release_operations VALUES ('op','project','repo','completed',1,'{}',1,1);
             INSERT INTO release_attempts VALUES ('token','op','stage','build','succeeded',NULL,'/tmp/log',1,NULL);",
        )
        .unwrap();
    let retired_tables = || -> i64 {
        connection
            .query_row(
                "SELECT COUNT(*) FROM sqlite_master WHERE type='table' AND name LIKE 'release_%'",
                [],
                |row| row.get(0),
            )
            .unwrap()
    };
    migrate(&connection).unwrap();
    assert_eq!(retired_tables(), 0);
    assert_eq!(connection.query_row("SELECT COUNT(*) FROM schema_migrations WHERE version=79", [], |row| row.get::<_, i64>(0)).unwrap(), 1);
    // A later launch must stay a no-op rather than resurrecting or re-dropping anything.
    migrate(&connection).unwrap();
    assert_eq!(retired_tables(), 0);
    assert_eq!(connection.query_row("SELECT COUNT(*) FROM schema_migrations WHERE version=79", [], |row| row.get::<_, i64>(0)).unwrap(), 1);
}

#[test]
fn imports_cards_without_disconnected_cleaned_tombstones() {
    let mut connection = Connection::open_in_memory().unwrap();
    migrate(&connection).unwrap();
    assert_eq!(connection.query_row("SELECT COUNT(*) FROM sqlite_master WHERE type='table' AND name='kanban_cleaned_cards'", [], |row| row.get::<_, i64>(0)).unwrap(), 0);
    test_project(
        &connection,
        "superthread-project",
        "superthread",
        "/tmp/superthread",
    );
    let cards = sync_cards(
        &mut connection,
        "superthread-project",
        test_superthread_snapshot(
            vec![KanbanCardSnapshot {
                id: "42".into(),
                title: "Already cleaned".into(),
                content: Some(String::new()),
                board_id: "b1".into(),
                board_title: "Roadmap".into(),
                list_id: "doing".into(),
                list_title: "Doing".into(),
                card_url: String::new(),
                assignee_names: Vec::new(),
                task_parent_id: None,
                task_parent_title: None,
                parent_relationship_hydrated: false,
                total_task_children: 0,
                in_scope: Some(true),
            }],
            false,
        ),
    )
    .unwrap();
    assert_eq!(cards.len(), 1);
}

#[test]
fn manual_done_retirement_emits_removals_and_tombstones_superthread_reimport() {
    let mut db = Connection::open_in_memory().unwrap();
    configure_connection(&db).unwrap();
    migrate(&db).unwrap();
    test_project(&db,"owner","superthread","/tmp/project");
    let import = || test_superthread_snapshot(vec![superthread_card("42",Some("Brief"),"board","Doing",true)],false);
    let cards = sync_cards(&mut db,"owner",import()).unwrap();
    let id = cards[0].id.clone();
    let old = unix_timestamp()-8*24*60*60;
    db.execute("UPDATE kanban_cards SET status='done',completion_outcome='closed' WHERE id=?1", [&id]).unwrap();
    db.execute("UPDATE kanban_cards SET done_entered_at=?2 WHERE id=?1", params![id,old]).unwrap();
    // Re-importing/editing a retained Done card must not reset its retention.
    sync_cards(&mut db,"owner",import()).unwrap();
    assert_eq!(db.query_row("SELECT done_entered_at FROM kanban_cards WHERE id=?1", [&id], |row| row.get::<_,i64>(0)).unwrap(),old);
    let preview = super::done_retention::preview(&db,unix_timestamp()).unwrap();
    let storage_root = tempfile::tempdir().unwrap();
    let storage = storage_root.path().canonicalize().unwrap();
    let (result, change) = execute_board_mutation(&mut db, |db| super::done_retention::delete_candidates(db,&preview.candidates,unix_timestamp(), |_| Ok(()), |db,id| super::done_retention::stage_and_delete_at(db,id,&storage.join("live"),&storage.join("staged")))).unwrap();
    assert_eq!(result.deleted,1);
    assert_eq!(change.unwrap().removed_ids,vec![id.clone()]);
    // Same remote snapshot, even in an active column, must not resurrect it.
    assert!(sync_cards(&mut db,"owner",import()).unwrap().is_empty());
    assert_eq!(db.query_row("SELECT COUNT(*) FROM retired_provider_cards",[],|r|r.get::<_,i64>(0)).unwrap(),1);
    // The same external id in a different binding/account is independent.
    test_project(&db,"other","superthread","/tmp/other");
    assert_eq!(sync_cards(&mut db,"other",import()).unwrap().len(),1);
}

#[test]
fn local_card_numbers_are_monotonic_per_project() {
    let connection = Connection::open_in_memory().unwrap();
    migrate(&connection).unwrap();
    assert_eq!(next_local_card_number(&connection, "one").unwrap(), 1);
    assert_eq!(next_local_card_number(&connection, "one").unwrap(), 2);
    assert_eq!(next_local_card_number(&connection, "two").unwrap(), 1);
}

#[test]
fn local_card_creation_assigns_project_status_description_number_and_order() {
    let mut connection = Connection::open_in_memory().unwrap();
    migrate(&connection).unwrap();

    let first =
        create_local_card(&mut connection, "p1", "Project One", " First card ", "").unwrap();
    let second = create_local_card(
        &mut connection,
        "p1",
        "Project One",
        "Second card",
        " Details ",
    )
    .unwrap();

    assert_eq!(first.external_id, "1");
    assert_eq!(first.status, "needs_refinement");
    assert_eq!(first.project_id.as_deref(), Some("p1"));
    assert_eq!(first.board_title, "Project One");
    assert_eq!(first.content, "");
    assert_eq!(first.sort_order, 0);
    assert_eq!(second.external_id, "2");
    assert_eq!(second.content, "Details");
    assert_eq!(second.sort_order, 1);
}

#[test]
fn create_card_tool_is_eligible_only_for_local_projects() {
    assert!(is_local_kanban_source("local"));
    assert!(!is_local_kanban_source("superthread"));
}

fn environment_with_layout(connection: &mut Connection, layout_revision: i64) {
    local_card(connection);
    connection.execute(
            "INSERT INTO card_environments (id, card_id, project_id, worktree_path, branch, lifecycle_state, revision, created_at, updated_at)
             VALUES ('environment:test', 'local:test', 'project', '/repo-card-1', 'stacks/card-1', 'ready', 4, 1, 11)", [],
        ).unwrap();
    connection.execute(
            "INSERT INTO card_panes (id, environment_id, role, kind, sort_order) VALUES ('pane:old', 'environment:test', 'shell', 'terminal', 0)", [],
        ).unwrap();
    connection.execute(
            "INSERT INTO card_layouts (environment_id, split_layout, focused_pane_id, layout_revision, updated_at)
             VALUES ('environment:test', '{\"kind\":\"leaf\",\"terminalId\":\"pane:old\"}', 'pane:old', ?1, 1)",
            [layout_revision],
        ).unwrap();
}

#[test]
fn layout_revision_migration_preserves_existing_layout_and_panes() {
    let mut connection = Connection::open_in_memory().unwrap();
    migrate(&connection).unwrap();
    environment_with_layout(&mut connection, 7);
    connection
        .execute("ALTER TABLE card_layouts DROP COLUMN layout_revision", [])
        .unwrap();

    migrate(&connection).unwrap();

    let layout: (String, Option<String>, i64) = connection.query_row(
            "SELECT split_layout, focused_pane_id, layout_revision FROM card_layouts WHERE environment_id='environment:test'",
            [],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        ).unwrap();
    assert!(layout.0.contains("pane:old"));
    assert_eq!(layout.1.as_deref(), Some("pane:old"));
    assert_eq!(layout.2, 1);
    assert_eq!(
        connection
            .query_row(
                "SELECT COUNT(*) FROM card_panes WHERE id='pane:old'",
                [],
                |row| row.get::<_, i64>(0)
            )
            .unwrap(),
        1
    );
}

#[test]
fn layout_saves_are_atomic_and_independent_from_environment_revisions() {
    let mut connection = Connection::open_in_memory().unwrap();
    migrate(&connection).unwrap();
    environment_with_layout(&mut connection, 2);

    save_environment_layout(
            &mut connection,
            "local:test",
            serde_json::json!({"kind":"split","direction":"row","children":[{"kind":"leaf","terminalId":"pane:a"},{"kind":"leaf","terminalId":"pane:b"}]}),
            Some("pane:b".into()),
            vec![
                CardPane { id: "pane:a".into(), role: "shell".into(), kind: "terminal".into(), command: None, sort_order: 0 },
                CardPane { id: "pane:b".into(), role: "shell".into(), kind: "terminal".into(), command: None, sort_order: 1 },
            ],
            2,
        ).unwrap();

    let environment_state: (i64, i64) = connection
        .query_row(
            "SELECT revision, updated_at FROM card_environments WHERE id='environment:test'",
            [],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .unwrap();
    assert_eq!(environment_state, (4, 11));
    let loaded = get_card(&connection, "local:test")
        .unwrap()
        .unwrap()
        .environment
        .unwrap();
    assert_eq!(loaded.revision, 4);
    assert_eq!(loaded.layout_revision, 3);
    assert_eq!(loaded.focused_pane_id.as_deref(), Some("pane:b"));
    assert_eq!(
        loaded
            .panes
            .iter()
            .filter(|pane| pane.role == "shell")
            .count(),
        2
    );

    // A repository writer advances only the environment revision. The current
    // layout revision remains valid, and a focus-only save leaves it untouched.
    assert_eq!(connection.execute(
            "UPDATE card_environments SET revision=revision+1 WHERE id='environment:test' AND revision=4",
            [],
        ).unwrap(), 1);
    save_environment_layout(
        &mut connection,
        "local:test",
        loaded.split_layout.clone(),
        Some("pane:a".into()),
        loaded.panes.clone(),
        3,
    )
    .unwrap();
    let revisions: (i64, i64) = connection.query_row(
            "SELECT e.revision, l.layout_revision FROM card_environments e JOIN card_layouts l ON l.environment_id=e.id WHERE e.id='environment:test'",
            [],
            |row| Ok((row.get(0)?, row.get(1)?)),
        ).unwrap();
    assert_eq!(revisions, (5, 4));

    let before_stale: (String, Option<String>, i64) = connection.query_row(
            "SELECT split_layout, focused_pane_id, layout_revision FROM card_layouts WHERE environment_id='environment:test'",
            [],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        ).unwrap();
    let stale_error = save_environment_layout(
        &mut connection,
        "local:test",
        serde_json::json!({"kind":"leaf","terminalId":"pane:stale"}),
        Some("pane:stale".into()),
        vec![CardPane {
            id: "pane:stale".into(),
            role: "shell".into(),
            kind: "terminal".into(),
            command: None,
            sort_order: 0,
        }],
        3,
    )
    .unwrap_err();
    assert!(stale_error.contains("Card layout changed; reload"));
    let after_stale: (String, Option<String>, i64) = connection.query_row(
            "SELECT split_layout, focused_pane_id, layout_revision FROM card_layouts WHERE environment_id='environment:test'",
            [],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        ).unwrap();
    assert_eq!(after_stale, before_stale);
    assert_eq!(connection.query_row("SELECT COUNT(*) FROM card_panes WHERE environment_id='environment:test' AND role='shell'", [], |row| row.get::<_, i64>(0)).unwrap(), 2);
    assert_eq!(
        connection
            .query_row(
                "SELECT COUNT(*) FROM card_panes WHERE id='pane:stale'",
                [],
                |row| row.get::<_, i64>(0)
            )
            .unwrap(),
        0
    );

    // Layout writes do not make a current repository revision stale.
    assert_eq!(connection.execute(
            "UPDATE card_environments SET lifecycle_state='cleanup_pending', revision=revision+1 WHERE id='environment:test' AND revision=5",
            [],
        ).unwrap(), 1);
}

#[test]
fn environment_aggregate_restores_layout_and_panes() {
    let mut connection = Connection::open_in_memory().unwrap();
    migrate(&connection).unwrap();
    local_card(&mut connection);
    connection.execute(
            "INSERT INTO card_environments (id, card_id, project_id, worktree_path, branch, lifecycle_state, revision, created_at, updated_at)
             VALUES ('environment:test', 'local:test', 'project', '/repo-card-1', 'stacks/card-1', 'ready', 4, 1, 1)", [],
        ).unwrap();
    connection.execute(
            "INSERT INTO card_panes (id, environment_id, role, kind, sort_order) VALUES ('pane:shell', 'environment:test', 'shell', 'terminal', 0)", [],
        ).unwrap();
    connection.execute(
            "INSERT INTO card_layouts (environment_id, split_layout, focused_pane_id, updated_at)
             VALUES ('environment:test', '{\"kind\":\"leaf\",\"terminalId\":\"pane:shell\"}', 'pane:shell', 1)", [],
        ).unwrap();
    let environment = get_card(&connection, "local:test")
        .unwrap()
        .unwrap()
        .environment
        .unwrap();
    assert_eq!(environment.worktree_path, "/repo-card-1");
    assert_eq!(environment.revision, 4);
    assert_eq!(environment.layout_revision, 1);
    assert_eq!(environment.panes[0].id, "pane:shell");
    assert_eq!(environment.split_layout["terminalId"], "pane:shell");
}

#[test]
fn card_runtime_owns_pi_session_metadata() {
    let owner = card_pi_session("kanban-card:superthread:42:planning")
        .unwrap()
        .unwrap();
    assert_eq!(owner.card_id, "superthread:42");
    assert_eq!(owner.thread, "planning");
    assert!(owner
        .directory
        .ends_with("superthread_42/pi-sessions/planning"));
    assert!(card_pi_session("workspace:123").unwrap().is_none());
}

#[test]
fn migrates_legacy_merged_cards_to_done_with_merged_outcome() {
    let connection = Connection::open_in_memory().unwrap();
    connection.execute_batch("CREATE TABLE kanban_cards (
            id TEXT PRIMARY KEY, external_provider TEXT NOT NULL, external_id TEXT NOT NULL, title TEXT NOT NULL,
            content TEXT NOT NULL DEFAULT '', board_id TEXT NOT NULL DEFAULT '', board_title TEXT NOT NULL DEFAULT '',
            list_id TEXT NOT NULL DEFAULT '', list_title TEXT NOT NULL DEFAULT '', card_url TEXT NOT NULL DEFAULT '',
            assignee_names TEXT NOT NULL DEFAULT '[]', status TEXT NOT NULL CHECK(status IN ('needs_refinement','ready','agent_working','needs_human','approved','merged')),
            workflow_revision INTEGER NOT NULL DEFAULT 1, project_id TEXT, workspace_id TEXT, created_at INTEGER NOT NULL,
            updated_at INTEGER NOT NULL, sort_order INTEGER NOT NULL DEFAULT 0, in_scope INTEGER NOT NULL DEFAULT 1,
            UNIQUE(external_provider, external_id));
            CREATE TABLE card_events (
                id INTEGER PRIMARY KEY AUTOINCREMENT, card_id TEXT NOT NULL, created_at INTEGER NOT NULL,
                actor TEXT NOT NULL, event_type TEXT NOT NULL, outcome TEXT NOT NULL,
                from_status TEXT, to_status TEXT, summary TEXT, error_code TEXT, error_detail TEXT
            );
            INSERT INTO kanban_cards (id,external_provider,external_id,title,status,created_at,updated_at)
            VALUES ('legacy','local:p','1','Legacy','merged',1,1);
            INSERT INTO card_events (card_id,created_at,actor,event_type,outcome,from_status,to_status)
            VALUES ('legacy',1,'user','merge','success','approved','merged');").unwrap();
    migrate(&connection).unwrap();
    let result: (String, Option<String>) = connection
        .query_row(
            "SELECT status,completion_outcome FROM kanban_cards WHERE id='legacy'",
            [],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .unwrap();
    assert_eq!(result, ("done".to_string(), Some("merged".to_string())));
    let event_statuses: (Option<CardStatus>, Option<CardStatus>) = connection
        .query_row(
            "SELECT from_status,to_status FROM card_events WHERE card_id='legacy'",
            [],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .unwrap();
    assert_eq!(
        event_statuses,
        (Some(CardStatus::Approved), Some(CardStatus::Done))
    );
}

#[test]
fn migrates_current_status_constraint_without_losing_rows_or_relationships() {
    let connection = Connection::open_in_memory().unwrap();
    migrate(&connection).unwrap();
    connection.execute("INSERT INTO kanban_cards (id,external_provider,external_id,title,status,feature_environment,delivery_operation_stage,delivery_error,workflow_revision,project_id,workspace_id,created_at,updated_at,sort_order,in_scope) VALUES ('kept','local:p','9','Kept','needs_refinement',1,'stage','detail',7,'p','w',1,2,3,1)", []).unwrap();
    connection.execute("INSERT INTO card_events (card_id,created_at,actor,event_type,outcome) VALUES ('kept',1,'user','test','success')", []).unwrap();
    connection.execute("INSERT INTO card_environments (id,card_id,project_id,worktree_path,created_at,updated_at) VALUES ('env','kept','p','/tmp/work',1,1)", []).unwrap();
    connection.execute("INSERT INTO card_pull_requests (card_id,repository,number,title,url,state,updated_at) VALUES ('kept','o/r',9,'PR','url','open',1)", []).unwrap();
    connection.execute_batch(
            "PRAGMA foreign_keys=OFF; PRAGMA legacy_alter_table=ON; BEGIN;
             ALTER TABLE kanban_cards RENAME TO cards_expanded;
             CREATE TABLE kanban_cards (
                id TEXT PRIMARY KEY, external_provider TEXT NOT NULL, external_id TEXT NOT NULL, title TEXT NOT NULL,
                content TEXT NOT NULL DEFAULT '', board_id TEXT NOT NULL DEFAULT '', board_title TEXT NOT NULL DEFAULT '',
                list_id TEXT NOT NULL DEFAULT '', list_title TEXT NOT NULL DEFAULT '', card_url TEXT NOT NULL DEFAULT '', assignee_names TEXT NOT NULL DEFAULT '[]',
                status TEXT NOT NULL DEFAULT 'needs_refinement' CHECK(status IN ('needs_refinement','ready','agent_working','needs_human','approved','done')),
                completion_outcome TEXT CHECK(completion_outcome IN ('merged','closed')), feature_environment INTEGER NOT NULL DEFAULT 0,
                delivery_operation_stage TEXT, delivery_error TEXT, workflow_revision INTEGER NOT NULL DEFAULT 1, project_id TEXT, workspace_id TEXT,
                created_at INTEGER NOT NULL, updated_at INTEGER NOT NULL, sort_order INTEGER NOT NULL DEFAULT 0, in_scope INTEGER NOT NULL DEFAULT 1,
                UNIQUE(external_provider,external_id));
             INSERT INTO kanban_cards (id,external_provider,external_id,title,content,board_id,board_title,list_id,list_title,card_url,assignee_names,status,completion_outcome,feature_environment,delivery_operation_stage,delivery_error,workflow_revision,project_id,workspace_id,created_at,updated_at,sort_order,in_scope)
             SELECT id,external_provider,external_id,title,content,board_id,board_title,list_id,list_title,card_url,assignee_names,status,completion_outcome,feature_environment,delivery_operation_stage,delivery_error,workflow_revision,project_id,workspace_id,created_at,updated_at,sort_order,in_scope FROM cards_expanded;
             DROP TABLE cards_expanded; COMMIT;
             PRAGMA legacy_alter_table=OFF; PRAGMA foreign_keys=ON;"
        ).unwrap();

    migrate(&connection).unwrap();
    let kept: (String, i64, Option<String>, Option<String>, i64) = connection.query_row(
            "SELECT status,feature_environment,delivery_operation_stage,delivery_error,workflow_revision FROM kanban_cards WHERE id='kept'",
            [],
            |row| Ok((row.get(0)?,row.get(1)?,row.get(2)?,row.get(3)?,row.get(4)?)),
        ).unwrap();
    assert_eq!(
        kept,
        (
            "needs_refinement".into(),
            1,
            Some("stage".into()),
            Some("detail".into()),
            7
        )
    );
    assert_eq!(
        connection
            .query_row(
                "SELECT COUNT(*) FROM card_events WHERE card_id='kept'",
                [],
                |row| row.get::<_, i64>(0)
            )
            .unwrap(),
        1
    );
    assert_eq!(
        connection
            .query_row(
                "SELECT COUNT(*) FROM card_environments WHERE card_id='kept'",
                [],
                |row| row.get::<_, i64>(0)
            )
            .unwrap(),
        1
    );
    assert_eq!(
        connection
            .query_row(
                "SELECT COUNT(*) FROM card_pull_requests WHERE card_id='kept'",
                [],
                |row| row.get::<_, i64>(0)
            )
            .unwrap(),
        1
    );
    connection
        .execute(
            "UPDATE kanban_cards SET status='refining' WHERE id='kept'",
            [],
        )
        .unwrap();
    connection
        .execute(
            "UPDATE kanban_cards SET status='needs_refinement_input' WHERE id='kept'",
            [],
        )
        .unwrap();
}

#[test]
fn feature_environment_prefix_is_applied_exactly_once() {
    assert_eq!(feature_environment_title("Title"), "[FE] Title");
    assert_eq!(feature_environment_title("[FE] Title"), "[FE] Title");
    assert_eq!(feature_environment_title("[FE] [FE] Title"), "[FE] Title");
    assert_eq!(pull_request_title("[FE] Title", false), "Title");
    assert_eq!(pull_request_title("[FE] [FE] Title", true), "[FE] Title");
}

#[test]
fn environment_creation_migration_persists_one_active_operation_per_card() {
    let mut connection = Connection::open_in_memory().unwrap();
    migrate(&connection).unwrap();
    let card = local_card(&mut connection);
    let insert = |connection: &Connection, id: &str| {
        connection.execute(
            "INSERT INTO environment_creation_operations (id,card_id,project_id,repository_id,expected_workflow_revision,target_checkout_path,target_branch,observed_target_revision,setup_command,phase,result_path,pre_worktrees,pre_branches,created_at,updated_at) VALUES (?1,?2,'project','repo',1,'/target','main','tip','setup','prepared','/result','[]','{}',1,1)",
            params![id,card.id],
        )
    };
    insert(&connection, "operation:1").unwrap();
    assert!(insert(&connection, "operation:2").is_err());
    let operation = load_creation_operation(&connection, &card.id)
        .unwrap()
        .unwrap();
    assert_eq!(operation.phase, "prepared");
    assert_eq!(operation.revision, 1);
}

fn git_ok(path: &Path, args: &[&str]) {
    let output = Command::new("git")
        .arg("-C")
        .arg(path)
        .args(args)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
}

fn merge_repository() -> (PathBuf, PathBuf, PathBuf) {
    let root = std::env::temp_dir().join(format!(
        "stacks-card-merge-{}-{}",
        std::process::id(),
        uuid::Uuid::new_v4()
    ));
    let target = root.join("target");
    let source = root.join("source");
    fs::create_dir_all(&target).unwrap();
    git_ok(&target, &["init", "-b", "main"]);
    git_ok(&target, &["config", "user.email", "stacks@example.com"]);
    git_ok(&target, &["config", "user.name", "Stacks Tests"]);
    fs::write(target.join("base.txt"), "base\n").unwrap();
    git_ok(&target, &["add", "."]);
    git_ok(&target, &["commit", "-m", "base"]);
    git_ok(
        &target,
        &["worktree", "add", "-b", "feature", source.to_str().unwrap()],
    );
    fs::write(source.join("feature.txt"), "feature\n").unwrap();
    git_ok(&source, &["add", "."]);
    git_ok(&source, &["commit", "-m", "feature"]);
    (root, target, source)
}

fn upstream_merge_repository() -> (PathBuf, PathBuf, PathBuf) {
    let root = std::env::temp_dir().join(format!(
        "stacks-target-merge-{}-{}",
        std::process::id(),
        uuid::Uuid::new_v4()
    ));
    let remote = root.join("remote.git");
    let target = root.join("target");
    let source = root.join("source");
    fs::create_dir_all(&root).unwrap();
    git_ok(&root, &["init", "--bare", remote.to_str().unwrap()]);
    git_ok(
        &root,
        &["clone", remote.to_str().unwrap(), target.to_str().unwrap()],
    );
    git_ok(&target, &["config", "user.email", "stacks@example.com"]);
    git_ok(&target, &["config", "user.name", "Stacks Tests"]);
    git_ok(&target, &["checkout", "-b", "main"]);
    fs::write(target.join("base.txt"), "base\n").unwrap();
    git_ok(&target, &["add", "."]);
    git_ok(&target, &["commit", "-m", "base"]);
    git_ok(&target, &["push", "-u", "origin", "main"]);
    git_ok(
        &target,
        &["worktree", "add", "-b", "feature", source.to_str().unwrap()],
    );
    git_ok(&source, &["config", "user.email", "stacks@example.com"]);
    git_ok(&source, &["config", "user.name", "Stacks Tests"]);
    fs::write(source.join("feature.txt"), "feature\n").unwrap();
    git_ok(&source, &["add", "."]);
    git_ok(&source, &["commit", "-m", "feature"]);
    (root, target, source)
}

fn local_merge_connection(source: &Path, target: &Path, workflow: &str) -> Connection {
    let connection = Connection::open_in_memory().unwrap();
    migrate(&connection).unwrap();
    crate::store::migrate_store_schema(&connection).unwrap();
    let now = unix_timestamp();
    connection.execute("INSERT INTO projects (id,name,path,kanban_source,delivery_workflow,target_branch,github_merge_strategy,require_passing_ci,require_approval) VALUES ('p','Project',?1,'local',?2,'main','merge',1,0)", params![target.to_str().unwrap(), workflow]).unwrap();
    connection.execute("INSERT INTO kanban_cards (id, external_provider, external_id, title, status, workflow_revision, project_id, created_at, updated_at) VALUES ('local:merge', 'local:p', '1', 'Merge', 'approved', 3, 'p', ?1, ?1)", [now]).unwrap();
    let repository = repository_identity(target.to_str().unwrap()).unwrap();
    let source_tip = git_output(source.to_str().unwrap(), &["rev-parse", "HEAD"]).unwrap();
    let target_tip = git_output(target.to_str().unwrap(), &["rev-parse", "HEAD"]).unwrap();
    connection.execute("INSERT INTO card_environments (id, card_id, project_id, worktree_path, branch, repository_id, target_checkout_path, target_branch, source_revision, target_revision, revision, created_at, updated_at) VALUES ('e', 'local:merge', 'p', ?1, 'feature', ?2, ?3, 'main', ?4, ?5, 2, ?6, ?6)", params![source.to_str().unwrap(), repository, target.to_str().unwrap(), source_tip, target_tip, now]).unwrap();
    connection
}

fn target_merge_connection(source: &Path, target: &Path, status: &str) -> Connection {
    let connection = Connection::open_in_memory().unwrap();
    migrate(&connection).unwrap();
    test_project(&connection, "p", "local", target.to_str().unwrap());
    let now = unix_timestamp();
    connection.execute("INSERT INTO kanban_cards (id,external_provider,external_id,title,status,workflow_revision,project_id,created_at,updated_at) VALUES ('local:target-merge','local:p','1','Target merge',?1,4,'p',?2,?2)", params![status,now]).unwrap();
    let repository = repository_identity(target.to_str().unwrap()).unwrap();
    let source_tip = git_output(source.to_str().unwrap(), &["rev-parse", "HEAD"]).unwrap();
    let target_tip = git_output(target.to_str().unwrap(), &["rev-parse", "HEAD"]).unwrap();
    connection.execute("INSERT INTO card_environments (id,card_id,project_id,worktree_path,branch,repository_id,target_checkout_path,target_branch,source_revision,target_revision,lifecycle_state,revision,created_at,updated_at) VALUES ('target-merge-e','local:target-merge','p',?1,'feature',?2,?3,'main',?4,?5,'ready',2,?6,?6)", params![source.to_str().unwrap(),repository,target.to_str().unwrap(),source_tip,target_tip,now]).unwrap();
    connection
}

fn approval_connection(source: &Path, target: &Path) -> Connection {
    let connection = Connection::open_in_memory().unwrap();
    migrate(&connection).unwrap();
    test_project(&connection, "p", "local", target.to_str().unwrap());
    let now = unix_timestamp();
    connection.execute("INSERT INTO kanban_cards (id, external_provider, external_id, title, status, workflow_revision, project_id, created_at, updated_at) VALUES ('local:approve', 'local:p', '1', 'Approve', 'needs_human', 5, 'p', ?1, ?1)", [now]).unwrap();
    let repository = repository_identity(target.to_str().unwrap()).unwrap();
    let source_tip = git_output(source.to_str().unwrap(), &["rev-parse", "HEAD"]).unwrap();
    let target_tip = git_output(target.to_str().unwrap(), &["rev-parse", "HEAD"]).unwrap();
    connection.execute("INSERT INTO card_environments (id, card_id, project_id, worktree_path, branch, repository_id, target_checkout_path, target_branch, source_revision, target_revision, lifecycle_state, revision, created_at, updated_at) VALUES ('approve-e', 'local:approve', 'p', ?1, 'feature', ?2, ?3, 'main', ?4, ?5, 'ready', 2, ?6, ?6)", params![source.to_str().unwrap(), repository, target.to_str().unwrap(), source_tip, target_tip, now]).unwrap();
    connection
}

#[test]
fn approval_accepts_clean_committed_work_and_records_transition() {
    let (root, target, source) = merge_repository();
    let mut connection = approval_connection(&source, &target);
    let result =
        approve_and_commit_with_failure_record(&mut connection, "local:approve", 5, 2).unwrap();
    assert_eq!(result.card.status, "approved");
    assert_eq!(result.card.workflow_revision, 6);
    assert_eq!(result.card.environment.unwrap().revision, 3);
    let event: (String, String) = connection.query_row(
            "SELECT event_type, outcome FROM card_events WHERE card_id='local:approve' ORDER BY id DESC LIMIT 1",
            [], |row| Ok((row.get(0)?, row.get(1)?)),
        ).unwrap();
    assert_eq!(event, ("approve_and_commit".into(), "success".into()));
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn approval_does_not_change_feature_environment_mode() {
    let (root, target, source) = merge_repository();
    let mut connection = approval_connection(&source, &target);
    connection
        .execute(
            "UPDATE kanban_cards SET feature_environment=1 WHERE id='local:approve'",
            [],
        )
        .unwrap();

    let result = approve_and_commit(&mut connection, "local:approve", 5, 2).unwrap();
    assert!(result.card.feature_environment);

    fs::remove_dir_all(root).unwrap();
}

#[test]
fn pr_creation_mode_is_structurally_validated_and_overwrites_stale_mode() {
    let (root, target, source) = merge_repository();
    let mut connection = approval_connection(&source, &target);
    approve_and_commit(&mut connection, "local:approve", 5, 2).unwrap();

    assert!(begin_pull_request_creation(&connection, "local:approve", false).is_err());
    connection
        .execute(
            "UPDATE projects SET delivery_workflow='github_pull_request' WHERE id='p'",
            [],
        )
        .unwrap();
    assert!(begin_pull_request_creation(&connection, "local:approve", true).is_err());

    begin_pull_request_creation(&connection, "local:approve", false).unwrap();
    let plain: (bool, String) = connection
        .query_row(
            "SELECT feature_environment, delivery_operation_stage FROM kanban_cards WHERE id='local:approve'",
            [],
            |row| Ok((row.get::<_, i64>(0)? != 0, row.get(1)?)),
        )
        .unwrap();
    assert_eq!(plain, (false, "creating_pr".to_string()));

    connection
        .execute(
            "UPDATE projects SET supports_feature_environments=1 WHERE id='p'",
            [],
        )
        .unwrap();
    begin_pull_request_creation(&connection, "local:approve", true).unwrap();
    assert!(connection
        .query_row(
            "SELECT feature_environment FROM kanban_cards WHERE id='local:approve'",
            [],
            |row| row.get::<_, i64>(0),
        )
        .unwrap()
        != 0);
    begin_pull_request_creation(&connection, "local:approve", false).unwrap();
    assert_eq!(
        connection
            .query_row(
                "SELECT feature_environment FROM kanban_cards WHERE id='local:approve'",
                [],
                |row| row.get::<_, i64>(0),
            )
            .unwrap(),
        0
    );

    fs::remove_dir_all(root).unwrap();
}

#[test]
fn approved_card_can_be_committed_again_after_its_source_revision_changes() {
    let (root, target, source) = merge_repository();
    let mut connection = approval_connection(&source, &target);
    let first = approve_and_commit(&mut connection, "local:approve", 5, 2).unwrap();
    assert_eq!(first.card.status, "approved");

    fs::write(source.join("after-ship.txt"), "follow-up\n").unwrap();
    git_ok(&source, &["add", "."]);
    git_ok(&source, &["commit", "-m", "follow-up after ship"]);
    let changed_tip = git_output(source.to_str().unwrap(), &["rev-parse", "HEAD"]).unwrap();
    let merge_error = merge_card(&mut connection, "local:approve", 6, 3).unwrap_err();
    assert!(
        merge_error.to_lowercase().contains("commit updates"),
        "{merge_error}"
    );

    let refreshed = approve_and_commit(&mut connection, "local:approve", 6, 3).unwrap();
    assert_eq!(refreshed.card.status, "approved");
    assert_eq!(refreshed.card.workflow_revision, 6);
    assert_eq!(
        refreshed
            .card
            .environment
            .as_ref()
            .unwrap()
            .source_revision
            .as_deref(),
        Some(changed_tip.as_str())
    );
    assert!(refreshed.message.contains("re-verified"));
    assert_eq!(
        merge_card(&mut connection, "local:approve", 6, 4)
            .unwrap()
            .card
            .status,
        "done"
    );
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn approval_reconciles_the_expected_agent_status_cycle() {
    for (status, revision) in [("agent_working", 6), ("needs_human", 7)] {
        let (root, target, source) = merge_repository();
        let mut connection = approval_connection(&source, &target);
        connection
            .execute(
                "UPDATE kanban_cards SET status=?1, workflow_revision=?2 WHERE id='local:approve'",
                params![status, revision],
            )
            .unwrap();
        let result = approve_and_commit(&mut connection, "local:approve", 5, 2).unwrap();
        assert_eq!(result.card.status, "approved");
        fs::remove_dir_all(root).unwrap();
    }
}

#[test]
fn approval_reports_modified_staged_untracked_and_deleted_files() {
    enum Dirty {
        Modified,
        Staged,
        Untracked,
        Deleted,
    }
    for (dirty, expected_counts) in [
        (Dirty::Modified, "0 new, 1 modified, 0 deleted"),
        (Dirty::Staged, "0 new, 1 modified, 0 deleted"),
        (Dirty::Untracked, "1 new, 0 modified, 0 deleted"),
        (Dirty::Deleted, "0 new, 0 modified, 1 deleted"),
    ] {
        let (root, target, source) = merge_repository();
        let mut connection = approval_connection(&source, &target);
        match dirty {
            Dirty::Modified => fs::write(source.join("feature.txt"), "changed\n").unwrap(),
            Dirty::Staged => {
                fs::write(source.join("feature.txt"), "staged\n").unwrap();
                git_ok(&source, &["add", "feature.txt"]);
            }
            Dirty::Untracked => fs::write(source.join("new.txt"), "new\n").unwrap(),
            Dirty::Deleted => fs::remove_file(source.join("feature.txt")).unwrap(),
        }
        let detail =
            approve_and_commit_with_failure_record(&mut connection, "local:approve", 5, 2)
                .unwrap_err();
        assert!(detail.contains("worktree is not clean"), "{detail}");
        assert!(detail.contains(expected_counts), "{detail}");
        assert!(detail.contains("files remain"), "{detail}");
        // The message names what is left, so nobody has to go hunting in a terminal.
        let (dirty_file, instruction) = match dirty {
            Dirty::Modified | Dirty::Staged => ("feature.txt", "Commit or discard"),
            Dirty::Untracked => ("new.txt", "Commit or discard"),
            Dirty::Deleted => ("feature.txt", "Commit or discard"),
        };
        assert!(detail.contains(dirty_file), "{detail}");
        assert!(detail.contains(instruction), "{detail}");
        assert_eq!(
            get_card(&connection, "local:approve")
                .unwrap()
                .unwrap()
                .status,
            "needs_human"
        );
        let failure: (String, String) = connection.query_row(
                "SELECT outcome, error_detail FROM card_events WHERE card_id='local:approve' ORDER BY id DESC LIMIT 1",
                [], |row| Ok((row.get(0)?, row.get(1)?)),
            ).unwrap();
        assert_eq!(failure.0, "failure");
        assert!(failure.1.contains("files remain"));
        fs::remove_dir_all(root).unwrap();
    }
}

#[test]
fn approval_rejects_wrong_branch_and_stale_revisions() {
    let (root, target, source) = merge_repository();
    let mut connection = approval_connection(&source, &target);
    connection
        .execute(
            "UPDATE card_environments SET branch='unexpected' WHERE card_id='local:approve'",
            [],
        )
        .unwrap();
    assert!(
        approve_and_commit(&mut connection, "local:approve", 5, 2)
            .unwrap_err()
            .contains("expected unexpected")
    );
    connection
        .execute(
            "UPDATE card_environments SET branch='feature' WHERE card_id='local:approve'",
            [],
        )
        .unwrap();
    assert!(
        approve_and_commit(&mut connection, "local:approve", 4, 2)
            .unwrap_err()
            .contains("Card changed")
    );
    assert!(
        approve_and_commit(&mut connection, "local:approve", 5, 1)
            .unwrap_err()
            .contains("environment changed")
    );
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn merge_creates_explicit_commit_and_transitions_only_after_verification() {
    let (root, target, source) = merge_repository();
    let mut connection = local_merge_connection(&source, &target, "local_merge");
    let result = merge_card(&mut connection, "local:merge", 3, 2).unwrap();
    assert_eq!(result.card.status, "done");
    assert_eq!(
        result.card.completion_outcome,
        Some(CompletionOutcome::Merged)
    );
    assert_eq!(
        git_output(
            target.to_str().unwrap(),
            &["rev-list", "--parents", "-n", "1", "HEAD"]
        )
        .unwrap()
        .split_whitespace()
        .count(),
        3
    );
    assert!(result.message.contains("without a usable upstream"));
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn local_merge_ignores_missing_local_only_and_invalid_upstreams() {
    let (root, target, _source) = merge_repository();
    assert_eq!(configured_target_upstream(target.to_str().unwrap(), "main"), None);

    git_ok(&target, &["config", "branch.main.remote", "."]);
    git_ok(&target, &["config", "branch.main.merge", "refs/heads/main"]);
    assert_eq!(configured_target_upstream(target.to_str().unwrap(), "main"), None);

    git_ok(&target, &["config", "branch.main.remote", "missing"]);
    assert_eq!(configured_target_upstream(target.to_str().unwrap(), "main"), None);

    git_ok(&target, &["remote", "add", "origin", root.to_str().unwrap()]);
    git_ok(&target, &["config", "branch.main.remote", "origin"]);
    git_ok(&target, &["config", "branch.main.merge", "refs/tags/main"]);
    assert_eq!(configured_target_upstream(target.to_str().unwrap(), "main"), None);
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn local_merge_pushes_the_exact_configured_upstream() {
    let (root, target, source) = upstream_merge_repository();
    let mut connection = local_merge_connection(&source, &target, "local_merge");

    let result = merge_card(&mut connection, "local:merge", 3, 2).unwrap();
    let target_tip = git_output(target.to_str().unwrap(), &["rev-parse", "HEAD"]).unwrap();
    let remote_tip = git_output(
        root.join("remote.git").to_str().unwrap(),
        &["rev-parse", "refs/heads/main"],
    )
    .unwrap();

    assert_eq!(result.card.status, "done");
    assert_eq!(remote_tip, target_tip);
    assert!(result.message.contains("and pushed to origin refs/heads/main"));
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn local_merge_push_failure_keeps_the_merge_and_retry_only_pushes() {
    let (root, target, source) = upstream_merge_repository();
    let base = git_output(target.to_str().unwrap(), &["rev-parse", "HEAD"]).unwrap();
    fs::write(target.join("remote-only.txt"), "remote advance\n").unwrap();
    git_ok(&target, &["add", "."]);
    git_ok(&target, &["commit", "-m", "remote advance"]);
    git_ok(&target, &["push", "origin", "main"]);
    git_ok(&target, &["reset", "--hard", &base]);
    let mut connection = local_merge_connection(&source, &target, "local_merge");

    let error = merge_card(&mut connection, "local:merge", 3, 2).unwrap_err();
    let merged_tip = git_output(target.to_str().unwrap(), &["rev-parse", "HEAD"]).unwrap();
    assert!(error.starts_with("Git push failed after the local merge"), "{error}");
    assert_eq!(get_card(&connection, "local:merge").unwrap().unwrap().status, "approved");
    assert_eq!(get_card(&connection, "local:merge").unwrap().unwrap().environment.unwrap().revision, 2);
    assert_eq!(git_output(target.to_str().unwrap(), &["rev-list", "--parents", "-n", "1", "HEAD"]).unwrap().split_whitespace().count(), 3);
    let failure: (String, String) = connection.query_row(
        "SELECT error_code,error_detail FROM card_events WHERE card_id='local:merge' ORDER BY id DESC LIMIT 1",
        [],
        |row| Ok((row.get(0)?, row.get(1)?)),
    ).unwrap();
    assert_eq!(failure.0, "git_push_failed");
    assert!(failure.1.contains("card remains Ready to merge"));

    git_ok(&target, &["push", "--force", "origin", &format!("{base}:refs/heads/main")]);
    let result = merge_card(&mut connection, "local:merge", 3, 2).unwrap();
    assert_eq!(result.card.status, "done");
    assert!(result.idempotent);
    assert_eq!(git_output(target.to_str().unwrap(), &["rev-parse", "HEAD"]).unwrap(), merged_tip);
    assert_eq!(git_output(root.join("remote.git").to_str().unwrap(), &["rev-parse", "refs/heads/main"]).unwrap(), merged_tip);
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn scripted_merge_keeps_push_as_a_separate_action() {
    let (root, target, source) = upstream_merge_repository();
    let remote_before = git_output(root.join("remote.git").to_str().unwrap(), &["rev-parse", "refs/heads/main"]).unwrap();
    let mut connection = local_merge_connection(&source, &target, "scripted_delivery");

    let result = merge_card(&mut connection, "local:merge", 3, 2).unwrap();
    let remote_after = git_output(root.join("remote.git").to_str().unwrap(), &["rev-parse", "refs/heads/main"]).unwrap();
    assert_eq!(result.card.status, "approved");
    assert_eq!(result.card.delivery_operation_stage.as_deref(), Some("merged"));
    assert_eq!(remote_after, remote_before);
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn target_merge_migration_preserves_pending_operations() {
    let (root, target, source) = upstream_merge_repository();
    let connection = target_merge_connection(&source, &target, "needs_human");
    connection.execute_batch(
        "DROP VIEW card_target_merge_operations;
         CREATE TABLE card_target_merge_operations (
           id TEXT PRIMARY KEY, card_id TEXT NOT NULL UNIQUE, environment_id TEXT NOT NULL,
           workflow_revision INTEGER NOT NULL, environment_revision INTEGER NOT NULL, initial_status TEXT NOT NULL,
           repository_id TEXT NOT NULL, source_path TEXT NOT NULL, source_branch TEXT NOT NULL, target_branch TEXT NOT NULL,
           upstream_remote TEXT NOT NULL, upstream_merge_ref TEXT NOT NULL, source_revision TEXT NOT NULL,
           target_revision TEXT NOT NULL, phase TEXT NOT NULL, conflict_paths TEXT NOT NULL DEFAULT '[]', created_at INTEGER NOT NULL, updated_at INTEGER NOT NULL
         ); DELETE FROM schema_migrations WHERE version IN (72,74);"
    ).unwrap();
    let repository = repository_identity(target.to_str().unwrap()).unwrap();
    let source_tip = git_output(source.to_str().unwrap(), &["rev-parse", "HEAD"]).unwrap();
    let target_tip = git_output(target.to_str().unwrap(), &["rev-parse", "HEAD"]).unwrap();
    connection.execute("INSERT INTO card_target_merge_operations VALUES ('old','local:target-merge','target-merge-e',4,2,'needs_human',?1,?2,'feature','main','origin','refs/heads/main',?3,?4,'conflicted','[]',1,1)", params![repository,source.to_str().unwrap(),source_tip,target_tip]).unwrap();
    migrate(&connection).unwrap();
    let operation = load_target_merge_operation(&connection, "local:target-merge")
        .unwrap()
        .unwrap();
    assert_eq!(operation.phase, "source_conflicted");
    assert_eq!(operation.target_path, target.to_str().unwrap());
    assert_eq!(
        operation.pushed_target_revision.as_deref(),
        Some(target_tip.as_str())
    );
    fs::remove_dir_all(root).unwrap();
}

fn clone_writer(root: &Path) -> PathBuf {
    let writer = root.join(format!("writer-{}", uuid::Uuid::new_v4()));
    git_ok(
        root,
        &[
            "clone",
            root.join("remote.git").to_str().unwrap(),
            writer.to_str().unwrap(),
        ],
    );
    git_ok(&writer, &["config", "user.email", "writer@example.com"]);
    git_ok(&writer, &["config", "user.name", "Remote Writer"]);
    git_ok(&writer, &["checkout", "main"]);
    writer
}

#[test]
fn target_merge_reconciles_all_ancestry_states_and_uses_configured_upstream() {
    for state in ["equal", "remote-ahead", "local-ahead", "diverged"] {
        let (root, target, source) = upstream_merge_repository();
        git_ok(&target, &["remote", "rename", "origin", "team"]);
        if state == "local-ahead" || state == "diverged" {
            fs::write(target.join("local-target.txt"), state).unwrap();
            git_ok(&target, &["add", "."]);
            git_ok(&target, &["commit", "-m", "local target"]);
        }
        if state == "remote-ahead" || state == "diverged" {
            let writer = clone_writer(&root);
            fs::write(writer.join("remote-target.txt"), state).unwrap();
            git_ok(&writer, &["add", "."]);
            git_ok(&writer, &["commit", "-m", "remote target"]);
            git_ok(&writer, &["push", "origin", "main"]);
        }
        let local_before = git_output(target.to_str().unwrap(), &["rev-parse", "HEAD"]).unwrap();
        let mut connection = target_merge_connection(&source, &target, "approved");
        let prepared = prepare_target_merge(&mut connection, "local:target-merge", 4, 2).unwrap();
        assert_eq!(prepared.state, "source_merged", "{state}");
        let operation = load_target_merge_operation(&connection, "local:target-merge")
            .unwrap()
            .unwrap();
        assert_eq!(operation.upstream_remote, "team");
        assert_eq!(operation.push_attempts, 1);
        let pushed = operation.pushed_target_revision.clone().unwrap();
        assert_eq!(
            git_output(target.to_str().unwrap(), &["rev-parse", "HEAD"]).unwrap(),
            pushed
        );
        assert!(git_output(
            target.to_str().unwrap(),
            &["ls-remote", "team", "refs/heads/main"]
        )
        .unwrap()
        .starts_with(&pushed));
        if state == "local-ahead" {
            assert_eq!(pushed, local_before);
        }
        if state == "diverged" {
            assert_eq!(
                git_output(
                    target.to_str().unwrap(),
                    &["rev-list", "--parents", "-n", "1", "HEAD"]
                )
                .unwrap()
                .split_whitespace()
                .count(),
                3
            );
        }
        let result = finalize_target_merge(
            &mut connection,
            "local:target-merge",
            prepared.operation_id.as_deref().unwrap(),
        )
        .unwrap();
        assert_eq!(result.card.status, "approved");
        assert!(result.message.contains("Synchronized") || result.message.contains("synchronized"));
        fs::remove_dir_all(root).unwrap();
    }
}

#[test]
fn target_merge_rejects_dirty_or_active_primary_checkout_without_mutation() {
    for kind in ["modified", "staged", "untracked", "operation"] {
        let (root, target, source) = upstream_merge_repository();
        let mut connection = target_merge_connection(&source, &target, "needs_human");
        let before = git_output(target.to_str().unwrap(), &["rev-parse", "HEAD"]).unwrap();
        match kind {
            "modified" => fs::write(target.join("base.txt"), "dirty").unwrap(),
            "staged" => {
                fs::write(target.join("base.txt"), "staged").unwrap();
                git_ok(&target, &["add", "base.txt"]);
            }
            "untracked" => fs::write(target.join("untracked.txt"), "dirty").unwrap(),
            "operation" => {
                let marker = git_output(
                    target.to_str().unwrap(),
                    &["rev-parse", "--git-path", "CHERRY_PICK_HEAD"],
                )
                .unwrap();
                let marker = if Path::new(&marker).is_absolute() {
                    PathBuf::from(marker)
                } else {
                    target.join(marker)
                };
                fs::write(marker, &before).unwrap();
            }
            _ => unreachable!(),
        }
        let error = prepare_target_merge(&mut connection, "local:target-merge", 4, 2).unwrap_err();
        assert!(
            error.contains("modified or untracked") || error.contains("in-progress Git operation"),
            "{kind}: {error}"
        );
        assert_eq!(
            git_output(target.to_str().unwrap(), &["rev-parse", "HEAD"]).unwrap(),
            before
        );
        assert!(
            load_target_merge_operation(&connection, "local:target-merge")
                .unwrap()
                .is_none()
        );
        fs::remove_dir_all(root).unwrap();
    }
}

#[test]
fn primary_target_conflict_is_resumed_verified_pushed_then_merged_into_card() {
    let (root, target, source) = upstream_merge_repository();
    let writer = clone_writer(&root);
    fs::write(target.join("base.txt"), "local target\n").unwrap();
    git_ok(&target, &["add", "."]);
    git_ok(&target, &["commit", "-m", "local target"]);
    fs::write(writer.join("base.txt"), "remote target\n").unwrap();
    git_ok(&writer, &["add", "."]);
    git_ok(&writer, &["commit", "-m", "remote target"]);
    git_ok(&writer, &["push", "origin", "main"]);
    let mut connection = target_merge_connection(&source, &target, "needs_human");
    let first = prepare_target_merge(&mut connection, "local:target-merge", 4, 2).unwrap();
    assert_eq!(first.state, "target_conflicted");
    assert_eq!(first.checkout_path.as_deref(), target.to_str());
    fs::write(target.join("base.txt"), "resolved target\n").unwrap();
    git_ok(&target, &["add", "."]);
    git_ok(&target, &["commit", "-m", "Merge upstream target"]);
    let resumed = prepare_target_merge(&mut connection, "local:target-merge", 4, 2).unwrap();
    assert_eq!(resumed.state, "source_merged");
    let operation = load_target_merge_operation(&connection, "local:target-merge")
        .unwrap()
        .unwrap();
    assert!(operation.pushed_target_revision.is_some());
    finalize_target_merge(
        &mut connection,
        "local:target-merge",
        resumed.operation_id.as_deref().unwrap(),
    )
    .unwrap();
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn card_worktree_conflict_after_push_aborts_without_rolling_back_upstream() {
    let (root, target, source) = upstream_merge_repository();
    fs::write(source.join("base.txt"), "card version\n").unwrap();
    git_ok(&source, &["add", "."]);
    git_ok(&source, &["commit", "-m", "card conflict"]);
    fs::write(target.join("base.txt"), "target version\n").unwrap();
    git_ok(&target, &["add", "."]);
    git_ok(&target, &["commit", "-m", "target conflict"]);
    let mut connection = target_merge_connection(&source, &target, "needs_human");
    let starting_source = git_output(source.to_str().unwrap(), &["rev-parse", "HEAD"]).unwrap();

    let prepared = prepare_target_merge(&mut connection, "local:target-merge", 4, 2).unwrap();
    assert_eq!(prepared.state, "source_conflicted");
    assert_eq!(prepared.checkout_path.as_deref(), source.to_str());
    let operation = load_target_merge_operation(&connection, "local:target-merge")
        .unwrap()
        .unwrap();
    let pushed = operation.pushed_target_revision.clone().unwrap();
    assert!(has_git_operation(source.to_str().unwrap()).unwrap());
    assert!(git_output(
        target.to_str().unwrap(),
        &["ls-remote", "origin", "refs/heads/main"]
    )
    .unwrap()
    .starts_with(&pushed));

    abort_target_merge(&mut connection, "local:target-merge", &operation.id).unwrap();
    assert_eq!(
        git_output(source.to_str().unwrap(), &["rev-parse", "HEAD"]).unwrap(),
        starting_source
    );
    assert!(!has_git_operation(source.to_str().unwrap()).unwrap());
    assert_eq!(
        git_output(target.to_str().unwrap(), &["rev-parse", "HEAD"]).unwrap(),
        pushed
    );
    assert!(git_output(
        target.to_str().unwrap(),
        &["ls-remote", "origin", "refs/heads/main"]
    )
    .unwrap()
    .starts_with(&pushed));
    fs::remove_dir_all(root).unwrap();
}

#[cfg(unix)]
#[test]
fn target_merge_stops_after_two_non_fast_forward_push_attempts() {
    use std::os::unix::fs::PermissionsExt;
    let (root, target, source) = upstream_merge_repository();
    fs::write(target.join("local.txt"), "local\n").unwrap();
    git_ok(&target, &["add", "."]);
    git_ok(&target, &["commit", "-m", "local target"]);
    let writer = clone_writer(&root);
    let git_dir = git_output(target.to_str().unwrap(), &["rev-parse", "--git-dir"]).unwrap();
    let hook = if Path::new(&git_dir).is_absolute() {
        PathBuf::from(&git_dir)
    } else {
        target.join(&git_dir)
    }
    .join("hooks/pre-push");
    let counter = root.join("push-races");
    fs::write(&hook, format!("#!/bin/sh\nset -e\nn=0; test ! -f '{counter}' || n=$(cat '{counter}')\nn=$((n+1)); echo $n > '{counter}'\ngit -C '{writer}' pull --ff-only >/dev/null\necho $n >> '{writer}/race.txt'\ngit -C '{writer}' add race.txt\ngit -C '{writer}' commit -m race-$n >/dev/null\ngit -C '{writer}' push origin main >/dev/null\n", counter=counter.display(), writer=writer.display())).unwrap();
    let mut permissions = fs::metadata(&hook).unwrap().permissions();
    permissions.set_mode(0o755);
    fs::set_permissions(&hook, permissions).unwrap();
    let mut connection = target_merge_connection(&source, &target, "needs_human");

    let error = prepare_target_merge(&mut connection, "local:target-merge", 4, 2).unwrap_err();
    assert!(error.contains("both push attempts"), "{error}");
    let operation = load_target_merge_operation(&connection, "local:target-merge")
        .unwrap()
        .unwrap();
    assert_eq!(operation.push_attempts, 2);
    assert_eq!(operation.phase, "target_sync");
    assert!(operation.pushed_target_revision.is_none());
    assert!(!has_git_operation(target.to_str().unwrap()).unwrap());
    assert!(git_output(
        target.to_str().unwrap(),
        &["status", "--porcelain=v1", "--untracked-files=all"]
    )
    .unwrap()
    .is_empty());
    let advertised_before_abort = git_output(
        target.to_str().unwrap(),
        &["ls-remote", "origin", "refs/heads/main"],
    )
    .unwrap();
    abort_target_merge(&mut connection, "local:target-merge", &operation.id).unwrap();
    assert_eq!(
        git_output(target.to_str().unwrap(), &["rev-parse", "HEAD"]).unwrap(),
        operation.initial_target_revision
    );
    assert_eq!(
        git_output(
            target.to_str().unwrap(),
            &["ls-remote", "origin", "refs/heads/main"]
        )
        .unwrap(),
        advertised_before_abort
    );
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn start_preflight_allows_dirty_targets_but_source_validation_remains_strict() {
    let (root, target, _source) = merge_repository();
    let committed_head = git_output(target.to_str().unwrap(), &["rev-parse", "HEAD"]).unwrap();
    fs::write(target.join("base.txt"), "modified only in primary\n").unwrap();
    fs::write(target.join("dirty.txt"), "untracked only in primary\n").unwrap();
    let preflight = validate_target_checkout(target.to_str().unwrap(), None).unwrap();
    assert_eq!(preflight.target_revision, committed_head);
    let dirty_source = root.join("dirty-source");
    git_ok(
        &target,
        &[
            "worktree",
            "add",
            "-b",
            "dirty-feature",
            dirty_source.to_str().unwrap(),
        ],
    );
    assert_eq!(
        fs::read_to_string(dirty_source.join("base.txt")).unwrap(),
        "base\n"
    );
    assert!(!dirty_source.join("dirty.txt").exists());
    assert!(validate_checkout(target.to_str().unwrap(), None)
        .unwrap_err()
        .contains("modified or untracked"));
    git_ok(&target, &["checkout", "--detach"]);
    assert!(validate_target_checkout(target.to_str().unwrap(), None)
        .unwrap_err()
        .contains("detached"));
    fs::remove_dir_all(root).unwrap();
}

fn health_codes(connection: &Connection, card_id: &str) -> Vec<String> {
    environment_health(connection, card_id)
        .unwrap()
        .issues
        .into_iter()
        .map(|issue| issue.code)
        .collect()
}

#[test]
fn environment_health_is_status_aware_when_environment_is_absent() {
    let mut connection = Connection::open_in_memory().unwrap();
    migrate(&connection).unwrap();
    local_card(&mut connection);
    for status in [
        "needs_refinement",
        "refining",
        "needs_refinement_input",
        "ready",
        "done",
    ] {
        connection
            .execute(
                "UPDATE kanban_cards SET status=?1 WHERE id='local:test'",
                [status],
            )
            .unwrap();
        assert!(
            health_codes(&connection, "local:test").is_empty(),
            "{status}"
        );
    }
    for (status, step) in [
        ("agent_working", "work"),
        ("needs_human", "approval"),
        ("approved", "merge"),
    ] {
        connection
            .execute(
                "UPDATE kanban_cards SET status=?1 WHERE id='local:test'",
                [status],
            )
            .unwrap();
        let health = environment_health(&connection, "local:test").unwrap();
        assert_eq!(health.issues[0].code, "environment_missing");
        assert_eq!(health.issues[0].step, step);
    }
}

#[test]
fn environment_health_ignores_finalized_parent_with_active_child() {
    let mut connection = Connection::open_in_memory().unwrap();
    migrate(&connection).unwrap();
    local_card(&mut connection);
    connection
        .execute(
            "UPDATE kanban_cards SET status='ready', hierarchy_finalized=1 WHERE id='local:test'",
            [],
        )
        .unwrap();
    connection
            .execute(
                "INSERT INTO kanban_cards
                 (id, external_provider, external_id, title, status, project_id, parent_id, created_at, updated_at)
                 VALUES ('local:child', 'local:project', '2', 'Child', 'agent_working', 'project', 'local:test', 1, 1)",
                [],
            )
            .unwrap();

    let parent = get_card(&connection, "local:test").unwrap().unwrap();
    assert_eq!(parent.status, "agent_working");
    assert!(health_codes(&connection, "local:test").is_empty());
    connection.execute("UPDATE kanban_cards SET hierarchy_finalized=0 WHERE id='local:test'", []).unwrap();
    connection.execute("INSERT INTO card_environments(id,card_id,project_id,worktree_path,branch,created_at,updated_at) VALUES ('parent-env','local:test','project','/tmp/nonexistent','feature',1,1)", []).unwrap();
    assert!(health_codes(&connection, "local:test").contains(&"parent_state_inconsistent".into()));
    assert!(require_structural_capability(&connection, "local:test", WorkflowAction::StartWork).is_err());
}

#[test]
fn environment_health_accepts_healthy_and_dirty_active_worktrees() {
    let (root, target, source) = merge_repository();
    let connection = approval_connection(&source, &target);
    assert!(health_codes(&connection, "local:approve").is_empty());
    fs::write(
        source.join("feature.txt"),
        "ordinary implementation change\n",
    )
    .unwrap();
    assert!(health_codes(&connection, "local:approve").is_empty());
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn environment_health_reports_metadata_repository_branch_and_git_operation_blockers() {
    let (root, target, source) = merge_repository();
    let connection = approval_connection(&source, &target);
    connection.execute("UPDATE card_environments SET target_checkout_path=NULL, target_branch=NULL WHERE card_id='local:approve'", []).unwrap();
    let codes = health_codes(&connection, "local:approve");
    assert!(codes.contains(&"target_checkout_missing".to_string()));
    assert!(codes.contains(&"target_branch_missing".to_string()));

    connection.execute("UPDATE card_environments SET target_checkout_path=?1, target_branch='wrong-target', branch='wrong', repository_id='wrong-repository' WHERE card_id='local:approve'", [target.to_str().unwrap()]).unwrap();
    let operation_marker = git_output(
        source.to_str().unwrap(),
        &["rev-parse", "--git-path", "MERGE_HEAD"],
    )
    .unwrap();
    fs::write(&operation_marker, "in progress\n").unwrap();
    let codes = health_codes(&connection, "local:approve");
    assert!(codes.contains(&"source_repository_mismatch".to_string()));
    assert!(codes.contains(&"target_repository_mismatch".to_string()));
    assert!(codes.contains(&"source_branch_mismatch".to_string()));
    assert!(codes.contains(&"target_branch_mismatch".to_string()));
    assert!(codes.contains(&"source_git_operation_in_progress".to_string()));
    fs::remove_file(operation_marker).unwrap();
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn environment_health_reports_missing_detached_and_unregistered_source_worktrees() {
    let (root, target, source) = merge_repository();
    let connection = approval_connection(&source, &target);
    git_ok(&source, &["checkout", "--detach"]);
    assert!(health_codes(&connection, "local:approve")
        .contains(&"source_checkout_detached".to_string()));
    git_ok(&source, &["checkout", "feature"]);

    connection.execute("UPDATE card_environments SET worktree_path=?1, branch='main' WHERE card_id='local:approve'", [target.to_str().unwrap()]).unwrap();
    assert!(health_codes(&connection, "local:approve")
        .contains(&"source_worktree_not_registered".to_string()));
    connection.execute("UPDATE card_environments SET worktree_path='/missing/stacks/source' WHERE card_id='local:approve'", []).unwrap();
    assert!(health_codes(&connection, "local:approve")
        .contains(&"source_checkout_unavailable".to_string()));
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn environment_health_checks_merged_cleanup_revisions_and_ancestry() {
    let (root, target, source) = merge_repository();
    let connection = approval_connection(&source, &target);
    git_ok(&target, &["merge", "--no-ff", "feature", "-m", "merge"]);
    let source_tip = git_output(source.to_str().unwrap(), &["rev-parse", "HEAD"]).unwrap();
    let target_tip = git_output(target.to_str().unwrap(), &["rev-parse", "HEAD"]).unwrap();
    connection
            .execute(
                "UPDATE kanban_cards SET status='done', completion_outcome='merged' WHERE id='local:approve'",
                [],
            )
            .unwrap();
    connection.execute("UPDATE card_environments SET source_revision=?1, target_revision=?2 WHERE card_id='local:approve'", params![source_tip, target_tip]).unwrap();
    assert!(health_codes(&connection, "local:approve").is_empty());

    fs::write(source.join("later.txt"), "later\n").unwrap();
    git_ok(&source, &["add", "."]);
    git_ok(&source, &["commit", "-m", "later"]);
    assert!(
        health_codes(&connection, "local:approve").contains(&"source_revision_changed".to_string())
    );

    let new_tip = git_output(source.to_str().unwrap(), &["rev-parse", "HEAD"]).unwrap();
    connection
        .execute(
            "UPDATE card_environments SET source_revision=?1 WHERE card_id='local:approve'",
            [new_tip],
        )
        .unwrap();
    assert!(health_codes(&connection, "local:approve")
        .contains(&"source_revision_not_merged".to_string()));
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn environment_health_distinguishes_a_stale_target_checkout_from_a_lost_merge() {
    // Pull requests are merged on the forge. Until the primary checkout pulls, the
    // merged revision is an ancestor of origin/main but not of HEAD; reporting that as
    // "no longer reachable" sends the operator hunting for a rewritten history.
    let (root, target, source) = upstream_merge_repository();
    let connection = approval_connection(&source, &target);
    connection
        .execute(
            "UPDATE kanban_cards SET status='done', completion_outcome='merged' WHERE id='local:approve'",
            [],
        )
        .unwrap();
    let source_tip = git_output(source.to_str().unwrap(), &["rev-parse", "HEAD"]).unwrap();
    connection
        .execute(
            "UPDATE card_environments SET source_revision=?1 WHERE card_id='local:approve'",
            [&source_tip],
        )
        .unwrap();

    // Merge the feature into the upstream main, exactly as GitHub does, and leave the
    // primary checkout where it was.
    git_ok(&target, &["push", "origin", "feature"]);
    git_ok(&target, &["fetch", "-q", "origin"]);
    git_ok(&target, &["merge", "--no-ff", "origin/feature", "-m", "Merge pull request #1"]);
    git_ok(&target, &["push", "origin", "main"]);
    git_ok(&target, &["reset", "--hard", "-q", "origin/main~1"]);

    let codes = health_codes(&connection, "local:approve");
    assert!(codes.contains(&"target_checkout_behind".to_string()), "{codes:?}");
    assert!(!codes.contains(&"source_revision_not_merged".to_string()), "{codes:?}");

    // A pull is the whole fix.
    git_ok(&target, &["merge", "--ff-only", "-q", "origin/main"]);
    assert!(health_codes(&connection, "local:approve").is_empty());
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn cleanup_phases_are_ordered_and_cover_every_resumable_boundary() {
    let mut visited = vec![CLEANUP_PHASES[0]];
    while let Some(next) = next_cleanup_phase(visited.last().unwrap()) {
        visited.push(next);
    }
    assert_eq!(visited, CLEANUP_PHASES);
    assert_eq!(next_cleanup_phase("record_completion"), None);
}

#[test]
fn cleanup_operation_schema_retains_completed_audit_after_environment_deletion() {
    let connection = Connection::open_in_memory().unwrap();
    migrate(&connection).unwrap();
    test_project(&connection, "p", "local", "/tmp/repo");
    let now = unix_timestamp();
    connection.execute("INSERT INTO kanban_cards (id,external_provider,external_id,title,status,completion_outcome,workflow_revision,project_id,created_at,updated_at) VALUES ('local:cleanup','local:p','64','Cleanup','done','closed',3,'p',?1,?1)", [now]).unwrap();
    connection.execute("INSERT INTO card_environments (id,card_id,project_id,worktree_path,branch,revision,created_at,updated_at) VALUES ('cleanup-env','local:cleanup','p','/tmp/source','feature',2,?1,?1)", [now]).unwrap();
    connection.execute("INSERT INTO card_cleanup_operations (card_id,environment_id,workflow_revision,environment_revision,status,phase,completion_outcome,repository_id,source_path,target_path,source_branch,target_branch,source_revision,delete_local_branch,delete_remote_branch,started_at,updated_at) VALUES ('local:cleanup','cleanup-env',3,2,'pending','remove_metadata','closed','repo','/tmp/source','/tmp/repo','feature','main','abc',0,0,?1,?1)", [now]).unwrap();
    assert_eq!(connection.query_row("SELECT override_authorized FROM card_cleanup_operations WHERE card_id='local:cleanup'", [], |row| row.get::<_, i64>(0)).unwrap(), 0);
    connection.execute("UPDATE card_cleanup_operations SET override_authorized=1 WHERE card_id='local:cleanup'", []).unwrap();
    assert_eq!(load_cleanup_snapshot(&connection, "local:cleanup").unwrap().override_authorized, true);
    let immutable_error = connection.execute("UPDATE card_cleanup_operations SET source_revision='changed' WHERE card_id='local:cleanup'", []).unwrap_err();
    assert!(immutable_error
        .to_string()
        .contains("snapshot is immutable"));
    connection
        .execute("DELETE FROM card_environments WHERE id='cleanup-env'", [])
        .unwrap();
    connection.execute("UPDATE card_cleanup_operations SET status='completed',phase='record_completion',completed_at=?1 WHERE card_id='local:cleanup'", [now]).unwrap();
    assert_eq!(connection.query_row("SELECT COUNT(*) FROM card_cleanup_operations WHERE card_id='local:cleanup' AND status='completed'", [], |row| row.get::<_, i64>(0)).unwrap(), 1);
    assert!(get_card(&connection, "local:cleanup")
        .unwrap()
        .unwrap()
        .cleanup_operation
        .is_some());
}

#[test]
fn cleanup_phase_advancement_is_compare_and_set_and_resumable_at_every_boundary() {
    let mut connection = Connection::open_in_memory().unwrap();
    migrate(&connection).unwrap();
    test_project(&connection, "p", "local", "/tmp/repo");
    let now = unix_timestamp();
    connection.execute("INSERT INTO kanban_cards (id,external_provider,external_id,title,status,completion_outcome,workflow_revision,project_id,created_at,updated_at) VALUES ('local:phases','local:p','64','Phases','done','closed',3,'p',?1,?1)", [now]).unwrap();
    connection.execute("INSERT INTO card_environments (id,card_id,project_id,worktree_path,branch,revision,created_at,updated_at) VALUES ('phase-env','local:phases','p','/tmp/source','feature',2,?1,?1)", [now]).unwrap();
    connection.execute("INSERT INTO card_cleanup_operations (card_id,environment_id,workflow_revision,environment_revision,status,phase,completion_outcome,repository_id,source_path,target_path,source_branch,target_branch,source_revision,delete_local_branch,delete_remote_branch,started_at,updated_at) VALUES ('local:phases','phase-env',3,2,'failed','runtime_sessions','closed','repo','/tmp/source','/tmp/repo','feature','main','abc',0,0,?1,?1)", [now]).unwrap();

    let stale = load_cleanup_snapshot(&connection, "local:phases").unwrap();
    advance_cleanup_phase_in_connection(&mut connection, &stale).unwrap();
    assert!(advance_cleanup_phase_in_connection(&mut connection, &stale)
        .unwrap_err()
        .contains("changed"));
    loop {
        let current = load_cleanup_snapshot(&connection, "local:phases").unwrap();
        if current.status == "completed" {
            break;
        }
        if current.phase == "remove_metadata" {
            remove_cleanup_metadata_in_test(&mut connection, &current);
        }
        advance_cleanup_phase_in_connection(&mut connection, &current).unwrap();
    }
    let completed = load_cleanup_snapshot(&connection, "local:phases").unwrap();
    assert_eq!(completed.status, "completed");
    assert!(completed.registration_validated);
    assert_eq!(connection.query_row("SELECT COUNT(*) FROM card_events WHERE card_id='local:phases' AND event_type='cleanup' AND outcome='success'", [], |row| row.get::<_, i64>(0)).unwrap(), 1);
}

fn remove_cleanup_metadata_in_test(connection: &mut Connection, operation: &CleanupSnapshot) {
    connection.execute("DELETE FROM card_environments WHERE id=?1", [&operation.environment_id]).unwrap();
    connection.execute("UPDATE kanban_cards SET workflow_revision=workflow_revision+1 WHERE id=?1", [&operation.card_id]).unwrap();
    connection.execute("INSERT INTO card_cleanup_phase_outcomes(card_id,phase,outcome,detail,completed_at) VALUES (?1,'remove_metadata','success',NULL,?2)", params![operation.card_id, unix_timestamp()]).unwrap();
}

#[test]
fn cleanup_identity_distinguishes_removed_replaced_and_failed_resources_without_writes() {
    let mut db = Connection::open_in_memory().unwrap();
    migrate(&db).unwrap();
    test_project(&db, "p", "local", "/tmp/repo");
    let now = unix_timestamp();
    db.execute("INSERT INTO kanban_cards (id,external_provider,external_id,title,status,completion_outcome,workflow_revision,project_id,created_at,updated_at) VALUES ('local:phases','local:p','64','Phases','done','closed',3,'p',?1,?1)", [now]).unwrap();
    db.execute("INSERT INTO card_environments (id,card_id,project_id,worktree_path,branch,revision,created_at,updated_at) VALUES ('phase-env','local:phases','p','/tmp/source','feature',2,?1,?1)", [now]).unwrap();
    db.execute("INSERT INTO card_cleanup_operations (card_id,environment_id,workflow_revision,environment_revision,status,phase,completion_outcome,repository_id,source_path,target_path,source_branch,target_branch,source_revision,delete_local_branch,delete_remote_branch,started_at,updated_at) VALUES ('local:phases','phase-env',3,2,'failed','runtime_sessions','closed','repo','/tmp/source','/tmp/repo','feature','main','abc',0,0,?1,?1)", [now]).unwrap();
    let op = load_cleanup_snapshot(&db, "local:phases").unwrap();
    assert!(verify_cleanup_identity(&db, &op).is_ok());
    db.execute("UPDATE card_cleanup_operations SET status='completed' WHERE card_id='local:phases'", []).unwrap();
    let completed_with_resources = load_cleanup_snapshot(&db, "local:phases").unwrap();
    assert!(verify_cleanup_identity(&db, &completed_with_resources).unwrap_err().contains("still has"));
    assert!(health_codes(&db, "local:phases").contains(&"cleanup_environment_retained".into()));
    db.execute("UPDATE card_cleanup_operations SET status='failed' WHERE card_id='local:phases'", []).unwrap();
    db.execute("UPDATE card_environments SET id='replacement' WHERE card_id='local:phases'", []).unwrap();
    assert!(verify_cleanup_identity(&db, &op).unwrap_err().contains("replaced"));
    assert!(health_codes(&db, "local:phases").contains(&"cleanup_environment_replaced".into()));
    db.execute("DELETE FROM card_environments WHERE card_id='local:phases'", []).unwrap();
    assert!(verify_cleanup_identity(&db, &op).unwrap_err().contains("missing"));
    assert!(health_codes(&db, "local:phases").contains(&"cleanup_environment_missing".into()));
    db.execute("UPDATE card_cleanup_operations SET phase='remove_metadata',registration_validated=1 WHERE card_id='local:phases'", []).unwrap();
    let op = load_cleanup_snapshot(&db, "local:phases").unwrap();
    assert!(verify_cleanup_identity(&db, &op).is_err());
    db.execute("INSERT INTO card_cleanup_phase_outcomes(card_id,phase,outcome,completed_at) VALUES ('local:phases','remove_metadata','success',?1)", [now]).unwrap();
    assert!(verify_cleanup_identity(&db, &op).is_ok());
    advance_cleanup_phase_in_connection(&mut db, &op).unwrap();
    let op = load_cleanup_snapshot(&db, "local:phases").unwrap();
    advance_cleanup_phase_in_connection(&mut db, &op).unwrap();
    assert!(health_codes(&db, "local:phases").is_empty());
}

fn cleanup_snapshot(target: &Path, source: &Path, outcome: &str) -> CleanupSnapshot {
    CleanupSnapshot {
        card_id: "local:cleanup".into(),
        environment_id: "env".into(),
        workflow_revision: 1,
        environment_revision: 1,
        status: "pending".into(),
        phase: "validate_repository".into(),
        completion_outcome: outcome.into(),
        repository_id: repository_identity(target.to_str().unwrap()).unwrap(),
        source_path: source.to_str().unwrap().into(),
        target_path: target.to_str().unwrap().into(),
        source_branch: "feature".into(),
        target_branch: "main".into(),
        source_revision: git_output(source.to_str().unwrap(), &["rev-parse", "HEAD"]).unwrap(),
        delete_local_branch: outcome == "merged",
        delete_remote_branch: false,
        merged_pr_head_revision: None,
        pane_ids: Vec::new(),
        override_authorized: false,
        registration_validated: false,
    }
}

#[test]
fn cleanup_reconciles_worktree_and_local_branch_side_effects() {
    let (root, target, source) = merge_repository();
    git_ok(&target, &["merge", "--no-ff", "feature", "-m", "merge"]);
    let mut operation = cleanup_snapshot(&target, &source, "merged");
    validate_cleanup_repository(&operation).unwrap();
    operation.registration_validated = true;

    remove_cleanup_worktree(&operation).unwrap();
    assert!(!source.exists());
    remove_cleanup_worktree(&operation).unwrap();
    delete_cleanup_local_branch(&operation).unwrap();
    assert!(local_ref_tip(target.to_str().unwrap(), "feature")
        .unwrap()
        .is_none());
    delete_cleanup_local_branch(&operation).unwrap();
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn cleanup_remote_deletion_uses_exact_tip_lease_and_reconciles_absence() {
    let (root, target, source) = merge_repository();
    git_ok(&target, &["merge", "--no-ff", "feature", "-m", "merge"]);
    let remote = root.join("remote.git");
    let output = Command::new("git")
        .args(["init", "--bare", remote.to_str().unwrap()])
        .output()
        .unwrap();
    assert!(output.status.success());
    git_ok(
        &target,
        &["remote", "add", "origin", remote.to_str().unwrap()],
    );
    git_ok(&target, &["push", "origin", "feature"]);
    let mut operation = cleanup_snapshot(&target, &source, "merged");
    operation.registration_validated = true;
    operation.delete_remote_branch = true;
    operation.merged_pr_head_revision = Some(operation.source_revision.clone());
    delete_cleanup_remote_branch(&operation).unwrap();
    delete_cleanup_remote_branch(&operation).unwrap();

    git_ok(&target, &["push", "origin", "main:feature"]);
    assert!(delete_cleanup_remote_branch(&operation)
        .unwrap_err()
        .contains("tip changed"));
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn authorized_cleanup_forces_dirty_merged_worktree_removal() {
    let (root, target, source) = merge_repository();
    git_ok(&target, &["merge", "--no-ff", "feature", "-m", "merge"]);
    let mut operation = cleanup_snapshot(&target, &source, "closed");
    operation.override_authorized = true;
    fs::write(source.join("dirty.txt"), "discard me\n").unwrap();
    validate_cleanup_repository(&operation).unwrap();
    remove_cleanup_worktree(&operation).unwrap();
    assert!(!source.exists());
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn cleanup_rejects_absent_unvalidated_and_changed_source_evidence() {
    let (root, target, source) = merge_repository();
    let mut operation = cleanup_snapshot(&target, &source, "closed");
    git_ok(&target, &["merge", "--no-ff", "feature", "-m", "merge"]);
    fs::write(source.join("dirty.txt"), "unsafe\n").unwrap();
    assert!(validate_cleanup_repository(&operation)
        .unwrap_err()
        .contains("became dirty"));
    fs::remove_file(source.join("dirty.txt")).unwrap();
    git_ok(&target, &["worktree", "remove", source.to_str().unwrap()]);
    // Branch-only reconciliation does not require a live worktree registration.
    remove_cleanup_worktree(&operation).unwrap();
    operation.registration_validated = true;
    remove_cleanup_worktree(&operation).unwrap();
    git_ok(&target, &["branch", "-f", "feature", "main"]);
    assert!(remove_cleanup_worktree(&operation)
        .unwrap_err()
        .contains("tip changed"));
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn runtime_ownership_parsing_is_exact_for_delimited_and_prefixed_card_ids() {
    assert_eq!(
        card_pi_owner("kanban-card:local:7:planning").as_deref(),
        Some("local:7")
    );
    assert_eq!(
        card_terminal_owner("kanban-card:local:7:terminal:shell").as_deref(),
        Some("local:7")
    );
    assert_ne!(
        card_pi_owner("kanban-card:local:72:planning").as_deref(),
        Some("local:7")
    );
    assert_ne!(
        card_terminal_owner("kanban-card:local:72:terminal:shell").as_deref(),
        Some("local:7")
    );
    assert!(card_pi_owner("kanban-card:local:7:terminal:shell").is_none());
}

#[test]
fn close_validates_and_commits_pending_cleanup_before_teardown() {
    let mut connection = Connection::open_in_memory().unwrap();
    migrate(&connection).unwrap();
    let card = local_card(&mut connection);
    connection.execute("INSERT INTO card_environments (id,card_id,project_id,worktree_path,created_at,updated_at) VALUES ('env','local:test','project','/tmp/card',1,1)", []).unwrap();
    connection.execute("INSERT INTO card_panes (id,environment_id,role,kind,sort_order) VALUES ('kanban-card:local:test:terminal:custom','env','custom','terminal',0), ('kanban-card:local:test-more:terminal:foreign','env','foreign','terminal',1)", []).unwrap();

    assert!(commit_card_close(&mut connection, &card.id, card.workflow_revision + 1).is_err());
    let unchanged = get_card(&connection, &card.id).unwrap().unwrap();
    assert_eq!(unchanged.status, "needs_refinement");
    assert_eq!(unchanged.workflow_revision, card.workflow_revision);
    assert!(unchanged.runtime_cleanup_status.is_none());
    assert_eq!(unchanged.events.len(), 0);

    let targets = commit_card_close(&mut connection, &card.id, card.workflow_revision).unwrap();
    let committed = get_card(&connection, &card.id).unwrap().unwrap();
    assert_eq!(committed.status, "done");
    assert_eq!(
        committed.completion_outcome,
        Some(CompletionOutcome::Closed)
    );
    assert_eq!(committed.workflow_revision, card.workflow_revision + 1);
    assert_eq!(committed.runtime_cleanup_status.as_deref(), Some("pending"));
    assert_eq!(
        committed
            .events
            .iter()
            .filter(|event| event.event_type == "close" && event.outcome == "success")
            .count(),
        1
    );
    assert!(targets
        .pty
        .contains("kanban-card:local:test:terminal:custom"));
    assert!(!targets
        .pty
        .contains("kanban-card:local:test-more:terminal:foreign"));
    assert!(commit_card_close(&mut connection, &card.id, committed.workflow_revision).is_err());
}

#[test]
fn runtime_cleanup_attempts_every_target_and_recovers_without_workflow_change() {
    use std::cell::RefCell;
    let mut targets = CardRuntimeTargets::default();
    targets.pi.extend([
        "kanban-card:local:test:planning".into(),
        "kanban-card:local:test:work".into(),
    ]);
    targets.pty.extend([
        "kanban-card:local:test:terminal:shell".into(),
        "kanban-card:local:test:terminal:server".into(),
    ]);
    let attempted = RefCell::new(Vec::new());
    let outcomes = execute_runtime_cleanup(
        targets,
        |id| {
            attempted.borrow_mut().push(format!("stop:{id}"));
            if id.ends_with(":planning") {
                Err("stuck".into())
            } else {
                Ok(())
            }
        },
        |id| {
            attempted.borrow_mut().push(format!("delete:{id}"));
            Ok(())
        },
        |id| {
            attempted.borrow_mut().push(format!("pty:{id}"));
            Ok(())
        },
    );
    assert_eq!(
        outcomes.iter().filter(|outcome| !outcome.success).count(),
        2
    );
    assert!(attempted
        .borrow()
        .iter()
        .any(|value| value.ends_with(":work")));
    assert!(attempted
        .borrow()
        .iter()
        .any(|value| value.ends_with(":terminal:server")));
    assert!(!attempted
        .borrow()
        .iter()
        .any(|value| value == "delete:kanban-card:local:test:planning"));

    let mut connection = Connection::open_in_memory().unwrap();
    migrate(&connection).unwrap();
    let card = local_card(&mut connection);
    commit_card_close(&mut connection, &card.id, card.workflow_revision).unwrap();
    let revision = card.workflow_revision + 1;
    persist_runtime_cleanup_result(
        &connection,
        &card.id,
        &[RuntimeResourceOutcome {
            resource_type: "pty".into(),
            id: "shell".into(),
            success: false,
            error: Some("permission denied".into()),
        }],
    )
    .unwrap();
    let failed = get_card(&connection, &card.id).unwrap().unwrap();
    assert_eq!(failed.status, "done");
    assert_eq!(failed.workflow_revision, revision);
    assert_eq!(failed.runtime_cleanup_status.as_deref(), Some("failed"));
    assert!(failed
        .runtime_cleanup_error
        .as_deref()
        .unwrap()
        .contains("permission denied"));
    persist_runtime_cleanup_result(&connection, &card.id, &[]).unwrap();
    let recovered = get_card(&connection, &card.id).unwrap().unwrap();
    assert_eq!(recovered.workflow_revision, revision);
    assert_eq!(
        recovered.runtime_cleanup_status.as_deref(),
        Some("complete")
    );
    assert!(recovered.runtime_cleanup_error.is_none());
}

#[test]
fn provider_operations_capture_transition_identity_and_exclude_synthetic_done() {
    let mut connection = Connection::open_in_memory().unwrap();
    initialize_connection(&mut connection).unwrap();
    test_project(&connection, "owner", "superthread", "/tmp");
    connection.execute("UPDATE projects SET superthread_in_progress_column_id='progress',superthread_in_progress_column_name='In progress',superthread_done_column_id='done',superthread_done_column_name='Stacks is done',superthread_mapping_revision=4 WHERE id='owner'", []).unwrap();
    connection.execute("INSERT INTO kanban_cards(id,external_provider,external_id,title,board_id,list_id,list_title,status,workflow_revision,project_id,created_at,updated_at) VALUES ('superthread:141','superthread','141','Lifecycle','board','incoming','Incoming','agent_working',8,'owner',1,1)", []).unwrap();

    let first = provider_sync::enqueue_transition(&connection, "superthread:141", "start_work", 8).unwrap();
    let duplicate = provider_sync::enqueue_transition(&connection, "superthread:141", "start_work", 8).unwrap();
    assert_eq!(first, duplicate);
    let captured: (String,String,String,String,i64,i64,String) = connection.query_row("SELECT external_id,board_id,source_column_id,destination_column_id,workflow_revision,integration_revision,state FROM provider_sync_operations", [], |row| Ok((row.get(0)?,row.get(1)?,row.get(2)?,row.get(3)?,row.get(4)?,row.get(5)?,row.get(6)?))).unwrap();
    assert_eq!(captured, ("141".into(),"board".into(),"incoming".into(),"progress".into(),8,4,"pending".into()));

    connection.execute("UPDATE kanban_cards SET status='done',completion_outcome='closed',scope_suspended=1,workflow_revision=9 WHERE id='superthread:141'", []).unwrap();
    provider_sync::enqueue_repairs(&connection, "owner").unwrap();
    let done_count: i64 = connection.query_row("SELECT COUNT(*) FROM provider_sync_operations WHERE kind='done'", [], |row| row.get(0)).unwrap();
    assert_eq!(done_count, 0);
}

#[test]
fn mapping_changes_supersede_and_replace_applicable_operations() {
    let mut connection = Connection::open_in_memory().unwrap();
    initialize_connection(&mut connection).unwrap();
    test_project(&connection, "owner", "superthread", "/tmp");
    connection.execute("UPDATE projects SET superthread_in_progress_column_id='old',superthread_in_progress_column_name='Old',superthread_done_column_id='done',superthread_done_column_name='Done',superthread_mapping_revision=1 WHERE id='owner'", []).unwrap();
    connection.execute("INSERT INTO kanban_cards(id,external_provider,external_id,title,board_id,list_id,list_title,status,workflow_revision,project_id,created_at,updated_at) VALUES ('superthread:1','superthread','1','Work','board','incoming','Incoming','agent_working',2,'owner',1,1)", []).unwrap();
    provider_sync::enqueue_transition(&connection,"superthread:1","start_work",2).unwrap();
    connection.execute("UPDATE projects SET superthread_in_progress_column_id='new',superthread_in_progress_column_name='New',superthread_mapping_revision=2 WHERE id='owner'", []).unwrap();
    provider_sync::supersede_for_mapping_change(&connection,"owner").unwrap();
    let states = connection.prepare("SELECT state,destination_column_id,integration_revision FROM provider_sync_operations ORDER BY created_at,id").unwrap().query_map([],|row|Ok((row.get::<_,String>(0)?,row.get::<_,String>(1)?,row.get::<_,i64>(2)?))).unwrap().collect::<Result<Vec<_>,_>>().unwrap();
    assert!(states.contains(&("superseded".into(),"old".into(),1)));
    assert!(states.contains(&("pending".into(),"new".into(),2)));
}

#[test]
fn makes_card_ids_safe_for_directories() {
    assert_eq!(
        safe_card_key("superthread:42/../../oops"),
        "superthread_42_______oops"
    );
}

#[test]

fn board_projection_omits_detail_and_history_fields() {
    let mut connection = Connection::open_in_memory().unwrap();
    initialize_connection(&mut connection).unwrap();
    test_project(&connection, "project", "local", "/tmp/project");
    local_card(&mut connection);
    connection.execute("INSERT INTO card_events(card_id,created_at,actor,event_type,outcome) VALUES ('local:test',10,'user','edited','success')", []).unwrap();
    let snapshot = board_snapshot(&mut connection).unwrap();
    let json = serde_json::to_value(snapshot).unwrap();
    let card = &json["cards"][0];
    assert!(card.get("content").is_none());
    assert!(card.get("events").is_none());
    assert!(card.get("capabilities").is_none());
    assert!(card.get("provider_sync").is_none());
}

#[test]
fn event_pages_use_timestamp_and_id_cursor_without_duplicates() {
    let mut connection = Connection::open_in_memory().unwrap();
    migrate(&connection).unwrap();
    local_card(&mut connection);
    for index in 0..30 {
        connection.execute("INSERT INTO card_events(card_id,created_at,actor,event_type,outcome,summary) VALUES ('local:test',10,'system','test','success',?1)", [index.to_string()]).unwrap();
    }
    let first = load_event_page(&connection, "local:test", None, 25).unwrap();
    assert_eq!(first.events.len(), 25);
    let second = load_event_page(&connection, "local:test", first.next_cursor, 25).unwrap();
    assert_eq!(second.events.len(), 5);
    assert!(second.next_cursor.is_none());
    let ids = first.events.iter().chain(&second.events).map(|event| event.id).collect::<HashSet<_>>();
    assert_eq!(ids.len(), 30);
}

#[test]
fn atomic_board_mutation_tracks_relationships_once_and_commits_revisions() {
    let mut connection = Connection::open_in_memory().unwrap();
    initialize_connection(&mut connection).unwrap();
    test_project(&connection, "project", "local", "/tmp/project");
    for (id, parent) in [("parent", None), ("child", Some("parent"))] {
        connection.execute(
            "INSERT INTO kanban_cards(id,external_provider,external_id,title,status,project_id,parent_id,created_at,updated_at,in_scope) VALUES(?1,'local:project',?1,?1,'needs_refinement','project',?2,1,1,1)",
            params![id, parent],
        ).unwrap();
    }

    let (_, change) = execute_board_mutation(&mut connection, |connection| {
        connection.execute("UPDATE kanban_cards SET title='Changed' WHERE id='child'", []).map_err(db_error)?;
        // Duplicate writes still produce one record revision increment.
        connection.execute("UPDATE kanban_cards SET content='Description' WHERE id='child'", []).map_err(db_error)?;
        Ok(())
    }).unwrap();
    let change = change.unwrap();
    assert_eq!(change.board_revision, 1);
    assert_eq!(change.upserts.iter().map(|card| card.id.as_str()).collect::<Vec<_>>(), vec!["child", "parent"]);
    assert!(change.upserts.iter().all(|card| card.record_revision == 2));
}

#[test]
fn board_mutation_tracking_tolerates_repeated_upserts_for_the_same_card() {
    let mut connection = Connection::open_in_memory().unwrap();
    initialize_connection(&mut connection).unwrap();
    connection.execute("INSERT INTO kanban_cards(id,external_provider,external_id,title,status,created_at,updated_at,in_scope) VALUES('card','local:p','1','Before','needs_refinement',1,1,1)", []).unwrap();

    let (_, change) = execute_board_mutation(&mut connection, |connection| {
        for title in ["First", "Second"] {
            connection.execute(
                "INSERT INTO kanban_cards(id,external_provider,external_id,title,status,created_at,updated_at,in_scope) VALUES('card','local:p','1',?1,'needs_refinement',1,1,1) ON CONFLICT(id) DO UPDATE SET title=excluded.title",
                [title],
            ).map_err(db_error)?;
        }
        Ok(())
    }).unwrap();

    let change = change.unwrap();
    assert_eq!(change.board_revision, 1);
    assert_eq!(change.upserts.len(), 1);
    assert_eq!(change.upserts[0].title, "Second");
    assert_eq!(change.upserts[0].record_revision, 2);
}

#[test]
fn failed_and_noop_board_mutations_leave_domain_and_revisions_unchanged() {
    let mut connection = Connection::open_in_memory().unwrap();
    initialize_connection(&mut connection).unwrap();
    connection.execute("INSERT INTO kanban_cards(id,external_provider,external_id,title,status,created_at,updated_at,in_scope) VALUES('card','local:p','1','Before','needs_refinement',1,1,1)", []).unwrap();

    let error = execute_board_mutation(&mut connection, |connection| {
        connection.execute("UPDATE kanban_cards SET title='After' WHERE id='card'", []).map_err(db_error)?;
        Err::<(), _>("reject".into())
    }).unwrap_err();
    assert_eq!(error, "reject");
    let row: (String, i64) = connection.query_row("SELECT title,record_revision FROM kanban_cards WHERE id='card'", [], |row| Ok((row.get(0)?,row.get(1)?))).unwrap();
    assert_eq!(row, ("Before".into(), 1));
    assert_eq!(board_revision(&connection).unwrap(), 0);

    let (_, change) = execute_board_mutation(&mut connection, |_| Ok(())).unwrap();
    assert!(change.is_none());
    assert_eq!(board_revision(&connection).unwrap(), 0);
}

#[test]
fn board_mutation_reports_deletions_and_project_capability_dependencies() {
    let mut connection = Connection::open_in_memory().unwrap();
    initialize_connection(&mut connection).unwrap();
    test_project(&connection, "project", "local", "/tmp/project");
    for id in ["one", "two"] {
        connection.execute("INSERT INTO kanban_cards(id,external_provider,external_id,title,status,project_id,created_at,updated_at,in_scope) VALUES(?1,'local:project',?1,?1,'needs_refinement','project',1,1,1)", [id]).unwrap();
    }
    let (_, unrelated) = execute_board_mutation(&mut connection, |connection| {
        connection.execute("UPDATE projects SET notes='not card-visible' WHERE id='project'", []).map_err(db_error)?;
        Ok(())
    }).unwrap();
    assert!(unrelated.is_none());
    assert_eq!(board_revision(&connection).unwrap(), 0);

    let (_, change) = execute_board_mutation(&mut connection, |connection| {
        connection.execute("UPDATE projects SET supports_feature_environments=1 WHERE id='project'", []).map_err(db_error)?;
        connection.execute("DELETE FROM kanban_cards WHERE id='two'", []).map_err(db_error)?;
        Ok(())
    }).unwrap();
    let change = change.unwrap();
    assert_eq!(change.removed_ids, vec!["two"]);
    assert_eq!(change.upserts.iter().map(|card| card.id.as_str()).collect::<Vec<_>>(), vec!["one"]);
    assert_eq!(change.upserts[0].record_revision, 2);
    assert_eq!(change.board_revision, 1);
}

#[test]
fn deleting_a_parent_affects_surviving_children() {
    let mut connection = Connection::open_in_memory().unwrap();
    initialize_connection(&mut connection).unwrap();
    for (id, parent) in [("parent", None), ("child", Some("parent"))] {
        connection.execute(
            "INSERT INTO kanban_cards(id,external_provider,external_id,title,status,parent_id,created_at,updated_at,in_scope) VALUES(?1,'local:p',?1,?1,'needs_refinement',?2,1,1,1)",
            params![id, parent],
        ).unwrap();
    }
    let (_, change) = execute_board_mutation(&mut connection, |connection| {
        connection.execute("DELETE FROM kanban_cards WHERE id='parent'", []).map_err(db_error)?;
        Ok(())
    }).unwrap();
    let change = change.unwrap();
    assert_eq!(change.removed_ids, vec!["parent"]);
    assert_eq!(change.upserts.iter().map(|card| card.id.as_str()).collect::<Vec<_>>(), vec!["child"]);
    assert!(change.upserts[0].parent.is_none());
    assert_eq!(change.upserts[0].record_revision, 2);
}

#[test]
fn concurrent_board_mutations_are_monotonic_while_reads_continue() {
    use std::sync::{Arc, Barrier};
    use std::thread;

    let path = std::env::temp_dir().join(format!("stacks-kanban-concurrency-{}.sqlite3", uuid::Uuid::new_v4()));
    let mut setup = Connection::open(&path).unwrap();
    configure_connection(&setup).unwrap();
    setup.pragma_update(None, "journal_mode", "WAL").unwrap();
    initialize_connection(&mut setup).unwrap();
    test_project(&setup, "project", "local", "/tmp/project");
    for id in ["one", "two"] {
        setup.execute("INSERT INTO kanban_cards(id,external_provider,external_id,title,status,project_id,created_at,updated_at,in_scope) VALUES(?1,'local:p',?1,?1,'needs_refinement','project',1,1,1)", [id]).unwrap();
    }
    drop(setup);

    let barrier = Arc::new(Barrier::new(4));
    let mut workers = Vec::new();
    for id in ["one", "two"] {
        let path = path.clone();
        let barrier = barrier.clone();
        workers.push(thread::spawn(move || {
            let mut connection = Connection::open(path).unwrap();
            configure_connection(&connection).unwrap();
            barrier.wait();
            execute_board_mutation(&mut connection, |connection| {
                connection.execute("UPDATE kanban_cards SET title=title || ' changed' WHERE id=?1", [id]).map_err(db_error)?;
                Ok(())
            }).unwrap().1.unwrap().board_revision
        }));
    }
    let ordinary_path = path.clone();
    let ordinary_barrier = barrier.clone();
    let ordinary = thread::spawn(move || {
        let connection = Connection::open(ordinary_path).unwrap();
        configure_connection(&connection).unwrap();
        ordinary_barrier.wait();
        connection.execute("UPDATE projects SET notes='saved concurrently' WHERE id='project'", []).unwrap();
    });
    let reader_path = path.clone();
    let reader_barrier = barrier.clone();
    let reader = thread::spawn(move || {
        let connection = Connection::open(reader_path).unwrap();
        configure_connection(&connection).unwrap();
        reader_barrier.wait();
        connection.query_row("SELECT COUNT(*) FROM kanban_cards", [], |row| row.get::<_, i64>(0)).unwrap()
    });
    let mut revisions = workers.into_iter().map(|worker| worker.join().unwrap()).collect::<Vec<_>>();
    revisions.sort();
    assert_eq!(revisions, vec![1, 2]);
    ordinary.join().unwrap();
    assert_eq!(reader.join().unwrap(), 2);
    let connection = Connection::open(&path).unwrap();
    assert_eq!(board_revision(&connection).unwrap(), 2);
    assert_eq!(connection.query_row("SELECT notes FROM projects WHERE id='project'", [], |row| row.get::<_, String>(0)).unwrap(), "saved concurrently");
    let revisions = connection.prepare("SELECT record_revision FROM kanban_cards ORDER BY id").unwrap()
        .query_map([], |row| row.get::<_, i64>(0)).unwrap().collect::<Result<Vec<_>, _>>().unwrap();
    assert_eq!(revisions, vec![2, 2]);
    drop(connection);
    let _ = std::fs::remove_file(&path);
    let _ = std::fs::remove_file(path.with_extension("sqlite3-wal"));
    let _ = std::fs::remove_file(path.with_extension("sqlite3-shm"));

}
