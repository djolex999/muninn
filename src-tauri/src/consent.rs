//! Verbal consent for an in-person recording (M10). The user asks out loud, the app transcribes the
//! first seconds of the growing `_me.wav` and keeps recording only if it HEARD a yes. No yes (a "ne",
//! silence, an unclear answer, a missing model) stops the recording and discards it.
//!
//! The decision (`consent_answer`) is pure and tested; the runtime below only moves audio and
//! state around it. With one mic the asker's own sentence is in the transcript too, so it is cut
//! off before the answer is looked for (see `consent_answer`).

use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use serde::{Deserialize, Serialize};
use specta::Type;
use tauri::{AppHandle, Manager};
use tauri_specta::Event;

use crate::capture::session::StopMode;
use crate::controller;
use crate::error::AppError;
use crate::models;
use crate::notify::notify;
use crate::pipeline::{self, JobKind};
use crate::settings::Settings;
use crate::state::AppState;
use crate::transcribe::{self, fmt_ts, Language, Segment, Speaker};

/// The check looks at this much of the recording.
pub const CHECK_SECONDS: u32 = 20;
/// The check runs by itself once the recording is this old.
const CHECK_AT_MS: u32 = CHECK_SECONDS * 1000;
/// "Check now" is offered from here, so a quick yes does not wait for the full 20 s.
pub const CHECK_NOW_FROM_MS: u32 = 8_000;
const POLL: Duration = Duration::from_millis(250);
/// A stop or start in flight makes the discard wait a moment; it tries this many times.
const DISCARD_TRIES: u32 = 10;
const QUOTE_MAX_CHARS: usize = 140;

/// What the popover shows about consent.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(tag = "state")]
pub enum ConsentState {
    /// Waiting for the question to be asked and answered.
    Listening,
    /// The first seconds are being transcribed (the recording keeps running).
    Checking,
    /// A yes was heard at `at` (`mm:ss`); `quote` is what was said.
    Heard { at: String, quote: String },
    /// A "ne" was heard.
    Refused,
    /// Neither a yes nor a no.
    Unclear,
    /// No Whisper model on disk: consent cannot be checked, so nothing is kept.
    ModelMissing,
    /// The check itself failed (the audio could not be read or transcribed).
    Failed { message: String },
}

impl ConsentState {
    /// Whether the check has decided (anything but listening and checking).
    pub fn is_final(&self) -> bool {
        !matches!(self, Self::Listening | Self::Checking)
    }

    /// The text shown and notified when the recording is thrown away; `None` when it is kept
    /// (or still undecided).
    pub fn refusal_text(&self) -> Option<String> {
        match self {
            Self::Refused | Self::Unclear => Some("No consent heard. Recording discarded.".to_owned()),
            Self::ModelMissing => Some(
                "Consent cannot be checked until the model is downloaded. Recording discarded.".to_owned(),
            ),
            Self::Failed { message } => {
                Some(format!("Consent could not be checked ({message}). Recording discarded."))
            }
            Self::Listening | Self::Checking | Self::Heard { .. } => None,
        }
    }
}

/// Emitted whenever the consent state of the running in-person recording changes.
#[derive(Debug, Clone, Serialize, Deserialize, Type, Event)]
pub struct ConsentChanged {
    pub state: ConsentState,
}

/// What the in-person screen needs in one call (a re-created popover resyncs from it).
#[derive(Debug, Serialize, Type)]
pub struct InPersonStatus {
    /// The sentence to say. It lives only here: the UI holds no copy.
    pub sentence: String,
    pub consent: ConsentState,
    pub mail_after: bool,
}

/// The in-person recording that is running (or ran last). Lives in `AppState`.
#[derive(Debug)]
pub struct InPersonRun {
    /// The session id this belongs to; 0 once the recording was discarded by the user.
    pub id: u32,
    pub title: String,
    pub consent: ConsentState,
    /// Open a mail draft with the summary when the note is done.
    pub mail_after: bool,
    /// "Check now" was pressed.
    pub check_now: bool,
}

impl Default for InPersonRun {
    fn default() -> Self {
        Self {
            id: 0,
            title: String::new(),
            consent: ConsentState::Listening,
            mail_after: false,
            check_now: false,
        }
    }
}

impl InPersonRun {
    /// The app is quitting during recording `id`. `None`: a yes was heard, the audio stays. Else
    /// the run is closed, so a check still running stores nothing, and the text to notify comes
    /// back. Undecided counts as no: nothing can finish the check once the app is gone.
    pub fn refuse_at_quit(&mut self, id: u32) -> Option<String> {
        if self.id == id && matches!(self.consent, ConsentState::Heard { .. }) {
            return None;
        }
        self.id = 0;
        Some(
            self.consent
                .refusal_text()
                .unwrap_or_else(|| "Muninn quit before a yes was heard. Recording discarded.".to_owned()),
        )
    }
}

/// The sentence the user says. It never promises a deletion that will not happen: audio is only
/// deleted after the note when `delete_audio_after_note` is on.
pub fn consent_sentence(settings: &Settings) -> String {
    if settings.delete_audio_after_note {
        "Snimam radi beleški, audio se briše posle, važi?".to_owned()
    } else {
        "Snimam radi beleški, važi?".to_owned()
    }
}

// ---------- the decision (pure) ----------

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Answer {
    /// `at_s` is the start of the segment that holds the deciding word.
    Yes { at_s: f64 },
    No,
    Unclear,
}

