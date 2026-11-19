use std::path::PathBuf;

use chrono::DateTime;
use serde::Serialize;
use specta::Type;
use tauri::{AppHandle, State};

use crate::capture::session::{self, RecordingResult, RecordingStatus, StopMode};
use crate::error::AppError;
use crate::keychain;
use crate::models::{self, ModelsStatus};
use crate::pipeline::PipelineUpdate;
use crate::settings::Settings;
use crate::state::AppState;
use crate::summarize::{self, RerunResult};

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

/// Stops, closes both WAVs and queues the note pipeline (progress arrives as `PipelineUpdate`).
#[tauri::command]
#[specta::specta]
pub async fn stop_recording(state: State<'_, AppState>) -> Result<RecordingResult, AppError> {
    let result = stop(&state, StopMode::Keep).await?;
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
    Ok(result)
}

/// The latest pipeline update, so a re-created popover can show the current job.
#[tauri::command]
#[specta::specta]
pub fn pipeline_status(state: State<'_, AppState>) -> Option<PipelineUpdate> {
    state.pipeline.last_update()
}

/// Cancels the running job. The audio stays on disk.
#[tauri::command]
#[specta::specta]
pub fn cancel_pipeline(state: State<'_, AppState>) {
    state.pipeline.cancel();
}

/// Runs two saved WAVs through the pipeline again (after a failure, cancel or missing model).
#[tauri::command]
#[specta::specta]
pub fn reprocess(
    state: State<'_, AppState>,
    me_path: String,
    them_path: String,
    title: String,
) -> Result<(), AppError> {
    state
        .pipeline
        .reprocess(PathBuf::from(me_path), PathBuf::from(them_path), title)
        .map(|_| ())
}

/// Stores the Claude API key in the Keychain. The key is never returned by any command.
#[tauri::command]
#[specta::specta]
pub async fn set_claude_key(key: String) -> Result<(), AppError> {
    let key = key.trim().to_owned();
    if key.is_empty() {
        return Err(AppError::Keychain {
            message: "the API key must not be empty".to_owned(),
        });
    }
    blocking(move || keychain::set_key(&key)).await
}

/// Whether a key is stored. Reading the Keychain can prompt, hence off the UI thread.
#[tauri::command]
#[specta::specta]
pub async fn has_claude_key() -> Result<bool, AppError> {
    blocking(|| keychain::get_key().map(|k| k.is_some_and(|k| !k.trim().is_empty()))).await
}

#[tauri::command]
#[specta::specta]
pub async fn clear_claude_key() -> Result<(), AppError> {
    blocking(keychain::clear_key).await
}

/// Summarizes the transcript stored in the note again and replaces the note's summary. On
/// failure the note is untouched and the error is returned.
#[tauri::command]
#[specta::specta]
pub async fn rerun_summary(note_path: String) -> Result<RerunResult, AppError> {
    let settings = Settings::default();
    // The key is read only when the engine is Claude. That read may block this worker thread
    // on a Keychain prompt; the other runtime threads keep running.
    summarize::rerun(&settings, &keychain::get_key, &PathBuf::from(note_path)).await
}

async fn blocking<T: Send + 'static>(
    f: impl FnOnce() -> Result<T, AppError> + Send + 'static,
) -> Result<T, AppError> {
    tauri::async_runtime::spawn_blocking(f)
        .await
        .map_err(|e| AppError::Internal {
            message: e.to_string(),
        })?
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
