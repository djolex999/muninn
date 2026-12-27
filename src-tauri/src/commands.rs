use std::path::{Path, PathBuf};

use serde::Serialize;
use specta::Type;
use tauri::{AppHandle, State};
use tauri_plugin_autostart::ManagerExt;
use tauri_plugin_dialog::DialogExt;

use crate::capture::input::{self, InputDevice};
use crate::capture::session::{RecordingResult, RecordingStatus, SessionKind, StopMode};
use crate::consent::{self, InPersonStatus};
use crate::controller::{self, StartInfo};
use crate::error::AppError;
use crate::shortcut;
use crate::keychain;
use crate::models::{self, ModelsStatus};
use crate::notepad::{NoteLine, Tag};
use crate::capture::session::raw_dir;
use crate::meetings;
use crate::notes;
use crate::pipeline::{self, JobKind, PipelineUpdate};
use crate::settings::Settings;
use crate::state::AppState;
use crate::huginn::{self, RerunResult, SuggestSection, Suggestions};
use crate::reminders;
use crate::voice_store;
use crate::watch;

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

/// Which OS the app runs on, for the few places where the UI differs (Settings' calendar row).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Type)]
#[serde(rename_all = "lowercase")]
pub enum AppPlatform {
    Macos,
    Windows,
    Other,
}

#[tauri::command]
#[specta::specta]
pub fn app_platform() -> AppPlatform {
    if cfg!(target_os = "macos") {
        AppPlatform::Macos
    } else if cfg!(windows) {
        AppPlatform::Windows
    } else {
        AppPlatform::Other
    }
}

fn lock_err<T>(_: std::sync::PoisonError<T>) -> AppError {
    AppError::Internal {
        message: "state lock poisoned".to_owned(),
    }
}

/// Starts recording (shared with the global shortcut, see `controller`).
#[tauri::command]
#[specta::specta]
pub async fn start_recording(app: AppHandle, title: String) -> Result<StartInfo, AppError> {
    controller::start(&app, title).await
}

/// Starts a mic-only idea recording (the popover's "Record idea"; stop with `stop_recording`).
#[tauri::command]
#[specta::specta]
pub async fn start_idea(app: AppHandle) -> Result<StartInfo, AppError> {
    controller::start_idea(&app).await
}

/// Starts an in-person recording (mic only). Consent is checked at 20 s; no yes, no recording.
#[tauri::command]
#[specta::specta]
pub async fn start_in_person(app: AppHandle, title: String) -> Result<StartInfo, AppError> {
    controller::start_in_person(&app, title).await
}

/// The consent sentence and state of the in-person screen (a re-created popover resyncs here).
#[tauri::command]
#[specta::specta]
pub fn in_person_status(state: State<'_, AppState>) -> InPersonStatus {
    let run = state.in_person.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    InPersonStatus {
        sentence: consent::consent_sentence(&state.settings_snapshot()),
        consent: run.consent.clone(),
        mail_after: run.mail_after,
    }
}

/// "Check now": runs the consent check without waiting for 20 s. Offered from 8 s.
#[tauri::command]
#[specta::specta]
pub fn consent_check_now(state: State<'_, AppState>) -> Result<(), AppError> {
    let (elapsed, id) = {
        let guard = state.recording.lock().map_err(lock_err)?;
        let active = guard.as_ref().ok_or(AppError::NotRecording)?;
        if active.kind() != SessionKind::InPerson {
            return Err(AppError::NotRecording);
        }
        (active.elapsed_ms(), active.id())
    };
    if elapsed < consent::CHECK_NOW_FROM_MS {
        return Err(AppError::Capture {
            message: "give the answer a few seconds first".to_owned(),
        });
    }
    let mut run = state.in_person.lock().map_err(lock_err)?;
    if run.id == id {
        run.check_now = true;
    }
    Ok(())
}

/// The "Send summary to attendees after" switch: opens a mail draft once the note is done.
#[tauri::command]
#[specta::specta]
pub fn set_mail_after(state: State<'_, AppState>, on: bool) -> Result<(), AppError> {
    state.in_person.lock().map_err(lock_err)?.mail_after = on;
    Ok(())
}

/// Records a 10 s voice comment for a moment note; it stops itself and is appended to the note.
#[tauri::command]
#[specta::specta]
pub async fn start_voice_comment(app: AppHandle, note_path: String) -> Result<StartInfo, AppError> {
    controller::start_voice_comment(&app, PathBuf::from(note_path)).await
}