const YES: &[&str] = &["da", "vazi", "moze", "ok", "okej", "okay", "naravno", "yes", "slazem"];
const NO: &[&str] = &["ne", "nemoj", "necu", "no", "nikako"];
/// The asker's sentence starts with a word that begins like this (`snimam`, as Whisper may spell it).
const ASK_START_PREFIX: &str = "snim";
const ASK_END_WORD: &str = "vazi";

#[derive(Debug, PartialEq)]
enum Tok {
    Word(String),
    Question,
}

/// Lowercase letters without diacritics: `Važi` and `vazi` are the same word.
fn fold(c: char) -> char {
    match c {
        'š' => 's',
        'ž' => 'z',
        'č' | 'ć' => 'c',
        'đ' => 'd',
        'á' | 'à' | 'â' | 'ä' | 'ã' => 'a',
        'é' | 'è' | 'ê' | 'ë' => 'e',
        'í' | 'ì' | 'î' | 'ï' => 'i',
        'ó' | 'ò' | 'ô' | 'ö' | 'õ' => 'o',
        'ú' | 'ù' | 'û' | 'ü' => 'u',
        'ñ' => 'n',
        other => other,
    }
}

/// Words (whole tokens, split on anything that is not a letter) and question marks, each with the
/// index of its segment.
fn tokens(segments: &[Segment]) -> Vec<(Tok, usize)> {
    let mut out = Vec::new();
    for (i, seg) in segments.iter().enumerate() {
        let mut word = String::new();
        for c in seg.text.chars().flat_map(char::to_lowercase).map(fold) {
            if c.is_alphabetic() {
                word.push(c);
                continue;
            }
            if !word.is_empty() {
                out.push((Tok::Word(std::mem::take(&mut word)), i));
            }
            if c == '?' {
                out.push((Tok::Question, i));
            }
        }
        if !word.is_empty() {
            out.push((Tok::Word(word), i));
        }
    }
    out
}

/// The answer and the index of the segment that decided it.
fn analyze(segments: &[Segment]) -> (Answer, Option<usize>) {
    let toks = tokens(segments);
    // The asker said the question into the same mic. It starts at `snimam` and ends at the first
    // `?` or the first `važi` after it; only what comes after that can be the answer. A question
    // that never ends leaves nothing to look at. Whisper may write the first word differently
    // (`Sniman`, `Snimamo`), so any word that starts with `snim` opens the ask. If it is missing
    // altogether (dropped, or worded differently), a `važi` right before a `?` still closes the
    // asker's sentence: failing closed beats counting the asker's own "važi?" as the answer.
    let is_ask_start = |t: &Tok| matches!(t, Tok::Word(w) if w.starts_with(ASK_START_PREFIX));
    let from = match toks.iter().position(|(t, _)| is_ask_start(t)) {
        None => toks
            .windows(2)
            .position(|w| w[0].0 == Tok::Word(ASK_END_WORD.to_owned()) && w[1].0 == Tok::Question)
            .map_or(0, |i| i + 2),
        Some(start) => toks[start + 1..]
            .iter()
            .position(|(t, _)| *t == Tok::Question || *t == Tok::Word(ASK_END_WORD.to_owned()))
            .map_or(toks.len(), |end| start + 1 + end + 1),
    };
    for (tok, seg) in &toks[from.min(toks.len())..] {
        if let Tok::Word(w) = tok {
            if YES.contains(&w.as_str()) {
                return (Answer::Yes { at_s: segments[*seg].start_s }, Some(*seg));
            }
            if NO.contains(&w.as_str()) {
                return (Answer::No, Some(*seg));
            }
        }
    }
    (Answer::Unclear, None)
}

/// Reads the transcript of the first seconds: the first yes or no after the asker's own sentence
/// decides ("ne, ne važi" is a No: the first one wins).
pub fn consent_answer(segments: &[Segment]) -> Answer {
    analyze(segments).0
}

/// What was said in the segment that held the yes, cut to a short line for the card.
pub fn heard_quote(segments: &[Segment]) -> Option<String> {
    let (_, seg) = analyze(segments);
    let text = segments.get(seg?)?.text.trim();
    let mut quote: String = text.chars().take(QUOTE_MAX_CHARS).collect();
    if text.chars().count() > QUOTE_MAX_CHARS {
        quote.push('…');
    }
    Some(quote)
}

/// The state a transcript (or its absence) leads to. `transcribe` is not called without a model.
pub fn state_from(
    models_present: bool,
    transcribe: impl FnOnce() -> Result<Vec<Segment>, AppError>,
) -> ConsentState {
    if !models_present {
        return ConsentState::ModelMissing;
    }
    match transcribe() {
        Ok(segments) => match consent_answer(&segments) {
            Answer::Yes { at_s } => ConsentState::Heard {
                at: fmt_ts(at_s),
                quote: heard_quote(&segments).unwrap_or_default(),
            },
            Answer::No => ConsentState::Refused,
            Answer::Unclear => ConsentState::Unclear,
        },
        Err(e) => ConsentState::Failed { message: e.to_string() },
    }
}

/// The pipeline job a decided recording becomes: only a heard yes keeps it.
pub fn job_kind(state: &ConsentState, mail_after: bool) -> Option<JobKind> {
    match state {
        ConsentState::Heard { at, .. } => Some(JobKind::InPerson {
            consent_at: at.clone(),
            mail_after,
        }),
        _ => None,
    }
}

