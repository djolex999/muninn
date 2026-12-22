//! Start, stop and toggle of a recording. The popover commands and the global shortcut both go
//! through here, so they share one busy guard, the tray icon, the notification and the
//! `RecordingChanged` event.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use chrono::DateTime;
use serde::{Deserialize, Serialize};
use specta::Type;
use tauri_plugin_dialog::DialogExt;
use tauri::{AppHandle, Manager};
use tauri_specta::Event;

use crate::capture::session::{self, Active, RecordingResult, SessionKind, StopMode};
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

/// A second ⌘⇧M within this window of the last one is ignored. On 2026-11-22 a shortcut start
/// was followed by a stop about one second later (a 1 s "Sastanak" note); the cause (double
/// press, key repeat or a duplicate handler) is unknown, so the shortcut simply cannot start and
/// stop a recording in the same breath.
pub const TOGGLE_DEBOUNCE: Duration = Duration::from_millis(1500);

static LAST_TOGGLE: std::sync::Mutex<Option<Instant>> = std::sync::Mutex::new(None);

/// The calendar invite's names for the running meeting recording, by session id (M24). Filled by
/// a background task right after the start (the calendar must never delay a recording), taken
/// when the recording stops.
static INVITED: std::sync::Mutex<Vec<(u32, Vec<String>)>> = std::sync::Mutex::new(Vec::new());

/// The live Huginn key as it was registered at the start, so Stop unregisters that one even if
/// the setting changed during the recording.
static LIVE_KEY: std::sync::Mutex<Option<String>> = std::sync::Mutex::new(None);

fn note_live_key(key: String) {
    if let Ok(mut k) = LIVE_KEY.lock() {
        *k = Some(key);
    }
}

/// Whether the "Answer that" shortcut is registered for the running meeting, so Stop unregisters
/// exactly then (never because another key happened to register, and never a user's own key).
static ANSWER_KEY_ON: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

fn take_live_key() -> Option<String> {
    LIVE_KEY.lock().ok()?.take()
}

/// The calendar event id of the running meeting recording, by session id: live Huginn and the
/// notepad's brief row read the brief of THIS event (`brief::next_call` moves on after 5 min).
static EVENT: std::sync::Mutex<Vec<(u32, String)>> = std::sync::Mutex::new(Vec::new());

pub fn keep_event(session_id: u32, event_id: String) {
    if let Ok(mut map) = EVENT.lock() {
        map.retain(|(id, _)| *id >= session_id);
        map.retain(|(id, _)| *id != session_id);
        map.push((session_id, event_id));
    }
}

pub fn peek_event(session_id: u32) -> Option<String> {
    EVENT.lock().ok()?.iter().find(|(id, _)| *id == session_id).map(|(_, e)| e.clone())
}

/// Looks up the event this meeting recording belongs to and keeps its guests for `session_id`.
/// No access, no event or any failure: nothing is kept and nothing else changes.
fn remember_invited(session_id: u32) {
    let now = chrono::Utc::now().timestamp();
    let events = match crate::calendar::fetch_events(now - 3600, now + 3600) {
        Ok(events) => events,
        Err(e) => {
            eprintln!("calendar invite not read: {e}");
            return;
        }
    };
    if let Some(event) = crate::detect::current_event(&events, now) {
        keep_event(session_id, event.id.clone());
    }
    let names = crate::detect::invited_names(&events, now);
    if names.is_empty() {
        return;
    }
    if let Ok(mut map) = INVITED.lock() {
        map.retain(|(id, _)| *id != session_id);
        map.push((session_id, names));
    }
}

/// The names kept for `session_id`, left in place (live Huginn reads them during the call).
pub fn peek_invited(session_id: u32) -> Vec<String> {
    INVITED
        .lock()
        .ok()
        .and_then(|map| map.iter().find(|(id, _)| *id == session_id).map(|(_, names)| names.clone()))
        .unwrap_or_default()
}

