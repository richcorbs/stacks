//! The error every command returns.
//!
//! A command used to fail with a bare `String`: good copy, no machine-readable class, so
//! the frontend could not tell "reload and retry" from "you must clear this" from "retry
//! later" without matching English. The message is unchanged; `kind`, `retryable` and
//! `reload` travel beside it.

use serde::Serialize;

use crate::failure::classify;

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AppError {
    pub kind: &'static str,
    pub message: String,
    pub retryable: bool,
    pub reload: bool,
}

impl AppError {
    pub(crate) fn from_message(message: impl Into<String>) -> Self {
        let message = message.into();
        let kind = classify(&message);
        crate::failure::log_failure(&message, kind);
        Self {
            kind: kind.as_str(),
            message,
            retryable: kind.retryable(),
            reload: kind.requires_reload(),
        }
    }

}

impl std::fmt::Display for AppError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(&self.message)
    }
}

impl std::error::Error for AppError {}

impl From<String> for AppError {
    fn from(message: String) -> Self {
        Self::from_message(message)
    }
}

impl From<&str> for AppError {
    fn from(message: &str) -> Self {
        Self::from_message(message)
    }
}

impl From<crate::process::ProcessError> for AppError {
    fn from(error: crate::process::ProcessError) -> Self {
        Self::from_message(error.to_string())
    }
}

/// Pins a command body's error type so the boundary conversion is unambiguous even when
/// the body cannot prove it (a closure whose tail is `Ok(..)`), and so a command that
/// calls another command (now `AppError`) still funnels through one place.
pub(crate) fn string_result<T>(value: Result<T, String>) -> Result<T, String> {
    value
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_message_is_preserved_and_the_class_travels_beside_it() {
        let blocked = AppError::from("Cleanup is not available while card is agent_working".to_string());
        assert_eq!(
            blocked.message,
            "Cleanup is not available while card is agent_working"
        );
        assert_eq!(blocked.kind, "blocked");
        assert!(!blocked.retryable);
        assert!(!blocked.reload);

        let conflict = AppError::from("Card changed; reload before approving");
        assert_eq!(conflict.kind, "conflict");
        assert!(conflict.reload);

        let transient = AppError::from("Git push did not finish within 120s");
        assert_eq!(transient.kind, "transient");
        assert!(transient.retryable);
    }

    #[test]
    fn it_serializes_to_what_the_frontend_reads() {
        let value = serde_json::to_value(AppError::from("A title is required")).unwrap();
        assert_eq!(value["kind"], "invalid");
        assert_eq!(value["message"], "A title is required");
        assert_eq!(value["retryable"], false);
        assert_eq!(value["reload"], false);
    }
}