/// Whether the check is due: the recording is 20 s old, or "Check now" was pressed after 8 s.
pub fn check_due(elapsed_ms: u32, check_now: bool) -> bool {
    elapsed_ms >= CHECK_AT_MS || (check_now && elapsed_ms >= CHECK_NOW_FROM_MS)
}

// ---------- files ----------

/// `<stamp>_consent.wav` next to `<stamp>_me.wav`.
pub fn consent_clip_path(me_path: &Path) -> PathBuf {
    let name = me_path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let stem = name.strip_suffix("_me.wav").unwrap_or_else(|| name.strip_suffix(".wav").unwrap_or(&name));
    me_path.with_file_name(format!("{stem}_consent.wav"))
}

/// Copies the first `seconds` of `src` into its own WAV at `dst` (16 kHz mono i16) and returns
/// the number of frames. `src` may still be written to: it is read only as far as its header says,
/// and a file that is shorter than the header claims (or whose last block is torn) gives what is
/// readable, not an error.
pub fn cut_clip(src: &Path, dst: &Path, seconds: u32) -> Result<u32, AppError> {
    let mut reader = hound::WavReader::open(src)
        .map_err(|e| AppError::io(format!("{}: {e}", src.display())))?;
    let spec = reader.spec();
    if spec.channels != 1 || spec.bits_per_sample != 16 || spec.sample_format != hound::SampleFormat::Int {
        return Err(AppError::io(format!("{}: expected mono 16-bit PCM", src.display())));
    }
    let limit = u64::from(seconds) * u64::from(spec.sample_rate);
    let mut writer = hound::WavWriter::create(dst, spec)
        .map_err(|e| AppError::io(format!("{}: {e}", dst.display())))?;
    let mut frames = 0u64;
    for sample in reader.samples::<i16>() {
        // A read error here is the end of what has been written so far.
        let Ok(sample) = sample else { break };
        writer
            .write_sample(sample)
            .map_err(|e| AppError::io(format!("{}: {e}", dst.display())))?;
        frames += 1;
        if frames >= limit {
            break;
        }
    }
    writer
        .finalize()
        .map_err(|e| AppError::io(format!("{}: {e}", dst.display())))?;
    Ok(u32::try_from(frames).unwrap_or(u32::MAX))
}

/// What an in-person recording has on disk: the track, the notepad sidecar and the consent clip.
fn own_files(me_path: &Path) -> [PathBuf; 3] {
    [me_path.to_path_buf(), crate::notepad::sidecar_path(me_path), consent_clip_path(me_path)]
}

fn anything_left(me_path: &Path) -> bool {
    own_files(me_path).iter().any(|p| p.exists())
}

/// Deletes everything a discarded in-person recording left: both tracks (only `_me` exists), the
/// notepad sidecar and the consent clip (there was no consent to keep). Missing files are fine.
pub fn remove_recording_files(me_path: &Path, them_path: &Path) {
    for path in own_files(me_path).into_iter().chain([them_path.to_path_buf()]) {
        if let Err(e) = std::fs::remove_file(&path) {
            if e.kind() != std::io::ErrorKind::NotFound {
                eprintln!("could not remove {}: {e}", path.display());
            }
        }
    }
}

// ---------- audio nobody agreed to yet, across a quit or a crash ----------

/// `<app data>/awaiting-consent`: one file per in-person recording that has no yes yet, holding the
/// path of its `_me.wav`. Written at the start, removed at the yes or when the audio is deleted.
/// Whatever is still here at the next launch belongs to a recording nobody agreed to.
fn awaiting_dir(app: &AppHandle) -> Option<PathBuf> {
    app.path().app_data_dir().ok().map(|d| d.join("awaiting-consent"))
}

fn marker(dir: &Path, me_path: &Path) -> Option<PathBuf> {
    let stem = me_path.file_name()?.to_str()?.strip_suffix("_me.wav")?;
    Some(dir.join(stem))
}

fn mark_in(dir: &Path, me_path: &Path) -> std::io::Result<()> {
    let file = marker(dir, me_path).ok_or_else(|| std::io::Error::other("not a recording name"))?;
    std::fs::create_dir_all(dir)?;
    std::fs::write(file, me_path.to_string_lossy().as_bytes())
}

fn unmark_in(dir: &Path, me_path: &Path) {
    if let Some(Err(e)) = marker(dir, me_path).map(std::fs::remove_file) {
        if e.kind() != std::io::ErrorKind::NotFound {
            eprintln!("consent marker not removed: {e}");
        }
    }
}

/// The recording has a yes, or its name now belongs to another kind of recording.
pub fn unmark(app: &AppHandle, me_path: &Path) {
    if let Some(dir) = awaiting_dir(app) {
        unmark_in(&dir, me_path);
    }
}

/// `remove_recording_files`, and the marker once every file is really gone (else the next launch
/// tries again).
pub fn discard_audio(app: &AppHandle, me_path: &Path, them_path: &Path) {
    remove_recording_files(me_path, them_path);
    if !anything_left(me_path) {
        unmark(app, me_path);
    }
}