/// The names kept for `session_id` (and forgets them, with any older session's: a recording that
/// was discarded never comes back to take its own).
fn take_invited(session_id: u32) -> Vec<String> {
    let Ok(mut map) = INVITED.lock() else {
        return Vec::new();
    };
    let found = map.iter().find(|(id, _)| *id == session_id).map(|(_, names)| names.clone());
    map.retain(|(id, _)| *id > session_id);
    found.unwrap_or_default()
}

/// True when a shortcut toggle at `now` should be ignored because the previous one was at `last`.
pub fn toggle_too_soon(last: Option<Instant>, now: Instant) -> bool {
    last.is_some_and(|t| now.saturating_duration_since(t) < TOGGLE_DEBOUNCE)
}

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
    let settings = state.settings_snapshot();
    let mic = settings.mic_device.clone();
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
    // On disk while it records, so a quit or a crash cannot lose the note. In-person waits for
    // the consent check (`consent::ensure_checked`).
    let job_kind = match kind {
        SessionKind::Meeting => Some(JobKind::Meeting),
        SessionKind::Idea => Some(JobKind::Idea),
        SessionKind::Clip => active.comment_target().map(|n| JobKind::Comment { note_path: n.to_path_buf() }),
        SessionKind::InPerson => None,
    };
    let me_path = active.me_path().to_path_buf();
    if let Some(job_kind) = job_kind {
        state.pipeline.expect(job_kind, title.clone(), &me_path);
        // A leftover marker of a deleted recording with the same name must not cost this one.
        consent::unmark(app, &me_path);
    }
    let live_inputs = (kind == SessionKind::Meeting && settings.live_transcript)
        .then(|| (active.me_path().to_path_buf(), active.clock()));
    *state.recording.lock().map_err(lock_err)? = Some(active);
    if let Some((me, clock)) = live_inputs {
        start_live(app, me, clock, &settings);
    }

    if kind.records_system_audio() {
        // A shortcut that cannot be registered (another app holds it) never fails the recording.
        if let Err(e) = shortcut::register_moment(app) {
            eprintln!("moment shortcut not registered: {e}");
        }
    }
    if kind == SessionKind::Meeting {
        state.live_ask.reset();
        match shortcut::register_live(app, &settings.live_shortcut) {
            Ok(()) => note_live_key(settings.live_shortcut.clone()),
            Err(e) => eprintln!("live Huginn shortcut not registered: {e}"),
        }
        match shortcut::register_answer_now(app) {
            Ok(()) => ANSWER_KEY_ON.store(true, std::sync::atomic::Ordering::SeqCst),
            Err(e) => eprintln!("answer shortcut not registered: {e}"),
        }
    }
    tray::set_recording(app, true);
    crate::windows::apply_on_top(app);
    notify(app, "Recording");
    emit_changed(app, true, Some(kind), Some(title.clone()), Some(info.mic_device.clone()));
    crate::notice::copy_on_start(app, &settings, kind);
    if kind == SessionKind::Meeting {
        // Off the start path: EventKit may take a moment, the recording must not wait for it.
        drop(tauri::async_runtime::spawn_blocking(move || remember_invited(id)));
    }
    if kind == SessionKind::Clip {
        spawn_clip_timer(app.clone(), id);
    }
    if kind == SessionKind::InPerson {
        consent::begin(app, id, title, &me_path);
    }
    Ok(info)
}

