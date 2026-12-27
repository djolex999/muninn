//! After Stop: transcribe both tracks, summarize (Claude or Ollama), write the note. One job at a
//! time on a worker thread; a new recording may start while a job runs. Every stage is emitted
//! as a typed `PipelineUpdate`, and the last one is kept so a re-created popover can resync.
//!
//! The audio is never deleted here (M4 decides that). A missing model, a failure or a cancel
//! keeps both WAVs, and `reprocess` can run them again.

use std::collections::HashMap;
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::mpsc;
use std::sync::{Arc, Mutex};

use chrono::{DateTime, FixedOffset, NaiveDateTime, TimeZone};
use chrono_tz::Europe::Belgrade;
use serde::{Deserialize, Serialize};
use specta::Type;
use tauri::{AppHandle, Manager};
use tauri_specta::Event;

use crate::error::AppError;
use crate::labels;
use crate::models;
use crate::notepad;
use crate::notes::{self, NoteMeta, ParsedNoteLine};
use crate::notify::notify;
use crate::pending;
use crate::settings::Settings;
use crate::state::AppState;
use crate::keychain;
use crate::huginn::{self, Shape, Summary};
use crate::transcribe::{self, Segment, Speaker};
use crate::voices;

/// A `them` file this small holds no audio (a bare WAV header), as in meet.py.
const MIN_TRACK_BYTES: u64 = 1024;

/// What a saved moment knows about where it came from.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MomentCtx {
    pub title: String,
    pub url: Option<String>,
    pub app: Option<String>,
    /// The PNG already saved next to the future note (in `Moments/`).
    pub screenshot: Option<PathBuf>,
    /// The screenshot as a base64 JPEG for Claude; `None` for Ollama, no picture or a failed resize.
    pub image_b64: Option<String>,
    pub seconds: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum JobKind {
    Meeting,
    /// A mic-only idea: `me_path` is the only track.
    Idea,
    /// The dumped system audio of a moment: `me_path` is the `_moment.wav`.
    Moment(MomentCtx),
    /// A voice comment: `me_path` is the clip; its text is appended to the moment note.
    Comment { note_path: PathBuf },
    /// A conversation in the room: `me_path` is the only track, consent was heard at
    /// `consent_at` (`mm:ss`). `mail_after` opens a mail draft once the note is done.
    InPerson { consent_at: String, mail_after: bool },
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Job {
    pub id: u32,
    pub kind: JobKind,
    pub title: String,
    pub started: DateTime<FixedOffset>,
    pub duration_ms: u32,
    pub me_path: PathBuf,
    pub them_path: PathBuf,
    /// Names from the calendar invite (M24); meetings only, empty when there was no event.
    pub invited: Vec<String>,
    /// The template the user picked by hand on the note this job replaces (a Reprocess of a note
    /// with `template_by: user`). `None`: Huginn picks it from the transcript.
    pub template: Option<huginn::Template>,
    /// The label set of the note this job replaces (a Reprocess keeps its words). `None`: the set
    /// follows the language setting (`job_labels`).
    pub labels: Option<labels::Labels>,
    /// `title` is one Huginn made up earlier for this recording (a Reprocess of such a note), so
    /// the new note is marked too, whatever becomes of the old one (`NoteMeta::title_by`).
    #[serde(default)]
    pub title_made_up: bool,
}

impl Job {
    /// The title for a system notification, which anyone can read on a shared screen: `None` for
    /// one Huginn made from what was said.
    fn public_title(&self) -> Option<&str> {
        (!self.title_made_up).then_some(self.title.as_str())
    }

    /// The same inside a sentence.
    fn public_label(&self) -> String {
        self.public_title().map_or_else(|| "an earlier call".to_owned(), |t| format!("“{t}”"))
    }
}

/// `NoteMeta::title_by` for a job's note: Huginn's new title, or the made-up one it came with.
fn title_by(new_title: Option<&str>, job: &Job) -> Option<String> {
    (new_title.is_some() || job.title_made_up).then(|| notes::TITLE_BY_HUGINN.to_owned())
}

/// The words the note of this job is written in: the replaced note's own set, else English when
/// the language setting is English, else Serbian (`auto` stays Serbian until the detected
/// language is measured on real recordings). Meetings only: ideas, moments and in-person notes
/// stay Serbian.
fn job_labels(job: &Job, settings: &Settings) -> labels::Labels {
    job.labels.unwrap_or_else(|| labels::Labels::for_language(settings.language.label()))
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(tag = "stage")]
pub enum Stage {
    AudioSaved,
    /// `percent` is overall transcription progress (0 to 100) across the tracks being
    /// transcribed; `track` is the one running now.
    Transcribing { track: Speaker, percent: u8 },
    Summarizing,
    WritingNote,
    Done { note_path: String },
    Failed { message: String },
    Cancelled,
    /// No Whisper or VAD model on disk. The audio is kept; download the model, then reprocess.
    ModelMissing,
}

/// One progress event. Carries the job's identity so the UI needs no other state.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type, Event)]
pub struct PipelineUpdate {
    pub job_id: u32,
    pub title: String,
    pub duration_ms: u32,
    pub me_path: String,
    pub them_path: String,
    pub stage: Stage,
}

type TranscribeFn<'a> =
    dyn FnMut(Speaker, &Path, &mut dyn FnMut(u8)) -> Result<Vec<Segment>, AppError> + 'a;

/// Title, transcript and the user's notepad lines in; the summary out.
type SummarizeFn<'a> = dyn Fn(&str, &str, &[ParsedNoteLine]) -> Result<Summary, AppError> + 'a;

/// Title (the model's for an idea), transcript in; an idea or a moment shaped out.
type ShapeFn<'a> = dyn Fn(Shape, &str, &str) -> Result<Summary, AppError> + 'a;

/// Transcribes each track in order and merges the segments. Progress is overall across tracks.
fn transcribe_tracks(
    tracks: Vec<(Speaker, &Path)>,
    transcribe: &mut TranscribeFn<'_>,
    emit: &mut dyn FnMut(Stage),
) -> Result<Vec<Segment>, AppError> {
    let n = tracks.len() as u32;
    let mut per_track = Vec::new();
    let path_of = |wanted: Speaker| tracks.iter().find(|(s, _)| *s == wanted).map(|(_, p)| *p);
    let both = path_of(Speaker::Me).zip(path_of(Speaker::Others));
    for (i, (speaker, path)) in tracks.into_iter().enumerate() {
        let base = i as u32 * 100 / n;
        let mut last = u8::MAX;
        let mut report = |p: u8| {
            let overall = (base + u32::from(p.min(100)) / n).min(100) as u8;
            if overall != last {
                last = overall;
                emit(Stage::Transcribing {
                    track: speaker,
                    percent: overall,
                });
            }
        };
        report(0);
        let segments = transcribe(speaker, path, &mut report)?;
        per_track.push(match both {
            Some((me, them)) if speaker == Speaker::Me => crate::echo::drop_echo(segments, me, them),
            _ => segments,
        });
    }
    Ok(transcribe::merge(transcribe::drop_bleed(per_track)))
}

fn no_speech() -> AppError {
    AppError::Transcribe {
        message: "No speech detected. Check that the right devices were recorded.".to_owned(),
    }
}

/// Runs one job to a written note. `transcribe`, `summarize` and `shape` are parameters so the
/// stage order can be tested without a model. A summary failure does not fail the job: the note is
/// written with the error and the transcript. `summarize` is the meeting's, `shape` the idea's and
/// the moment's.
pub fn run_job(
    job: &Job,
    settings: &Settings,
    transcribe: &mut TranscribeFn<'_>,
    summarize: &SummarizeFn<'_>,
    shape: &ShapeFn<'_>,
    emit: &mut dyn FnMut(Stage),
) -> Result<PathBuf, AppError> {
    match &job.kind {
        JobKind::Meeting => run_meeting(job, settings, transcribe, summarize, emit),
        JobKind::Idea => run_idea(job, settings, transcribe, shape, emit),
        JobKind::Moment(ctx) => run_moment(job, ctx, settings, transcribe, shape, emit),
        JobKind::Comment { note_path } => run_comment(job, note_path, settings, transcribe, emit),
        JobKind::InPerson { consent_at, .. } => run_in_person(job, consent_at, settings, transcribe, shape, emit),
    }
}

/// One mic, one neutral label (`Govornik`). The whole transcript is kept, the consent exchange
/// included. The summary is the meeting's (`SYSTEM_PROMPT` verbatim) plus the in-person paragraph
/// in the user message.
fn run_in_person(
    job: &Job,
    consent_at: &str,
    settings: &Settings,
    transcribe: &mut TranscribeFn<'_>,
    shape: &ShapeFn<'_>,
    emit: &mut dyn FnMut(Stage),
) -> Result<PathBuf, AppError> {
    let segments = transcribe_tracks(vec![(Speaker::Room, job.me_path.as_path())], transcribe, emit)?;
    if segments.is_empty() {
        return Err(no_speech());
    }
    let transcript = transcribe::render_transcript(&segments);

    emit(Stage::Summarizing);
    let (summary_md, engine, title) = match shape(Shape::InPerson, &job.title, &transcript) {
        Ok(s) => (s.markdown, s.engine, s.title),
        Err(e) => (huginn::failure_text(&e.to_string()), settings.summarizer.as_str(), None),
    };

    emit(Stage::WritingNote);
    let mut meta = NoteMeta::in_person(
        title.as_deref().unwrap_or(&job.title),
        job.started,
        minutes_up(job.duration_ms),
        settings.language.label(),
        Some(engine),
        consent_at,
    );
    meta.title_by = title_by(title.as_deref(), job);
    notes::write_note(&settings.notes_dir()?, job.started, &meta, &summary_md, &transcript)
}

/// Whole minutes rounded up, at least 1: an idea or a clip is never "0 min".
fn minutes_up(ms: u32) -> u32 {
    ms.div_ceil(60_000).max(1)
}

fn run_idea(
    job: &Job,
    settings: &Settings,
    transcribe: &mut TranscribeFn<'_>,
    shape: &ShapeFn<'_>,
    emit: &mut dyn FnMut(Stage),
) -> Result<PathBuf, AppError> {
    let segments = transcribe_tracks(vec![(Speaker::Me, job.me_path.as_path())], transcribe, emit)?;
    if segments.is_empty() {
        return Err(no_speech());
    }
    let transcript = transcribe::render_transcript(&segments);

    emit(Stage::Summarizing);
    let (title, body, engine) = match shape(Shape::Idea, &job.title, &transcript) {
        Ok(s) => {
            let (title, body) = huginn::split_idea_title(&s.markdown);
            (title, body, s.engine)
        }
        Err(e) => (
            notes::IDEA_TITLE.to_owned(),
            huginn::failure_text(&e.to_string()),
            settings.summarizer.as_str(),
        ),
    };
    // A reply that was only a title still gets a note, with the transcript below.
    let body = if body.trim().is_empty() { "Nema.".to_owned() } else { body };

    emit(Stage::WritingNote);
    let meta = NoteMeta::idea(
        &title,
        job.started,
        minutes_up(job.duration_ms),
        settings.language.label(),
        Some(engine),
    );
    notes::write_note(&settings.notes_dir()?.join(notes::IDEAS_DIR), job.started, &meta, &body, &transcript)
}

/// `Izvor: <app> · <url>`, the parts that exist.
fn source_line(ctx: &MomentCtx) -> Option<String> {
    let parts: Vec<&str> = [ctx.app.as_deref(), ctx.url.as_deref()].into_iter().flatten().collect();
    (!parts.is_empty()).then(|| format!("Izvor: {}", parts.join(" · ")))
}

fn run_moment(
    job: &Job,
    ctx: &MomentCtx,
    settings: &Settings,
    transcribe: &mut TranscribeFn<'_>,
    shape: &ShapeFn<'_>,
    emit: &mut dyn FnMut(Stage),
) -> Result<PathBuf, AppError> {
    // The dump is system audio, but it has one voice label at most: "Oni".
    let segments = transcribe_tracks(vec![(Speaker::Others, job.me_path.as_path())], transcribe, emit)?;
    let transcript = transcribe::render_transcript(&segments);

    // Music or silence is not an error: the screenshot and the source are the value. With a
    // picture for Claude (`image_b64` is only set for Claude) the summary comes from the screen alone.
    let (summary, engine) = if segments.is_empty() && ctx.image_b64.is_none() {
        ("Nema govora.".to_owned(), None)
    } else {
        emit(Stage::Summarizing);
        match shape(Shape::Moment, &ctx.title, &transcript) {
            Ok(s) => (s.markdown, Some(s.engine)),
            Err(e) => (
                format!("Sažetak nije uspeo: {e}"),
                Some(settings.summarizer.as_str()),
            ),
        }
    };

    emit(Stage::WritingNote);
    let mut body = String::new();
    if let Some(png) = ctx.screenshot.as_ref().and_then(|p| p.file_name()) {
        body.push_str(&format!("![[{}]]\n\n", png.to_string_lossy()));
    }
    if let Some(line) = source_line(ctx) {
        body.push_str(&line);
        body.push_str("\n\n");
    }
    body.push_str(summary.trim());
    let meta = NoteMeta::moment(
        &ctx.title,
        job.started,
        ctx.seconds,
        ctx.url.as_deref(),
        settings.language.label(),
        engine,
    );
    notes::write_note(&settings.notes_dir()?.join(notes::MOMENTS_DIR), job.started, &meta, &body, &transcript)
}

fn run_comment(
    job: &Job,
    note_path: &Path,
    settings: &Settings,
    transcribe: &mut TranscribeFn<'_>,
    emit: &mut dyn FnMut(Stage),
) -> Result<PathBuf, AppError> {
    // Checked first: nothing is transcribed for a note we may not write.
    let note = huginn::note_inside(&settings.notes_dir()?, note_path)?;
    let segments = transcribe_tracks(vec![(Speaker::Me, job.me_path.as_path())], transcribe, emit)?;
    if segments.is_empty() {
        return Err(no_speech());
    }
    let text = segments.iter().map(|s| s.text.trim()).collect::<Vec<_>>().join(" ");
    emit(Stage::WritingNote);
    notes::append_section(&note, "Moj glas", &text)?;
    Ok(note)
}

fn run_meeting(
    job: &Job,
    settings: &Settings,
    transcribe: &mut TranscribeFn<'_>,
    summarize: &SummarizeFn<'_>,
    emit: &mut dyn FnMut(Stage),
) -> Result<PathBuf, AppError> {
    let mut tracks = vec![(Speaker::Me, job.me_path.as_path())];
    if std::fs::metadata(&job.them_path).is_ok_and(|m| m.len() > MIN_TRACK_BYTES) {
        tracks.push((Speaker::Others, job.them_path.as_path()));
    }
    let segments = transcribe_tracks(tracks, transcribe, emit)?;
    if segments.is_empty() {
        return Err(no_speech());
    }
    let labels = job_labels(job, settings);
    let transcript = transcribe::render_transcript_in(&segments, labels);

    // The lines typed during the recording. An unreadable sidecar must not cost the note: it
    // stays on disk for a later look, and the note is written without them.
    // (`process` tells the user through `notepad_notice` when the Done notification goes out.)
    let my_lines = notepad::load(&notepad::sidecar_path(&job.me_path)).unwrap_or_default();
    let my_notes = ParsedNoteLine::from_lines(&my_lines);

    emit(Stage::Summarizing);
    // A failed summary still produces a note; its `summary_engine` is the engine that was tried.
    let (summary_md, engine, picked, title) = match summarize(&job.title, &transcript, &my_notes) {
        Ok(s) => (s.markdown, s.engine, s.template, s.title),
        Err(e) => (huginn::failure_text(&e.to_string()), settings.summarizer.as_str(), None, None),
    };

    emit(Stage::WritingNote);
    let duration_min = (f64::from(job.duration_ms) / 60_000.0).round() as u32;
    let mut meta = NoteMeta::meeting(
        title.as_deref().unwrap_or(&job.title),
        job.started,
        duration_min,
        settings.language.label(),
        Some(engine),
        false,
    )
    .with_labels(labels);
    meta.title_by = title_by(title.as_deref(), job);
    // Separated voices (M15) replace the single "Oni" in the people list.
    if let Some(people) = voices::people(&segments, labels) {
        meta.people = people;
    }
    meta.invited.clone_from(&job.invited);
    // The user's own pick survives a Reprocess. Otherwise the template Huginn named on its
    // `Vrsta:` line, or (no such line, or no summary) the one the title picks.
    match job.template {
        Some(t) => {
            meta.template = Some(t.key().to_owned());
            meta.template_by = Some("user".to_owned());
        }
        None => meta.template = picked.unwrap_or_else(|| huginn::pick_template(&job.title)).frontmatter_value(),
    }
    notes::write_note_with_notes(&settings.notes_dir()?, job.started, &meta, &summary_md, &my_lines, &transcript)
}

/// The Whisper and VAD model paths, if both are on disk.
pub(crate) fn locate_models(dir: &Path) -> Option<(PathBuf, PathBuf)> {
    (models::is_present(dir, &models::TURBO) && models::is_present(dir, &models::VAD))
        .then(|| (dir.join(models::TURBO.name), dir.join(models::VAD.name)))
}

/// `<stamp>_them.wav` beside `<stamp>_me.wav`.
fn them_beside(me_path: &Path) -> Option<PathBuf> {
    let stem = me_path.file_name()?.to_str()?.strip_suffix("_me.wav")?;
    Some(me_path.with_file_name(format!("{stem}_them.wav")))
}

/// Both tracks of the meeting a picked raw WAV belongs to (`_me` or `_them`), for "Make a note
/// from a recording". `None` for any other file, and for a recording with no `_them.wav`: that is
/// an idea, a voice comment or an in-person one, and an in-person recording must never become a
/// note without its consent check.
pub fn recording_pair(picked: &Path) -> Option<(PathBuf, PathBuf)> {
    started_from_raw_name(picked)?;
    let name = picked.file_name()?.to_str()?;
    let stem = name.strip_suffix("_me.wav").or_else(|| name.strip_suffix("_them.wav"))?;
    let me = picked.with_file_name(format!("{stem}_me.wav"));
    let them = them_beside(&me)?;
    them.is_file().then_some((me, them))
}

/// Parses `YYYY-MM-DD_HHMM` (optionally `SS` and `_n`) from a raw file name like
/// `2026-11-19_0905_me.wav`, as Belgrade time.
fn started_from_raw_name(path: &Path) -> Option<DateTime<FixedOffset>> {
    let name = path.file_name()?.to_str()?;
    let stamp = name.get(..15)?;
    let seconds = name.get(15..17).filter(|s| s.bytes().all(|b| b.is_ascii_digit()));
    let naive = match seconds {
        Some(s) => NaiveDateTime::parse_from_str(&format!("{stamp}{s}"), "%Y-%m-%d_%H%M%S").ok()?,
        None => NaiveDateTime::parse_from_str(stamp, "%Y-%m-%d_%H%M").ok()?,
    };
    Some(Belgrade.from_local_datetime(&naive).earliest()?.fixed_offset())
}

/// The raw WAVs of the recording that started at `started`, as the recorder named them: the minute
/// stamp (`2026-11-19_0905`) or, when that was taken, the seconds stamp (`2026-11-19_090542`), in
/// Belgrade time. `None` when no `_me.wav` exists under either name. The `them` path is returned
/// even if that file is missing (an idea or an in-person recording has none).
pub fn find_raw_wavs(raw_dir: &Path, started: DateTime<FixedOffset>) -> Option<(PathBuf, PathBuf)> {
    let local = started.with_timezone(&Belgrade);
    ["%Y-%m-%d_%H%M", "%Y-%m-%d_%H%M%S"].iter().find_map(|fmt| {
        let stamp = local.format(fmt).to_string();
        let me = raw_dir.join(format!("{stamp}_me.wav"));
        me.is_file().then(|| (me, raw_dir.join(format!("{stamp}_them.wav"))))
    })
}

/// Length of a 16 kHz track from its header.
fn wav_duration_ms(path: &Path) -> Result<u32, AppError> {
    let reader = hound::WavReader::open(path)
        .map_err(|e| AppError::io(format!("{}: {e}", path.display())))?;
    let ms = u64::from(reader.duration()) * 1000 / u64::from(reader.spec().sample_rate.max(1));
    Ok(u32::try_from(ms).unwrap_or(u32::MAX))
}

struct Shared {
    cancel: AtomicBool,
    /// True while the worker runs a job (see `work_loop`).
    busy: AtomicBool,
    next_id: AtomicU32,
    last: Mutex<Option<PipelineUpdate>>,
    /// The kind each queued `me_path` was made as, so `reprocess` runs an idea as an idea, an
    /// in-person recording with its consent time, and so on. In memory: the UI only offers
    /// Reprocess for a job of this session.
    kinds: Mutex<HashMap<PathBuf, JobKind>>,
    /// Finished notes waiting to be replaced: queued `me_path` to the old note. Set by
    /// `replace_note`, taken when that job ends (a failed or cancelled job leaves the old note alone).
    replacements: Mutex<HashMap<PathBuf, PathBuf>>,
    /// The note the running job will replace. Locked after `replacements`, never before.
    replacing: Mutex<Option<PathBuf>>,
    /// Titles Huginn made up, per `me_path`: "Process again" after a cancelled Reprocess brings
    /// only the title back, and it must keep its mark (`Job::title_made_up`).
    made_up: Mutex<HashMap<PathBuf, String>>,
    /// One line per job id that the "Note ready" notification must carry (a quiet partial
    /// failure, such as unreadable notepad lines). Taken when the job's `Done` is published.
    notices: Mutex<HashMap<u32, String>>,
    /// The calendar invite's names per `me_path` (M24), set before the job is queued and kept so a
    /// `reprocess` of the same recording (a failed job) summarizes with them again.
    invited: Mutex<HashMap<PathBuf, Vec<String>>>,
    /// Huginn's live nudges per `me_path`, set at Stop and taken once the note is written (kept
    /// until then so a `reprocess` of a failed job still has them).
    nudges: Mutex<HashMap<PathBuf, Vec<huginn::NudgeNote>>>,
    /// Where unfinished jobs are kept across restarts (`pending.rs`), locked for every read-then-
    /// write of a file in it. `None`: no app data folder.
    pending: Option<Mutex<PathBuf>>,
}

impl Shared {
    fn new(pending_dir: Option<PathBuf>) -> Self {
        Self {
            cancel: AtomicBool::new(false),
            busy: AtomicBool::new(false),
            next_id: AtomicU32::new(1),
            last: Mutex::new(None),
            kinds: Mutex::new(HashMap::new()),
            invited: Mutex::new(HashMap::new()),
            nudges: Mutex::new(HashMap::new()),
            replacements: Mutex::new(HashMap::new()),
            replacing: Mutex::new(None),
            made_up: Mutex::new(HashMap::new()),
            notices: Mutex::new(HashMap::new()),
            pending: pending_dir.map(Mutex::new),
        }
    }

    fn journal(&self) -> Option<std::sync::MutexGuard<'_, PathBuf>> {
        self.pending.as_ref().map(|m| m.lock().unwrap_or_else(std::sync::PoisonError::into_inner))
    }
}