/// Stops, closes both WAVs and queues the note pipeline (progress arrives as `PipelineUpdate`).
#[tauri::command]
#[specta::specta]
pub async fn stop_recording(app: AppHandle) -> Result<RecordingResult, AppError> {
    controller::stop(&app, StopMode::Keep).await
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

/// What `reprocess_note` would run, or why it cannot.
// Short-lived; only over clippy's size limit with Windows' larger PathBuf.
#[allow(clippy::large_enum_variant)]
enum ReprocessPlan {
    Ready {
        old: PathBuf,
        title: String,
        kind: JobKind,
        me: PathBuf,
        them: PathBuf,
    },
    Blocked(String),
}

/// Finds the raw WAVs of a finished meeting note (from its own `date`) and the job to run again.
fn reprocess_plan(notes_dir: &Path, raw_dir: &Path, path: &Path) -> Result<ReprocessPlan, AppError> {
    let old = huginn::note_inside(notes_dir, path)?;
    let note = notes::parse_note_loose(
        &std::fs::read_to_string(&old).map_err(|e| AppError::io(format!("{}: {e}", old.display())))?,
    )?;
    if note.meta.kind != "meeting" {
        return Ok(ReprocessPlan::Blocked("Only meeting notes can be reprocessed".to_owned()));
    }
    let Some(started) = meetings::parse_date(&note.meta.date) else {
        return Ok(ReprocessPlan::Blocked("The note has no readable date".to_owned()));
    };
    let Some((me, them)) = pipeline::find_raw_wavs(raw_dir, started) else {
        let why = if note.meta.audio_deleted { "Audio was deleted" } else { "Recording not found" };
        return Ok(ReprocessPlan::Blocked(why.to_owned()));
    };
    let kind = if note.meta.mode.as_deref() == Some("in_person") {
        JobKind::InPerson {
            consent_at: note.meta.consent_at.clone().unwrap_or_default(),
            mail_after: false,
        }
    } else {
        JobKind::Meeting
    };
    let title = meetings::title_of(&note, &old);
    Ok(ReprocessPlan::Ready { old, title, kind, me, them })
}

/// Why the Reprocess button is disabled for this note (`None`: it can run).
#[tauri::command]
#[specta::specta]
pub async fn reprocess_blocked_reason(
    state: State<'_, AppState>,
    path: String,
) -> Result<Option<String>, AppError> {
    let dir = state.settings_snapshot().notes_dir()?;
    meetings::blocking(move || {
        Ok(match reprocess_plan(&dir, &raw_dir()?, Path::new(&path))? {
            ReprocessPlan::Ready { .. } => None,
            ReprocessPlan::Blocked(why) => Some(why),
        })
    })
    .await
}

/// Transcribes and summarizes a finished meeting again from its raw recording, under its current
/// title. When the job finishes, the new note replaces this one (see `notes::replace_note`); if it
/// fails or is cancelled, this note is untouched. Progress arrives as `PipelineUpdate`.
#[tauri::command]
#[specta::specta]
pub async fn reprocess_note(state: State<'_, AppState>, path: String) -> Result<(), AppError> {
    let dir = state.settings_snapshot().notes_dir()?;
    let plan = meetings::blocking(move || reprocess_plan(&dir, &raw_dir()?, Path::new(&path))).await?;
    match plan {
        ReprocessPlan::Ready { old, title, kind, me, them } => {
            state.pipeline.replace_note(old, me, them, title, kind).map(|_| ())
        }
        ReprocessPlan::Blocked(message) => Err(AppError::Note { message }),
    }
}

/// Opens the macOS print dialog for the calling window ("Save as PDF" is in it). The page's print
/// CSS limits the output to the note. `window.print()` does nothing in this webview.
#[tauri::command]
#[specta::specta]
pub fn print_note(window: tauri::WebviewWindow, title: String) -> Result<(), AppError> {
    // The macOS print dialog suggests the WINDOW title as the PDF name, not document.title.
    // The title stays in the title bar until the next print or the window is reopened.
    let title = crate::notes::clean_title(&title);
    if let Err(e) = window.set_title(&title) {
        eprintln!("could not set the window title for printing: {e}");
    }
    window.print().map_err(|e| AppError::io(format!("could not open the print dialog: {e}")))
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

/// One tiny request with the stored Claude key, so a wrong key shows up at setup and not after the
/// first meeting. Costs a few tokens. The key never leaves Rust; only the outcome does.
#[tauri::command]
#[specta::specta]
pub async fn test_claude_key(state: State<'_, AppState>) -> Result<(), AppError> {
    let mut settings = state.settings_snapshot();
    settings.summarizer = crate::settings::Summarizer::Claude;
    huginn::complete(&settings, &keychain::get_key, "Reply with the single word OK.", "ping")
        .await
        .map(|_| ())
}

/// The System Settings pages a permission problem sends the user to.
#[derive(Debug, Clone, Copy, serde::Deserialize, Type)]
pub enum PrivacyPane {
    Microphone,
    SystemAudio,
    Calendar,
}

impl PrivacyPane {
    #[cfg(target_os = "macos")]
    fn url(self) -> &'static str {
        match self {
            Self::Microphone => "x-apple.systempreferences:com.apple.preference.security?Privacy_Microphone",
            Self::SystemAudio => "x-apple.systempreferences:com.apple.preference.security?Privacy_AudioCapture",
            Self::Calendar => "x-apple.systempreferences:com.apple.preference.security?Privacy_Calendars",
        }
    }

    #[cfg(windows)]
    fn url(self) -> &'static str {
        match self {
            Self::Microphone | Self::SystemAudio => "ms-settings:privacy-microphone",
            Self::Calendar => "ms-settings:privacy-calendar",
        }
    }
}

