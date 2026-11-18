use serde::Serialize;
use specta::Type;

/// Error returned by commands. Serialized as `{ kind: "..." }` so the UI can branch on it.
#[derive(Debug, thiserror::Error, Serialize, Type)]
#[serde(tag = "kind")]
pub enum AppError {
    #[error("name must not be empty")]
    EmptyName,
    #[error("internal error: {message}")]
    Internal { message: String },
}