/// Set when a meeting's notepad lines could not be read, so the note went out without them.
/// A missing sidecar is "nothing typed" and gives no notice.
fn notepad_notice(job: &Job) -> Option<String> {
    if !matches!(job.kind, JobKind::Meeting) {
        return None;
    }
    let sidecar = notepad::sidecar_path(&job.me_path);
    notepad::load(&sidecar).err().map(|e| {
        format!(
            "Your notepad lines could not be read, so the note was made without them ({e}). They are still at {}.",
            sidecar.display()
        )
    })
}

/// Handle to the worker thread, kept in app state.
pub struct Pipeline {
    tx: mpsc::Sender<Job>,
    shared: Arc<Shared>,
}

/// Runs every job in turn. A job that panics is reported through `failed` and the loop goes on:
/// a dead worker would refuse every later job for the rest of the session.
/// `busy` is true exactly while a job runs (live transcription stays off then, so two Whisper
/// models are never loaded at once).
fn work_loop(
    rx: mpsc::Receiver<Job>,
    shared: &Shared,
    mut run: impl FnMut(&Job),
    mut failed: impl FnMut(&Job, String),
) {
    for job in rx {
        shared.busy.store(true, Ordering::SeqCst);
        // The record is this job's only while it carries its id: the same recording queued again
        // overwrites it, and then it belongs to the later job.
        let own = |dir: &Path| pending::load(dir, &job.me_path).filter(|r| r.job.id == job.id);
        if let Some(dir) = shared.journal() {
            if let Some(mut record) = own(&dir) {
                record.starts += 1;
                pending::save(&dir, &record);
            }
        }
        let outcome = catch_unwind(AssertUnwindSafe(|| run(&job)));
        // However it ended (note, failure, cancel, panic), it is not run again by itself.
        if let Some(dir) = shared.journal() {
            if own(&dir).is_some() {
                pending::remove(&dir, &job.me_path);
            }
        }
        if let Ok(mut replacing) = shared.replacing.lock() {
            *replacing = None;
        }
        shared.busy.store(false, Ordering::SeqCst);
        if let Err(payload) = outcome {
            let detail = payload
                .downcast_ref::<&str>()
                .map(|s| (*s).to_owned())
                .or_else(|| payload.downcast_ref::<String>().cloned())
                .unwrap_or_else(|| "unknown panic".to_owned());
            failed(&job, format!("internal error while making the note ({detail}). The audio is kept."));
        }
    }
}

impl Pipeline {
    pub fn start(app: AppHandle) -> Result<Self, AppError> {
        let (tx, rx) = mpsc::channel::<Job>();
        let pending_dir = app
            .path()
            .app_data_dir()
            .inspect_err(|e| eprintln!("unfinished jobs will not survive a quit: {e}"))
            .ok()
            .map(|d| d.join("pending"));
        let shared = Arc::new(Shared::new(pending_dir));
        let worker_shared = Arc::clone(&shared);
        std::thread::Builder::new()
            .name("pipeline".to_owned())
            .spawn(move || {
                work_loop(
                    rx,
                    &worker_shared,
                    |job| {
                        worker_shared.cancel.store(false, Ordering::SeqCst);
                        process(&app, &worker_shared, job);
                    },
                    |job, message| publish(&app, &worker_shared, job, Stage::Failed { message }),
                );
            })
            .map_err(AppError::io)?;
        Ok(Self { tx, shared })
    }

    /// Remembers the calendar invite's names for the recording at `me_path`; the next `enqueue`
    /// (and any `reprocess`) of that recording takes them. Empty names clear the entry.
    pub fn set_invited(&self, me_path: PathBuf, names: Vec<String>) {
        if let Ok(mut map) = self.shared.invited.lock() {
            if names.is_empty() {
                map.remove(&me_path);
            } else {
                map.insert(me_path, names);
            }
        }
    }

    /// Remembers whether `title` is one Huginn made up for the recording at `me_path`.
    fn set_made_up(&self, me_path: PathBuf, title: &str, made_up: bool) {
        if let Ok(mut map) = self.shared.made_up.lock() {
            if made_up {
                map.insert(me_path, title.to_owned());
            } else {
                map.remove(&me_path);
            }
        }
    }

    /// True while a Reprocess of the note at `path` waits or runs: the note must keep its file
    /// name until then, or the new one cannot replace it.
    pub fn is_replacing(&self, path: &Path) -> bool {
        let Ok(waiting) = self.shared.replacements.lock() else { return false };
        waiting.values().any(|old| old == path)
            || self.shared.replacing.lock().is_ok_and(|now| now.as_deref() == Some(path))
    }

    /// The note of the last job moved: "Open note" in the popover must find it.
    pub fn note_moved(&self, old: &Path, new: &Path) {
        if let Ok(mut last) = self.shared.last.lock() {
            if let Some(Stage::Done { note_path }) = last.as_mut().map(|u| &mut u.stage) {
                if Path::new(note_path.as_str()) == old {
                    *note_path = new.to_string_lossy().into_owned();
                }
            }
        }
    }

    /// Remembers Huginn's live nudges for the recording at `me_path`; they are saved under the
    /// note's id when its note is written. No nudges clears the entry.
    pub fn set_nudges(&self, me_path: PathBuf, nudges: Vec<huginn::NudgeNote>) {
        if let Ok(mut map) = self.shared.nudges.lock() {
            if nudges.is_empty() {
                map.remove(&me_path);
            } else {
                map.insert(me_path, nudges);
            }
        }
    }

    /// Queues a job; returns its id. Jobs run one at a time, in order.
    pub fn enqueue(
        &self,
        kind: JobKind,
        title: String,
        started: DateTime<FixedOffset>,
        duration_ms: u32,
        me_path: PathBuf,
        them_path: PathBuf,
    ) -> Result<u32, AppError> {
        self.queue(kind, title, started, duration_ms, me_path, them_path, 0)
    }

