//! Start, stop and toggle of a recording. The popover commands and the global shortcut both go
//! through here, so they share one busy guard, the tray icon, the notification and the
//! `RecordingChanged` event.

use std::path::{Path, PathBuf};
use std::time::Duration;

use chrono::DateTime;
use serde::{Deserialize, Serialize};
use specta::Type;
use tauri::{AppHandle, Manager};
use tauri_specta::Event;

use crate::capture::session::{self, RecordingResult, SessionKind, StopMode};
use crate::consent;
use crate::error::AppError;
use crate::notepad::{NoteLine, NotepadChanged};
use crate::notes;
use crate::notify::notify;
use crate::pipeline::{self, JobKind};
use crate::shortcut;
use crate::state::AppState;
use crate::tray;
use crate::watch;

/// Title of a recording started by the shortcut (the popover asks the user for one).
pub const SHORTCUT_TITLE: &str = "Sastanak";

/// A voice comment stops itself after this long.
pub const CLIP_SECONDS: u64 = 10;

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
    pub kind: Option<SessionKind>,
    pub title: Option<String>,
    pub mic_device: Option<String>,
}

fn lock_err<T>(_: std::sync::PoisonError<T>) -> AppError {
    AppError::Internal {
        message: "state lock poisoned".to_owned(),
    }
}

/// Runs a watch-mode step that opens or closes a tap (it joins a thread and may wait on Core
/// Audio) off the async workers.
async fn watch_blocking(app: &AppHandle, step: fn(&AppHandle)) {
    let app = app.clone();
    if let Err(e) = tauri::async_runtime::spawn_blocking(move || step(&app)).await {
        eprintln!("watch mode step failed: {e}");
    }
}

/// Starts a meeting recording (both tracks).
pub async fn start(app: &AppHandle, title: String) -> Result<StartInfo, AppError> {
    start_kind(app, title, SessionKind::Meeting, None).await
}

/// Starts a recording of any kind. A meeting opens the system tap, so watch mode (which owns a
/// tap of its own) is suspended first and resumed if the start fails.
async fn start_kind(
    app: &AppHandle,
    title: String,
    kind: SessionKind,
    comment_target: Option<PathBuf>,
) -> Result<StartInfo, AppError> {
    let state = app.state::<AppState>();
    let _busy = state.busy.acquire()?;
    if state.recording.lock().map_err(lock_err)?.is_some() {
        return Err(AppError::AlreadyRecording);
    }
    let mic = state.settings_snapshot().mic_device;
    if kind.records_system_audio() {
        watch_blocking(app, watch::suspend).await;
    }
    // Opening devices can take a moment (and may show a permission dialog): off the main thread.
    let task_app = app.clone();
    let task_title = title.clone();
    let started =
        tauri::async_runtime::spawn_blocking(move || session::start(task_app, task_title, mic, kind))
            .await
            .map_err(|e| AppError::Internal {
                message: e.to_string(),
            })
            .and_then(|r| r);
    let mut active = match started {
        Ok(a) => a,
        Err(e) => {
            // A failed start stays idle: the icon must not be left red.
            tray::set_recording(app, false);
            if kind.records_system_audio() {
                watch_blocking(app, watch::resume).await;
            }
            return Err(e);
        }
    };
    if let Some(note) = comment_target {
        active = active.with_comment_target(note);
    }
    let info = StartInfo {
        mic_device: active.mic_device().to_owned(),
        warning: active.mic_warning().map(str::to_owned),
    };
    let id = active.id();
    *state.recording.lock().map_err(lock_err)? = Some(active);

    if kind.records_system_audio() {
        // A shortcut that cannot be registered (another app holds it) never fails the recording.
        if let Err(e) = shortcut::register_moment(app) {
            eprintln!("moment shortcut not registered: {e}");
        }
    }
    tray::set_recording(app, true);
    notify(app, "Recording");
    emit_changed(app, true, Some(kind), Some(title), Some(info.mic_device.clone()));
    if kind == SessionKind::Clip {
        spawn_clip_timer(app.clone(), id);
    }
    if kind == SessionKind::InPerson {
        consent::begin(app, id);
    }
    Ok(info)
}

/// Starts an in-person recording (mic only). It is thrown away at 20 s unless the check heard a
/// yes, so without a model it does not start at all: nobody should be asked for consent for a
/// recording that cannot be kept.
pub async fn start_in_person(app: &AppHandle, title: String) -> Result<StartInfo, AppError> {
    let located = crate::models::models_dir(app).ok().and_then(|dir| pipeline::locate_models(&dir));
    if located.is_none() {
        return Err(AppError::Transcribe {
            message: "Consent cannot be checked until the model is downloaded".to_owned(),
        });
    }
    start_kind(app, title, SessionKind::InPerson, None).await
}

