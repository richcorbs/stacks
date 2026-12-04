//! Fixtures for tests that use the real production paths.
//!
//! The kanban module talks to a SQLite file through global connections and holds one board
//! lock, and that is exactly where its bugs live — but the tests were mostly hand-written
//! `INSERT` statements against a separate in-memory connection. A fixture that redirects
//! the app data directory to a temporary one lets a test drive `with_board_mutation`,
//! `with_read_connection`, the journal and `retire` as the app does, without touching the
//! developer's live database.

use std::path::{Path, PathBuf};

/// A temporary app data directory, installed for the lifetime of the guard.
pub(in crate::kanban) struct Board {
    root: tempfile::TempDir,
}

impl Board {
    /// A migrated database, reachable through the app's own connection helpers.
    pub(in crate::kanban) fn new() -> Self {
        let root = tempfile::tempdir().expect("a temporary data directory");
        let board = Self { root };
        crate::fs_paths::with_test_app_data_root(board.root.path(), || {
            std::fs::create_dir_all(board.data_root()).expect("the data directory");
            super::repository::initialize_database_in(&board.data_root())
                .expect("the board database initializes");
        });
        board
    }

    pub(in crate::kanban) fn data_root(&self) -> PathBuf {
        self.root
            .path()
            .join(crate::fs_paths::app_data_dir_name(
                crate::fs_paths::current_app_profile(),
            ))
    }

    /// Run `work` with the app's data directory pointed at this board.
    pub(in crate::kanban) fn with<T>(&self, work: impl FnOnce() -> T) -> T {
        crate::fs_paths::with_test_app_data_root(self.root.path(), work)
    }

    /// A local card in the given status, created through the module's own insert path so a
    /// schema change cannot leave the fixture behind.
    pub(in crate::kanban) fn local_card(&self, id: &str, status: &str) -> String {
        self.with(|| {
            super::repository::with_board_mutation(|connection| {
                connection
                    .execute(
                        "INSERT INTO kanban_cards (id,external_provider,external_id,title,status,workflow_revision,project_id,in_scope,created_at,updated_at)
                         VALUES (?1,'local:p',?1,?1,?2,0,NULL,1,1,1)",
                        rusqlite::params![id, status],
                    )
                    .map_err(|error| error.to_string())?;
                Ok(id.to_string())
            })
            .expect("the fixture card is inserted")
        })
    }

    /// A project row, so cards have an owner when a path is needed. Unused by the current
    /// fixtures; kept because every card-ending test needs one eventually.
    #[allow(dead_code)]
    pub(in crate::kanban) fn project(&self, id: &str, path: &Path, delivery_workflow: &str) {
        self.with(|| {
            super::repository::with_board_mutation(|connection| {
                connection
                    .execute(
                        "INSERT INTO projects (id,name,path,target_branch,delivery_workflow,kanban_source,created_at,updated_at)
                         VALUES (?1,?1,?2,'main',?3,'local',1,1)",
                        rusqlite::params![id, path.to_string_lossy().to_string(), delivery_workflow],
                    )
                    .map_err(|error| error.to_string())?;
                Ok(())
            })
            .expect("the fixture project is inserted")
        })
    }

    pub(in crate::kanban) fn count(&self, sql: &str, params: impl rusqlite::Params) -> i64 {
        self.with(|| {
            super::repository::with_read_connection(|connection| {
                connection
                    .query_row(sql, params, |row| row.get::<_, i64>(0))
                    .map_err(|error| error.to_string())
            })
            .expect("the fixture query runs")
        })
    }

    pub(in crate::kanban) fn text(&self, sql: &str, params: impl rusqlite::Params) -> Option<String> {
        self.with(|| {
            super::repository::with_read_connection(|connection| {
                use rusqlite::OptionalExtension;
                connection
                    .query_row(sql, params, |row| row.get::<_, String>(0))
                    .optional()
                    .map_err(|error| error.to_string())
            })
            .expect("the fixture query runs")
        })
    }
}

/// The production path for ending a card: board mutation, gate, journal, events, outcome.
/// Nothing used to cover this layer end to end — every test stopped at a helper.
#[cfg(test)]
mod ending_tests {
    use super::*;
    use crate::kanban::retirement::{retire, RetirementContext, RetirementOutcome, RetirementRequest};

    #[test]
    fn closing_a_card_goes_through_the_journal_and_reports_an_outcome() {
        let board = Board::new();
        board.local_card("local:close-me", "needs_human");

        // Closing stops the card's processes, so it needs the registries a real request has.
        let pty = std::sync::Mutex::new(crate::pty_cwd::PtyRegistry::default());
        let pi = std::sync::Mutex::new(crate::pi_rpc::PiRpcRegistry::default());
        let outcome = board.with(|| {
            retire(
                RetirementRequest::Preserve {
                    card_id: "local:close-me".to_string(),
                    expected_revision: Some(0),
                },
                RetirementContext {
                    pty: Some(&pty),
                    pi: Some(&pi),
                    setup: None,
                },
            )
        });

        match outcome {
            Ok(RetirementOutcome::Preserved(card)) => {
                assert_eq!(card.card.status, "done", "closing finishes the card");
                assert_eq!(card.card.completion_outcome, Some(crate::kanban::CompletionOutcome::Closed));
            }
            other => panic!("expected the card to be preserved, got {other:?}"),
        }
        assert_eq!(
            board.text(
                "SELECT status || ':' || COALESCE(completion_outcome,'') FROM kanban_cards WHERE id='local:close-me'",
                []
            )
            .as_deref(),
            Some("done:closed")
        );
        assert!(
            board.count(
                "SELECT COUNT(*) FROM operations WHERE card_id='local:close-me' AND kind='retire_preserve_resources'",
                []
            ) >= 1,
            "the journal owns the closing"
        );
        assert!(
            board.count(
                "SELECT COUNT(*) FROM card_events WHERE card_id='local:close-me'",
                []
            ) >= 1,
            "the card history records it"
        );
    }

    #[test]
    fn a_retirement_that_the_gate_refuses_leaves_the_card_alone() {
        let board = Board::new();
        board.local_card("local:refused", "agent_working");

        let attempt = board.with(|| {
            retire(
                RetirementRequest::DeleteRecord {
                    card_id: "local:refused".to_string(),
                },
                RetirementContext::none(),
            )
        });

        let error = attempt.unwrap_err();
        assert!(error.contains("not available"), "{error}");
        // The journal is where the class lives: a UI or agent can branch on the code
        // without parsing English.
        let recorded = board.text(
            "SELECT COALESCE(error_code,'') FROM operations WHERE card_id='local:refused'",
            [],
        );
        assert!(
            recorded.as_deref().is_some_and(|code| code.starts_with("retirement_blocked")),
            "the refusal is classified in the journal: {recorded:?}"
        );
        assert_eq!(
            board.count("SELECT COUNT(*) FROM kanban_cards WHERE id='local:refused'", []),
            1,
            "the refusal did not remove the card"
        );

    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_board_database_is_temporary_and_migrated() {
        let board = Board::new();
        let version = board.count("SELECT MAX(version) FROM schema_migrations", []);
        assert!(version >= 1, "the fixture board is migrated");
        let live = crate::fs_paths::app_data_dir().unwrap();
        assert!(
            !board.data_root().eq(&live),
            "the fixture never points at the developer's data directory"
        );
        board.local_card("local:fixture", "needs_human");
        assert_eq!(
            board.text("SELECT status FROM kanban_cards WHERE id='local:fixture'", []),
            Some("needs_human".to_string())
        );
    }
}