/// The recordings in `dir` still waiting for a yes. `heard`: the note job is on disk, so there was
/// one and only the marker is stale; it is dropped.
fn unheard_in(dir: &Path, heard: impl Fn(&Path) -> bool) -> Vec<PathBuf> {
    let mut waiting = Vec::new();
    for file in std::fs::read_dir(dir).into_iter().flatten().filter_map(Result::ok).map(|e| e.path()) {
        let Ok(text) = std::fs::read_to_string(&file) else { continue };
        let me_path = PathBuf::from(text);
        // Only a path this app wrote: the marker is named after the recording.
        if marker(dir, &me_path).as_deref() != Some(file.as_path()) {
            continue;
        }
        if heard(&me_path) {
            unmark_in(dir, &me_path);
        } else {
            waiting.push(me_path);
        }
    }
    waiting
}

/// Deletes the audio of `waiting` and its markers; returns how many recordings were deleted.
/// `growing`: another running copy of the app is recording it.
fn delete_unheard(dir: &Path, waiting: &[PathBuf], growing: impl Fn(&Path) -> bool) -> usize {
    let mut deleted = 0;
    for me_path in waiting {
        // The clip alone counts too: it is the first 20 s of the same voices.
        if anything_left(me_path) {
            if me_path.exists() && growing(me_path) {
                continue;
            }
            remove_recording_files(me_path, me_path);
            if anything_left(me_path) {
                continue;
            }
            deleted += 1;
        }
        unmark_in(dir, me_path);
    }
    deleted
}

/// Whether the file is still being written (the recorder updates its header every 2 s).
fn still_growing(path: &Path) -> bool {
    let changed = || std::fs::metadata(path).and_then(|m| m.modified()).ok();
    let before = changed();
    std::thread::sleep(Duration::from_secs(5));
    before != changed()
}

/// At launch, before the unfinished jobs are resumed: a resumed job that ends takes its record with
/// it, so who had a yes is read first. Only the deleting waits on a thread.
pub fn sweep_unconsented(app: &AppHandle) {
    let Some(dir) = awaiting_dir(app).filter(|d| d.is_dir()) else { return };
    let waiting = unheard_in(&dir, |me| app.state::<AppState>().pipeline.is_kept(me));
    if waiting.is_empty() {
        return;
    }
    let app = app.clone();
    std::thread::spawn(move || {
        let deleted = delete_unheard(&dir, &waiting, still_growing);
        if deleted > 0 {
            notify(&app, "Muninn closed before a yes was heard. That in-person recording was deleted.");
        }
    });
}

// ---------- runtime ----------

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Stores `state` for session `id` and tells the UI. `false` when the run is no longer `id`'s
/// (the user discarded the recording while the check was running): nothing is stored or emitted.
fn set_state(app: &AppHandle, id: u32, state: ConsentState) -> bool {
    let app_state = app.state::<AppState>();
    {
        let mut run = lock(&app_state.in_person);
        if run.id != id {
            return false;
        }
        run.consent = state.clone();
    }
    let _ = ConsentChanged { state }.emit(app);
    true
}

/// Starts the consent bookkeeping for a new in-person recording and the thread that runs the
/// check at 20 s (or at "Check now").
pub fn begin(app: &AppHandle, id: u32, title: String, me_path: &Path) {
    let marked = awaiting_dir(app).map_or(Ok(()), |dir| mark_in(&dir, me_path));
    if let Err(e) = marked {
        eprintln!("consent marker not written, a crash before the yes would keep the audio: {e}");
    }
    *lock(&app.state::<AppState>().in_person) = InPersonRun {
        id,
        title,
        ..InPersonRun::default()
    };
    let _ = ConsentChanged { state: ConsentState::Listening }.emit(app);
    spawn_watcher(app.clone(), id);
}

/// The user threw the recording away: a check still running must not store or emit anything.
pub fn forget(app: &AppHandle) {
    lock(&app.state::<AppState>().in_person).id = 0;
}

/// Runs the check on the first seconds of `me_path` unless it already decided. One check at a
/// time: a Stop that arrives while the 20 s check runs waits for it instead of loading the model
/// twice. Blocking (model load and transcription): call it off the async workers.
pub fn ensure_checked(app: &AppHandle, id: u32, me_path: &Path) -> ConsentState {
    let state = app.state::<AppState>();
    let _one_at_a_time = lock(&state.consent_check);
    {
        let run = lock(&state.in_person);
        if run.id != id {
            // Discarded meanwhile: nothing to keep.
            return ConsentState::Unclear;
        }
        if run.consent.is_final() {
            return run.consent.clone();
        }
    }
    set_state(app, id, ConsentState::Checking);
    let result = check(app, me_path);
    if !set_state(app, id, result.clone()) {
        // The user discarded the recording during the check; the clip it wrote is an orphan.
        let _ = std::fs::remove_file(consent_clip_path(me_path));
    } else {
        // A yes: from here a quit must not lose the note.
        let (title, mail_after) = {
            let run = lock(&state.in_person);
            (run.title.clone(), run.mail_after)
        };
        if let Some(kind) = job_kind(&result, mail_after) {
            // In this order: with both on disk the sweep keeps the audio.
            state.pipeline.expect(kind, title, me_path);
            unmark(app, me_path);
        }
    }
    result
}

