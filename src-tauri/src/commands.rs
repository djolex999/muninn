use serde::Serialize;
use specta::Type;
use tauri::{AppHandle, State};

use crate::capture::session::{self, RecordingResult, RecordingStatus, StopMode};
use crate::error::AppError;
use crate::models::{self, ModelsStatus};
use crate::state::AppState;

#[derive(Debug, Serialize, Type)]
pub struct StartInfo {
    pub mic_device: String,
}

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

fn lock_err<T>(_: std::sync::PoisonError<T>) -> AppError {
    AppError::Internal {
        message: "state lock poisoned".to_owned(),
    }
}

#[tauri::command]
#[specta::specta]
pub async fn start_recording(
    app: AppHandle,
    state: State<'_, AppState>,
    title: String,
) -> Result<StartInfo, AppError> {
    if state.recording.lock().map_err(lock_err)?.is_some() {
        return Err(AppError::AlreadyRecording);
    }
    // Opening devices can take a moment (and may show a permission dialog): off the main thread.
    let active = tauri::async_runtime::spawn_blocking(move || session::start(app, title))
        .await
        .map_err(|e| AppError::Internal {
            message: e.to_string(),
        })??;
    let info = StartInfo {
        mic_device: active.mic_device().to_owned(),
    };
    *state.recording.lock().map_err(lock_err)? = Some(active);
    Ok(info)
}

async fn stop(state: &AppState, mode: StopMode) -> Result<RecordingResult, AppError> {
    let active = state
        .recording
        .lock()
        .map_err(lock_err)?
        .take()
        .ok_or(AppError::NotRecording)?;
    tauri::async_runtime::spawn_blocking(move || active.finish(mode))
        .await
        .map_err(|e| AppError::Internal {
            message: e.to_string(),
        })?
}

#[tauri::command]
#[specta::specta]
pub async fn stop_recording(state: State<'_, AppState>) -> Result<RecordingResult, AppError> {
    stop(&state, StopMode::Keep).await
}

/// Stop and delete both files.
#[tauri::command]
#[specta::specta]
pub async fn discard_recording(state: State<'_, AppState>) -> Result<(), AppError> {
    stop(&state, StopMode::Discard).await.map(|_| ())
}

#[tauri::command]
#[specta::specta]
pub fn models_status(app: AppHandle, state: State<'_, AppState>) -> Result<ModelsStatus, AppError> {
    models::status(&app, &state.download)
}

/// Downloads the VAD and Whisper models (progress arrives as `DownloadProgress` events).
#[tauri::command]
#[specta::specta]
pub async fn download_models(app: AppHandle, state: State<'_, AppState>) -> Result<(), AppError> {
    models::download_all(&app, &state.download).await
}

#[tauri::command]
#[specta::specta]
pub fn cancel_download(state: State<'_, AppState>) {
    models::cancel(&state.download);
}

/// Rehashes the models on disk (slow for the 1.6 GB one). Errors if a file is corrupt.
#[tauri::command]
#[specta::specta]
pub async fn verify_models(app: AppHandle) -> Result<(), AppError> {
    tauri::async_runtime::spawn_blocking(move || models::verify(&app))
        .await
        .map_err(|e| AppError::Internal {
            message: e.to_string(),
        })?
}

#[tauri::command]
#[specta::specta]
pub fn recording_status(state: State<'_, AppState>) -> Result<RecordingStatus, AppError> {
    let guard = state.recording.lock().map_err(lock_err)?;
    Ok(match guard.as_ref() {
        Some(a) => RecordingStatus {
            active: true,
            title: Some(a.title().to_owned()),
            mic_device: Some(a.mic_device().to_owned()),
            elapsed_ms: a.elapsed_ms(),
        },
        None => RecordingStatus {
            active: false,
            title: None,
            mic_device: None,
            elapsed_ms: 0,
        },
    })
}
