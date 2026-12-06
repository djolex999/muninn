use serde::Serialize;
use specta::Type;

/// Error returned by commands. Serialized as `{ kind: "..." }` so the UI can branch on it.
#[derive(Debug, thiserror::Error, Serialize, Type)]
#[serde(tag = "kind")]
pub enum AppError {
    #[error("name must not be empty")]
    EmptyName,
    #[error("already recording")]
    AlreadyRecording,
    #[error("not recording")]
    NotRecording,
    #[error("capture failed: {message}")]
    Capture { message: String },
    #[error("download failed: {message}")]
    Download { message: String },
    #[error("a download is already running")]
    DownloadInProgress,
    #[error("download cancelled")]
    DownloadCancelled,
    #[error("transcription failed: {message}")]
    Transcribe { message: String },
    #[error("transcription cancelled")]
    TranscribeCancelled,
    #[error("summary failed: {message}")]
    Summarize { message: String },
    #[error("keychain error: {message}")]
    Keychain { message: String },
    #[error("calendar error: {message}")]
    Calendar { message: String },
    #[error("note error: {message}")]
    Note { message: String },
    #[error("the action changed in the note: refresh and try again")]
    StaleAction,
    #[error("a start or stop is already in progress")]
    Busy,
    #[error("settings error: {message}")]
    Settings { message: String },
    #[error("file error: {message}")]
    Io { message: String },
    #[error("internal error: {message}")]
    Internal { message: String },
}

impl AppError {
    pub fn capture(message: impl std::fmt::Display) -> Self {
        Self::Capture {
            message: message.to_string(),
        }
    }

    pub fn io(message: impl std::fmt::Display) -> Self {
        Self::Io {
            message: message.to_string(),
        }
    }
}