/// Opens the matching privacy page of System Settings. A fixed list, never a caller's URL.
#[tauri::command]
#[specta::specta]
pub fn open_privacy_pane(pane: PrivacyPane) -> Result<(), AppError> {
    #[cfg(target_os = "macos")]
    let status = std::process::Command::new("open").arg(pane.url()).status();
    #[cfg(windows)]
    let status = std::process::Command::new("cmd").args(["/C", "start", "", pane.url()]).status();
    #[cfg(not(any(target_os = "macos", windows)))]
    let status: std::io::Result<std::process::ExitStatus> = {
        let _ = pane;
        Err(std::io::Error::other("not supported on this system"))
    };
    match status {
        Ok(s) if s.success() => Ok(()),
        Ok(s) => Err(AppError::io(format!("could not open System Settings ({s})"))),
        Err(e) => Err(AppError::io(format!("could not open System Settings: {e}"))),
    }
}

/// Stores the Speechmatics key (cloud live transcript) in the Keychain; never returned.
#[tauri::command]
#[specta::specta]
pub async fn set_speechmatics_key(key: String) -> Result<(), AppError> {
    let key = key.trim().to_owned();
    if key.is_empty() {
        return Err(AppError::Keychain { message: "the Speechmatics key must not be empty".to_owned() });
    }
    blocking(move || keychain::set_speechmatics_key(&key)).await
}

#[tauri::command]
#[specta::specta]
pub async fn has_speechmatics_key() -> Result<bool, AppError> {
    blocking(|| keychain::get_speechmatics_key().map(|k| k.is_some_and(|k| !k.trim().is_empty()))).await
}

#[tauri::command]
#[specta::specta]
pub async fn clear_speechmatics_key() -> Result<(), AppError> {
    blocking(keychain::clear_speechmatics_key).await
}

/// Summarizes the transcript stored in the note again and replaces the note's summary. On
/// failure the note is untouched and the error is returned. `template` (M25) is the one the user
/// picked in the note view; without it the note's own template is used.
#[tauri::command]
#[specta::specta]
pub async fn rerun_summary(
    app: tauri::AppHandle,
    state: State<'_, AppState>,
    note_path: String,
    template: Option<huginn::Template>,
) -> Result<RerunResult, AppError> {
    let settings = state.settings_snapshot();
    let huginn_dir = huginn::sidecar_dir(&app)?;
    // The key is read only when the engine is Claude. That read may block this worker thread
    // on a Keychain prompt; the other runtime threads keep running.
    let (done, renamed) =
        huginn::rerun(&settings, &keychain::get_key, &PathBuf::from(note_path), &huginn_dir, template, &|p| {
            state.pipeline.is_replacing(p)
        })
        .await?;
    if let Some(renamed) = renamed {
        // The summary and the title are saved: a problem here must not read as a failed rerun.
        if let Err(e) = crate::meetings::follow_rename(&app, renamed).await {
            eprintln!("title: {e}");
        }
    }
    Ok(done)
}

/// Huginn's suggestions for the empty sections of a note. Read-only: the note is not touched.
#[tauri::command]
#[specta::specta]
pub async fn suggest_for_note(
    app: AppHandle,
    state: State<'_, AppState>,
    path: String,
) -> Result<Suggestions, AppError> {
    let settings = state.settings_snapshot();
    // No app data dir only means no live leads; the suggestions still run.
    let nudges = huginn::nudge_dir(&app).ok();
    huginn::suggest_for_note(&settings, &keychain::get_key, &PathBuf::from(path), nudges.as_deref()).await
}

/// "Ask Muninn": one question over all notes. The notes are found in the index (no model), then
/// the engine in settings answers from them and cites the numbered notes. Nothing is written.
#[tauri::command]
#[specta::specta]
pub async fn ask_muninn(
    app: AppHandle,
    state: State<'_, AppState>,
    question: String,
) -> Result<huginn::Answer, AppError> {
    let question = question.trim().to_owned();
    if question.is_empty() {
        return Err(AppError::Note {
            message: "type a question first".to_owned(),
        });
    }
    let settings = state.settings_snapshot();
    let today = crate::queries::belgrade_today();
    let q = question.clone();
    let context = blocking(move || {
        crate::queries::ask_context_in(&crate::queries::open_index(&app)?, &q, today)
    })
    .await?;
    huginn::ask(&settings, &keychain::get_key, &question, &context, today).await
}