/// Cuts the first 20 s into `<stamp>_consent.wav`, transcribes that clip and reads the answer.
fn check(app: &AppHandle, me_path: &Path) -> ConsentState {
    let settings = app
        .try_state::<AppState>()
        .map_or_else(Settings::default, |s| s.settings_snapshot());
    let located = models::models_dir(app).ok().and_then(|dir| pipeline::locate_models(&dir));
    let clip = consent_clip_path(me_path);
    let never_cancelled = AtomicBool::new(false);
    state_from(located.is_some(), || {
        let (model, vad) = located.as_ref().ok_or_else(|| AppError::Transcribe {
            message: "model missing".to_owned(),
        })?;
        cut_clip(me_path, &clip, CHECK_SECONDS)?;
        // Whisper's own guess can turn a Serbian yes into English, and an unclear answer discards
        // the recording. Serbian when the clip does not say.
        let lang = match settings.language {
            Language::Auto => transcribe::detect_language(model, vad, &[(&clip, Speaker::Room)])
                .unwrap_or_else(|e| {
                    eprintln!("consent language: {e}");
                    None
                })
                .unwrap_or(Language::Sr),
            lang => lang,
        };
        transcribe::transcribe_track(
            model,
            vad,
            &clip,
            Speaker::Room,
            lang,
            &settings.vocabulary,
            |_| {},
            &never_cancelled,
        )
    })
}

fn spawn_watcher(app: AppHandle, id: u32) {
    let spawned = std::thread::Builder::new().name("consent".to_owned()).spawn(move || {
        let state = app.state::<AppState>();
        let me_path = loop {
            std::thread::sleep(POLL);
            let running = lock_recording(&state, id);
            // The recording ended (stopped or discarded) before the check was due: the Stop path
            // runs the check itself.
            let Some((elapsed, me_path)) = running else { return };
            let check_now = {
                let run = lock(&state.in_person);
                run.id == id && run.check_now
            };
            if check_due(elapsed, check_now) {
                break me_path;
            }
        };
        let result = ensure_checked(&app, id, &me_path);
        let Some(text) = result.refusal_text() else { return };
        discard_running(&app, id, &text);
    });
    if let Err(e) = spawned {
        eprintln!("consent check not started: {e}");
    }
}

/// `(elapsed ms, me_path)` of the running recording if it is session `id`.
fn lock_recording(state: &AppState, id: u32) -> Option<(u32, PathBuf)> {
    state
        .recording
        .lock()
        .ok()
        .and_then(|g| g.as_ref().filter(|a| a.id() == id).map(|a| (a.elapsed_ms(), a.me_path().to_path_buf())))
}

/// Stops and discards the running recording if it is still session `id`, then says why. A user
/// who pressed Stop or Discard at the same moment already did the work (and reports it), so
/// nothing is added then; and a different recording that started since is never touched.
fn discard_running(app: &AppHandle, id: u32, text: &str) {
    for _ in 0..DISCARD_TRIES {
        match tauri::async_runtime::block_on(controller::stop_if(app, id, StopMode::Discard)) {
            Ok(_) => return notify(app, text),
            Err(AppError::Busy) => std::thread::sleep(POLL),
            Err(AppError::NotRecording) => return,
            Err(e) => {
                eprintln!("consent: could not discard the recording: {e}");
                return notify(app, &format!("Could not discard the recording: {e}"));
            }
        }
    }
    eprintln!("consent: the recording could not be discarded (busy)");
    notify(app, "No consent heard, but the recording could not be stopped. Stop it yourself.");
}

#[cfg(test)]
mod tests {
    use super::*;

    fn seg(start_s: f64, text: &str) -> Segment {
        Segment {
            start_s,
            end_s: start_s + 1.0,
            speaker: Speaker::Room,
            text: text.to_owned(),
            voice: None,
        }
    }

    fn answer(parts: &[(f64, &str)]) -> Answer {
        let segments: Vec<Segment> = parts.iter().map(|(t, s)| seg(*t, s)).collect();
        consent_answer(&segments)
    }

    const ASK: &str = "Snimam radi beleški, važi?";

    #[test]
    fn the_ask_then_a_yes_is_a_yes_at_the_start_of_the_yes_segment() {
        assert_eq!(answer(&[(0.5, ASK), (4.0, "Važi.")]), Answer::Yes { at_s: 4.0 });
        assert_eq!(answer(&[(0.5, ASK), (4.0, "Da, naravno.")]), Answer::Yes { at_s: 4.0 });
    }

    #[test]
    fn the_ask_then_a_no_is_a_no() {
        assert_eq!(answer(&[(0.5, ASK), (4.0, "Ne, radije ne.")]), Answer::No);
        assert_eq!(answer(&[(0.5, ASK), (4.0, "Nemoj.")]), Answer::No);
    }

    #[test]
    fn the_ask_alone_is_unclear_not_a_yes() {
        // The asker's own "važi?" must never count.
        assert_eq!(answer(&[(0.5, ASK)]), Answer::Unclear);
        assert_eq!(answer(&[(0.5, "Snimam radi beleški.")]), Answer::Unclear);
        assert_eq!(answer(&[(0.5, "Snimam radi beleški, audio se briše posle, važi?")]), Answer::Unclear);
        // The asker's sentence never ends: nothing after it is an answer.
        assert_eq!(answer(&[(0.5, "Snimam radi beleški audio se briše")]), Answer::Unclear);
    }

    #[test]
    fn the_ask_and_the_answer_in_one_segment_is_a_yes() {
        assert_eq!(
            answer(&[(1.0, "Snimam radi beleški, važi? Važi, nema problema.")]),
            Answer::Yes { at_s: 1.0 }
        );
    }

