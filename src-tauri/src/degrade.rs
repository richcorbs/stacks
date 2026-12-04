//! Failures that are allowed to not stop what is happening, but are never allowed to be
//! invisible.
//!
//! `let _ =` is the codebase's most expensive habit: the target pull fast-forwarded
//! successfully, the card_event that records it failed to write, and nothing anywhere
//! said so. Best-effort work still has evidence — a log line naming what was lost.

/// Run a best-effort step. On failure the error is logged with what was being attempted,
/// and `None` is returned so the caller can keep going.
pub(crate) fn best_effort<T, E: std::fmt::Display>(what: &str, result: Result<T, E>) -> Option<T> {
    match result {
        Ok(value) => Some(value),
        Err(error) => {
            tracing::warn!(attempt = what, %error, "Best-effort step failed");
            None
        }
    }
}

/// For the rare step that is merely noise when it fails (deleting a temp file, killing a
/// child that already exited): still traced at debug level, never silently dropped.
pub(crate) fn incidental<T, E: std::fmt::Display>(what: &str, result: Result<T, E>) -> Option<T> {
    match result {
        Ok(value) => Some(value),
        Err(error) => {
            tracing::debug!(attempt = what, %error, "Incidental step failed");
            None
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn best_effort_returns_the_value_or_none() {
        assert_eq!(best_effort("read", Ok::<_, String>(7)), Some(7));
        assert_eq!(best_effort::<i32, _>("read", Err("nope")), None);
    }

    #[test]
    fn incidental_is_the_quiet_one() {
        assert_eq!(incidental("unlink", Ok::<_, String>(())), Some(()));
        assert_eq!(incidental::<(), _>("unlink", Err("missing")), None);
    }
}