/// Adds one accepted suggestion to its section of the note, marked `(predlog)`.
#[tauri::command]
#[specta::specta]
pub async fn accept_suggestion(
    state: State<'_, AppState>,
    path: String,
    section: SuggestSection,
    text: String,
) -> Result<(), AppError> {
    let dir = state.settings_snapshot().notes_dir()?;
    blocking(move || huginn::accept_suggestion(&dir, &PathBuf::from(path), section, &text)).await
}

/// What the note view needs to rename a voice (M26): the labels that have a fingerprint (only
/// those get "Remember this voice"), and the name suggestions: the invite's, then remembered ones.
#[derive(Debug, Serialize, Type)]
pub struct VoiceRenameInfo {
    pub fingerprinted: Vec<String>,
    pub invited: Vec<String>,
    pub remembered: Vec<String>,
    /// M27: a remembered name for a voice still called `Osoba N`. One click accepts it.
    pub suggested: Vec<VoiceSuggestion>,
}

/// "Osoba 3 might be Nevena". The score is not sent: it is a hint, not a number to read.
#[derive(Debug, Serialize, Type)]
pub struct VoiceSuggestion {
    pub label: String,
    pub name: String,
}

#[tauri::command]
#[specta::specta]
pub async fn voice_rename_info(
    app: AppHandle,
    state: State<'_, AppState>,
    note_path: String,
) -> Result<VoiceRenameInfo, AppError> {
    let dir = state.settings_snapshot().notes_dir()?;
    blocking(move || {
        let note = notes::read_note(&huginn::note_inside(&dir, Path::new(&note_path))?)?;
        let saved = voice_store::read_note_voices(&voice_store::sidecar_dir(&app)?, &note.meta.id);
        // A broken voices.json only costs the suggestions here; remembering reports it.
        let (remembered, suggested) = match voice_store::Store::load(&voice_store::store_path(&app)?) {
            Ok(store) => {
                let suggested = saved
                    .as_ref()
                    .map(|s| voice_store::suggestions_for_note(&store, &note.meta.id, s))
                    .unwrap_or_default()
                    .into_iter()
                    .map(|s| VoiceSuggestion {
                        label: voice_store::label_in_note(&note.meta.people, &format!("Osoba {}", s.voice)),
                        name: s.name,
                    })
                    .collect();
                (store.names(), suggested)
            }
            Err(e) => {
                eprintln!("{e}");
                (Vec::new(), Vec::new())
            }
        };
        let fingerprinted = saved
            .map(|v| v.voices.into_values().map(|v| voice_store::label_in_note(&note.meta.people, &v.label)).collect())
            .unwrap_or_default();
        Ok(VoiceRenameInfo { fingerprinted, invited: note.meta.invited, remembered, suggested })
    })
    .await
}

/// Renames a separated voice across the note (`Osoba 3` to `Nevena`, see `notes::rename_voice`),
/// then its label in the voice sidecar. With `remember` the call's fingerprint is kept under the
/// new name; without it, this call's sample of the voice is dropped from the remembered voices.
/// `merge`: the name is another voice of this note, and both are one person.
#[tauri::command]
#[specta::specta]
pub async fn rename_voice(
    app: AppHandle,
    state: State<'_, AppState>,
    note_path: String,
    from: String,
    to: String,
    remember: bool,
    merge: bool,
) -> Result<(), AppError> {
    let dir = state.settings_snapshot().notes_dir()?;
    blocking(move || {
        let path = huginn::note_inside(&dir, Path::new(&note_path))?;
        let done = notes::rename_voice(&path, &from, &to, merge, Some(&huginn::sidecar_dir(&app)?))?;
        crate::index::reindex_file(&crate::queries::open_index(&app)?, &path)?;
        let voices_dir = voice_store::sidecar_dir(&app)?;
        let kept = voice_store::relabel(&voices_dir, &done.id, from.trim(), &done.to, merge)
            .and_then(|found| {
                if found.is_empty() {
                    return Ok(());
                }
                voice_store::update(&voice_store::store_path(&app)?, |s| {
                    for (voice, embedding) in found {
                        if remember {
                            s.remember(&done.to, &done.id, voice, embedding);
                        } else {
                            s.forget_sample(&done.id, voice);
                        }
                    }
                })
            });
        kept.map_err(|e| AppError::Internal {
            message: format!("the note now says {}, but the voice could not be remembered: {e}", done.to),
        })
    })
    .await
}

