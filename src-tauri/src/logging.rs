//! The one place Stacks writes diagnostics.
//!
//! Every failure that used to disappear into `let _ =` has to land somewhere a human
//! can read after the fact. The app owns PTYs, git worktrees and network calls; when one
//! of them misbehaves the evidence is a log line, not a toast that already faded.
//!
//! - `~/Library/Logs/Stacks/stacks.log` (release) / `stacks-dev.log` (debug)
//! - rotated at [`MAX_LOG_BYTES`]: `.1` holds the previous file, older files are dropped
//! - level from `STACKS_LOG` (e.g. `STACKS_LOG=debug`), default `info`

use std::fs::{self, File, OpenOptions};
use std::io::{self, Write};
use std::path::PathBuf;
use std::sync::{Mutex, OnceLock};

/// Rotate before the file grows past this. Two files are kept, so the cap is 2x.
pub(crate) const MAX_LOG_BYTES: u64 = 4 * 1024 * 1024;

fn log_directory() -> Option<PathBuf> {
    if cfg!(target_os = "macos") {
        dirs::home_dir().map(|home| home.join("Library").join("Logs").join("Stacks"))
    } else {
        dirs::state_dir().or_else(dirs::data_local_dir).map(|path| path.join("stacks").join("logs"))
    }
}

/// Where this build logs. `None` when the platform has no writable location, in which
/// case only stderr (debug builds) is used.
pub(crate) fn log_path() -> Option<PathBuf> {
    let name = if cfg!(debug_assertions) { "stacks-dev.log" } else { "stacks.log" };
    log_directory().map(|directory| directory.join(name))
}

/// Rename `path` to `path.1` once it is larger than `max`. Returns whether it rotated.
/// Split out from [`init`] so the policy is testable without touching the real log.
pub(crate) fn rotate_if_needed(path: &std::path::Path, max: u64) -> io::Result<bool> {
    let Ok(metadata) = fs::metadata(path) else { return Ok(false) };
    if metadata.len() <= max {
        return Ok(false);
    }
    let rotated = path.with_extension(format!(
        "{}.1",
        path.extension().and_then(|value| value.to_str()).unwrap_or("log")
    ));
    crate::degrade::incidental("remove a temporary file", fs::remove_file(&rotated));
    fs::rename(path, rotated)?;
    Ok(true)
}

struct Sink {
    file: Mutex<File>,
}

impl Write for &Sink {
    fn write(&mut self, buffer: &[u8]) -> io::Result<usize> {
        let Ok(mut file) = self.file.lock() else {
            return Ok(buffer.len());
        };
        file.write(buffer)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.file.lock().map(|mut file| file.flush()).unwrap_or(Ok(()))
    }
}

/// Hands the subscriber a `&'static Sink`, which is what an `OnceLock`-style global
/// writer needs: `MakeWriter` must be implemented by the value passed in, not by a
/// reference to it.
struct SinkHandle(&'static Sink);

impl<'a> tracing_subscriber::fmt::MakeWriter<'a> for SinkHandle {
    type Writer = &'a Sink;

    fn make_writer(&'a self) -> Self::Writer {
        self.0
    }
}

fn level_filter() -> tracing_subscriber::filter::LevelFilter {
    use tracing_subscriber::filter::LevelFilter;
    match std::env::var("STACKS_LOG").ok().as_deref() {
        Some("trace") => LevelFilter::TRACE,
        Some("debug") => LevelFilter::DEBUG,
        Some("warn") => LevelFilter::WARN,
        Some("error") => LevelFilter::ERROR,
        Some("off") | Some("none") => LevelFilter::OFF,
        _ => LevelFilter::INFO,
    }
}

static INITIALIZED: OnceLock<()> = OnceLock::new();

/// Install the subscriber once. Safe to call from every entry point.
pub(crate) fn init() {
    if INITIALIZED.set(()).is_err() {
        return;
    }
    let filter = level_filter();
    let Some(path) = log_path() else {
        let builder = tracing_subscriber::fmt()
            .with_max_level(filter)
            .with_timer(tracing_subscriber::fmt::time::SystemTime)
            .with_writer(io::stderr);
        let _ = builder.try_init();
        return;
    };
    if let Some(directory) = path.parent() {
        let _ = fs::create_dir_all(directory);
    }
    if let Err(error) = rotate_if_needed(&path, MAX_LOG_BYTES) {
        eprintln!("Stacks could not rotate {}: {error}", path.display());
    }
    let file = OpenOptions::new().create(true).append(true).open(&path);
    let Ok(file) = file else {
        eprintln!("Stacks could not open {}; logging to stderr", path.display());
        let _ = tracing_subscriber::fmt()
            .with_max_level(filter)
            .with_timer(tracing_subscriber::fmt::time::SystemTime)
            .with_writer(io::stderr)
            .try_init();
        return;
    };
    let sink: &'static Sink = Box::leak(Box::new(Sink { file: Mutex::new(file) }));
    let result = tracing_subscriber::fmt()
        .with_max_level(filter)
        .with_timer(tracing_subscriber::fmt::time::SystemTime)
        .with_ansi(false)
        .with_writer(SinkHandle(sink))
        .try_init();
    if result.is_ok() {
        tracing::info!(path = %path.display(), level = %filter, "Stacks logging started");
    }
}

/// The last `lines` lines of the current log, newest last. Used by diagnostics surfaces
/// so an operator can paste what happened instead of describing it.
pub(crate) fn tail(lines: usize) -> Vec<String> {
    let Some(path) = log_path() else { return Vec::new() };
    let Ok(text) = fs::read_to_string(path) else { return Vec::new() };
    let collected: Vec<&str> = text.lines().collect();
    collected[collected.len().saturating_sub(lines)..]
        .iter()
        .map(|line| line.to_string())
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rotation_renames_only_when_the_file_is_too_large() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("stacks.log");
        fs::write(&path, "small\n").unwrap();
        assert!(!rotate_if_needed(&path, 1024).unwrap(), "a small log stays put");

        fs::write(&path, "x".repeat(2048)).unwrap();
        assert!(rotate_if_needed(&path, 1024).unwrap(), "a large log rotates");
        assert!(!path.exists(), "the active log is empty after rotation");
        assert_eq!(
            fs::metadata(path.with_extension("log.1")).unwrap().len(),
            2048
        );

        // A second rotation replaces the older copy rather than failing.
        fs::write(&path, "y".repeat(2048)).unwrap();
        assert!(rotate_if_needed(&path, 1024).unwrap());
        assert_eq!(
            fs::read_to_string(path.with_extension("log.1")).unwrap().len(),
            2048
        );
    }

    #[test]
    fn level_filter_reads_the_environment() {
        std::env::set_var("STACKS_LOG", "debug");
        assert_eq!(level_filter(), tracing_subscriber::filter::LevelFilter::DEBUG);
        std::env::set_var("STACKS_LOG", "off");
        assert_eq!(level_filter(), tracing_subscriber::filter::LevelFilter::OFF);
        std::env::remove_var("STACKS_LOG");
        assert_eq!(level_filter(), tracing_subscriber::filter::LevelFilter::INFO);
    }
}