    #[test]
    fn without_the_ask_a_plain_yes_counts() {
        assert_eq!(answer(&[(3.0, "Da.")]), Answer::Yes { at_s: 3.0 });
        // No ask at all, but a "važi?" closes the asker's sentence: it is not the answer.
        assert_eq!(answer(&[(2.0, "Hoću da zapišem, važi?")]), Answer::Unclear);
        assert_eq!(answer(&[(2.0, "Hoću da zapišem, važi?"), (5.0, "Da.")]), Answer::Yes { at_s: 5.0 });
    }

    #[test]
    fn a_misheard_ask_never_turns_the_askers_own_vazi_into_a_yes() {
        // E3: Whisper wrote `Sniman`, `Snimamo` or `Snima`; the asker's "važi?" must not count.
        for ask in [
            "Sniman radi beleški, važi?",
            "Snimamo radi beleški, važi?",
            "Snima radi beleški, važi?",
            "Radi beleški, važi?",
        ] {
            assert_eq!(answer(&[(0.5, ask)]), Answer::Unclear, "{ask}");
            assert_eq!(answer(&[(0.5, ask), (4.0, "Važi.")]), Answer::Yes { at_s: 4.0 }, "{ask}");
            assert_eq!(answer(&[(0.5, ask), (4.0, "Ne.")]), Answer::No, "{ask}");
        }
    }

    #[test]
    fn the_watcher_discards_only_its_own_session() {
        // E1: the discard must go through `stop_if(id)`, never the unscoped `stop`.
        let src = include_str!("consent.rs");
        let body = src.split("fn discard_running").nth(1).and_then(|s| s.split("\n}\n").next()).unwrap();
        assert!(body.contains("controller::stop_if(app, id,"), "{body}");
        assert!(!body.contains("controller::stop("), "{body}");
    }

    #[test]
    fn case_and_diacritics_do_not_matter() {
        assert_eq!(answer(&[(0.0, "SNIMAM RADI BELEŠKI, VAŽI?"), (3.0, "VAŽI")]), Answer::Yes { at_s: 3.0 });
        assert_eq!(answer(&[(0.0, "Snimam radi beleski, vazi?"), (3.0, "Vazi.")]), Answer::Yes { at_s: 3.0 });
        assert_eq!(answer(&[(0.0, ASK), (3.0, "MOŽE")]), Answer::Yes { at_s: 3.0 });
        assert_eq!(answer(&[(0.0, ASK), (3.0, "Može, može.")]), Answer::Yes { at_s: 3.0 });
        assert_eq!(answer(&[(0.0, ASK), (3.0, "Slažem se.")]), Answer::Yes { at_s: 3.0 });
        assert_eq!(answer(&[(0.0, ASK), (3.0, "Okej")]), Answer::Yes { at_s: 3.0 });
        assert_eq!(answer(&[(0.0, ASK), (3.0, "NEĆU")]), Answer::No);
        assert_eq!(answer(&[(0.0, ASK), (3.0, "necu")]), Answer::No);
        assert_eq!(answer(&[(0.0, ASK), (3.0, "Nikako.")]), Answer::No);
    }

    #[test]
    fn empty_input_is_unclear() {
        assert_eq!(consent_answer(&[]), Answer::Unclear);
        assert_eq!(answer(&[(0.0, "")]), Answer::Unclear);
        assert_eq!(answer(&[(0.0, "   ...  ")]), Answer::Unclear);
    }

    #[test]
    fn ne_inside_another_word_is_not_a_no() {
        assert_eq!(answer(&[(0.0, ASK), (3.0, "Nema problema.")]), Answer::Unclear);
        assert_eq!(answer(&[(0.0, ASK), (3.0, "Neko je rekao nešto.")]), Answer::Unclear);
        assert_eq!(answer(&[(0.0, ASK), (3.0, "Nemam ništa protiv.")]), Answer::Unclear);
        // And "da" inside a word is not a yes.
        assert_eq!(answer(&[(0.0, ASK), (3.0, "Danas je dobar dan.")]), Answer::Unclear);
    }

    #[test]
    fn the_first_of_yes_and_no_wins() {
        assert_eq!(answer(&[(0.0, ASK), (3.0, "Ne, ne važi.")]), Answer::No);
        assert_eq!(answer(&[(0.0, ASK), (3.0, "Da, ali ne sad.")]), Answer::Yes { at_s: 3.0 });
        assert_eq!(answer(&[(0.0, "Snimam radi beleški?"), (3.0, "Ne, ne važi.")]), Answer::No);
    }

    #[test]
    fn the_asker_ending_on_a_question_mark_skips_a_da_or_ok_inside_the_question() {
        assert_eq!(answer(&[(0.0, "Snimam radi beleški, da li je ok?")]), Answer::Unclear);
        assert_eq!(answer(&[(0.0, "Snimam radi beleški, da li je ok?"), (4.0, "Jeste")]), Answer::Unclear);
        assert_eq!(
            answer(&[(0.0, "Snimam radi beleški, da li je ok?"), (4.0, "Jeste, ok.")]),
            Answer::Yes { at_s: 4.0 }
        );
    }

    #[test]
    fn a_question_without_a_mark_ends_at_vazi() {
        assert_eq!(answer(&[(0.0, "Snimam radi beleški važi"), (3.0, "okej")]), Answer::Yes { at_s: 3.0 });
        assert_eq!(answer(&[(0.0, "Snimam radi beleški važi")]), Answer::Unclear);
    }