/// The (x) on a name suggestion (M27): that voice of this note is not suggested again.
#[tauri::command]
#[specta::specta]
pub async fn dismiss_voice_suggestion(
    app: AppHandle,
    state: State<'_, AppState>,
    note_path: String,
    label: String,
) -> Result<(), AppError> {
    let dir = state.settings_snapshot().notes_dir()?;
    blocking(move || {
        let note = notes::read_note(&huginn::note_inside(&dir, Path::new(&note_path))?)?;
        let saved = voice_store::read_note_voices(&voice_store::sidecar_dir(&app)?, &note.meta.id);
        // No fingerprint for that label: nothing was suggested, nothing to hide.
        if let Some((voice, _)) = saved.as_ref().and_then(|s| s.by_label(&label)) {
            voice_store::update(&voice_store::store_path(&app)?, |s| s.dismiss(&note.meta.id, voice))?;
        }
        Ok(())
    })
    .await
}

/// Settings > Remembered voices.
#[tauri::command]
#[specta::specta]
pub async fn remembered_voices(app: AppHandle) -> Result<Vec<voice_store::RememberedVoice>, AppError> {
    blocking(move || Ok(voice_store::Store::load(&voice_store::store_path(&app)?)?.summary())).await
}

/// Forgets a remembered person and all their fingerprints.
#[tauri::command]
#[specta::specta]
pub async fn forget_voice(app: AppHandle, name: String) -> Result<(), AppError> {
    blocking(move || {
        voice_store::update(&voice_store::store_path(&app)?, |s| s.forget(&name)).map(|_| ())
    })
    .await
}

// ---------- Apple Reminders (M29) ----------

/// A note read for Reminders: its id, title, date and parsed actions.
struct ReminderNote {
    id: String,
    title: String,
    date: chrono::NaiveDate,
    actions: Vec<crate::actions::Action>,
}

fn read_reminder_note(notes_dir: &Path, note_path: &str) -> Result<ReminderNote, AppError> {
    let path = huginn::note_inside(notes_dir, Path::new(note_path))?;
    let text = std::fs::read_to_string(&path).map_err(|e| AppError::io(format!("{}: {e}", path.display())))?;
    let note = notes::parse_note_loose(&text)?;
    Ok(ReminderNote {
        id: note.meta.id.clone(),
        title: meetings::title_of(&note, &path),
        date: meetings::date_of(&note, &path).date_naive(),
        actions: crate::actions::parse_actions(&text),
    })
}

/// Makes sure Reminders access is granted, asking once when it was never asked. Returns the state.
fn ensure_reminders_access() -> Result<crate::calendar::CalAuth, AppError> {
    match reminders::authorization() {
        crate::calendar::CalAuth::NotDetermined => reminders::request_access(),
        other => Ok(other),
    }
}

/// Current Reminders access, for the Settings row.
#[tauri::command]
#[specta::specta]
pub fn reminders_status() -> crate::calendar::CalAuth {
    reminders::authorization()
}

/// The "Connect Reminders" button: asks for access when it was never asked, and waits for the
/// answer. Returns the access state after asking.
#[tauri::command]
#[specta::specta]
pub async fn connect_reminders() -> Result<crate::calendar::CalAuth, AppError> {
    blocking(ensure_reminders_access).await
}

/// Which open `Ja:` actions of these notes are already in Reminders, as `(note_path, line_no)`.
#[derive(Debug, Clone, Serialize, Type)]
pub struct SentAction {
    pub note_path: String,
    pub line_no: u32,
}

#[tauri::command]
#[specta::specta]
pub async fn reminders_sent(
    app: AppHandle,
    state: State<'_, AppState>,
    note_paths: Vec<String>,
) -> Result<Vec<SentAction>, AppError> {
    let dir = state.settings_snapshot().notes_dir()?;
    blocking(move || {
        let store = reminders::store_path(&app)?;
        let mut out = Vec::new();
        for note_path in note_paths {
            let note = read_reminder_note(&dir, &note_path)?;
            for line_no in reminders::already_sent(&store, &note.id, &note.actions)? {
                out.push(SentAction { note_path: note_path.clone(), line_no });
            }
        }
        Ok(out)
    })
    .await
}

/// Sends one open `Ja:` action to Reminders. A second click on the same action adds nothing and
/// reports `already_there`. Asks for access the first time.
#[tauri::command]
#[specta::specta]
pub async fn add_to_reminders(
    app: AppHandle,
    state: State<'_, AppState>,
    note_path: String,
    line_no: u32,
) -> Result<reminders::AddReport, AppError> {
    let dir = state.settings_snapshot().notes_dir()?;
    blocking(move || {
        let note = read_reminder_note(&dir, &note_path)?;
        let action = note
            .actions
            .iter()
            .find(|a| a.line_no == line_no)
            .ok_or(AppError::StaleAction)?;
        if !reminders::qualifies(action) {
            return Err(AppError::Note {
                message: "Only an open action of yours (Ja:) can go to Reminders".to_owned(),
            });
        }
        send_to_reminders(&app, &note, &[action])
    })
    .await
}