/// Stops the clip with this session id after `CLIP_SECONDS`, unless it was stopped (or replaced
/// by another session) before.
fn spawn_clip_timer(app: AppHandle, id: u32) {
    let spawned = std::thread::Builder::new().name("clip-timer".to_owned()).spawn(move || {
        std::thread::sleep(Duration::from_secs(CLIP_SECONDS));
        let still_running = app
            .state::<AppState>()
            .recording
            .lock()
            .is_ok_and(|g| g.as_ref().is_some_and(|a| a.id() == id));
        if !still_running {
            return;
        }
        match tauri::async_runtime::block_on(stop(&app, StopMode::Keep)) {
            // The user pressed Stop at the same moment: the other path did the work.
            Ok(_) | Err(AppError::Busy | AppError::NotRecording) => {}
            Err(e) => {
                eprintln!("voice comment: {e}");
                notify(&app, &format!("Could not stop the voice comment: {e}"));
            }
        }
    });
    if let Err(e) = spawned {
        eprintln!("clip timer not started: {e}");
    }
}

/// Starts the voice comment for a moment note: the mic for `CLIP_SECONDS`, then a Comment job.
pub async fn start_voice_comment(app: &AppHandle, note_path: PathBuf) -> Result<StartInfo, AppError> {
    let settings = app.state::<AppState>().settings_snapshot();
    let note = crate::summarize::note_inside(&settings.notes_dir()?, &note_path)?;
    if !is_moment_note(&settings.notes_dir()?, &note) {
        return Err(AppError::Note {
            message: "a voice comment can only be added to a moment note".to_owned(),
        });
    }
    start_kind(app, "Voice comment".to_owned(), SessionKind::Clip, Some(note)).await
}

/// Whether `canonical_note` sits directly in `<notes>/Moments/`.
fn is_moment_note(notes_dir: &Path, canonical_note: &Path) -> bool {
    notes_dir
        .join(notes::MOMENTS_DIR)
        .canonicalize()
        .ok()
        .is_some_and(|moments| canonical_note.parent() == Some(moments.as_path()))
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
    let kind = active.kind();
    let session_id = active.id();
    let comment_target = active.comment_target().map(Path::to_path_buf);
    if kind.records_system_audio() {
        if let Err(e) = shortcut::unregister_moment(app) {
            eprintln!("moment shortcut not unregistered: {e}");
        }
    }
    if kind == SessionKind::InPerson && mode == StopMode::Discard {
        // A check that is still running must not store or announce anything for this recording.
        consent::forget(app);
    }
    let finished = tauri::async_runtime::spawn_blocking(move || active.finish(mode))
        .await
        .map_err(|e| AppError::Internal {
            message: e.to_string(),
        })?;
    // The recording is gone from state either way, so the icon and the popover follow.
    tray::set_recording(app, false);
    emit_changed(app, false, None, None, None);
    if kind.records_system_audio() {
        // The meeting's own tap is closed: watch mode may open its tap again (empty buffer).
        watch_blocking(app, watch::resume).await;
    }
    let result = finished?;

    if kind == SessionKind::InPerson && mode == StopMode::Discard {
        // The recorder removed the tracks; the consent clip (and any sidecar) goes too.
        consent::remove_recording_files(Path::new(&result.me_path), Path::new(&result.them_path));
    }

    if mode == StopMode::Keep {
        let started = DateTime::parse_from_rfc3339(&result.started_at).map_err(|e| AppError::Internal {
            message: format!("bad start time {}: {e}", result.started_at),
        })?;
        let job_kind = match (kind, comment_target) {
            (SessionKind::Meeting, _) => JobKind::Meeting,
            (SessionKind::Idea, _) => JobKind::Idea,
            (SessionKind::InPerson, _) => match in_person_verdict(app, session_id, &result).await? {
                Some(job_kind) => job_kind,
                // No yes was heard: the recording is already thrown away and the UI told.
                None => return Ok(result),
            },
            (SessionKind::Clip, Some(note_path)) => JobKind::Comment { note_path },
            (SessionKind::Clip, None) => {
                return Err(AppError::Internal {
                    message: "a voice comment has no note to attach to".to_owned(),
                })
            }
        };
        state.pipeline.enqueue(
            job_kind,
            result.title.clone(),
            started,
            result.duration_ms,
            PathBuf::from(&result.me_path),
            PathBuf::from(&result.them_path),
        )?;
    }
    Ok(result)
}