    #[test]
    fn the_quote_is_the_segment_that_decided() {
        let segs = vec![seg(0.5, ASK), seg(4.0, "Važi, nema problema.")];
        assert_eq!(heard_quote(&segs).as_deref(), Some("Važi, nema problema."));
        assert_eq!(heard_quote(&[seg(0.5, ASK)]), None);
        let long = "da ".to_owned() + &"x".repeat(300);
        let q = heard_quote(&[seg(0.0, &long)]).unwrap();
        assert_eq!(q.chars().count(), QUOTE_MAX_CHARS + 1);
        assert!(q.ends_with('…'));
    }

    #[test]
    fn the_sentence_follows_the_delete_setting() {
        let keep = Settings {
            delete_audio_after_note: false,
            ..Settings::default()
        };
        let delete = Settings {
            delete_audio_after_note: true,
            ..Settings::default()
        };
        assert_eq!(consent_sentence(&keep), "Snimam radi beleški, važi?");
        assert_eq!(consent_sentence(&delete), "Snimam radi beleški, audio se briše posle, važi?");
    }

    #[test]
    fn the_check_is_due_at_20_s_or_at_check_now_after_8_s() {
        assert!(!check_due(7_999, true));
        assert!(check_due(8_000, true));
        assert!(!check_due(8_000, false));
        assert!(!check_due(19_999, false));
        assert!(check_due(20_000, false));
    }

    fn fake_transcript(parts: &[(f64, &str)]) -> Result<Vec<Segment>, AppError> {
        Ok(parts.iter().map(|(t, s)| seg(*t, s)).collect())
    }

    #[test]
    fn no_or_unclear_discards_with_no_job_and_a_yes_gives_a_job_with_consent_at() {
        let no = state_from(true, || fake_transcript(&[(0.5, ASK), (4.0, "Ne.")]));
        assert_eq!(no, ConsentState::Refused);
        assert_eq!(job_kind(&no, false), None);
        assert_eq!(no.refusal_text().as_deref(), Some("No consent heard. Recording discarded."));

        let unclear = state_from(true, || fake_transcript(&[(0.5, ASK)]));
        assert_eq!(unclear, ConsentState::Unclear);
        assert_eq!(job_kind(&unclear, true), None);
        assert!(unclear.refusal_text().is_some());

        let silence = state_from(true, || Ok(Vec::new()));
        assert_eq!(silence, ConsentState::Unclear);

        let yes = state_from(true, || fake_transcript(&[(0.5, ASK), (7.4, "Važi, nema problema.")]));
        assert_eq!(
            yes,
            ConsentState::Heard {
                at: "00:07".to_owned(),
                quote: "Važi, nema problema.".to_owned()
            }
        );
        assert_eq!(
            job_kind(&yes, true),
            Some(JobKind::InPerson {
                consent_at: "00:07".to_owned(),
                mail_after: true
            })
        );
        assert_eq!(yes.refusal_text(), None);
    }

    #[test]
    fn a_missing_model_or_a_failed_check_discards_and_never_transcribes_without_a_model() {
        let missing = state_from(false, || panic!("must not transcribe without a model"));
        assert_eq!(missing, ConsentState::ModelMissing);
        assert_eq!(job_kind(&missing, false), None);
        assert!(missing.refusal_text().unwrap().contains("model is downloaded"));

        let failed = state_from(true, || Err(AppError::io("disk gone")));
        assert!(matches!(failed, ConsentState::Failed { .. }));
        assert_eq!(job_kind(&failed, false), None);
        assert!(failed.is_final());
        assert!(!ConsentState::Listening.is_final());
        assert!(!ConsentState::Checking.is_final());
    }

    // ----- files -----

