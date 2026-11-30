//! Calendar access where EventKit does not exist (everything but macOS). Same public API as
//! `calendar.rs`: the calendar is never connected and has no events.

use serde::{Deserialize, Serialize};
use specta::Type;

use crate::detect::CalEvent;
use crate::error::AppError;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Type)]
pub enum CalAuth {
    NotDetermined,
    Authorized,
    /// Denied, restricted, or write-only (which cannot read events).
    Denied,
}

/// Always "not connected": `NotDetermined` is the state the Settings row shows as such.
pub fn authorization() -> CalAuth {
    CalAuth::NotDetermined
}

/// There is no system calendar to ask for.
pub fn request_access() -> Result<(), AppError> {
    Ok(())
}

pub fn fetch_events(_from_ts: i64, _to_ts: i64) -> Result<Vec<CalEvent>, AppError> {
    Ok(Vec::new())
}

/// Current calendar access, for the Settings row.
#[tauri::command]
#[specta::specta]
pub fn calendar_status() -> CalAuth {
    authorization()
}

/// The "Connect calendar" button. Nothing to connect to yet: stays "not connected".
#[tauri::command]
#[specta::specta]
pub fn connect_calendar() -> Result<CalAuth, AppError> {
    if authorization() == CalAuth::NotDetermined {
        request_access()?;
    }
    Ok(authorization())
}