/// The Stop of an in-person recording that is kept: makes sure consent was checked (the check
/// waits for one that is already running), then either returns the job to queue or, without a
/// heard yes, deletes everything, says so and returns `None`.
async fn in_person_verdict(
    app: &AppHandle,
    session_id: u32,
    result: &RecordingResult,
) -> Result<Option<JobKind>, AppError> {
    let me_path = PathBuf::from(&result.me_path);
    let check_app = app.clone();
    let check_path = me_path.clone();
    let verdict = tauri::async_runtime::spawn_blocking(move || {
        consent::ensure_checked(&check_app, session_id, &check_path)
    })
    .await
    .map_err(|e| AppError::Internal {
        message: e.to_string(),
    })?;
    let state = app.state::<AppState>();
    let mail_after = {
        let run = state.in_person.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        run.id == session_id && run.mail_after
    };
    let job = consent::job_kind(&verdict, mail_after);
    if job.is_none() {
        consent::remove_recording_files(&me_path, Path::new(&result.them_path));
        if let Some(text) = verdict.refusal_text() {
            notify(app, &text);
        }
    }
    Ok(job)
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
    let running = state.recording.lock().ok().and_then(|g| g.as_ref().map(|a| a.kind()));
    // The meeting shortcut never stops an idea or a voice comment: those have their own.
    match running {
        Some(SessionKind::Idea) => return notify(app, "Stop the idea recording first"),
        Some(SessionKind::Clip) => return notify(app, "Finish the voice comment first"),
        Some(SessionKind::InPerson) => return notify(app, "Stop the in-person recording first"),
        Some(SessionKind::Meeting) | None => {}
    }
    let recording = running.is_some();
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

#[derive(Debug, PartialEq, Eq)]
pub enum IdeaToggle {
    Start,
    Stop,
    /// Nothing happens (a start or stop is in flight).
    Refuse,
    /// Nothing happens, and the user is told why.
    Blocked(&'static str),
}

/// What the idea shortcut does, given the kind of the running recording. A meeting or a voice
/// comment is never stopped by it: one mic stream, one recorder.
pub fn decide_idea(running: Option<SessionKind>, busy: bool) -> IdeaToggle {
    if busy {
        return IdeaToggle::Refuse;
    }
    match running {
        None => IdeaToggle::Start,
        Some(SessionKind::Idea) => IdeaToggle::Stop,
        Some(SessionKind::Meeting) => IdeaToggle::Blocked("Stop the meeting recording first"),
        Some(SessionKind::Clip) => IdeaToggle::Blocked("Finish the voice comment first"),
        Some(SessionKind::InPerson) => IdeaToggle::Blocked("Stop the in-person recording first"),
    }
}

/// The idea shortcut's action (and the popover's "Record idea" button, through `start_idea`).
pub async fn toggle_idea(app: &AppHandle) {
    let state = app.state::<AppState>();
    let running = state.recording.lock().ok().and_then(|g| g.as_ref().map(|a| a.kind()));
    let outcome = match decide_idea(running, state.busy.is_set()) {
        IdeaToggle::Refuse => return,
        IdeaToggle::Blocked(why) => return notify(app, why),
        IdeaToggle::Start => start_idea(app).await.map(|_| ()),
        IdeaToggle::Stop => stop(app, StopMode::Keep).await.map(|_| ()),
    };
    match outcome {
        Ok(()) | Err(AppError::Busy) => {}
        Err(e) => {
            eprintln!("idea shortcut: {e}");
            notify(app, &format!("Idea: {e}"));
        }
    }
}

/// Starts a mic-only idea recording.
pub async fn start_idea(app: &AppHandle) -> Result<StartInfo, AppError> {
    start_kind(app, notes::IDEA_TITLE.to_owned(), SessionKind::Idea, None).await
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

fn emit_changed(
    app: &AppHandle,
    active: bool,
    kind: Option<SessionKind>,
    title: Option<String>,
    mic_device: Option<String>,
) {
    // A webview that missed the event resyncs through `recording_status`.
    let _ = RecordingChanged {
        active,
        kind,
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

    #[test]
    fn the_idea_shortcut_toggles_ideas_and_never_touches_a_meeting() {
        assert_eq!(decide_idea(None, false), IdeaToggle::Start);
        assert_eq!(decide_idea(Some(SessionKind::Idea), false), IdeaToggle::Stop);
        assert_eq!(
            decide_idea(Some(SessionKind::Meeting), false),
            IdeaToggle::Blocked("Stop the meeting recording first")
        );
        assert!(matches!(decide_idea(Some(SessionKind::Clip), false), IdeaToggle::Blocked(_)));
        assert!(matches!(decide_idea(Some(SessionKind::InPerson), false), IdeaToggle::Blocked(_)));
        for running in [None, Some(SessionKind::Idea), Some(SessionKind::Meeting)] {
            assert_eq!(decide_idea(running, true), IdeaToggle::Refuse);
        }
    }

    #[test]
    fn only_a_note_directly_in_moments_takes_a_voice_comment() {
        let dir = std::env::temp_dir().join(format!("muninn-ctl-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("Moments")).unwrap();
        std::fs::create_dir_all(dir.join("Ideas")).unwrap();
        let moment = dir.join("Moments/a.md");
        let idea = dir.join("Ideas/b.md");
        let meeting = dir.join("c.md");
        for f in [&moment, &idea, &meeting] {
            std::fs::write(f, "x").unwrap();
        }
        let canon = dir.canonicalize().unwrap();
        assert!(is_moment_note(&canon, &moment.canonicalize().unwrap()));
        assert!(!is_moment_note(&canon, &idea.canonicalize().unwrap()));
        assert!(!is_moment_note(&canon, &meeting.canonicalize().unwrap()));
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