/// Sends every open `Ja:` action of a note that is not in Reminders yet.
#[tauri::command]
#[specta::specta]
pub async fn add_all_to_reminders(
    app: AppHandle,
    state: State<'_, AppState>,
    note_path: String,
) -> Result<reminders::AddReport, AppError> {
    let dir = state.settings_snapshot().notes_dir()?;
    blocking(move || {
        let note = read_reminder_note(&dir, &note_path)?;
        let mine: Vec<&crate::actions::Action> = note.actions.iter().filter(|a| reminders::qualifies(a)).collect();
        send_to_reminders(&app, &note, &mine)
    })
    .await
}

fn send_to_reminders(
    app: &AppHandle,
    note: &ReminderNote,
    actions: &[&crate::actions::Action],
) -> Result<reminders::AddReport, AppError> {
    let access = ensure_reminders_access()?;
    if access != crate::calendar::CalAuth::Authorized {
        return Ok(reminders::AddReport { access, added: 0, already_there: 0 });
    }
    let (added, already_there) =
        reminders::send_actions(&reminders::store_path(app)?, &note.id, &note.title, note.date, actions, reminders::add)?;
    Ok(reminders::AddReport { access, added, already_there })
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

/// Adds or edits one notepad line of the running recording. The line's time is when Rust first
/// sees its `id`; later edits keep it. Empty text on an unseen id is ignored, and a known line
/// whose text becomes empty is removed.
#[tauri::command]
#[specta::specta]
pub fn notepad_upsert_line(
    state: State<'_, AppState>,
    id: String,
    text: String,
    tag: Option<Tag>,
) -> Result<(), AppError> {
    state.with_notepad(|pad, now_ms| pad.upsert(&id, &text, tag, now_ms))
}

#[tauri::command]
#[specta::specta]
pub fn notepad_remove_line(state: State<'_, AppState>, id: String) -> Result<(), AppError> {
    state.with_notepad(|pad, _| pad.remove(&id))
}

/// Marks the current moment, the same as the global shortcut.
#[tauri::command]
#[specta::specta]
pub async fn notepad_add_moment(app: AppHandle) -> Result<NoteLine, AppError> {
    blocking(move || controller::add_moment(&app)).await
}

/// All lines so far, so a re-opened window restores its state.
#[tauri::command]
#[specta::specta]
pub fn notepad_lines(state: State<'_, AppState>) -> Result<Vec<NoteLine>, AppError> {
    state.with_notepad(|pad, _| Ok(pad.lines().to_vec()))
}

/// The live transcript so far (empty when live is off or nothing records), so a re-opened
/// notepad restores the drawer.
#[tauri::command]
#[specta::specta]
pub fn live_lines(state: State<'_, AppState>) -> Result<Vec<crate::live::worker::LiveLine>, AppError> {
    Ok(state.live.lock().map_err(lock_err)?.as_ref().map(|h| h.buffer().all()).unwrap_or_default())
}

/// Which live transcript runs and what the cloud one has cost so far.
#[tauri::command]
#[specta::specta]
pub fn live_status(state: State<'_, AppState>) -> Result<Option<crate::live::LiveStatus>, AppError> {
    Ok(state.live.lock().map_err(lock_err)?.as_ref().map(crate::live::LiveRun::status))
}

/// Turns the live transcript on or off: saves the setting and starts or stops it for the meeting
/// that records now.
#[tauri::command]
#[specta::specta]
pub async fn set_live_transcript(app: AppHandle, on: bool) -> Result<(), AppError> {
    blocking(move || {
        let state = tauri::Manager::state::<AppState>(&app);
        let mut new = state.settings_snapshot();
        new.live_transcript = on;
        new.save(&app)?;
        *state.settings.lock().map_err(lock_err)? = new.clone();
        if !on {
            let handle = state.live.lock().map_err(lock_err)?.take();
            if let Some(h) = handle {
                h.stop();
            }
            return Ok(());
        }
        // Check and start under one lock: two quick toggles never start two threads.
        let mut slot = state.live.lock().map_err(lock_err)?;
        if slot.is_some() {
            return Ok(());
        }
        let inputs = state
            .recording
            .lock()
            .map_err(lock_err)?
            .as_ref()
            .filter(|a| a.kind() == crate::capture::session::SessionKind::Meeting)
            .map(|a| (a.me_path().to_path_buf(), a.clock()));
        if let Some((me, clock)) = inputs {
            match crate::live::start(&app, me, clock, &new) {
                Ok(handle) => *slot = Some(handle),
                Err(e) => eprintln!("live transcript not started: {e}"),
            }
        }
        Ok(())
    })
    .await
}

/// The brief of the calendar event this meeting recording belongs to, for the live notepad.
#[tauri::command]
#[specta::specta]
pub async fn current_brief(app: AppHandle) -> Result<Option<crate::brief::Brief>, AppError> {
    blocking(move || crate::live::ask::current_brief(&app)).await
}

/// Huginn's answers and cost so far in this recording, for a notepad opened mid-call.
#[tauri::command]
#[specta::specta]
pub fn live_huginn_state(state: State<'_, AppState>) -> crate::live::ask::LiveHuginnState {
    state.live_ask.snapshot(&state.settings_snapshot().claude_model)
}

/// Asks Huginn now (the notepad's Huginn / "What did I miss?" buttons; ⌘⇧J does the same).
#[tauri::command]
#[specta::specta]
pub async fn huginn_live(app: AppHandle, wants_catch_up: bool) -> Result<crate::huginn::LiveAnswer, AppError> {
    crate::live::ask::ask(app, wants_catch_up).await
}

/// One message to Huginn from the chat window; returns his answer.
#[tauri::command]
#[specta::specta]
pub async fn huginn_chat(app: AppHandle, question: String) -> Result<crate::huginn::ChatTurn, AppError> {
    crate::live::ask::chat(app, question).await
}

/// Huginn looks at the call on his own (Auto in the Huginn window); true when he said something.
#[tauri::command]
#[specta::specta]
pub async fn huginn_nudge(app: AppHandle) -> Result<bool, AppError> {
    crate::live::ask::nudge(app).await
}

/// The Answer questions / Catch asks switches of this recording.
#[tauri::command]
#[specta::specta]
pub fn huginn_toggles(state: State<'_, AppState>) -> crate::live::ask::LiveToggles {
    state.live_ask.toggles()
}

/// Sets both switches for this recording; returns what is now set.
#[tauri::command]
#[specta::specta]
pub fn set_huginn_toggles(state: State<'_, AppState>, toggles: crate::live::ask::LiveToggles) -> crate::live::ask::LiveToggles {
    state.live_ask.set_toggles(toggles);
    state.live_ask.toggles()
}

/// The Huginn window tells Rust whether Auto is on, so a new line from the other side only starts
/// a look while it is.
#[tauri::command]
#[specta::specta]
pub fn set_huginn_auto(state: State<'_, AppState>, on: bool) {
    state.live_ask.set_auto(on);
}

/// The chat so far (a window opened mid-call restores it).
#[tauri::command]
#[specta::specta]
pub fn huginn_chat_state(state: State<'_, AppState>) -> crate::live::ask::LiveChat {
    state.live_ask.chat_state_now(&state.settings_snapshot().claude_model)
}

/// Stop and delete both files.
#[tauri::command]
#[specta::specta]
pub async fn discard_recording(app: AppHandle) -> Result<(), AppError> {
    controller::stop(&app, StopMode::Discard).await.map(|_| ())
}

#[tauri::command]
#[specta::specta]
pub fn get_settings(state: State<'_, AppState>) -> Settings {
    state.settings_snapshot()
}

/// How many vocabulary terms there are and how many of them reach the transcriber.
#[derive(Debug, Serialize, Type)]
pub struct VocabularyStatus {
    pub total: u32,
    pub in_transcription: u32,
}

/// The Whisper prompt only fits the first terms; the Settings chips mark the rest.
#[tauri::command]
#[specta::specta]
pub fn vocabulary_status(words: Vec<String>) -> VocabularyStatus {
    VocabularyStatus {
        total: u32::try_from(words.len()).unwrap_or(u32::MAX),
        in_transcription: u32::try_from(crate::transcribe::transcription_term_count(&words))
            .unwrap_or(u32::MAX),
    }
}

/// Validates and saves settings, applying the shortcut and open-at-login side effects. If a
/// side effect fails the error is returned and the previous settings stay in force and on disk.
/// Saves the reference text pasted in the Huginn window (M30), cut to the cap. Returns what was kept.
#[tauri::command]
#[specta::specta]
pub fn set_huginn_reference(app: AppHandle, state: State<'_, AppState>, text: String) -> Result<String, AppError> {
    let kept: String = text.chars().take(crate::settings::HUGINN_REFERENCE_MAX_CHARS).collect();
    let new = {
        let mut s = state.settings.lock().map_err(lock_err)?;
        s.huginn_reference = kept.clone();
        s.clone()
    };
    new.save(&app)?;
    if !kept.trim().is_empty() {
        state.live_ask.touch_reference();
    }
    Ok(kept)
}

/// Saves the standing facts about the user typed in the Huginn window, cut to the cap. Returns
/// what was kept.
#[tauri::command]
#[specta::specta]
pub fn set_huginn_facts(app: AppHandle, state: State<'_, AppState>, text: String) -> Result<String, AppError> {
    let kept: String = text.chars().take(crate::settings::HUGINN_FACTS_MAX_CHARS).collect();
    let new = {
        let mut s = state.settings.lock().map_err(lock_err)?;
        s.huginn_facts = kept.clone();
        s.clone()
    };
    new.save(&app)?;
    Ok(kept)
}

#[tauri::command]
#[specta::specta]
pub async fn update_settings(
    app: AppHandle,
    state: State<'_, AppState>,
    settings: Settings,
) -> Result<Settings, AppError> {
    let new = settings.normalize()?;
    let old = state.settings_snapshot();
    let (app2, old2, new2) = (app.clone(), old.clone(), new.clone());
    // Registering a shortcut waits for the main thread: not on this async worker's own turn.
    blocking(move || apply_settings(&app2, &old2, &new2)).await?;
    *state.settings.lock().map_err(lock_err)? = new.clone();
    // A different moment length empties the buffer: it holds the old length's worth.
    if old.moment_seconds != new.moment_seconds {
        watch::resize(&app, new.moment_seconds);
    }
    Ok(new)
}

/// Side effects first, then the file; anything that fails undoes what was done before it.
fn apply_settings(app: &AppHandle, old: &Settings, new: &Settings) -> Result<(), AppError> {
    // The meeting and idea shortcuts are always registered; the save-moment one only while watch
    // mode is on. Each is moved the safe way: the new key first, so a refusal keeps the old one.
    let watching = watch::is_on(app);
    let moves = [
        (shortcut::Action::Toggle, &old.shortcut, &new.shortcut, true),
        (shortcut::Action::Idea, &old.idea_shortcut, &new.idea_shortcut, true),
        (shortcut::Action::SaveMoment, &old.moment_shortcut, &new.moment_shortcut, watching),
    ];
    let mut moved: Vec<(shortcut::Action, &String, &String)> = Vec::new();
    let undo_shortcuts = |moved: &[(shortcut::Action, &String, &String)]| {
        for (action, from, to) in moved.iter().rev() {
            if let Err(e) = shortcut::change(app, *action, to, from) {
                eprintln!("could not restore the previous shortcut: {e}");
            }
        }
    };
    for (action, from, to, active) in moves {
        if !active || from == to {
            continue;
        }
        if let Err(e) = shortcut::change(app, action, from, to) {
            undo_shortcuts(&moved);
            return Err(e);
        }
        moved.push((action, from, to));
    }
    let undo_shortcut = || undo_shortcuts(&moved);

    let autostart_changed = old.open_at_login != new.open_at_login;
    if autostart_changed {
        if let Err(e) = set_autostart(app, new.open_at_login) {
            undo_shortcut();
            return Err(e);
        }
    }
    if let Err(e) = new.save(app) {
        if autostart_changed {
            let _ = set_autostart(app, old.open_at_login);
        }
        undo_shortcut();
        return Err(e);
    }
    #[cfg(target_os = "macos")]
    if old.show_in_dock != new.show_in_dock {
        // Cosmetic and reversible: a failure here must not undo the saved settings.
        if let Err(e) = app.set_activation_policy(dock_policy(new.show_in_dock)) {
            eprintln!("dock icon: {e}");
        }
    }
    Ok(())
}

/// Regular shows the Dock icon, Accessory (the default) hides it.
#[cfg(target_os = "macos")]
pub fn dock_policy(show: bool) -> tauri::ActivationPolicy {
    if show {
        tauri::ActivationPolicy::Regular
    } else {
        tauri::ActivationPolicy::Accessory
    }
}

fn set_autostart(app: &AppHandle, enabled: bool) -> Result<(), AppError> {
    let manager = app.autolaunch();
    let result = if enabled { manager.enable() } else { manager.disable() };
    result.map_err(|e| AppError::Settings {
        message: format!("open at login: {e}"),
    })
}

/// Native folder picker for the notes folder. `None` when the user cancels. The dialog blocks,
/// so it runs on a blocking worker, never on the UI thread.
#[tauri::command]
#[specta::specta]
pub async fn pick_folder(app: AppHandle) -> Result<Option<String>, AppError> {
    blocking(move || {
        let Some(picked) = app.dialog().file().set_title("Notes folder").blocking_pick_folder() else {
            return Ok(None);
        };
        let path = picked.into_path().map_err(AppError::io)?;
        Ok(Some(path.to_string_lossy().into_owned()))
    })
    .await
}

#[tauri::command]
#[specta::specta]
pub async fn list_input_devices() -> Result<Vec<InputDevice>, AppError> {
    blocking(input::list_devices).await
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

/// Rehashes the models on disk (slow for the Whisper one). Errors if a file is corrupt.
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
            kind: Some(a.kind()),
            title: Some(a.title().to_owned()),
            mic_device: Some(a.mic_device().to_owned()),
            elapsed_ms: a.elapsed_ms(),
        },
        None => RecordingStatus {
            active: false,
            kind: None,
            title: None,
            mic_device: None,
            elapsed_ms: 0,
        },
    })
}