    /// `enqueue` for a job that earlier sessions already started `starts` times.
    #[allow(clippy::too_many_arguments)]
    fn queue(
        &self,
        kind: JobKind,
        title: String,
        started: DateTime<FixedOffset>,
        duration_ms: u32,
        me_path: PathBuf,
        them_path: PathBuf,
        starts: u32,
    ) -> Result<u32, AppError> {
        let id = self.shared.next_id.fetch_add(1, Ordering::SeqCst);
        if let Ok(mut kinds) = self.shared.kinds.lock() {
            kinds.insert(me_path.clone(), kind.clone());
        }
        let invited = if matches!(kind, JobKind::Meeting) {
            self.shared
                .invited
                .lock()
                .ok()
                .and_then(|map| map.get(&me_path).cloned())
                .unwrap_or_default()
        } else {
            Vec::new()
        };
        let title_made_up =
            self.shared.made_up.lock().is_ok_and(|map| map.get(&me_path).is_some_and(|made_up| *made_up == title));
        let job = Job {
            id,
            kind,
            title,
            started,
            duration_ms,
            me_path,
            them_path,
            invited,
            template: None,
            labels: None,
            title_made_up,
        };
        // On disk before the worker can see it.
        if let Some(dir) = self.shared.journal() {
            let me = &job.me_path;
            let record = pending::Record {
                replaces: self.shared.replacements.lock().ok().and_then(|r| r.get(me).cloned()),
                nudges: self.shared.nudges.lock().ok().and_then(|n| n.get(me).cloned()).unwrap_or_default(),
                starts,
                job: job.clone(),
            };
            pending::save(&dir, &record);
        }
        self.tx
            .send(job)
            .map_err(|_| AppError::Internal {
                message: "pipeline worker is gone".to_owned(),
            })?;
        Ok(id)
    }

    /// Puts the note of a recording that is still running on disk, so that a quit or a crash before
    /// (or during) Stop cannot lose it. `enqueue` overwrites it; `forget` drops it.
    pub fn expect(&self, kind: JobKind, title: String, me_path: &Path) {
        let (Some(started), Some(them_path)) = (started_from_raw_name(me_path), them_beside(me_path)) else {
            eprintln!("pending job not saved: {} is not a recording name", me_path.display());
            return;
        };
        let job = Job {
            id: 0,
            kind,
            title,
            started,
            duration_ms: 0,
            me_path: me_path.to_owned(),
            them_path,
            invited: Vec::new(),
            template: None,
            labels: None,
            title_made_up: false,
        };
        if let Some(dir) = self.shared.journal() {
            pending::save(&dir, &pending::Record { job, replaces: None, nudges: Vec::new(), starts: 0 });
        }
    }

    /// Whether a note of this recording is still to be made.
    pub fn is_kept(&self, me_path: &Path) -> bool {
        self.shared.journal().is_some_and(|dir| pending::load(&dir, me_path).is_some())
    }

    /// The recording is being thrown away: nothing is to be made of it.
    pub fn forget(&self, me_path: &Path) {
        if let Some(dir) = self.shared.journal() {
            pending::remove(&dir, me_path);
        }
    }

    /// Queues again every job the last session did not finish. Returns, as notifications may show
    /// them (`Job::public_label`), the ones queued and the
    /// ones given up on (started `MAX_STARTS` times without ending, or the audio is gone).
    pub fn resume(&self) -> (Vec<String>, Vec<String>) {
        let (mut queued, mut dropped) = (Vec::new(), Vec::new());
        let Some(records) = self.shared.journal().map(|dir| pending::load_all(&dir)) else {
            return (queued, dropped);
        };
        for record in records {
            let pending::Record { job, replaces, nudges, starts } = record;
            // No audio: a start that failed, or a recording thrown away as the app went.
            let gone = !job.me_path.is_file();
            if gone || starts >= pending::MAX_STARTS {
                self.forget(&job.me_path);
                if !gone {
                    dropped.push(job.public_label());
                }
                continue;
            }
            let label = job.public_label();
            // 0: written while still recording (`expect`), so the header is what there is.
            let duration_ms = match job.duration_ms {
                0 => wav_duration_ms(&job.me_path).unwrap_or(0),
                ms => ms,
            };
            if let Some(old) = replaces {
                if let Ok(mut map) = self.shared.replacements.lock() {
                    map.insert(job.me_path.clone(), old);
                }
            }
            self.set_invited(job.me_path.clone(), job.invited);
            self.set_made_up(job.me_path.clone(), &job.title, job.title_made_up);
            self.set_nudges(job.me_path.clone(), nudges);
            let outcome = self.queue(
                job.kind,
                job.title,
                job.started,
                duration_ms,
                job.me_path,
                job.them_path,
                starts,
            );
            match outcome {
                Ok(_) => queued.push(label),
                Err(e) => eprintln!("pending job not queued: {e}"),
            }
        }
        (queued, dropped)
    }

    /// The app is quitting on purpose: the running job's start must not count against it. Returns
    /// true while a job runs, so the caller can leave without running static destructors.
    pub fn quitting(&self) -> bool {
        if !self.is_busy() {
            return false;
        }
        if let Some(dir) = self.shared.journal() {
            for mut record in pending::load_all(&dir).into_iter().filter(|r| r.starts > 0) {
                record.starts -= 1;
                pending::save(&dir, &record);
            }
        }
        true
    }

    /// Runs the two saved WAVs again (after a failure, a cancel or a missing model), as the same
    /// kind of job they were first queued as. A path this session never queued runs as a meeting.
    pub fn reprocess(&self, me_path: PathBuf, them_path: PathBuf, title: String) -> Result<u32, AppError> {
        if !me_path.is_file() {
            return Err(AppError::io(format!("{} does not exist", me_path.display())));
        }
        let started = started_from_raw_name(&me_path)
            .unwrap_or_else(|| chrono::Utc::now().with_timezone(&Belgrade).fixed_offset());
        let duration_ms = wav_duration_ms(&me_path)?;
        let kind = self
            .shared
            .kinds
            .lock()
            .ok()
            .and_then(|kinds| kinds.get(&me_path).cloned())
            .unwrap_or(JobKind::Meeting);
        self.enqueue(kind, title, started, duration_ms, me_path, them_path)
    }

    /// Reprocesses a finished note: queues its WAVs under the note's current `title` and `kind`.
    /// When the job writes its note, that note replaces `old_note` (see `notes::replace_note`).
    pub fn replace_note(
        &self,
        old_note: PathBuf,
        me_path: PathBuf,
        them_path: PathBuf,
        title: String,
        kind: JobKind,
    ) -> Result<u32, AppError> {
        if !me_path.is_file() {
            return Err(AppError::io(format!("{} does not exist", me_path.display())));
        }
        let started = started_from_raw_name(&me_path).ok_or_else(|| {
            AppError::io(format!("{} is not a recording name", me_path.display()))
        })?;
        let duration_ms = wav_duration_ms(&me_path)?;
        let mut pending = self.shared.replacements.lock().map_err(|_| AppError::Internal {
            message: "pipeline state is poisoned".to_owned(),
        })?;
        if pending.contains_key(&me_path) {
            return Err(AppError::Internal {
                message: "this recording is already being reprocessed".to_owned(),
            });
        }
        // The names the old note was made with (M24): a reprocess summarizes with the same invite.
        // An unreadable old note simply has none; `replace_note` in notes.rs fails on it later.
        let (invited, title_by) =
            notes::read_note(&old_note).map(|n| (n.meta.invited, n.meta.title_by)).unwrap_or_default();
        self.set_invited(me_path.clone(), invited);
        self.set_made_up(me_path.clone(), &title, title_by.is_some());
        pending.insert(me_path.clone(), old_note);
        drop(pending);
        self.enqueue(kind, title, started, duration_ms, me_path.clone(), them_path)
            .inspect_err(|_| {
                if let Ok(mut pending) = self.shared.replacements.lock() {
                    pending.remove(&me_path);
                }
            })
    }

    /// Cancels the job that is running now (the transcriber stops within about a second).
    pub fn cancel(&self) {
        self.shared.cancel.store(true, Ordering::SeqCst);
    }

    /// True while a note is being made (a new one, a Reprocess, a voice comment).
    pub fn is_busy(&self) -> bool {
        self.shared.busy.load(Ordering::SeqCst)
    }

    pub fn last_update(&self) -> Option<PipelineUpdate> {
        self.shared.last.lock().ok().and_then(|g| g.clone())
    }
}

fn publish(app: &AppHandle, shared: &Shared, job: &Job, stage: Stage) {
    let update = PipelineUpdate {
        job_id: job.id,
        title: job.title.clone(),
        duration_ms: job.duration_ms,
        me_path: job.me_path.to_string_lossy().into_owned(),
        them_path: job.them_path.to_string_lossy().into_owned(),
        stage,
    };
    if let Ok(mut last) = shared.last.lock() {
        *last = Some(update.clone());
    }
    // A UI that missed an event resyncs from `last`: ignore emit failures.
    let _ = update.emit(app);
    let notice = shared.notices.lock().ok().and_then(|mut n| n.remove(&job.id));
    if let Some(body) = notification_body(job.public_title(), &update.stage, notice.as_deref()) {
        notify(app, &body);
    }
}

/// The notification text for the stages that end a job with a note or an error. A `notice` is
/// one extra line on "Note ready" (something that went wrong quietly on the way).
fn notification_body(title: Option<&str>, stage: &Stage, notice: Option<&str>) -> Option<String> {
    match stage {
        Stage::Done { .. } => {
            let ready = title.map_or_else(|| "Note ready".to_owned(), |t| format!("Note ready: {t}"));
            Some(match notice {
                Some(line) => format!("{ready}\n{line}"),
                None => ready,
            })
        }
        // A note's file name is its title: the popover has the whole message.
        Stage::Failed { message } if message.contains(".md") => {
            Some("Could not finish the note. Open Muninn to see why.".to_owned())
        }
        Stage::Failed { message } => Some(format!("Could not make the note: {message}")),
        _ => None,
    }
}

/// The note kind the Vir hand-over filters on. `None`: this job writes no new note.
fn vir_kind(kind: &JobKind) -> Option<&'static str> {
    match kind {
        JobKind::Meeting | JobKind::InPerson { .. } => Some("meeting"),
        JobKind::Idea => Some("idea"),
        JobKind::Moment(_) => Some("moment"),
        JobKind::Comment { .. } => None,
    }
}

/// The title the note ended up with: its file name without the `YYYY-MM-DD HHMM ` prefix (an
/// idea's title comes from the model, so the job's own title can differ).
fn vir_title(path: &Path, fallback: &str) -> String {
    let stem = path.file_stem().and_then(|s| s.to_str()).unwrap_or_default();
    stem.get(16..)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or(fallback)
        .to_owned()
}

/// The template the user picked by hand on `note` (`template_by: user`), if any. An unreadable
/// note has none: Huginn picks again.
fn hand_picked_template(note: &Path) -> Option<huginn::Template> {
    let meta = notes::read_note(note).ok()?.meta;
    (meta.template_by.as_deref() == Some("user")).then(|| huginn::Template::from_key(meta.template.as_deref()))
}

/// Matches the voices of a reprocessed note to the old note's and writes the names they had into
/// the new note and into Huginn's raw summary (a rerun tells hand-added lines apart with it). Any
/// problem costs only the names: the voices are then asked about again.
fn names_put_back(
    app: &AppHandle,
    old: &Path,
    new: &Path,
    fps: Option<&std::collections::BTreeMap<u8, Vec<f32>>>,
    raw_summary: &std::cell::RefCell<Option<String>>,
) -> Vec<crate::voice_store::Carried> {
    let Some(fps) = fps else { return Vec::new() };
    let put_back = || -> Result<Vec<crate::voice_store::Carried>, AppError> {
        let old_id = notes::read_note(old)?.meta.id;
        let Some(before) = crate::voice_store::read_note_voices(&crate::voice_store::sidecar_dir(app)?, &old_id) else {
            return Ok(Vec::new());
        };
        let mut carried = crate::voice_store::carry(&before, fps);
        let people = notes::read_note(new)?.meta.people;
        // A lone other voice is written as "Oni": there is no `Osoba N` to give the name to.
        let in_note = |to: u8| {
            let stored = format!("Osoba {to}");
            let label = crate::voice_store::label_in_note(&people, &stored);
            people.contains(&label).then_some(label)
        };
        carried.retain(|c| in_note(c.to).is_some());
        let names: Vec<(String, String)> =
            carried.iter().filter_map(|c| Some((in_note(c.to)?, c.name.clone()?))).collect();
        if !names.is_empty() {
            notes::rename_voices_in_file(new, &names)?;
            if let Some(raw) = raw_summary.borrow_mut().as_mut() {
                for (from, to) in &names {
                    *raw = notes::rename_voice_in_summary(raw, from, to);
                }
            }
        }
        Ok(carried)
    };
    put_back().unwrap_or_else(|e| {
        eprintln!("voice names not put back: {e}");
        Vec::new()
    })
}

/// The remembered samples of a reprocessed note follow their voices (`Store::renumber`).
fn move_remembered(app: &AppHandle, note: &Path, carried: &[crate::voice_store::Carried]) {
    let moved = || -> Result<(), AppError> {
        let store = crate::voice_store::store_path(app)?;
        if !store.exists() {
            return Ok(());
        }
        let id = notes::read_note(note)?.meta.id;
        crate::voice_store::update(&store, |s| s.renumber(&id, carried))
    };
    if let Err(e) = moved() {
        eprintln!("remembered voices not moved: {e}");
    }
}

