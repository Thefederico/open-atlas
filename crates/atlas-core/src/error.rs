use serde::{Deserialize, Serialize};
use thiserror::Error;

/// Typed, serializable domain error replacing raw `Result<T, String>` across Open Atlas.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Error)]
#[error("[{domain}:{code}] {message}")]
pub struct AtlasError {
    pub code: String,
    pub domain: String,
    pub message: String,
    pub recoverable: bool,
}

impl AtlasError {
    pub fn new(
        domain: impl Into<String>,
        code: impl Into<String>,
        message: impl Into<String>,
        recoverable: bool,
    ) -> Self {
        Self {
            code: code.into(),
            domain: domain.into(),
            message: message.into(),
            recoverable,
        }
    }

    pub fn validation(message: impl Into<String>) -> Self {
        Self::new("validation", "INVALID_INPUT", message, true)
    }

    pub fn security(code: impl Into<String>, message: impl Into<String>) -> Self {
        Self::new("security", code, message, false)
    }

    pub fn storage(message: impl Into<String>) -> Self {
        Self::new("storage", "STORAGE_ERROR", message, true)
    }

    pub fn auth(message: impl Into<String>) -> Self {
        Self::new("auth", "AUTH_ERROR", message, true)
    }

    pub fn guild(code: impl Into<String>, message: impl Into<String>, recoverable: bool) -> Self {
        Self::new("guild", code, message, recoverable)
    }

    pub fn filter(message: impl Into<String>) -> Self {
        Self::new("filter", "FILTER_ERROR", message, true)
    }

    pub fn not_found(message: impl Into<String>) -> Self {
        Self::new("service", "NOT_FOUND", message, true)
    }

    pub fn cancelled(message: impl Into<String>) -> Self {
        Self::new("guild", "CANCELLED", message, true)
    }

    pub fn as_legacy_string(&self) -> String {
        self.message.clone()
    }
}

impl From<String> for AtlasError {
    fn from(message: String) -> Self {
        let lower = message.to_ascii_lowercase();
        if lower.contains("poesessid") {
            Self::security("POESESSID_FORBIDDEN", message)
        } else if lower.contains("cancel") {
            Self::cancelled(message)
        } else if lower.contains("sqlite") || lower.contains("db ") {
            Self::storage(message)
        } else if lower.contains("filter") || lower.contains("staged") {
            Self::filter(message)
        } else if lower.contains("oauth") || lower.contains("clerk") || lower.contains("pkce") {
            Self::auth(message)
        } else {
            Self::new("atlas", "OPERATION_FAILED", message, true)
        }
    }
}

impl From<&str> for AtlasError {
    fn from(message: &str) -> Self {
        AtlasError::from(message.to_string())
    }
}
