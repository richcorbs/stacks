//! One place that decides what kind of failure a command returned.
//!
//! The IPC contract stays `Result<T, String>` — the frontend renders the message and the
//! message is good. What was missing is the *class*: "reload and retry" (the card moved),
//! "you must clear a blocker", "retry later" (a timeout), and "this is a bug" arrived as
//! identical strings. Commands log the class, and the journal records it, so a failure can
//! be investigated and counted without parsing English.

use std::fmt;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum FailureKind {
    /// The caller's view is stale: re-read the card and retry.
    Conflict,
    /// A guard refused the action; a human clears the named blocker.
    Blocked,
    /// Time or environment; retrying later can succeed.
    Transient,
    /// The input is not acceptable.
    Invalid,
    /// Something the code did not anticipate.
    Internal,
}

impl FailureKind {
    pub(crate) const fn as_str(self) -> &'static str {
        match self {
            Self::Conflict => "conflict",
            Self::Blocked => "blocked",
            Self::Transient => "transient",
            Self::Invalid => "invalid",
            Self::Internal => "internal",
        }
    }

    /// Whether an immediate retry with the same input can succeed.
    pub(crate) const fn retryable(self) -> bool {
        matches!(self, Self::Transient)
    }

    /// Whether the caller must re-read state before trying again.
    pub(crate) const fn requires_reload(self) -> bool {
        matches!(self, Self::Conflict)
    }
}

impl fmt::Display for FailureKind {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(self.as_str())
    }
}

/// Classify a command failure from what the code that produced it knows. Retirement
/// prefixes its errors with the class, so those are exact; the rest are recognised from
/// message shapes this crate itself writes.
pub(crate) fn classify(message: &str) -> FailureKind {
    let head = message.lines().next().unwrap_or_default();
    if let Some(specific) = head.strip_prefix("retirement_blocked") {
        let _ = specific;
        return FailureKind::Blocked;
    }
    if message.starts_with("retirement_conflict") {
        return FailureKind::Conflict;
    }
    if message.starts_with("retirement_transient") {
        return FailureKind::Transient;
    }
    const CONFLICT: [&str; 6] = [
        "reload before",
        "changed while",
        "stale workflow",
        "stale environment",
        "has changed;",
        "conflict:",
    ];
    if CONFLICT.iter().any(|marker| message.contains(marker)) {
        return FailureKind::Conflict;
    }
    const TRANSIENT: [&str; 4] = [
        "did not finish within",
        "could not be started",
        "TLS handshake timeout",
        "connection reset",
    ];
    if TRANSIENT.iter().any(|marker| message.contains(marker)) {
        return FailureKind::Transient;
    }
    if message.contains("is not available while card is")
        || message.contains("has no workflow")
        || message.contains("cannot perform")
    {
        return FailureKind::Blocked;
    }
    const INVALID: [&str; 4] = [
        "is required",
        "cannot be empty",
        "must be",
        "is not valid",
    ];
    if INVALID.iter().any(|marker| message.contains(marker)) {
        return FailureKind::Invalid;
    }
    FailureKind::Internal
}

/// Log a failure with its class and the two questions callers ask of it.
pub(crate) fn log_failure(message: &str, kind: FailureKind) {
    let (retryable, reload) = (kind.retryable(), kind.requires_reload());
    if kind == FailureKind::Internal {
        tracing::error!(kind = %kind, retryable, reload, detail = %message, "Command failed");
    } else {
        tracing::info!(kind = %kind, retryable, reload, detail = %message, "Command failed");
    }
}

/// Pass a command failure through unchanged, but record its class first. The message the
/// frontend shows is untouched.
pub(crate) fn note_command_failure(command: &str, message: String) -> String {
    let kind = classify(&message);
    let _ = command;
    log_failure(&message, kind);
    message
}

/// Wrap a command body so every failure is classified exactly once, whatever layer it
/// came from.
pub(crate) fn classify_command<T>(
    command: &'static str,
    result: Result<T, String>,
) -> Result<T, String> {
    result.map_err(|message| note_command_failure(command, message))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn retirement_classes_are_read_from_the_prefix() {
        assert_eq!(
            classify("retirement_blocked:unregistered_source_worktree\nRegister the worktree"),
            FailureKind::Blocked
        );
        assert_eq!(
            classify("retirement_conflict\nCard changed; reload"),
            FailureKind::Conflict
        );
        assert_eq!(
            classify("retirement_transient\ngit did not finish within 120s"),
            FailureKind::Transient
        );
    }

    #[test]
    fn message_shapes_map_to_retry_advice() {
        assert!(classify("Card changed; reload before approving").requires_reload());
        assert!(classify("git fetch did not finish within 120s").retryable());
        assert_eq!(
            classify("Cleanup is not available while card is agent_working"),
            FailureKind::Blocked
        );
        assert_eq!(classify("A title is required"), FailureKind::Invalid);
        assert_eq!(classify("index out of bounds"), FailureKind::Internal);
    }

    #[test]
    fn classification_never_changes_the_message() {
        let message = "retirement_blocked:runtime_processes\nStop the processes".to_string();
        let returned = note_command_failure("cleanup", message.clone());
        assert_eq!(returned, message, "the operator's text is passed through");
    }
}