    fn temp_dir(tag: &str) -> PathBuf {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!("muninn-consent-{tag}-{}-{nanos}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn spec() -> hound::WavSpec {
        hound::WavSpec {
            channels: 1,
            sample_rate: 16_000,
            bits_per_sample: 16,
            sample_format: hound::SampleFormat::Int,
        }
    }

    /// A finished 16 kHz mono WAV whose sample n is `n % 30000`.
    fn write_counter_wav(path: &Path, frames: u32) {
        let mut w = hound::WavWriter::create(path, spec()).unwrap();
        for n in 0..frames {
            w.write_sample((n % 30_000) as i16).unwrap();
        }
        w.finalize().unwrap();
    }

    fn read_all(path: &Path) -> Vec<i16> {
        hound::WavReader::open(path).unwrap().samples::<i16>().map(Result::unwrap).collect()
    }

    #[test]
    fn the_clip_path_sits_next_to_the_me_track() {
        assert_eq!(
            consent_clip_path(Path::new("/r/2026-11-19_0905_me.wav")),
            Path::new("/r/2026-11-19_0905_consent.wav")
        );
        assert_eq!(
            consent_clip_path(Path::new("/r/2026-11-19_090512_2_me.wav")),
            Path::new("/r/2026-11-19_090512_2_consent.wav")
        );
    }

    #[test]
    fn a_long_recording_is_cut_to_the_first_20_seconds() {
        let dir = temp_dir("long");
        let src = dir.join("a_me.wav");
        let dst = dir.join("a_consent.wav");
        write_counter_wav(&src, 16_000 * 30);
        assert_eq!(cut_clip(&src, &dst, 20).unwrap(), 16_000 * 20);
        let clip = read_all(&dst);
        assert_eq!(clip.len(), 16_000 * 20);
        assert_eq!(clip[0], 0);
        assert_eq!(clip[12_345], 12_345);
        assert_eq!(hound::WavReader::open(&dst).unwrap().spec(), spec());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_short_file_gives_a_short_clip() {
        let dir = temp_dir("short");
        let src = dir.join("a_me.wav");
        let dst = dir.join("a_consent.wav");
        write_counter_wav(&src, 8_000);
        assert_eq!(cut_clip(&src, &dst, 20).unwrap(), 8_000);
        assert_eq!(read_all(&dst).len(), 8_000);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_header_that_lags_is_read_to_what_it_says() {
        // The writer rewrites the header about every 2 s: the file is longer than it claims.
        let dir = temp_dir("lag");
        let src = dir.join("a_me.wav");
        let dst = dir.join("a_consent.wav");
        write_counter_wav(&src, 16_000 * 3);
        let mut bytes = std::fs::read(&src).unwrap();
        bytes.resize(bytes.len() + 16_000 * 2 * 5, 7);
        std::fs::write(&src, bytes).unwrap();
        assert_eq!(cut_clip(&src, &dst, 20).unwrap(), 16_000 * 3);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_file_shorter_than_its_header_gives_what_is_there() {
        // A header that is ahead of the data (a torn copy): a short read, not an error.
        let dir = temp_dir("torn");
        let src = dir.join("a_me.wav");
        let dst = dir.join("a_consent.wav");
        write_counter_wav(&src, 16_000 * 3);
        let bytes = std::fs::read(&src).unwrap();
        std::fs::write(&src, &bytes[..44 + 16_000]).unwrap();
        assert_eq!(cut_clip(&src, &dst, 20).unwrap(), 8_000);
        assert_eq!(read_all(&dst).len(), 8_000);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_wav_in_the_wrong_format_is_refused_and_a_missing_file_is_an_error() {
        let dir = temp_dir("fmt");
        let src = dir.join("stereo.wav");
        let mut w = hound::WavWriter::create(&src, hound::WavSpec { channels: 2, ..spec() }).unwrap();
        w.write_sample(1i16).unwrap();
        w.write_sample(1i16).unwrap();
        w.finalize().unwrap();
        assert!(cut_clip(&src, &dir.join("x.wav"), 20).is_err());
        assert!(cut_clip(&dir.join("nope.wav"), &dir.join("x.wav"), 20).is_err());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_discard_removes_the_tracks_the_sidecar_and_the_consent_clip_and_nothing_else() {
        let dir = temp_dir("discard");
        let me = dir.join("2026-11-19_0905_me.wav");
        let them = dir.join("2026-11-19_0905_them.wav");
        let clip = consent_clip_path(&me);
        let side = crate::notepad::sidecar_path(&me);
        let other = dir.join("2026-11-19_0800_me.wav");
        for f in [&me, &clip, &side, &other] {
            std::fs::write(f, b"x").unwrap();
        }
        // `them` does not exist for an in-person recording: that is fine.
        remove_recording_files(&me, &them);
        for f in [&me, &clip, &side] {
            assert!(!f.exists(), "{} should be gone", f.display());
        }
        assert!(other.exists());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_quit_keeps_in_person_audio_only_after_a_yes() {
        let run = |consent: ConsentState| InPersonRun { id: 7, consent, ..InPersonRun::default() };
        let mut heard = run(ConsentState::Heard { at: "00:05".to_owned(), quote: "važi".to_owned() });
        assert_eq!(heard.refuse_at_quit(7), None);
        assert_eq!(heard.id, 7);
        for state in [
            ConsentState::Listening,
            ConsentState::Checking,
            ConsentState::Refused,
            ConsentState::Unclear,
            ConsentState::ModelMissing,
            ConsentState::Failed { message: "x".to_owned() },
        ] {
            let mut r = run(state.clone());
            assert!(r.refuse_at_quit(7).is_some(), "{state:?}");
            assert_eq!(r.id, 0, "a check still running must store nothing: {state:?}");
        }
    }

    #[test]
    fn audio_still_waiting_for_a_yes_is_deleted_at_the_next_launch_and_nothing_else() {
        let dir = temp_dir("awaiting");
        let marks = dir.join("awaiting-consent");
        let rec = |stem: &str| {
            let p = dir.join(format!("{stem}_me.wav"));
            std::fs::write(&p, b"audio").unwrap();
            p
        };
        let (silent, heard, running, meeting) = (rec("silent"), rec("heard"), rec("running"), rec("meeting"));
        std::fs::write(consent_clip_path(&silent), b"clip").unwrap();
        for p in [&silent, &heard, &running] {
            mark_in(&marks, p).unwrap();
        }
        // The track went but its clip did not: the marker still finds the clip.
        let half = dir.join("half_me.wav");
        std::fs::write(consent_clip_path(&half), b"clip").unwrap();
        mark_in(&marks, &half).unwrap();
        // A marker that points at another file is not ours to follow.
        std::fs::write(marks.join("odd"), meeting.to_string_lossy().as_bytes()).unwrap();
        let waiting = unheard_in(&marks, |p| p == heard);
        assert_eq!(delete_unheard(&marks, &waiting, |p| p == running), 2);
        assert!(!consent_clip_path(&half).exists() && !marks.join("half").exists());
        assert!(!silent.exists() && !consent_clip_path(&silent).exists());
        assert!(heard.exists() && running.exists() && meeting.exists());
        assert!(!marks.join("silent").exists() && !marks.join("heard").exists() && marks.join("running").exists());
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