/// Starts the live transcript for the meeting that records now. A missing model only logs.
pub fn start_live(app: &AppHandle, me: PathBuf, clock: std::sync::Arc<crate::capture::clock::SessionClock>, settings: &crate::settings::Settings) {
    match crate::live::start(app, me, clock, settings) {
        Ok(handle) => match app.state::<AppState>().live.lock() {
            Ok(mut slot) => *slot = Some(handle),
            Err(_) => handle.stop(),
        },
        Err(e) => eprintln!("live transcript not started: {e}"),
    }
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
        match tauri::async_runtime::block_on(stop_if(&app, id, StopMode::Keep)) {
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
    let note = crate::huginn::note_inside(&settings.notes_dir()?, &note_path)?;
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
    stop_session(app, None, mode).await
}

/// Like `stop`, but only if the running recording is session `id`. Background timers and the
/// consent watcher use it: a recording that started after theirs must never be stopped by them
/// (a different session counts as `NotRecording`).
pub async fn stop_if(app: &AppHandle, id: u32, mode: StopMode) -> Result<RecordingResult, AppError> {
    stop_session(app, Some(id), mode).await
}

/// Whether a stop that expects session `expected` (`None`: any) may take the recording whose id
/// is `current`.
fn may_stop(current: Option<u32>, expected: Option<u32>) -> bool {
    match (current, expected) {
        (None, _) => false,
        (Some(_), None) => true,
        (Some(c), Some(e)) => c == e,
    }
}

async fn stop_session(
    app: &AppHandle,
    expected: Option<u32>,
    mode: StopMode,
) -> Result<RecordingResult, AppError> {
    let state = app.state::<AppState>();
    let _busy = state.busy.acquire()?;
    let active = {
        let mut recording = state.recording.lock().map_err(lock_err)?;
        if !may_stop(recording.as_ref().map(|a| a.id()), expected) {
            return Err(AppError::NotRecording);
        }
        recording.take().ok_or(AppError::NotRecording)?
    };
    let kind = active.kind();
    let session_id = active.id();
    let comment_target = active.comment_target().map(Path::to_path_buf);
    if mode == StopMode::Discard {
        state.pipeline.forget(active.me_path());
    }
    if kind.records_system_audio() {
        if let Err(e) = shortcut::unregister_moment(app) {
            eprintln!("moment shortcut not unregistered: {e}");
        }
    }
    if let Some(live_key) = take_live_key() {
        if let Err(e) = shortcut::unregister(app, &live_key) {
            eprintln!("live Huginn shortcut not unregistered: {e}");
        }
    }
    if ANSWER_KEY_ON.swap(false, std::sync::atomic::Ordering::SeqCst) {
        if let Err(e) = shortcut::unregister_answer_now(app) {
            eprintln!("answer shortcut not unregistered: {e}");
        }
    }
    if kind == SessionKind::InPerson && mode == StopMode::Discard {
        // A check that is still running must not store or announce anything for this recording.
        consent::forget(app);
    }
    // Live is told to stop first, capture closes, then live is joined: its model is gone before
    // the note job loads Whisper (spec: never two). A poisoned lock must not lose the recording.
    let live = state.live.lock().unwrap_or_else(std::sync::PoisonError::into_inner).take();
    if let Some(live) = &live {
        live.signal();
    }
    let finished = tauri::async_runtime::spawn_blocking(move || {
        let result = active.finish(mode);
        drop(live);
        result
    })
        .await
        .map_err(|e| AppError::Internal {
            message: e.to_string(),
        })?;
    // The recording is gone from state either way, so the icon and the popover follow.
    tray::set_recording(app, false);
    crate::windows::apply_on_top(app);
    emit_changed(app, false, None, None, None);
    if kind.records_system_audio() {
        // The meeting's own tap is closed: watch mode may open its tap again (empty buffer).
        watch_blocking(app, watch::resume).await;
    }
    let mut result = finished?;

    if kind == SessionKind::InPerson && mode == StopMode::Discard {
        // The recorder removed the tracks; the consent clip (and any sidecar) goes too.
        consent::discard_audio(app, Path::new(&result.me_path), Path::new(&result.them_path));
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
        if kind == SessionKind::Meeting {
            state.pipeline.set_invited(PathBuf::from(&result.me_path), take_invited(session_id));
            state.pipeline.set_nudges(PathBuf::from(&result.me_path), state.live_ask.nudge_leads());
        }
        result = queue_note(result, kind, |r| {
            state.pipeline.enqueue(
                job_kind,
                r.title.clone(),
                started,
                r.duration_ms,
                PathBuf::from(&r.me_path),
                PathBuf::from(&r.them_path),
            )
        });
    }
    if let Some(problem) = &result.problem {
        // The shortcut has no popover to show it: the notification is the one place it reaches.
        eprintln!("recording kept with a problem: {problem}");
        notify(app, problem);
    }
    Ok(result)
}

/// Queues the note job. A pipeline that cannot take it never costs the recording: the result
/// still comes back, with a `problem` that says where the audio is.
fn queue_note(
    mut result: RecordingResult,
    kind: SessionKind,
    enqueue: impl FnOnce(&RecordingResult) -> Result<u32, AppError>,
) -> RecordingResult {
    if let Err(e) = enqueue(&result) {
        let place = if kind.records_system_audio() {
            format!("{} and {}", result.me_path, result.them_path)
        } else {
            result.me_path.clone()
        };
        let line = format!("The note could not be queued ({e}). The audio is kept at {place}.");
        result.problem = Some(match result.problem.take() {
            Some(earlier) => format!("{earlier} {line}"),
            None => line,
        });
    }
    result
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
        consent::discard_audio(app, &me_path, Path::new(&result.them_path));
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
    {
        let mut last = LAST_TOGGLE.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        let now = Instant::now();
        if toggle_too_soon(*last, now) {
            eprintln!("shortcut: ignored a second toggle within {} ms", TOGGLE_DEBOUNCE.as_millis());
            return;
        }
        *last = Some(now);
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

/// Set while a Quit is stopping the recording; the exit that follows clears it first.
static EXIT_STOPPING: AtomicBool = AtomicBool::new(false);

/// How long a Quit waits for a start or stop that is already in flight.
const EXIT_WAIT: Duration = Duration::from_secs(30);

#[derive(Debug, PartialEq, Eq)]
pub enum ExitStep {
    /// Nothing is recording: quit now.
    Exit,
    /// Hold the quit, stop and keep the recording, then quit.
    StopThenExit,
    /// A stop for this quit is already running: hold this request too.
    Wait,
}

/// What a quit request does. `active` is a running recording or a start/stop in flight.
pub fn decide_exit(active: bool, stopping_for_exit: bool) -> ExitStep {
    if stopping_for_exit {
        ExitStep::Wait
    } else if active {
        ExitStep::StopThenExit
    } else {
        ExitStep::Exit
    }
}

/// `RunEvent::ExitRequested` (the tray's Quit, or macOS asking the app to quit). A recording is
/// never lost to a quit: the exit is held, the recording is stopped as on Stop (files closed, the
/// note queued), the user is told where the audio is, and then the app quits.
pub fn on_exit_requested(app: &AppHandle, api: &tauri::ExitRequestApi) {
    let Some(state) = app.try_state::<AppState>() else {
        return;
    };
    let recording = state.recording.lock().map_or(true, |g| g.is_some());
    let active = recording || state.busy.is_set();
    match decide_exit(active, EXIT_STOPPING.load(Ordering::SeqCst)) {
        ExitStep::Exit => {}
        ExitStep::Wait => api.prevent_exit(),
        ExitStep::StopThenExit => {
            api.prevent_exit();
            EXIT_STOPPING.store(true, Ordering::SeqCst);
            let app = app.clone();
            let spawned = std::thread::Builder::new().name("quit-stop".to_owned()).spawn({
                let app = app.clone();
                move || {
                    stop_for_exit(&app);
                    EXIT_STOPPING.store(false, Ordering::SeqCst);
                    app.exit(0);
                }
            });
            if let Err(e) = spawned {
                // Without the thread nothing could finish the stop: quit as before.
                eprintln!("quit: could not stop the recording first: {e}");
                EXIT_STOPPING.store(false, Ordering::SeqCst);
                app.exit(0);
            }
        }
    }
}

/// Stops and keeps the recording for a quit, waiting for a start or stop already in flight.
fn stop_for_exit(app: &AppHandle) {
    let deadline = Instant::now() + EXIT_WAIT;
    loop {
        match tauri::async_runtime::block_on(stop(app, StopMode::Keep)) {
            Ok(result) => {
                if Path::new(&result.me_path).exists() {
                    notify(
                        app,
                        &format!(
                            "Muninn quit while recording “{}”. The audio is saved; the note is made the next time you open Muninn.",
                            result.title
                        ),
                    );
                }
                return;
            }
            // The user's own Stop got there first, or a start failed: nothing is left to keep.
            Err(AppError::NotRecording) => return,
            Err(AppError::Busy) if Instant::now() < deadline => std::thread::sleep(Duration::from_millis(100)),
            Err(e) => {
                eprintln!("quit: {e}");
                notify(app, &format!("Could not stop the recording before quitting: {e}"));
                return;
            }
        }
    }
}

/// Queues the notes the last session did not finish, and says so.
pub fn resume_pending(app: &AppHandle) {
    let (queued, dropped) = app.state::<AppState>().pipeline.resume();
    for title in queued {
        notify(app, &format!("Finishing the note for “{title}”, interrupted last time."));
    }
    for title in dropped {
        notify(
            app,
            &format!("Gave up on the note for “{title}”. To try again, right-click the Muninn icon: Make a note from a recording."),
        );
    }
}

/// The tray's "Make a note from a recording…": for audio that never got one.
pub fn pick_recording(app: &AppHandle) {
    let mut dialog = app.dialog().file().set_title("Pick a recording (_me.wav)").add_filter("Recording", &["wav"]);
    if let Some(home) = crate::paths::home_dir() {
        dialog = dialog.set_directory(home.join("Meetings/raw"));
    }
    let app = app.clone();
    dialog.pick_file(move |picked| {
        let Some(path) = picked.and_then(|p| p.into_path().ok()) else {
            return;
        };
        let recording_now = app
            .state::<AppState>()
            .recording
            .lock()
            .map_or(true, |g| g.as_ref().is_some_and(|a| pipeline::recording_pair(&path).is_some_and(|p| p.0 == a.me_path())));
        let outcome = match pipeline::recording_pair(&path) {
            Some(_) if recording_now => Err("that recording is still running".to_owned()),
            Some((me, them)) => app
                .state::<AppState>()
                .pipeline
                .reprocess(me, them, SHORTCUT_TITLE.to_owned())
                .map(|_| ())
                .map_err(|e| e.to_string()),
            None => Err("pick the _me.wav of a meeting, with its _them.wav beside it".to_owned()),
        };
        notify(&app, &match outcome {
            Ok(()) => "Making the note from that recording.".to_owned(),
            Err(e) => format!("Could not make a note: {e}"),
        });
    });
}

/// How long the last-moment stop may hold up the exit.
const LAST_STOP_WAIT: Duration = Duration::from_secs(10);

/// `RunEvent::Exit`: the app is leaving and nothing can hold it. A macOS Apple-event Quit (also
/// logout and shutdown) comes straight here, without `ExitRequested`. A recording is still closed
/// and queued, and an unfinished job is left on disk for the next launch.
pub fn on_exit(app: &AppHandle) {
    let Some(state) = app.try_state::<AppState>() else {
        return;
    };
    let active = state.recording.lock().ok().and_then(|mut g| g.take());
    let was_recording = active.is_some();
    if let Some(active) = active {
        let (done_tx, done_rx) = std::sync::mpsc::channel();
        let app = app.clone();
        // Off the main thread, so a stop that waits for it cannot hang the quit.
        let spawned = std::thread::Builder::new().name("exit-stop".to_owned()).spawn(move || {
            keep_at_exit(&app, active);
            let _ = done_tx.send(());
        });
        match spawned {
            Ok(_) => {
                let _ = done_rx.recv_timeout(LAST_STOP_WAIT);
            }
            Err(e) => eprintln!("quit: could not stop the recording: {e}"),
        }
    }
    let working = state.pipeline.quitting();
    // A Start or Stop still in flight: its recording is in the journal already. Waiting for it
    // here could deadlock (it needs the main thread).
    let stopping = state.busy.is_set();
    if working || stopping {
        notify(app, "Muninn quit while making a note. It is made the next time you open Muninn.");
    }
    if working || stopping || was_recording {
        // The notification is sent from a task that needs a moment.
        std::thread::sleep(Duration::from_millis(500));
        // `exit()` would destroy ONNX Runtime's and ggml's globals under the running job and abort
        // (2026-12-21). `_exit` leaves without running them.
        // SAFETY: no arguments to get wrong; it never returns.
        unsafe { _exit(0) }
    }
}

extern "C" {
    fn _exit(code: i32) -> !;
}

/// Closes the files of the running recording and queues its note (which the journal keeps).
/// An in-person recording with a yes heard is only closed (it is in the journal already); without
/// one it is deleted, as on Stop.
fn keep_at_exit(app: &AppHandle, active: Active) {
    let kind = active.kind();
    let session_id = active.id();
    let comment_target = active.comment_target().map(Path::to_path_buf);
    let state = app.state::<AppState>();
    let live = state.live.lock().unwrap_or_else(std::sync::PoisonError::into_inner).take();
    if let Some(live) = &live {
        live.signal();
    }
    if kind == SessionKind::InPerson {
        let refused = state.in_person.lock().unwrap_or_else(std::sync::PoisonError::into_inner).refuse_at_quit(session_id);
        if let Some(why) = refused {
            let me_path = active.me_path().to_path_buf();
            state.pipeline.forget(&me_path);
            if let Err(e) = active.finish(StopMode::Discard) {
                eprintln!("quit: {e}");
            }
            // Also when the recorder failed to: nobody agreed to this audio. Mic only, one track.
            consent::discard_audio(app, &me_path, &me_path);
            return notify(app, &why);
        }
    }
    let result = match active.finish(StopMode::Keep) {
        Ok(result) => result,
        Err(e) => return eprintln!("quit: {e}"),
    };
    let job_kind = match (kind, comment_target) {
        (SessionKind::Meeting, _) => JobKind::Meeting,
        (SessionKind::Idea, _) => JobKind::Idea,
        (SessionKind::Clip, Some(note_path)) => JobKind::Comment { note_path },
        _ => return,
    };
    let me_path = PathBuf::from(&result.me_path);
    if kind == SessionKind::Meeting {
        state.pipeline.set_invited(me_path.clone(), take_invited(session_id));
        state.pipeline.set_nudges(me_path.clone(), state.live_ask.nudge_leads());
    }
    match DateTime::parse_from_rfc3339(&result.started_at) {
        Ok(started) => {
            let them = PathBuf::from(&result.them_path);
            if let Err(e) =
                state.pipeline.enqueue(job_kind, result.title, started, result.duration_ms, me_path, them)
            {
                eprintln!("quit: {e}");
            }
        }
        Err(e) => eprintln!("quit: bad start time {}: {e}", result.started_at),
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
    #[test]
    fn a_second_shortcut_press_within_the_debounce_is_ignored() {
        use std::time::{Duration, Instant};
        let t0 = Instant::now();
        assert!(!super::toggle_too_soon(None, t0), "the first press always counts");
        assert!(
            super::toggle_too_soon(Some(t0), t0 + Duration::from_millis(900)),
            "a 0.9 s double fire must not stop the recording"
        );
        assert!(!super::toggle_too_soon(Some(t0), t0 + super::TOGGLE_DEBOUNCE), "a deliberate stop after 1.5 s works");
        assert!(!super::toggle_too_soon(Some(t0), t0 + Duration::from_secs(60)));
    }

    #[test]
    fn a_scoped_stop_never_takes_another_session() {
        // E1: the consent watcher and the clip timer stop only their own session.
        use super::may_stop;
        assert!(may_stop(Some(3), None), "an unscoped stop takes whatever runs");
        assert!(may_stop(Some(3), Some(3)));
        assert!(!may_stop(Some(4), Some(3)), "a newer recording is not theirs");
        assert!(!may_stop(None, Some(3)));
        assert!(!may_stop(None, None));
    }

    use super::*;

    #[test]
    fn idle_starts_recording_stops_and_busy_refuses() {
        assert_eq!(decide(false, false), Toggle::Start);
        assert_eq!(decide(true, false), Toggle::Stop);
        assert_eq!(decide(false, true), Toggle::Refuse);
        assert_eq!(decide(true, true), Toggle::Refuse);
    }

    #[test]
    fn a_recording_takes_its_own_invited_names_once_and_drops_older_ones() {
        // Session ids far above anything another test uses, since the map is shared.
        let (old, mine, newer) = (4_000_000_001, 4_000_000_002, 4_000_000_003);
        {
            let mut map = INVITED.lock().unwrap();
            map.push((old, vec!["Ana".to_owned()]));
            map.push((mine, vec!["Nevena Petrović".to_owned()]));
            map.push((newer, vec!["Marko".to_owned()]));
        }
        assert_eq!(peek_invited(mine), ["Nevena Petrović"], "peek does not take");
        note_live_key("CmdOrCtrl+Shift+J".to_owned());
        assert_eq!(take_live_key().as_deref(), Some("CmdOrCtrl+Shift+J"), "the key that was registered");
        assert!(take_live_key().is_none(), "taken once");
        keep_event(mine, "evt-1".to_owned());
        assert_eq!(peek_event(mine).as_deref(), Some("evt-1"));
        assert!(peek_event(mine + 1).is_none(), "another recording has no event");
        assert_eq!(take_invited(mine), ["Nevena Petrović"]);
        assert!(take_invited(mine).is_empty(), "taken once");
        assert!(take_invited(old).is_empty(), "an older recording's names go with it");
        assert_eq!(take_invited(newer), ["Marko"]);
        assert!(take_invited(4_000_000_099).is_empty(), "no event: no names");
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

    // A4+B1: before the fix there was no ExitRequested handler, so every quit exited at once,
    // recording or not (the equivalent of `Exit` for every input).
    #[test]
    fn a_quit_while_recording_stops_first_and_a_second_quit_waits() {
        assert_eq!(decide_exit(false, false), ExitStep::Exit);
        assert_eq!(decide_exit(true, false), ExitStep::StopThenExit);
        assert_eq!(decide_exit(true, true), ExitStep::Wait);
        assert_eq!(decide_exit(false, true), ExitStep::Wait);
    }

    fn result(kind: SessionKind) -> RecordingResult {
        RecordingResult {
            kind,
            title: "T".to_owned(),
            started_at: "2026-11-19T09:00:00+01:00".to_owned(),
            me_path: "/raw/a_me.wav".to_owned(),
            them_path: "/raw/a_them.wav".to_owned(),
            duration_ms: 1000,
            xruns: 0,
            me_gaps: 0,
            them_gaps: 0,
            me_frames: 16_000,
            them_frames: 16_000,
            mic_device: "Mic".to_owned(),
            mic_channels: 1,
            mic_channel_peaks: vec![],
            problem: None,
        }
    }

    // A12+B2 (stop side): before the fix `enqueue(...)?` turned a dead pipeline into an `Err`,
    // and the `RecordingResult` with both paths was dropped.
    #[test]
    fn a_failed_enqueue_still_returns_the_recording_and_says_where_the_audio_is() {
        let gone = || Err(AppError::Internal { message: "pipeline worker is gone".to_owned() });
        let r = queue_note(result(SessionKind::Meeting), SessionKind::Meeting, |_| gone());
        assert_eq!(r.me_path, "/raw/a_me.wav");
        let problem = r.problem.unwrap();
        assert!(problem.contains("/raw/a_me.wav") && problem.contains("/raw/a_them.wav"), "{problem}");
        assert!(problem.contains("pipeline worker is gone"), "{problem}");

        // A mic-only recording names only the file that exists; an earlier problem is kept.
        let mut idea = result(SessionKind::Idea);
        idea.problem = Some("Earlier.".to_owned());
        let problem = queue_note(idea, SessionKind::Idea, |_| gone()).problem.unwrap();
        assert!(problem.starts_with("Earlier. "), "{problem}");
        assert!(!problem.contains("a_them.wav"), "{problem}");

        let ok = queue_note(result(SessionKind::Meeting), SessionKind::Meeting, |_| Ok(7));
        assert!(ok.problem.is_none());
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
