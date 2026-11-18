use serde::Serialize;
use specta::Type;

use crate::error::AppError;

#[derive(Debug, Serialize, Type)]
pub struct PingReply {
    pub message: String,
    pub app_version: String,
}

/// M0 round-trip: proves types flow Rust -> bindings.ts -> React.
#[tauri::command]
#[specta::specta]
pub fn ping(name: String) -> Result<PingReply, AppError> {
    let name = name.trim();
    if name.is_empty() {
        return Err(AppError::EmptyName);
    }
    Ok(PingReply {
        message: format!("Hello {name}, from Rust"),
        app_version: env!("CARGO_PKG_VERSION").to_owned(),
    })
}
