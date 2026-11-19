//! Start, stop and toggle of a recording. The popover commands and the global shortcut both go
//! through here, so they share one busy guard, the tray icon, the notification and the
//! `RecordingChanged` event.

use std::path::PathBuf;

use chrono::DateTime;
use serde::{Deserialize, Serialize};
use specta::Type;
use tauri::{AppHandle, Manager};
use tauri_specta::Event;

use crate::capture::session::{self, RecordingResult, StopMode};
use crate::error::AppError;
use crate::notepad::{NoteLine, NotepadChanged};
use crate::notify::notify;
use crate::shortcut;
use crate::state::AppState;
use crate::tray;

/// Title of a recording started by the shortcut (the popover asks the user for one).
pub const SHORTCUT_TITLE: &str = "Sastanak";

#[derive(Debug, Serialize, Type)]
pub struct StartInfo {
    pub mic_device: String,
    /// One line when the chosen microphone was missing and the default was used.
    pub warning: Option<String>,
}

/// Emitted whenever a recording starts or ends, so a popover that did not cause it (the
/// shortcut did) can follow along.
#[derive(Debug, Clone, Serialize, Deserialize, Type, Event)]
pub struct RecordingChanged {
    pub active: bool,
    pub title: Option<String>,
    pub mic_device: Option<String>,
}

fn lock_err<T>(_: std::sync::PoisonError<T>) -> AppError {
    AppError::Internal {
        message: "state lock poisoned".to_owned(),
    }
}

pub async fn start(app: &AppHandle, title: String) -> Result<StartInfo, AppError> {
    let state = app.state::<AppState>();
    let _busy = state.busy.acquire()?;
    if state.recording.lock().map_err(lock_err)?.is_some() {
        return Err(AppError::AlreadyRecording);
    }
    let mic = state.settings_snapshot().mic_device;
    // Opening devices can take a moment (and may show a permission dialog): off the main thread.
    let task_app = app.clone();
    let task_title = title.clone();
    let started = tauri::async_runtime::spawn_blocking(move || session::start(task_app, task_title, mic))
        .await
        .map_err(|e| AppError::Internal {
            message: e.to_string(),
        })?;
    let active = match started {
        Ok(a) => a,
        Err(e) => {
            // A failed start stays idle: the icon must not be left red.
            tray::set_recording(app, false);
            return Err(e);
        }
    };
    let info = StartInfo {
        mic_device: active.mic_device().to_owned(),
        warning: active.mic_warning().map(str::to_owned),
    };
    *state.recording.lock().map_err(lock_err)? = Some(active);

    // A shortcut that cannot be registered (another app holds it) never fails the recording.
    if let Err(e) = shortcut::register_moment(app) {
        eprintln!("moment shortcut not registered: {e}");
    }
    tray::set_recording(app, true);
    notify(app, "Recording");
    emit_changed(app, true, Some(title), Some(info.mic_device.clone()));
    Ok(info)
}

/// Stops and closes both WAVs. `Keep` also queues the note pipeline (progress arrives as
/// `PipelineUpdate`); `Discard` deletes both files.
pub async fn stop(app: &AppHandle, mode: StopMode) -> Result<RecordingResult, AppError> {
    let state = app.state::<AppState>();
    let _busy = state.busy.acquire()?;
    let active = state
        .recording
        .lock()
        .map_err(lock_err)?
        .take()
        .ok_or(AppError::NotRecording)?;
    if let Err(e) = shortcut::unregister_moment(app) {
        eprintln!("moment shortcut not unregistered: {e}");
    }
    let finished = tauri::async_runtime::spawn_blocking(move || active.finish(mode))
        .await
        .map_err(|e| AppError::Internal {
            message: e.to_string(),
        })?;
    // The recording is gone from state either way, so the icon and the popover follow.
    tray::set_recording(app, false);
    emit_changed(app, false, None, None);
    let result = finished?;

    if mode == StopMode::Keep {
        let started = DateTime::parse_from_rfc3339(&result.started_at).map_err(|e| AppError::Internal {
            message: format!("bad start time {}: {e}", result.started_at),
        })?;
        state.pipeline.enqueue(
            result.title.clone(),
            started,
            result.duration_ms,
            PathBuf::from(&result.me_path),
            PathBuf::from(&result.them_path),
        )?;
    }
    Ok(result)
}

#[derive(Debug, PartialEq, Eq)]
pub enum Toggle {
    Start,
    Stop,
    /// A start or stop is already in flight.
    Refuse,
}

/// What the shortcut does. Kept apart from Tauri so it can be unit-tested.
pub fn decide(recording: bool, busy: bool) -> Toggle {
    if busy {
        Toggle::Refuse
    } else if recording {
        Toggle::Stop
    } else {
        Toggle::Start
    }
}

/// The shortcut handler's action. Errors are reported by notification, since nobody is looking
/// at a popover.
pub async fn toggle(app: &AppHandle) {
    let state = app.state::<AppState>();
    let recording = state.recording.lock().is_ok_and(|g| g.is_some());
    let outcome = match decide(recording, state.busy.is_set()) {
        Toggle::Refuse => return,
        Toggle::Start => start(app, SHORTCUT_TITLE.to_owned()).await.map(|_| ()),
        Toggle::Stop => stop(app, StopMode::Keep).await.map(|_| ()),
    };
    match outcome {
        // Lost a race with the popover: the other path is already doing the work.
        Ok(()) | Err(AppError::Busy) => {}
        Err(e) => {
            eprintln!("shortcut: {e}");
            notify(app, &format!("Could not {}: {e}", if recording { "stop recording" } else { "start recording" }));
        }
    }
}

/// Marks the current moment (the global shortcut and `notepad_add_moment` both come here) and
/// tells any open notepad window to reload.
pub fn add_moment(app: &AppHandle) -> Result<NoteLine, AppError> {
    let state = app.state::<AppState>();
    let (line, count) = state.with_notepad(|pad, now_ms| {
        let line = pad.add_moment(now_ms)?;
        Ok((line, pad.lines().len()))
    })?;
    let _ = NotepadChanged {
        lines: u32::try_from(count).unwrap_or(u32::MAX),
    }
    .emit(app);
    Ok(line)
}

fn emit_changed(app: &AppHandle, active: bool, title: Option<String>, mic_device: Option<String>) {
    // A webview that missed the event resyncs through `recording_status`.
    let _ = RecordingChanged {
        active,
        title,
        mic_device,
    }
    .emit(app);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn idle_starts_recording_stops_and_busy_refuses() {
        assert_eq!(decide(false, false), Toggle::Start);
        assert_eq!(decide(true, false), Toggle::Stop);
        assert_eq!(decide(false, true), Toggle::Refuse);
        assert_eq!(decide(true, true), Toggle::Refuse);
    }
}