fn process(app: &AppHandle, shared: &Shared, job: &Job) {
    let mut emit = |stage: Stage| publish(app, shared, job, stage);
    // Taken up front: whatever ends this job early (no model, a failure, a cancel) leaves the old
    // note alone and frees the recording for another reprocess.
    let replaces = shared.replacements.lock().ok().and_then(|mut waiting| {
        let old = waiting.remove(&job.me_path);
        if let Ok(mut replacing) = shared.replacing.lock() {
            replacing.clone_from(&old);
        }
        old
    });
    let job = &Job {
        template: replaces.as_deref().and_then(hand_picked_template),
        labels: replaces.as_deref().and_then(|p| notes::read_note(p).ok()).map(|n| n.meta.labels),
        ..job.clone()
    };
    emit(Stage::AudioSaved);

    let models_dir = match models::models_dir(app) {
        Ok(dir) => dir,
        Err(e) => {
            emit(Stage::Failed {
                message: e.to_string(),
            });
            return;
        }
    };
    let Some((model, vad)) = locate_models(&models_dir) else {
        emit(Stage::ModelMissing);
        return;
    };

    // The saved settings as they are when the job starts (defaults only if state is missing).
    let mut settings = app
        .try_state::<AppState>()
        .map_or_else(Settings::default, |s| s.settings_snapshot());
    // `Auto` is resolved once, here, so the note's words, ekavian rewriting, frontmatter and
    // summary all follow the detected language. The others' track decides, the mic when nobody
    // speaks there. A failed or empty detection keeps `Auto` (Serbian words, as before).
    if settings.language == transcribe::Language::Auto {
        let me = if matches!(job.kind, JobKind::InPerson { .. }) { Speaker::Room } else { Speaker::Me };
        let mut tracks = vec![(job.me_path.as_path(), me)];
        if std::fs::metadata(&job.them_path).is_ok_and(|m| m.len() > MIN_TRACK_BYTES) {
            tracks.insert(0, (job.them_path.as_path(), Speaker::Others));
        }
        match transcribe::detect_language(&model, &vad, &tracks) {
            Ok(Some(found)) => settings.language = found,
            Ok(None) => {}
            Err(e) => eprintln!("language detection: {e}"),
        }
    }
    let lang = settings.language;
    // Voice separation (M15) is for the Oni track of a meeting only: not a moment (the dump
    // path), not in-person. Any failure inside leaves the lines as "Oni".
    let separate_voices = settings.separate_voices && matches!(job.kind, JobKind::Meeting);
    // One fingerprint per voice the note shows (M26), saved under the note's id once it exists.
    let fingerprints: std::cell::RefCell<Option<std::collections::BTreeMap<u8, Vec<f32>>>> =
        std::cell::RefCell::new(None);
    let mut transcriber = |speaker: Speaker, wav: &Path, progress: &mut dyn FnMut(u8)| {
        let mut segments = transcribe::transcribe_track(
            &model,
            &vad,
            wav,
            speaker,
            lang,
            &settings.vocabulary,
            progress,
            &shared.cancel,
        )?;
        if separate_voices && speaker == Speaker::Others && !segments.is_empty() {
            let t = std::time::Instant::now();
            let spans = voices::diarize(wav, &models_dir);
            // One speaker split in two by diarization is folded back before the lines are labelled.
            let (spans, mut fps) = voices::merge_phantom_voices(wav, &models_dir, spans);
            voices::apply(&mut segments, spans.as_deref());
            let kept = voices::voices_in(&segments);
            if let Some(fps) = fps.as_mut() {
                fps.retain(|voice, _| kept.contains(voice));
            }
            if spans.is_some() && !kept.is_empty() {
                eprintln!(
                    "voices: {} of {} voices fingerprinted (diarization and fingerprints {:.1}s)",
                    fps.as_ref().map_or(0, std::collections::BTreeMap::len),
                    kept.len(),
                    t.elapsed().as_secs_f32()
                );
                *fingerprints.borrow_mut() = fps;
            }
        }
        Ok(segments)
    };
    // The note's date in Belgrade, so "do petka" resolves against the meeting, not today.
    let date = job.started.with_timezone(&Belgrade).date_naive();
    // Huginn's own copy of each summary (M19), kept apart from the note: the raw output of the
    // meeting or in-person summary, saved under the note's id once the note exists.
    let huginn_dir = match huginn::sidecar_dir(app) {
        Ok(dir) => Some(dir),
        Err(e) => {
            eprintln!("huginn sidecar dir: {e}");
            None
        }
    };
    let raw_summary: std::cell::RefCell<Option<String>> = std::cell::RefCell::new(None);
    let summarizer = |title: &str, transcript: &str, my_notes: &[ParsedNoteLine]| -> Result<Summary, AppError> {
        let summary = tauri::async_runtime::block_on(huginn::summarize(
            &settings,
            &keychain::get_key,
            title,
            transcript,
            &settings.vocabulary,
            date,
            my_notes,
            &job.invited,
            // The user's pick on the note being reprocessed; otherwise Huginn picks (M25).
            job.template,
            job_labels(job, &settings),
        ))?;
        *raw_summary.borrow_mut() = Some(summary.markdown.clone());
        Ok(summary)
    };
    let moment_image = match &job.kind {
        JobKind::Moment(ctx) => ctx.image_b64.as_deref(),
        _ => None,
    };
    let shaper = |what: Shape, title: &str, transcript: &str| -> Result<Summary, AppError> {
        let summary = tauri::async_runtime::block_on(huginn::shape(
            &settings,
            &keychain::get_key,
            what,
            title,
            transcript,
            &settings.vocabulary,
            date,
            moment_image.filter(|_| what == Shape::Moment),
        ))?;
        if matches!(what, Shape::InPerson) {
            *raw_summary.borrow_mut() = Some(summary.markdown.clone());
        }
        Ok(summary)
    };
    match run_job(job, &settings, &mut transcriber, &summarizer, &shaper, &mut emit) {
        Ok(path) => {
            // A reprocess: names given to the voices before come back first (ticks go by owner).
            let carried = match &replaces {
                Some(old) if separate_voices => names_put_back(app, old, &path, fingerprints.borrow().as_ref(), &raw_summary),
                _ => Vec::new(),
            };
            // Then the new note takes the old one's place before anyone is told it is done.
            let old_path = replaces.clone();
            let (path, replaced) = match replaces {
                Some(old) => {
                    let outcome = settings.notes_dir().and_then(|dir| {
                        notes::replace_note(
                            &old,
                            &path,
                            &|p| crate::meetings::trash_note_in(&dir, p),
                            huginn_dir.as_deref(),
                        )
                    });
                    match outcome {
                        Ok(final_path) => (final_path, true),
                        Err(e) => {
                            crate::index::reindex_in_background(app);
                            emit(Stage::Failed {
                                message: format!(
                                    "The new note was written ({}), but it could not replace the old one: {e}. Both notes are kept.",
                                    path.display()
                                ),
                            });
                            return;
                        }
                    }
                }
                None => (path, false),
            };
            // The raw summary, under the final note's id (a reprocessed note keeps the old id).
            // Only when Huginn wrote one: a failed summary leaves the previous copy in place.
            if let (Some(dir), Some(raw)) = (huginn_dir.as_deref(), raw_summary.borrow().as_deref()) {
                huginn::save_sidecar(dir, &path, raw);
            }
            // The voice fingerprints, under the same id; a reprocess overwrites (or removes) them.
            if separate_voices {
                match crate::voice_store::sidecar_dir(app) {
                    Ok(dir) => crate::voice_store::save_for_note(&dir, &path, fingerprints.borrow().as_ref(), &carried),
                    Err(e) => eprintln!("voice fingerprints not saved: {e}"),
                }
            }
            if replaced && separate_voices {
                move_remembered(app, &path, &carried);
            }
            // Huginn's live nudges, under the same id (only a fresh meeting has any).
            let nudges = shared.nudges.lock().ok().and_then(|mut m| m.remove(&job.me_path));
            if let Some(nudges) = nudges {
                match huginn::nudge_dir(app) {
                    Ok(dir) => huginn::save_nudges(&dir, &path, &nudges),
                    Err(e) => eprintln!("huginn nudges not saved: {e}"),
                }
            }
            if let Some(notice) = notepad_notice(job) {
                if let Ok(mut notices) = shared.notices.lock() {
                    notices.insert(job.id, notice);
                }
            }
            emit(Stage::Done {
                note_path: path.to_string_lossy().into_owned(),
            });
            crate::index::reindex_in_background(app);
            // A note Huginn just named took a new file name.
            if let Some(old) = old_path.filter(|old| *old != path) {
                crate::meetings::announce_move(app, &old, &path);
                crate::meetings::tell_vir(app, &path, Some(&old));
            }
            // Optional and off this thread: a missing or broken `vir` can never touch the note.
            // A voice comment only extends a moment note that was already handed over; a replaced
            // note was handed over when it was first made.
            if let Some(kind) = vir_kind(&job.kind).filter(|_| !replaced) {
                crate::vir_hook::after_note(app, &path, kind, &vir_title(&path, &job.title));
            }
            // Asked for on the in-person screen: the draft opens once; a failure only notifies.
            if matches!(job.kind, JobKind::InPerson { mail_after: true, .. }) {
                if let Err(e) = crate::mail::draft_summary_mail(app, &path) {
                    eprintln!("mail draft: {e}");
                    notify(app, &format!("Could not open the mail draft: {e}"));
                }
            }
        }
        Err(AppError::TranscribeCancelled) => emit(Stage::Cancelled),
        Err(e) => emit(Stage::Failed {
            message: e.to_string(),
        }),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn raw_fixture(tag: &str, files: &[&str]) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("muninn-raw-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        for f in files {
            std::fs::write(dir.join(f), b"x").unwrap();
        }
        dir
    }

    #[test]
    fn raw_wavs_are_found_by_minute_name_then_seconds_name() {
        let minute = raw_fixture("minute", &["2026-11-23_1957_me.wav", "2026-11-23_1957_them.wav"]);
        let at = DateTime::parse_from_rfc3339("2026-11-23T19:57:00+01:00").unwrap();
        let (me, them) = find_raw_wavs(&minute, at).unwrap();
        assert_eq!(me, minute.join("2026-11-23_1957_me.wav"));
        assert_eq!(them, minute.join("2026-11-23_1957_them.wav"));

        let seconds = raw_fixture("seconds", &["2026-11-23_195742_me.wav"]);
        let at = DateTime::parse_from_rfc3339("2026-11-23T19:57:42+01:00").unwrap();
        let (me, them) = find_raw_wavs(&seconds, at).unwrap();
        assert_eq!(me, seconds.join("2026-11-23_195742_me.wav"));
        assert_eq!(them, seconds.join("2026-11-23_195742_them.wav"), "them is named even when absent");
        // Both names present: the minute name wins.
        let both = raw_fixture("both", &["2026-11-23_1957_me.wav", "2026-11-23_195700_me.wav"]);
        let at = DateTime::parse_from_rfc3339("2026-11-23T19:57:00+01:00").unwrap();
        assert_eq!(find_raw_wavs(&both, at).unwrap().0, both.join("2026-11-23_1957_me.wav"));
    }

    #[test]
    fn raw_wav_names_use_belgrade_time_in_winter_and_summer() {
        // The note's date may carry any offset; the file name is Belgrade wall-clock time.
        let winter = raw_fixture("winter", &["2026-01-15_0905_me.wav"]);
        let at = DateTime::parse_from_rfc3339("2026-01-15T08:05:00+00:00").unwrap();
        assert!(find_raw_wavs(&winter, at).is_some(), "UTC+1 in winter");
        let summer = raw_fixture("summer", &["2026-07-01_0905_me.wav"]);
        let at = DateTime::parse_from_rfc3339("2026-07-01T07:05:00+00:00").unwrap();
        assert!(find_raw_wavs(&summer, at).is_some(), "UTC+2 in summer");
        let wrong = DateTime::parse_from_rfc3339("2026-07-01T08:05:00+00:00").unwrap();
        assert!(find_raw_wavs(&summer, wrong).is_none());
    }

    #[test]
    fn missing_raw_wavs_give_none() {
        let empty = raw_fixture("empty", &[]);
        let at = DateTime::parse_from_rfc3339("2026-11-23T19:57:00+01:00").unwrap();
        assert!(find_raw_wavs(&empty, at).is_none());
        // Only the other track: no recording to run.
        let them_only = raw_fixture("themonly", &["2026-11-23_1957_them.wav"]);
        assert!(find_raw_wavs(&them_only, at).is_none());
        assert!(find_raw_wavs(Path::new("/nonexistent/raw"), at).is_none());
    }

    #[test]
    fn the_vir_hand_over_kind_and_title() {
        let mut job_kinds = [
            (JobKind::Meeting, Some("meeting")),
            (JobKind::InPerson { consent_at: "00:07".to_owned(), mail_after: false }, Some("meeting")),
            (JobKind::Idea, Some("idea")),
            (JobKind::Comment { note_path: PathBuf::from("/n/m.md") }, None),
        ];
        for (kind, expected) in &mut job_kinds {
            assert_eq!(vir_kind(kind), *expected);
        }
        let path = Path::new("/n/Ideas/2026-11-19 1030 Naplata po satu.md");
        assert_eq!(vir_title(path, "Ideja"), "Naplata po satu", "the note's own title, not the job's");
        assert_eq!(vir_title(Path::new("/n/short.md"), "Fallback"), "Fallback");
    }

    /// A plain text scan, not a parse: in the production part of each source file (before its
    /// test module), every `transcribe_track(` call's sixth argument must mention `vocabulary`,
    /// never be an empty list. New call sites (M9 and M10 added consent.rs) must be added here.
    #[test]
    fn every_transcribe_track_call_passes_the_vocabulary() {
        let sources = [
            ("pipeline.rs", include_str!("pipeline.rs")),
            ("consent.rs", include_str!("consent.rs")),
            ("watch.rs", include_str!("watch.rs")),
            ("moment.rs", include_str!("moment.rs")),
            ("controller.rs", include_str!("controller.rs")),
        ];
        let mut calls = 0;
        for (name, src) in sources {
            let prod = src.split("#[cfg(test)]").next().unwrap();
            for (at, _) in prod.match_indices("transcribe_track(") {
                let args = &prod[at + "transcribe_track(".len()..];
                let mut depth = 1;
                let end = args
                    .char_indices()
                    .find(|&(_, c)| {
                        match c {
                            '(' | '[' => depth += 1,
                            ')' | ']' => depth -= 1,
                            _ => {}
                        }
                        depth == 0
                    })
                    .map_or(args.len(), |(i, _)| i);
                let list: Vec<&str> = args[..end].split(',').map(str::trim).collect();
                assert!(
                    list.iter().any(|a| a.contains("vocabulary")),
                    "{name}: a transcribe_track call has no vocabulary argument: {:?}",
                    &args[..end]
                );
                assert!(
                    !args[..end].contains("&[]"),
                    "{name}: a transcribe_track call passes an empty list: {:?}",
                    &args[..end]
                );
                calls += 1;
            }
        }
        assert_eq!(calls, 2, "expected the pipeline and the consent check; update this test for a new call site");
    }

    fn temp_dir(tag: &str) -> PathBuf {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!("muninn-pipe-{tag}-{}-{nanos}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn job(dir: &Path, with_them: bool) -> Job {
        let me = dir.join("2026-11-19_0905_me.wav");
        let them = dir.join("2026-11-19_0905_them.wav");
        std::fs::write(&me, vec![0u8; 4096]).unwrap();
        if with_them {
            std::fs::write(&them, vec![0u8; 4096]).unwrap();
        }
        Job {
            id: 1,
            kind: JobKind::Meeting,
            title: "Rivian prep".to_owned(),
            started: started_from_raw_name(&me).unwrap(),
            duration_ms: 38 * 60_000,
            me_path: me,
            them_path: them,
            invited: Vec::new(),
            template: None,
            labels: None,
            title_made_up: false,
        }
    }

    #[test]
    fn an_english_language_setting_writes_an_english_note_and_a_reprocess_keeps_the_notes_set() {
        let dir = temp_dir("english");
        let job = job(&dir, true);
        let base = settings(&dir);
        let settings = Settings { language: crate::transcribe::Language::En, ..base.clone() };
        let path = run_job(
            &job,
            &settings,
            &mut |speaker, _, _| match speaker {
                Speaker::Me => Ok(vec![seg(5.0, Speaker::Me, "Hello")]),
                _ => Ok(vec![seg(0.0, Speaker::Others, "Hi there")]),
            },
            &|_, _, _| Ok(Summary { markdown: "## Summary\n\nShort.\n\n## Actions\n\n- [ ] Me: reply".to_owned(), engine: "claude", template: None, title: None }),
            &mut |_| {},
        )
        .unwrap();
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(text.contains("labels: en\n"), "{text}");
        assert!(text.contains("> [!note]- Transcript\n> [00:00] Them: Hi there\n> [00:05] Me: Hello"), "{text}");
        assert!(text.contains("people: [\"Me\", \"Them\"]"), "{text}");
        assert_eq!(notes::parse_note(&text).unwrap().meta.labels, labels::Labels::En);
        // The same recording with the language setting on Serbian is the note it always was; a job
        // that replaces an English note keeps English even then.
        let sr_settings = Settings { language: crate::transcribe::Language::Sr, ..base };
        assert_eq!(job_labels(&job, &sr_settings), labels::Labels::Sr);
        assert_eq!(job_labels(&Job { labels: Some(labels::Labels::En), ..job.clone() }, &sr_settings), labels::Labels::En);
    }

    /// The meeting tests below predate `shape`: they keep calling `run_job` with five arguments.
    fn run_job(
        job: &Job,
        settings: &Settings,
        transcribe: &mut TranscribeFn<'_>,
        summarize: &SummarizeFn<'_>,
        emit: &mut dyn FnMut(Stage),
    ) -> Result<PathBuf, AppError> {
        super::run_job(job, settings, transcribe, summarize, &|_, _, _| panic!("a meeting is not shaped"), emit)
    }

    fn settings(dir: &Path) -> Settings {
        Settings {
            notes_folder: dir.join("notes").to_string_lossy().into_owned(),
            ..Settings::default()
        }
    }

    fn seg(start_s: f64, speaker: Speaker, text: &str) -> Segment {
        Segment {
            start_s,
            end_s: start_s + 1.0,
            speaker,
            text: text.to_owned(),
            voice: None,
        }
    }

    fn ok_summary() -> Summary {
        Summary {
            markdown: "## Sažetak\n\nTekst.".to_owned(),
            engine: "claude",
            template: None,
            title: None,
        }
    }

    /// Fake transcriber: reports 50 and 100 percent, returns one line per speaker.
    fn fake(speaker: Speaker, _: &Path, progress: &mut dyn FnMut(u8)) -> Result<Vec<Segment>, AppError> {
        progress(50);
        progress(100);
        Ok(match speaker {
            Speaker::Me => vec![seg(5.0, Speaker::Me, "Cao")],
            Speaker::Others => vec![seg(0.0, Speaker::Others, "Zdravo")],
            Speaker::Room => vec![
                seg(0.5, Speaker::Room, "Snimam radi beleški, važi?"),
                seg(7.4, Speaker::Room, "Važi, nema problema."),
            ],
        })
    }

    #[test]
    fn stages_run_in_order_and_the_note_is_written() {
        let dir = temp_dir("order");
        let job = job(&dir, true);
        let mut stages = Vec::new();
        let path = run_job(
            &job,
            &settings(&dir),
            &mut fake,
            &|_, _, _| Ok(ok_summary()),
            &mut |s| stages.push(s),
        )
        .unwrap();

        assert_eq!(
            stages,
            vec![
                Stage::Transcribing { track: Speaker::Me, percent: 0 },
                Stage::Transcribing { track: Speaker::Me, percent: 25 },
                Stage::Transcribing { track: Speaker::Me, percent: 50 },
                Stage::Transcribing { track: Speaker::Others, percent: 50 },
                Stage::Transcribing { track: Speaker::Others, percent: 75 },
                Stage::Transcribing { track: Speaker::Others, percent: 100 },
                Stage::Summarizing,
                Stage::WritingNote,
            ]
        );
        assert!(path.ends_with("notes/2026-11-19 0905 Rivian prep.md"));
        let note = notes::read_note(&path).unwrap();
        assert_eq!(note.meta.duration_min, 38);
        assert_eq!(note.meta.date, "2026-11-19T09:05:00+01:00");
        assert_eq!(note.transcript, "[00:00] Oni: Zdravo\n[00:05] Ja: Cao");
        assert_eq!(note.summary_md, "## Sažetak\n\nTekst.");
        assert_eq!(note.meta.summary_engine.as_deref(), Some("claude"));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// What `process` does around the real transcriber for the Oni track (M15), with the spans
    /// of a fake diarization.
    fn with_voices(spans: Option<Vec<voices::VoiceSpan>>) -> impl FnMut(Speaker, &Path, &mut dyn FnMut(u8)) -> Result<Vec<Segment>, AppError> {
        move |speaker, wav, progress| {
            let mut segments = fake(speaker, wav, progress)?;
            if speaker == Speaker::Others {
                voices::apply(&mut segments, spans.as_deref());
            }
            Ok(segments)
        }
    }

    fn note_file(dir: &Path, transcribe: &mut TranscribeFn<'_>) -> String {
        let job = job(dir, true);
        let path = run_job(&job, &settings(dir), transcribe, &|_, _, _| Ok(ok_summary()), &mut |_| {}).unwrap();
        std::fs::read_to_string(path).unwrap()
    }

    /// Golden: when diarization gives nothing (no model, an error, one voice), the note is the
    /// same bytes as without the feature.
    #[test]
    fn no_diarization_result_gives_the_note_of_today() {
        let (a, b) = (temp_dir("golden-a"), temp_dir("golden-b"));
        let today = note_file(&a, &mut fake);
        let fallback = note_file(&b, &mut with_voices(None));
        assert_eq!(fallback, today);
        assert!(today.contains("people: [\"Ja\", \"Oni\"]"), "{today}");
        assert!(today.contains("[00:00] Oni: Zdravo"));
        std::fs::remove_dir_all(&a).unwrap();
        std::fs::remove_dir_all(&b).unwrap();
    }

    /// Golden (M24): a meeting with an invite gets one more frontmatter line, last; the rest of the
    /// note is the same bytes as without it, and a meeting with no event has no such line.
    #[test]
    fn the_invite_adds_one_frontmatter_line_and_nothing_else() {
        let (a, b) = (temp_dir("invite-a"), temp_dir("invite-b"));
        let plain_job = job(&a, true);
        let plain = std::fs::read_to_string(
            run_job(&plain_job, &settings(&a), &mut fake, &|_, _, _| Ok(ok_summary()), &mut |_| {}).unwrap(),
        )
        .unwrap();
        assert!(!plain.contains("invited"), "{plain}");

        let invited_job = Job { invited: vec!["Nevena Petrović".to_owned(), "Marko \"M\"".to_owned()], ..job(&b, true) };
        let path = run_job(&invited_job, &settings(&b), &mut fake, &|_, _, _| Ok(ok_summary()), &mut |_| {}).unwrap();
        let with = std::fs::read_to_string(path).unwrap();
        let line = "invited: [\"Nevena Petrović\", \"Marko \\\"M\\\"\"]\n";
        assert!(with.contains(&format!("url: null\n{line}---\n")), "{with}");
        assert_eq!(with.replacen(line, "", 1), plain);
        let back = notes::parse_note(&with).unwrap();
        assert_eq!(back.meta.invited, ["Nevena Petrović", "Marko \"M\""]);
        std::fs::remove_dir_all(&a).unwrap();
        std::fs::remove_dir_all(&b).unwrap();
    }

    /// M25: the template picked from the title is written as the last frontmatter line; a title that
    /// picks nothing leaves the note as it was.
    #[test]
    fn the_title_picks_a_template_that_is_written_to_the_frontmatter() {
        let (a, b) = (temp_dir("template-a"), temp_dir("template-b"));
        let plain = std::fs::read_to_string(
            run_job(&job(&a, true), &settings(&a), &mut fake, &|_, _, _| Ok(ok_summary()), &mut |_| {}).unwrap(),
        )
        .unwrap();
        assert!(!plain.contains("template:"), "{plain}");

        let sales_job = Job { title: "Demo za Rivian".to_owned(), ..job(&b, true) };
        let path = run_job(&sales_job, &settings(&b), &mut fake, &|_, _, _| Ok(ok_summary()), &mut |_| {}).unwrap();
        let with = std::fs::read_to_string(path).unwrap();
        assert!(with.contains("url: null\ntemplate: sales\n---\n"), "{with}");
        assert_eq!(notes::parse_note(&with).unwrap().meta.template.as_deref(), Some("sales"));
        std::fs::remove_dir_all(&a).unwrap();
        std::fs::remove_dir_all(&b).unwrap();
    }

    /// Huginn's own pick (the `Vrsta:` line) wins over the title; the user's pick on a reprocessed
    /// note wins over both and is written as the user's.
    #[test]
    fn huginns_pick_is_written_and_a_hand_pick_beats_it() {
        let (a, b, c) = (temp_dir("pick-a"), temp_dir("pick-b"), temp_dir("pick-c"));
        let interview = |_: &str, _: &str, _: &[ParsedNoteLine]| {
            Ok(Summary { template: Some(huginn::Template::Interview), ..ok_summary() })
        };
        let sales_job = Job { title: "Demo za Rivian".to_owned(), ..job(&a, true) };
        let text = std::fs::read_to_string(run_job(&sales_job, &settings(&a), &mut fake, &interview, &mut |_| {}).unwrap()).unwrap();
        assert!(text.contains("url: null\ntemplate: interview\n---\n"), "{text}");

        // Huginn picking General writes no key, even when the title would have said sales.
        let general = |_: &str, _: &str, _: &[ParsedNoteLine]| {
            Ok(Summary { template: Some(huginn::Template::General), ..ok_summary() })
        };
        let sales_job = Job { title: "Demo za Rivian".to_owned(), ..job(&b, true) };
        let text = std::fs::read_to_string(run_job(&sales_job, &settings(&b), &mut fake, &general, &mut |_| {}).unwrap()).unwrap();
        assert!(!text.contains("template"), "{text}");

        let mine = Job { template: Some(huginn::Template::General), ..job(&c, true) };
        let text = std::fs::read_to_string(run_job(&mine, &settings(&c), &mut fake, &interview, &mut |_| {}).unwrap()).unwrap();
        assert!(text.contains("url: null\ntemplate: general\ntemplate_by: user\n---\n"), "{text}");
        for d in [a, b, c] {
            std::fs::remove_dir_all(&d).unwrap();
        }
    }

    #[test]
    fn only_a_template_the_user_picked_is_kept_for_a_reprocess() {
        let dir = temp_dir("hand-picked");
        let started = started_from_raw_name(Path::new("2026-11-19_0900_me.wav")).unwrap();
        let base = NoteMeta::meeting("T", started, 1, "sr", Some("claude"), false);
        let write = |name: &str, meta: &NoteMeta| {
            let sub = dir.join(name);
            std::fs::create_dir_all(&sub).unwrap();
            notes::write_note(&sub, started, meta, "## Sažetak\n\nx", "[00:00] Ja: a").unwrap()
        };
        let plain = write("plain", &base);
        let huginns = write("huginn", &NoteMeta { template: Some("sales".to_owned()), ..base.clone() });
        let users = write(
            "user",
            &NoteMeta { template: Some("general".to_owned()), template_by: Some("user".to_owned()), ..base.clone() },
        );
        assert_eq!(hand_picked_template(&plain), None);
        assert_eq!(hand_picked_template(&huginns), None, "Huginn's pick may change on a reprocess");
        assert_eq!(hand_picked_template(&users), Some(huginn::Template::General));
        assert_eq!(hand_picked_template(&dir.join("missing.md")), None);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn separated_voices_reach_the_transcript_and_the_people_list() {
        let dir = temp_dir("voices");
        let job = job(&dir, true);
        let transcribe = |speaker: Speaker, _: &Path, _: &mut dyn FnMut(u8)| {
            Ok(match speaker {
                Speaker::Me => vec![seg(5.0, Speaker::Me, "Cao")],
                _ => vec![seg(0.0, Speaker::Others, "Zdravo"), seg(8.0, Speaker::Others, "Ja sam Isidora")],
            })
        };
        let summarized = std::cell::RefCell::new(String::new());
        let mut wrapped = |speaker: Speaker, wav: &Path, progress: &mut dyn FnMut(u8)| {
            let mut segments = transcribe(speaker, wav, progress)?;
            let spans = vec![
                voices::VoiceSpan { start_s: 0.0, end_s: 1.0, voice: 1 },
                voices::VoiceSpan { start_s: 8.0, end_s: 9.0, voice: 2 },
            ];
            if speaker == Speaker::Others {
                voices::apply(&mut segments, Some(&spans));
            }
            Ok(segments)
        };
        let path = run_job(
            &job,
            &settings(&dir),
            &mut wrapped,
            &|_, transcript, _| {
                *summarized.borrow_mut() = transcript.to_owned();
                Ok(ok_summary())
            },
            &mut |_| {},
        )
        .unwrap();
        let note = notes::read_note(&path).unwrap();
        assert_eq!(note.transcript, "[00:00] Osoba 1: Zdravo\n[00:05] Ja: Cao\n[00:08] Osoba 2: Ja sam Isidora");
        assert_eq!(note.meta.people, ["Ja", "Osoba 1", "Osoba 2"]);
        assert_eq!(*summarized.borrow(), note.transcript, "Huginn sees the same labels");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn without_a_them_file_only_me_is_transcribed_over_the_full_range() {
        let dir = temp_dir("solo");
        let job = job(&dir, false);
        let mut stages = Vec::new();
        run_job(&job, &settings(&dir), &mut fake, &|_, _, _| Ok(ok_summary()), &mut |s| {
            stages.push(s)
        })
        .unwrap();
        let percents: Vec<u8> = stages
            .iter()
            .filter_map(|s| match s {
                Stage::Transcribing { track: Speaker::Me, percent } => Some(*percent),
                _ => None,
            })
            .collect();
        assert_eq!(percents, [0, 50, 100]);
        assert!(!stages.iter().any(|s| matches!(s, Stage::Transcribing { track: Speaker::Others, .. })));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_failing_summary_still_writes_the_note_with_the_error() {
        let dir = temp_dir("sumfail");
        let job = job(&dir, true);
        let path = run_job(
            &job,
            &settings(&dir),
            &mut fake,
            &|_, _, _| {
                Err(AppError::Summarize {
                    message: "no key".to_owned(),
                })
            },
            &mut |_| {},
        )
        .unwrap();
        let note = notes::read_note(&path).unwrap();
        assert_eq!(
            note.summary_md,
            "## Sažetak\n\nSažetak nije uspeo: summary failed: no key\nPokreni ponovo: Rerun summary u aplikaciji."
        );
        // The engine that was attempted (the default is Claude), not null.
        assert_eq!(note.meta.summary_engine.as_deref(), Some("claude"));
        assert!(note.transcript.contains("Ja: Cao"));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn lines_from_the_sidecar_reach_the_summary_and_the_note() {
        use crate::notepad::{LineKind, Notepad, Tag};
        let dir = temp_dir("pad");
        let job = job(&dir, true);
        let mut pad = Notepad::new(notepad::sidecar_path(&job.me_path));
        pad.upsert("a", "probni zadatak", Some(Tag::Action), 192_400).unwrap();
        pad.add_moment(300_000).unwrap();

        let seen = std::cell::RefCell::new(Vec::new());
        let path = run_job(
            &job,
            &settings(&dir),
            &mut fake,
            &|_, _, my| {
                seen.borrow_mut().extend_from_slice(my);
                Ok(ok_summary())
            },
            &mut |_| {},
        )
        .unwrap();

        // The summarizer got the lines (whole seconds), ...
        let seen = seen.into_inner();
        assert_eq!(seen.len(), 2);
        assert_eq!((seen[0].ts_s, seen[0].tag, seen[0].text.as_str()), (192, Some(Tag::Action), "probni zadatak"));
        assert_eq!(seen[1].kind, LineKind::Moment);
        // ... the note carries the section between the summary and the transcript, ...
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(
            text.contains("Tekst.\n\n## Moje beleške\n\n- [03:12] {action} probni zadatak\n- [05:00] {moment}\n\n> [!note]- Transkript\n"),
            "{text}"
        );
        assert_eq!(notes::read_note(&path).unwrap().my_notes, seen);
        // ... and the sidecar stays, with the exact milliseconds.
        assert_eq!(notepad::load(&notepad::sidecar_path(&job.me_path)).unwrap()[0].t_ms, 192_400);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn no_sidecar_means_no_section_and_an_empty_outline() {
        let dir = temp_dir("nopad");
        let job = job(&dir, true);
        let called = std::cell::Cell::new(false);
        let path = run_job(
            &job,
            &settings(&dir),
            &mut fake,
            &|_, _, my| {
                called.set(true);
                assert!(my.is_empty());
                Ok(ok_summary())
            },
            &mut |_| {},
        )
        .unwrap();
        assert!(called.get());
        assert!(!std::fs::read_to_string(&path).unwrap().contains("Moje beleške"));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn an_unreadable_sidecar_does_not_cost_the_note() {
        let dir = temp_dir("badpad");
        let job = job(&dir, true);
        std::fs::write(notepad::sidecar_path(&job.me_path), "{broken").unwrap();
        let path = run_job(&job, &settings(&dir), &mut fake, &|_, _, my| {
            assert!(my.is_empty());
            Ok(ok_summary())
        }, &mut |_| {})
        .unwrap();
        assert!(!std::fs::read_to_string(&path).unwrap().contains("Moje beleške"));
        assert!(notepad::sidecar_path(&job.me_path).exists(), "the sidecar is left for a look");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn no_speech_fails_and_writes_no_note() {
        let dir = temp_dir("nospeech");
        let job = job(&dir, true);
        let err = run_job(
            &job,
            &settings(&dir),
            &mut |_, _, _| Ok(Vec::new()),
            &|_, _, _| Ok(ok_summary()),
            &mut |_| {},
        )
        .unwrap_err();
        assert!(matches!(err, AppError::Transcribe { .. }));
        assert!(!dir.join("notes").exists());
        assert!(job.me_path.exists() && job.them_path.exists());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn cancel_stops_before_summary_and_keeps_audio() {
        let dir = temp_dir("cancel");
        let job = job(&dir, true);
        let mut stages = Vec::new();
        let err = run_job(
            &job,
            &settings(&dir),
            &mut |_, _, _| Err(AppError::TranscribeCancelled),
            &|_, _, _| Ok(ok_summary()),
            &mut |s| stages.push(s),
        )
        .unwrap_err();
        assert!(matches!(err, AppError::TranscribeCancelled));
        assert_eq!(stages, vec![Stage::Transcribing { track: Speaker::Me, percent: 0 }]);
        assert!(!dir.join("notes").exists());
        assert!(job.me_path.exists());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn only_done_and_failed_notify() {
        let done = Stage::Done { note_path: "/x.md".to_owned() };
        assert_eq!(notification_body(Some("Rivian prep"), &done, None).as_deref(), Some("Note ready: Rivian prep"));
        let failed = Stage::Failed { message: "no speech".to_owned() };
        assert_eq!(
            notification_body(Some("Rivian prep"), &failed, None).as_deref(),
            Some("Could not make the note: no speech")
        );
        for s in [Stage::AudioSaved, Stage::Summarizing, Stage::WritingNote, Stage::Cancelled, Stage::ModelMissing] {
            assert_eq!(notification_body(Some("t"), &s, Some("x")), None);
        }
    }

    #[test]
    fn a_made_up_title_never_reaches_a_notification() {
        let dir = temp_dir("public-title");
        let typed = Job { title: "Rok i cena".to_owned(), ..job(&dir, true) };
        let made_up = Job { title_made_up: true, ..typed.clone() };
        let done = Stage::Done { note_path: "/n/Rok i cena.md".to_owned() };
        assert_eq!(notification_body(typed.public_title(), &done, None).as_deref(), Some("Note ready: Rok i cena"));
        assert_eq!(notification_body(made_up.public_title(), &done, None).as_deref(), Some("Note ready"));
        assert_eq!(notification_body(made_up.public_title(), &done, Some("x")).as_deref(), Some("Note ready\nx"));
        assert_eq!((typed.public_label(), made_up.public_label()), ("“Rok i cena”".to_owned(), "an earlier call".to_owned()));
        // The new note could not take the old one's place: the error has its path.
        let failed = Stage::Failed { message: "The new note was written (/n/Rok i cena.md), but".to_owned() };
        assert!(!notification_body(Some("Sastanak"), &failed, None).unwrap().contains("Rok"));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    // The unreadable-sidecar case used to reach `eprintln!` only.
    #[test]
    fn the_done_notification_carries_the_unreadable_notepad_line() {
        let dir = temp_dir("padnotice");
        let job = job(&dir, false);
        assert_eq!(notepad_notice(&job), None, "no sidecar means nothing was typed");

        let sidecar = notepad::sidecar_path(&job.me_path);
        std::fs::write(&sidecar, "{ not json").unwrap();
        let notice = notepad_notice(&job).expect("a corrupt sidecar must be reported");
        assert!(notice.contains("notepad lines could not be read"), "{notice}");
        assert!(notice.contains(&*sidecar.to_string_lossy()), "says where the lines are: {notice}");

        let done = Stage::Done { note_path: "/x.md".to_owned() };
        let body = notification_body(Some("Rivian prep"), &done, Some(&notice)).unwrap();
        assert!(body.starts_with("Note ready: Rivian prep\n") && body.contains("could not be read"), "{body}");

        // The note is still made, and the sidecar stays on disk.
        let mut stages = Vec::new();
        let path = run_job(&job, &settings(&dir), &mut |_, _, _| Ok(vec![seg(0.0, Speaker::Me, "Zdravo")]),
            &|_, _, _| Ok(ok_summary()), &mut |s| stages.push(s)).unwrap();
        assert!(path.exists());
        assert!(sidecar.exists());

        // Other kinds never read the sidecar, so they never report it.
        let idea = Job { kind: JobKind::Idea, ..job.clone() };
        assert_eq!(notepad_notice(&idea), None);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn raw_names_give_belgrade_start_times() {
        let t = started_from_raw_name(Path::new("/x/2026-11-19_0905_me.wav")).unwrap();
        assert_eq!(t.to_rfc3339(), "2026-11-19T09:05:00+01:00");
        let t = started_from_raw_name(Path::new("2026-07-01_090542_them.wav")).unwrap();
        assert_eq!(t.to_rfc3339(), "2026-07-01T09:05:42+02:00");
        let t = started_from_raw_name(Path::new("2026-07-01_090542_2_me.wav")).unwrap();
        assert_eq!(t.to_rfc3339(), "2026-07-01T09:05:42+02:00");
        assert!(started_from_raw_name(Path::new("1731990000_me.wav")).is_none());
    }

    fn write_wav(path: &Path, frames: u32) {
        let spec = hound::WavSpec {
            channels: 1,
            sample_rate: 16_000,
            bits_per_sample: 16,
            sample_format: hound::SampleFormat::Int,
        };
        let mut w = hound::WavWriter::create(path, spec).unwrap();
        for _ in 0..frames {
            w.write_sample(0i16).unwrap();
        }
        w.finalize().unwrap();
    }

    fn test_pipeline() -> (Pipeline, mpsc::Receiver<Job>) {
        let (tx, rx) = mpsc::channel();
        (Pipeline { tx, shared: Arc::new(Shared::new(None)) }, rx)
    }

    // M24: the invite's names travel with the recording, only for a meeting, and survive a reprocess.
    #[test]
    fn the_invited_names_reach_the_job_of_a_meeting_and_its_reprocess() {
        let dir = temp_dir("invited-queue");
        let (pipeline, rx) = test_pipeline();
        let started = chrono::Utc::now().fixed_offset();
        let me = dir.join("2026-11-19_0900_me.wav");
        let them = dir.join("2026-11-19_0900_them.wav");
        write_wav(&me, 16_000);
        let names = vec!["Nevena Petrović".to_owned(), "Marko".to_owned()];
        pipeline.set_invited(me.clone(), names.clone());
        pipeline.enqueue(JobKind::Meeting, "T".to_owned(), started, 1000, me.clone(), them.clone()).unwrap();
        assert_eq!(rx.recv().unwrap().invited, names);
        pipeline.reprocess(me.clone(), them.clone(), "T".to_owned()).unwrap();
        assert_eq!(rx.recv().unwrap().invited, names, "a reprocess lost the invite");

        // No event: nothing kept, nothing sent. Another kind never takes names.
        pipeline.set_invited(me.clone(), Vec::new());
        pipeline.enqueue(JobKind::Meeting, "T".to_owned(), started, 1000, me.clone(), them.clone()).unwrap();
        assert!(rx.recv().unwrap().invited.is_empty());
        pipeline.set_invited(me.clone(), names);
        pipeline.enqueue(JobKind::Idea, "T".to_owned(), started, 1000, me, them).unwrap();
        assert!(rx.recv().unwrap().invited.is_empty());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    // M24: replacing a note summarizes with the names the old note was made with.
    #[test]
    fn replace_note_takes_the_invited_names_from_the_old_note() {
        let dir = temp_dir("invited-replace");
        let (pipeline, rx) = test_pipeline();
        let me = dir.join("2026-11-19_0900_me.wav");
        write_wav(&me, 16_000);
        let meta = NoteMeta {
            invited: vec!["Nevena Petrović".to_owned()],
            ..NoteMeta::meeting("T", started_from_raw_name(&me).unwrap(), 1, "sr", Some("claude"), false)
        };
        let old = notes::write_note(&dir, started_from_raw_name(&me).unwrap(), &meta, "## Sažetak\n\nx", "[00:00] Ja: a").unwrap();
        pipeline.replace_note(old, me.clone(), dir.join("2026-11-19_0900_them.wav"), "T".to_owned(), JobKind::Meeting).unwrap();
        assert_eq!(rx.recv().unwrap().invited, ["Nevena Petrović"]);

        // An old note without the key (every note before M24) queues no names.
        let plain = NoteMeta::meeting("U", started_from_raw_name(&me).unwrap(), 1, "sr", Some("claude"), false);
        let old = notes::write_note(&dir, started_from_raw_name(&me).unwrap(), &plain, "## Sažetak\n\nx", "[00:00] Ja: a").unwrap();
        pipeline.shared.replacements.lock().unwrap().clear();
        pipeline.replace_note(old, me, dir.join("2026-11-19_0900_them.wav"), "U".to_owned(), JobKind::Meeting).unwrap();
        assert!(rx.recv().unwrap().invited.is_empty());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    // D1: before the fix `reprocess` always queued `JobKind::Meeting`.
    #[test]
    fn reprocess_runs_a_job_again_as_the_kind_it_was_queued_as() {
        let dir = temp_dir("reprocess-kind");
        let (pipeline, rx) = test_pipeline();
        let started = chrono::Utc::now().fixed_offset();
        let kinds = [
            JobKind::Idea,
            JobKind::InPerson { consent_at: "00:07".to_owned(), mail_after: true },
            JobKind::Comment { note_path: dir.join("Moments/m.md") },
        ];
        for (i, kind) in kinds.into_iter().enumerate() {
            let me = dir.join(format!("2026-11-19_090{i}_me.wav"));
            let them = dir.join(format!("2026-11-19_090{i}_them.wav"));
            write_wav(&me, 16_000);
            pipeline
                .enqueue(kind.clone(), "T".to_owned(), started, 1000, me.clone(), them.clone())
                .unwrap();
            assert_eq!(rx.recv().unwrap().kind, kind);
            pipeline.reprocess(me, them, "T".to_owned()).unwrap();
            let again = rx.recv().unwrap();
            assert_eq!(again.kind, kind, "reprocess changed the job kind");
            assert_eq!(again.duration_ms, 1000);
        }
        // A recording this session never queued still runs (as a meeting, the old default).
        let stray = dir.join("2026-11-19_0959_me.wav");
        write_wav(&stray, 160);
        pipeline.reprocess(stray, dir.join("x_them.wav"), "T".to_owned()).unwrap();
        assert_eq!(rx.recv().unwrap().kind, JobKind::Meeting);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    // A12+B2: before the fix the worker loop had no `catch_unwind`, so a panic in one job ended
    // the thread, the job never reported, and every later job was refused.
    #[test]
    fn a_panicking_job_is_reported_failed_and_the_next_job_still_runs() {
        let (pipeline, rx) = test_pipeline();
        let started = chrono::Utc::now().fixed_offset();
        for title in ["boom", "fine"] {
            pipeline
                .enqueue(JobKind::Meeting, title.to_owned(), started, 1, PathBuf::from(title), PathBuf::new())
                .unwrap();
        }
        drop(pipeline);
        let mut ran = Vec::new();
        let mut failed = Vec::new();
        work_loop(
            rx,
            &Shared::new(None),
            |job| {
                assert!(job.title != "boom", "simulated crash in the job");
                ran.push(job.title.clone());
            },
            |job, message| failed.push((job.title.clone(), message)),
        );
        assert_eq!(ran, ["fine"]);
        assert_eq!(failed.len(), 1);
        assert_eq!(failed[0].0, "boom");
        assert!(failed[0].1.contains("simulated crash"), "{}", failed[0].1);
        assert!(failed[0].1.contains("audio is kept"), "{}", failed[0].1);
    }

    #[test]
    fn work_loop_marks_busy_only_while_running() {
        let (pipeline, rx) = test_pipeline();
        let started = chrono::Utc::now().fixed_offset();
        for title in ["fine", "boom"] {
            pipeline
                .enqueue(JobKind::Meeting, title.to_owned(), started, 1, PathBuf::from(title), PathBuf::new())
                .unwrap();
        }
        drop(pipeline);
        let shared = Shared::new(None);
        let busy = &shared.busy;
        let mut seen = Vec::new();
        work_loop(
            rx,
            &shared,
            |job| {
                seen.push(busy.load(Ordering::SeqCst));
                assert!(job.title != "boom", "simulated crash");
            },
            |_, _| {},
        );
        assert_eq!(seen, [true, true]);
        assert!(!busy.load(Ordering::SeqCst), "a panicking job leaves it false too");
    }

    #[test]
    fn models_are_located_only_when_both_are_present() {
        let dir = temp_dir("models");
        assert!(locate_models(&dir).is_none());
        // Wrong size means not present (a partial or foreign file).
        std::fs::write(dir.join(models::VAD.name), b"x").unwrap();
        assert!(locate_models(&dir).is_none());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    // ---------- M9: idea, moment, comment ----------

    fn no_summary(_: &str, _: &str, _: &[ParsedNoteLine]) -> Result<Summary, AppError> {
        panic!("only a meeting is summarized with the meeting prompt")
    }

    fn idea_job(dir: &Path) -> Job {
        let me = dir.join("2026-11-19_1030_me.wav");
        std::fs::write(&me, vec![0u8; 4096]).unwrap();
        Job {
            id: 2,
            kind: JobKind::Idea,
            title: "Ideja".to_owned(),
            started: started_from_raw_name(&me).unwrap(),
            duration_ms: 70_000,
            me_path: me,
            // An idea has no system track: this file never exists.
            them_path: dir.join("2026-11-19_1030_them.wav"),
            invited: Vec::new(),
            template: None,
            labels: None,
            title_made_up: false,
        }
    }

    fn moment_ctx(dir: &Path) -> MomentCtx {
        MomentCtx {
            title: "Karpathy talk".to_owned(),
            url: Some("https://x.test/v".to_owned()),
            app: Some("Google Chrome".to_owned()),
            screenshot: Some(dir.join("notes/Moments/2026-11-19 1100 Karpathy talk.png")),
            image_b64: None,
            seconds: 90,
        }
    }

    fn moment_job(dir: &Path) -> Job {
        let wav = dir.join("2026-11-19_1100_moment.wav");
        std::fs::write(&wav, vec![0u8; 4096]).unwrap();
        Job {
            id: 3,
            kind: JobKind::Moment(moment_ctx(dir)),
            title: "Karpathy talk".to_owned(),
            started: started_from_raw_name(&wav).unwrap(),
            duration_ms: 90_000,
            me_path: wav,
            them_path: dir.join("none.wav"),
            invited: Vec::new(),
            template: None,
            labels: None,
            title_made_up: false,
        }
    }

    #[test]
    fn an_idea_transcribes_me_only_and_lands_in_ideas() {
        let dir = temp_dir("idea");
        let job = idea_job(&dir);
        let tracks = std::cell::RefCell::new(Vec::new());
        let shaped = std::cell::RefCell::new(Vec::new());
        let mut stages = Vec::new();
        let path = super::run_job(
            &job,
            &settings(&dir),
            &mut |speaker, _, progress| {
                tracks.borrow_mut().push(speaker);
                progress(100);
                Ok(vec![seg(0.0, Speaker::Me, "naplata po satu")])
            },
            &no_summary,
            &|what, title, transcript| {
                shaped.borrow_mut().push((what, title.to_owned(), transcript.to_owned()));
                Ok(Summary {
                    markdown: "Naslov: Naplata po satu\n\n## What\nX\n\n## Next step\nNema.".to_owned(),
                    engine: "claude",
                    template: None,
                    title: None,
                })
            },
            &mut |s| stages.push(s),
        )
        .unwrap();

        assert_eq!(*tracks.borrow(), [Speaker::Me], "mic only, even if a them file existed");
        assert_eq!(shaped.borrow()[0], (Shape::Idea, "Ideja".to_owned(), "[00:00] Ja: naplata po satu".to_owned()));
        assert_eq!(path, dir.join("notes/Ideas/2026-11-19 1030 Naplata po satu.md"));
        let note = notes::read_note(&path).unwrap();
        assert_eq!(note.meta.kind, "idea");
        assert_eq!(note.meta.title, "Naplata po satu");
        assert_eq!(note.meta.duration_min, 2, "70 s rounds up");
        assert_eq!(note.meta.people, ["Ja"]);
        assert_eq!(note.meta.mode, None);
        assert_eq!(note.summary_md, "## What\nX\n\n## Next step\nNema.");
        assert_eq!(note.transcript, "[00:00] Ja: naplata po satu");
        assert_eq!(
            stages,
            vec![
                Stage::Transcribing { track: Speaker::Me, percent: 0 },
                Stage::Transcribing { track: Speaker::Me, percent: 100 },
                Stage::Summarizing,
                Stage::WritingNote,
            ]
        );
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn an_idea_whose_summary_fails_is_still_written_with_the_error() {
        let dir = temp_dir("idea-fail");
        let job = idea_job(&dir);
        let path = super::run_job(
            &job,
            &settings(&dir),
            &mut fake,
            &no_summary,
            &|_, _, _| Err(AppError::Summarize { message: "no key".to_owned() }),
            &mut |_| {},
        )
        .unwrap();
        let note = notes::read_note(&path).unwrap();
        assert_eq!(note.meta.title, "Ideja");
        assert!(note.summary_md.contains("Sažetak nije uspeo: summary failed: no key"));
        assert_eq!(note.meta.summary_engine.as_deref(), Some("claude"));
        assert!(note.transcript.contains("Ja: Cao"));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn an_idea_with_no_speech_is_an_error_and_writes_nothing() {
        let dir = temp_dir("idea-quiet");
        let job = idea_job(&dir);
        let err = super::run_job(&job, &settings(&dir), &mut |_, _, _| Ok(Vec::new()), &no_summary, &|_, _, _| panic!("nothing to shape"), &mut |_| {})
            .unwrap_err();
        assert!(matches!(err, AppError::Transcribe { .. }));
        assert!(!dir.join("notes").exists());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_moment_with_an_empty_transcript_is_a_note_not_an_error() {
        let dir = temp_dir("moment-empty");
        let job = moment_job(&dir);
        let mut stages = Vec::new();
        let path = super::run_job(
            &job,
            &settings(&dir),
            &mut |speaker, _, _| {
                assert_eq!(speaker, Speaker::Others, "the dump is system audio");
                Ok(Vec::new())
            },
            &no_summary,
            &|_, _, _| panic!("silence is not sent to the model"),
            &mut |s| stages.push(s),
        )
        .unwrap();
        assert_eq!(path, dir.join("notes/Moments/2026-11-19 1100 Karpathy talk.md"));
        let note = notes::read_note(&path).unwrap();
        assert_eq!(note.meta.kind, "moment");
        assert_eq!(note.meta.url.as_deref(), Some("https://x.test/v"));
        assert_eq!(note.meta.duration_min, 2);
        assert_eq!(note.meta.summary_engine, None);
        assert_eq!(
            note.summary_md,
            "![[2026-11-19 1100 Karpathy talk.png]]\n\nIzvor: Google Chrome · https://x.test/v\n\nNema govora."
        );
        assert_eq!(note.transcript, "");
        assert!(!stages.contains(&Stage::Summarizing));
        assert_eq!(stages.last(), Some(&Stage::WritingNote));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_moment_with_no_speech_but_a_picture_for_claude_is_summarized_from_the_screen() {
        let dir = temp_dir("moment-image-only");
        let mut job = moment_job(&dir);
        job.kind = JobKind::Moment(MomentCtx { image_b64: Some("AAAA".to_owned()), ..moment_ctx(&dir) });
        let mut stages = Vec::new();
        let path = super::run_job(
            &job,
            &settings(&dir),
            &mut |_, _, _| Ok(Vec::new()),
            &no_summary,
            &|what, title, transcript| {
                assert_eq!((what, title, transcript), (Shape::Moment, "Karpathy talk", ""));
                Ok(Summary { markdown: "Slajd o agentima.".to_owned(), engine: "claude", template: None, title: None })
            },
            &mut |s| stages.push(s),
        )
        .unwrap();
        let note = notes::read_note(&path).unwrap();
        assert!(note.summary_md.ends_with("Slajd o agentima."));
        assert_eq!(note.meta.summary_engine.as_deref(), Some("claude"));
        assert!(stages.contains(&Stage::Summarizing));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_moment_with_speech_is_shaped_and_skips_missing_context() {
        let dir = temp_dir("moment-speech");
        let mut job = moment_job(&dir);
        job.kind = JobKind::Moment(MomentCtx {
            url: None,
            app: None,
            screenshot: None,
            image_b64: None,
            ..moment_ctx(&dir)
        });
        let path = super::run_job(
            &job,
            &settings(&dir),
            &mut |_, _, _| Ok(vec![seg(3.0, Speaker::Others, "zanimljiv deo")]),
            &no_summary,
            &|what, title, _| {
                assert_eq!((what, title), (Shape::Moment, "Karpathy talk"));
                Ok(Summary { markdown: "Govori o agentima.".to_owned(), engine: "claude", template: None, title: None })
            },
            &mut |_| {},
        )
        .unwrap();
        let note = notes::read_note(&path).unwrap();
        assert_eq!(note.summary_md, "Govori o agentima.", "no embed, no source line");
        assert_eq!(note.meta.summary_engine.as_deref(), Some("claude"));
        assert_eq!(note.transcript, "[00:03] Oni: zanimljiv deo");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_comment_appends_my_voice_to_the_moment_note_and_writes_no_new_note() {
        let dir = temp_dir("comment");
        let mut moment = moment_job(&dir);
        let note_path = super::run_job(&moment, &settings(&dir), &mut |_, _, _| Ok(Vec::new()), &no_summary, &|_, _, _| panic!(), &mut |_| {}).unwrap();
        let before = std::fs::read_to_string(&note_path).unwrap();

        let clip = dir.join("2026-11-19_1105_me.wav");
        std::fs::write(&clip, vec![0u8; 4096]).unwrap();
        moment.kind = JobKind::Comment { note_path: note_path.clone() };
        moment.me_path = clip;
        let mut stages = Vec::new();
        let done = super::run_job(
            &moment,
            &settings(&dir),
            &mut |speaker, _, _| {
                assert_eq!(speaker, Speaker::Me);
                Ok(vec![seg(0.0, Speaker::Me, "proveri ovo"), seg(4.0, Speaker::Me, "sa timom")])
            },
            &no_summary,
            &|_, _, _| panic!("a comment is not summarized"),
            &mut |s| stages.push(s),
        )
        .unwrap();
        assert_eq!(done, note_path.canonicalize().unwrap());
        let after = std::fs::read_to_string(&note_path).unwrap();
        assert!(after.contains("\n\n## Moj glas\n\nproveri ovo sa timom\n\n> [!note]- Transkript"), "{after}");
        let cut = before.rfind("\n> [!note]- Transkript").unwrap() + 1;
        assert!(after.starts_with(&before[..cut]) && after.ends_with(&before[cut..]));
        assert_eq!(std::fs::read_dir(dir.join("notes/Moments")).unwrap().count(), 1, "still one note");
        assert_eq!(stages.last(), Some(&Stage::WritingNote));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_comment_for_a_note_outside_the_notes_folder_is_refused_before_transcribing() {
        let dir = temp_dir("comment-out");
        let stray = dir.join("stray.md");
        std::fs::write(&stray, "x").unwrap();
        std::fs::create_dir_all(dir.join("notes")).unwrap();
        let mut job = idea_job(&dir);
        job.kind = JobKind::Comment { note_path: stray };
        let err = super::run_job(&job, &settings(&dir), &mut |_, _, _| panic!("must not transcribe"), &no_summary, &|_, _, _| panic!(), &mut |_| {})
            .unwrap_err();
        assert!(matches!(err, AppError::Note { .. }), "{err}");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    fn in_person_job(dir: &Path) -> Job {
        let mut j = job(dir, false);
        j.kind = JobKind::InPerson {
            consent_at: "00:07".to_owned(),
            mail_after: false,
        };
        j.title = "Kafa sa Markom".to_owned();
        j.duration_ms = 12 * 60_000;
        j
    }

    #[test]
    fn an_in_person_job_transcribes_one_track_as_govornik_and_writes_the_consent_frontmatter() {
        let dir = temp_dir("inperson");
        let job = in_person_job(&dir);
        let mut tracks = Vec::new();
        let mut stages = Vec::new();
        let shaped = std::cell::RefCell::new(Vec::new());
        let path = super::run_job(
            &job,
            &settings(&dir),
            &mut |speaker, wav, progress| {
                tracks.push((speaker, wav.to_path_buf()));
                fake(speaker, wav, progress)
            },
            &|_, _, _| panic!("an in-person job is not summarized as a meeting"),
            &|what, title, transcript| {
                shaped.borrow_mut().push((what, title.to_owned(), transcript.to_owned()));
                Ok(ok_summary())
            },
            &mut |s| stages.push(s),
        )
        .unwrap();

        assert_eq!(tracks, vec![(Speaker::Room, job.me_path.clone())], "the mic is the only track");
        assert_eq!(stages.last(), Some(&Stage::WritingNote));
        let transcript = "[00:00] Govornik: Snimam radi beleški, važi?\n[00:07] Govornik: Važi, nema problema.";
        assert_eq!(
            shaped.borrow().as_slice(),
            [(Shape::InPerson, "Kafa sa Markom".to_owned(), transcript.to_owned())],
            "the consent exchange stays in the transcript"
        );

        assert!(path.ends_with("notes/2026-11-19 0905 Kafa sa Markom.md"), "same folder and name as meetings");
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(text.contains("\nkind: meeting\n"));
        assert!(text.contains("\nmode: in_person\n"));
        assert!(text.contains("\npeople: [\"Govornik\"]\n"));
        assert!(text.contains("\nconsent: verbal\n"));
        assert!(text.contains("\nconsent_at: \"00:07\"\n"));
        assert!(text.contains("\naudio_deleted: false\n"));
        let note = notes::read_note(&path).unwrap();
        assert_eq!(note.meta.duration_min, 12);
        assert_eq!(note.meta.summary_engine.as_deref(), Some("claude"));
        assert_eq!(note.transcript, transcript);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn an_in_person_job_with_no_speech_fails_and_a_failed_summary_still_writes_the_note() {
        let dir = temp_dir("inperson-edge");
        let job = in_person_job(&dir);
        let err = super::run_job(&job, &settings(&dir), &mut |_, _, _| Ok(Vec::new()), &no_summary, &|_, _, _| panic!(), &mut |_| {})
            .unwrap_err();
        assert!(matches!(err, AppError::Transcribe { .. }), "{err}");

        let path = super::run_job(
            &job,
            &settings(&dir),
            &mut fake,
            &no_summary,
            &|_, _, _| Err(AppError::Summarize { message: "no key".to_owned() }),
            &mut |_| {},
        )
        .unwrap();
        let note = notes::read_note(&path).unwrap();
        assert!(note.summary_md.contains("Sažetak nije uspeo"));
        assert_eq!(note.meta.consent_at.as_deref(), Some("00:07"));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn minutes_round_up_and_are_at_least_one() {
        for (ms, min) in [(0, 1), (1, 1), (60_000, 1), (60_001, 2), (90_000, 2), (180_000, 3)] {
            assert_eq!(minutes_up(ms), min, "{ms}");
        }
    }

    fn pipeline_over(pending: &Path) -> (Pipeline, mpsc::Receiver<Job>) {
        let (tx, rx) = mpsc::channel();
        let shared = Arc::new(Shared::new(Some(pending.to_owned())));
        (Pipeline { tx, shared }, rx)
    }

    // 2026-12-21: a quit during voice split lost the note, because the queue lived in memory only.
    #[test]
    fn a_job_the_app_quit_on_is_queued_again_at_the_next_launch() {
        let dir = temp_dir("pending-resume");
        let pending_dir = dir.join("pending");
        let me = dir.join("2026-12-21_2047_me.wav");
        let them = dir.join("2026-12-21_2047_them.wav");
        write_wav(&me, 16_000);
        let started = started_from_raw_name(&me).unwrap();
        let nudges = vec![huginn::NudgeNote { text: "n".to_owned(), at_ms: 5 }];

        // First session: queued and picked up by the worker, which never gets to the end.
        let (first, rx) = pipeline_over(&pending_dir);
        first.set_invited(me.clone(), vec!["Marko".to_owned()]);
        first.set_nudges(me.clone(), nudges.clone());
        first.enqueue(JobKind::Meeting, "Call".to_owned(), started, 1000, me.clone(), them).unwrap();
        let job = rx.recv().unwrap();
        let mut record = pending::load(&pending_dir, &me).unwrap();
        record.starts = 1;
        pending::save(&pending_dir, &record);
        first.shared.busy.store(true, Ordering::SeqCst);
        assert!(first.quitting());
        assert_eq!(pending::load(&pending_dir, &me).unwrap().starts, 0, "a clean quit counted");

        // Second session.
        let (second, rx) = pipeline_over(&pending_dir);
        assert_eq!(second.resume(), (vec!["“Call”".to_owned()], Vec::new()));
        let again = rx.recv().unwrap();
        assert_eq!(pending::load(&pending_dir, &me).unwrap().starts, 0);
        assert_eq!((again.kind, again.started, again.duration_ms), (job.kind, started, 1000));
        assert_eq!((again.me_path, again.them_path, again.invited), (job.me_path, job.them_path, job.invited));
        assert_eq!(second.shared.nudges.lock().unwrap().get(&me), Some(&nudges));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_finished_job_leaves_nothing_and_one_that_keeps_dying_is_given_up() {
        let dir = temp_dir("pending-done");
        let pending_dir = dir.join("pending");
        let me = dir.join("2026-12-21_2047_me.wav");
        write_wav(&me, 16_000);
        let started = started_from_raw_name(&me).unwrap();

        for panics in [false, true] {
            let (pipeline, rx) = pipeline_over(&pending_dir);
            pipeline.enqueue(JobKind::Idea, "I".to_owned(), started, 1000, me.clone(), me.clone()).unwrap();
            let shared = Arc::clone(&pipeline.shared);
            drop(pipeline);
            let mut starts_while_running = None;
            work_loop(
                rx,
                &shared,
                |job| {
                    starts_while_running = pending::load(&pending_dir, &job.me_path).map(|r| r.starts);
                    assert!(!panics, "boom");
                },
                |_, _| {},
            );
            assert_eq!(starts_while_running, Some(1));
            assert!(pending::load(&pending_dir, &me).is_none(), "panics={panics}");
        }

        let (pipeline, rx) = pipeline_over(&pending_dir);
        pipeline.enqueue(JobKind::Idea, "I".to_owned(), started, 1000, me.clone(), me.clone()).unwrap();
        let mut record = pending::load(&pending_dir, &me).unwrap();
        record.starts = pending::MAX_STARTS;
        pending::save(&pending_dir, &record);
        rx.recv().unwrap();
        assert_eq!(pipeline.resume(), (Vec::new(), vec!["“I”".to_owned()]));
        assert!(rx.try_recv().is_err());
        assert!(pending::load(&pending_dir, &me).is_none());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_reprocess_that_was_cut_off_still_replaces_the_old_note() {
        let dir = temp_dir("pending-replace");
        let pending_dir = dir.join("pending");
        let me = dir.join("2026-11-19_0900_me.wav");
        write_wav(&me, 16_000);
        let old = dir.join("old.md");
        let (first, _rx) = pipeline_over(&pending_dir);
        first.replace_note(old.clone(), me.clone(), me.clone(), "T".to_owned(), JobKind::Meeting).unwrap();
        let (second, _rx) = pipeline_over(&pending_dir);
        second.resume();
        assert_eq!(second.shared.replacements.lock().unwrap().get(&me), Some(&old));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    // A quit before or during Stop: the record was written while recording.
    #[test]
    fn a_recording_the_app_quit_on_becomes_a_note_job() {
        let dir = temp_dir("pending-expect");
        let pending_dir = dir.join("pending");
        let me = dir.join("2026-12-21_2047_me.wav");
        let thrown = dir.join("2026-12-21_2100_me.wav");
        write_wav(&me, 32_000);
        write_wav(&thrown, 16);
        let (first, _rx) = pipeline_over(&pending_dir);
        first.expect(JobKind::Meeting, "Call".to_owned(), &me);
        first.expect(JobKind::Idea, "Gone".to_owned(), &thrown);
        first.forget(&thrown);
        // A start that failed leaves no audio: dropped without a word.
        first.expect(JobKind::Idea, "Never".to_owned(), &dir.join("2026-12-21_2200_me.wav"));

        let (second, rx) = pipeline_over(&pending_dir);
        assert_eq!(second.resume(), (vec!["“Call”".to_owned()], Vec::new()));
        let job = rx.try_recv().unwrap();
        assert_eq!((job.duration_ms, job.them_path), (2000, dir.join("2026-12-21_2047_them.wav")));
        assert_eq!(job.started, started_from_raw_name(&me).unwrap());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_job_that_ends_leaves_the_record_of_a_later_job_of_the_same_recording() {
        let dir = temp_dir("pending-twice");
        let pending_dir = dir.join("pending");
        let me = dir.join("2026-12-21_2047_me.wav");
        write_wav(&me, 16);
        let started = started_from_raw_name(&me).unwrap();
        let (pipeline, rx) = pipeline_over(&pending_dir);
        for _ in 0..2 {
            pipeline.enqueue(JobKind::Idea, "I".to_owned(), started, 1, me.clone(), me.clone()).unwrap();
        }
        let first = rx.recv().unwrap();
        let (tx, only_first) = mpsc::channel();
        tx.send(first).unwrap();
        drop(tx);
        work_loop(only_first, &pipeline.shared, |_| {}, |_, _| {});
        assert!(pending::load(&pending_dir, &me).is_some(), "the second job lost its record");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn only_a_me_track_can_be_made_into_a_note() {
        let dir = temp_dir("recovery-pair");
        let me = dir.join("2026-12-21_2047_me.wav");
        // Mic only (in-person, idea, clip): never a meeting note.
        write_wav(&me, 16);
        assert_eq!(recording_pair(&me), None);
        write_wav(&dir.join("2026-12-21_2047_them.wav"), 16);
        assert_eq!(recording_pair(&me), Some((me.clone(), dir.join("2026-12-21_2047_them.wav"))));
        // The other track, picked by mistake, means the same recording.
        assert_eq!(recording_pair(&dir.join("2026-12-21_2047_them.wav")).map(|p| p.0), Some(me));
        assert_eq!(recording_pair(&dir.join("2026-12-21_2047_moment.wav")), None);
        assert_eq!(recording_pair(&dir.join("song_me.wav")), None);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// The post-Stop chain (language detection, both tracks, voices, merge) on a real recording,
    /// transcript only, written to `MUNINN_OUT`; no summary, no note, nothing else touched:
    /// `MUNINN_ME_WAV=.. MUNINN_THEM_WAV=.. MUNINN_OUT=.. cargo test --release real_chain -- --ignored --nocapture`
    #[test]
    #[ignore = "needs the real models and a recorded call"]
    fn real_chain_writes_transcript() {
        let home = std::path::PathBuf::from(std::env::var("HOME").unwrap());
        let models_dir = home.join("Library/Application Support/com.growthqlab.muninn/models");
        let (model, vad) = locate_models(&models_dir).expect("models");
        let me = std::path::PathBuf::from(std::env::var("MUNINN_ME_WAV").expect("MUNINN_ME_WAV"));
        let them = std::path::PathBuf::from(std::env::var("MUNINN_THEM_WAV").expect("MUNINN_THEM_WAV"));
        let out = std::env::var("MUNINN_OUT").expect("MUNINN_OUT");
        let lang = transcribe::detect_language(&model, &vad, &[(&them, Speaker::Others), (&me, Speaker::Me)]).expect("detect").unwrap_or(transcribe::Language::Auto);
        println!("language: {lang:?}");
        let cancel = std::sync::atomic::AtomicBool::new(false);
        let run = |wav: &Path, speaker: Speaker| {
            let mut segs = transcribe::transcribe_track(&model, &vad, wav, speaker, lang, &[], |_| {}, &cancel).expect("transcribe");
            if speaker == Speaker::Others {
                voices::apply(&mut segs, voices::diarize(wav, &models_dir).as_deref());
            }
            segs
        };
        let tracks = vec![run(&me, Speaker::Me), run(&them, Speaker::Others)];
        let segments = transcribe::merge(transcribe::drop_bleed(tracks));
        let labels = labels::Labels::for_language(lang.label());
        let people = voices::people(&segments, labels);
        println!("{} lines; people {people:?}", segments.len());
        std::fs::write(out, transcribe::render_transcript_in(&segments, labels)).expect("write");
    }

    #[test]
    fn a_call_nobody_named_is_written_under_huginns_title() {
        let (a, b, c) = (temp_dir("title-a"), temp_dir("title-b"), temp_dir("title-c"));
        let titled = || Ok(Summary { title: Some("Rok i cena".to_owned()), ..ok_summary() });
        let call = Job { title: "Sastanak".to_owned(), ..job(&a, true) };
        let path = run_job(&call, &settings(&a), &mut fake, &|_, _, _| titled(), &mut |_| {}).unwrap();
        assert!(path.file_name().unwrap().to_string_lossy().ends_with(" Rok i cena.md"));
        let meta = notes::read_note(&path).unwrap().meta;
        assert_eq!((meta.title.as_str(), meta.title_by.as_deref()), ("Rok i cena", Some("huginn")));

        let room = Job { title: "Razgovor".to_owned(), ..in_person_job(&b) };
        let mut heard = |_: Speaker, _: &Path, _: &mut dyn FnMut(u8)| Ok(vec![seg(0.5, Speaker::Room, "Cena je ista.")]);
        let path = super::run_job(&room, &settings(&b), &mut heard, &|_, _, _| panic!("not a meeting"), &|_, _, _| titled(), &mut |_| {}).unwrap();
        assert_eq!(notes::read_note(&path).unwrap().meta.title_by.as_deref(), Some("huginn"));

        // No summary, no title: the note keeps the name it started with.
        let call = Job { title: "Sastanak".to_owned(), ..job(&c, true) };
        let path = run_job(&call, &settings(&c), &mut fake, &|_, _, _| Err(AppError::io("offline")), &mut |_| {}).unwrap();
        let meta = notes::read_note(&path).unwrap().meta;
        assert_eq!((meta.title.as_str(), meta.title_by), ("Sastanak", None));
        for d in [a, b, c] {
            std::fs::remove_dir_all(d).unwrap();
        }
    }

    #[test]
    fn a_made_up_title_keeps_its_mark_through_a_cancelled_reprocess() {
        let dir = temp_dir("made-up");
        let (pipeline, rx) = test_pipeline();
        let me = dir.join("2026-11-19_0900_me.wav");
        let them = dir.join("2026-11-19_0900_them.wav");
        write_wav(&me, 16_000);
        let started = started_from_raw_name(&me).unwrap();
        let mut meta = NoteMeta::meeting("Rok i cena", started, 1, "sr", Some("claude"), false);
        meta.title_by = Some(notes::TITLE_BY_HUGINN.to_owned());
        let old = notes::write_note(&dir, started, &meta, "## Sažetak\n\nx", "[00:00] Ja: a").unwrap();

        assert!(!pipeline.is_replacing(&old));
        pipeline.replace_note(old.clone(), me.clone(), them.clone(), "Rok i cena".to_owned(), JobKind::Meeting).unwrap();
        assert!(pipeline.is_replacing(&old), "waiting in the queue counts");
        assert!(rx.recv().unwrap().title_made_up);

        // Cancelled: the job is gone, and "Process again" brings only the title.
        pipeline.shared.replacements.lock().unwrap().clear();
        *pipeline.shared.replacing.lock().unwrap() = Some(old.clone());
        assert!(pipeline.is_replacing(&old), "so does running");
        *pipeline.shared.replacing.lock().unwrap() = None;
        pipeline.reprocess(me.clone(), them.clone(), "Rok i cena".to_owned()).unwrap();
        let again = Job { title_made_up: rx.recv().unwrap().title_made_up, title: "Rok i cena".to_owned(), ..job(&dir, true) };
        let path = run_job(&again, &settings(&dir), &mut fake, &|_, _, _| Ok(ok_summary()), &mut |_| {}).unwrap();
        assert_eq!(notes::read_note(&path).unwrap().meta.title_by.as_deref(), Some("huginn"), "marked before it replaces anything");

        // A title the user typed instead is theirs.
        pipeline.reprocess(me, them, "Moj naslov".to_owned()).unwrap();
        assert!(!rx.recv().unwrap().title_made_up);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_job_saved_by_an_older_version_still_loads() {
        let dir = temp_dir("old-job");
        let mut old = serde_json::to_value(job(&dir, true)).unwrap();
        old.as_object_mut().unwrap().remove("title_made_up").unwrap();
        assert!(!serde_json::from_value::<Job>(old).unwrap().title_made_up);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn open_note_finds_the_last_note_under_its_new_name() {
        let (pipeline, _rx) = test_pipeline();
        let update = PipelineUpdate {
            job_id: 1,
            title: "Sastanak".to_owned(),
            duration_ms: 1,
            me_path: String::new(),
            them_path: String::new(),
            stage: Stage::Done { note_path: "/n/a.md".to_owned() },
        };
        *pipeline.shared.last.lock().unwrap() = Some(update);
        pipeline.note_moved(Path::new("/n/other.md"), Path::new("/n/x.md"));
        pipeline.note_moved(Path::new("/n/a.md"), Path::new("/n/b.md"));
        assert_eq!(pipeline.last_update().unwrap().stage, Stage::Done { note_path: "/n/b.md".to_owned() });
    }
}
