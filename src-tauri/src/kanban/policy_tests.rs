//! Guards that read the source instead of the behaviour.
//!
//! Some invariants are about *where* code runs rather than what it computes: a slow call
//! inside the board's global write lock stalls every other card, and nothing about the
//! code makes that visible. These tests fail when such a call is added without either
//! moving it out or saying why it must stay.

use std::path::{Path, PathBuf};

/// Calls that can block for a long time: subprocesses, network, and filesystem trees.
const SLOW_CALLS: [&str; 7] = [
    "git_output",
    "git_status_success",
    "Runner::",
    "Command::new",
    "fs::remove_dir_all",
    "run_gh",
    "std::thread::sleep",
];

/// The annotation that says "this one is deliberate, here is why".
const ALLOWED: &str = "// stacks-lock:";

fn kanban_sources() -> Vec<PathBuf> {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("src/kanban");
    let mut files: Vec<PathBuf> = std::fs::read_dir(&root)
        .expect("the kanban sources")
        .filter_map(|entry| entry.ok().map(|entry| entry.path()))
        .filter(|path| {
            let name = path.file_name().and_then(|value| value.to_str()).unwrap_or_default();
            path.extension().and_then(|value| value.to_str()) == Some("rs")
                && !name.contains("test")
        })
        .collect();
    files.sort();
    files
}

/// The text between the opening and closing parenthesis of the call starting at `start`.
fn balanced_body(text: &str, open: usize) -> String {
    let bytes = text.as_bytes();
    let mut depth = 0usize;
    let mut index = open;
    while index < bytes.len() {
        match bytes[index] {
            b'(' => depth += 1,
            b')' => {
                depth -= 1;
                if depth == 0 {
                    return text[open + 1..index].to_string();
                }
            }
            _ => {}
        }
        index += 1;
    }
    text[open + 1..].to_string()
}

fn line_of(text: &str, offset: usize) -> usize {
    text[..offset].matches('\n').count() + 1
}

#[test]
fn no_slow_call_holds_the_board_lock_without_a_reason() {
    let mut offenders = Vec::new();
    for path in kanban_sources() {
        let text = std::fs::read_to_string(&path).expect("a readable source file");
        let mut search_from = 0;
        while let Some(found) = text[search_from..].find("with_board_mutation(") {
            let start = search_from + found;
            let open = start + "with_board_mutation".len();
            let body = balanced_body(&text, open);
            let slow: Vec<&str> = SLOW_CALLS
                .iter()
                .copied()
                .filter(|call| body.contains(call))
                .collect();
            if !slow.is_empty() {
                let line = line_of(&text, start);
                // The annotation sits immediately above the call, on its own line.
                let lines: Vec<&str> = text.lines().collect();
                // The reason sits directly above the call and may wrap over a few lines.
                let annotated = (1..=4).any(|back| {
                    line.checked_sub(back)
                        .and_then(|index| lines.get(index))
                        .is_some_and(|previous| previous.contains(ALLOWED))
                });
                if !annotated {
                    offenders.push(format!(
                        "{}:{line} holds the board lock across {slow:?}",
                        path.file_name().and_then(|value| value.to_str()).unwrap_or_default()
                    ));
                }
            }
            search_from = open;
        }
    }
    assert!(
        offenders.is_empty(),
        "slow work inside the board write lock stalls every card:\n{}\n\
         Move it out of the closure, or annotate the call with `{ALLOWED} <reason>`.",
        offenders.join("\n")
    );
}

#[test]
fn the_slow_call_list_still_matches_the_codebase() {
    // If a helper is renamed, the guard above silently stops seeing it. Keep the list honest.
    let all: String = kanban_sources()
        .iter()
        .map(|path| std::fs::read_to_string(path).unwrap_or_default())
        .collect();
    for call in SLOW_CALLS {
        assert!(
            all.contains(call),
            "{call} no longer appears in the kanban sources; update SLOW_CALLS"
        );
    }
}

/// The boundary is only typed while every command returns `AppError`. One new
/// `Result<T, String>` command would put the class back to "not available" for that
/// surface, and nothing else would notice.
#[test]
fn every_command_returns_app_error() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let mut offenders = Vec::new();
    let mut commands = 0;
    for path in walk(&root) {
        let text = std::fs::read_to_string(&path).unwrap_or_default();
        if !text.contains("#[tauri::command]") {
            continue;
        }
        let mut search = 0;
        while let Some(found) = text[search..].find("#[tauri::command]") {
            let start = search + found;
            let Some(brace) = text[start..].find('{').map(|offset| start + offset) else { break };
            let signature = &text[start..brace];
            if signature.contains("Result<") {
                commands += 1;
                if signature.contains(", String>") {
                    offenders.push(format!(
                        "{}:{}",
                        path.file_name().and_then(|value| value.to_str()).unwrap_or_default(),
                        text[..start].matches('\n').count() + 1
                    ));
                }
            }
            search = brace;
        }
    }
    assert!(commands > 100, "the scan found only {commands} commands");
    assert!(
        offenders.is_empty(),
        "these commands still return a bare String; use crate::app_error::AppError:\n{}",
        offenders.join("\n")
    );
}

fn walk(directory: &Path) -> Vec<PathBuf> {
    let mut files = Vec::new();
    let Ok(entries) = std::fs::read_dir(directory) else { return files };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            files.extend(walk(&path));
        } else if path.extension().and_then(|value| value.to_str()) == Some("rs") {
            files.push(path);
        }
    }
    files
}
