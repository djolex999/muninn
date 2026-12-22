//! A recording session. One recorder thread owns both cpal streams (so `Stream` never has to be
//! `Send`), emits level events and performs stop/discard. State lives here, in Rust; the webview
//! only displays it.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::mpsc::{self, RecvTimeoutError};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use chrono::{DateTime, Utc};
use chrono_tz::Europe::Belgrade;
use chrono_tz::Tz;
use serde::{Deserialize, Serialize};
use specta::Type;
use tauri::AppHandle;
use tauri_specta::Event;

use super::clock::SessionClock;
use super::input::{self, TrackShared};
use super::tap::SystemTap;
use super::writer::{self, Msg, WriterHandle, WriterReport};
use crate::error::AppError;
use crate::notepad::{self, Notepad};

/// ~15 Hz level updates.
const LEVEL_INTERVAL: Duration = Duration::from_millis(66);

#[derive(Debug, Clone, Serialize, Deserialize, Type, Event)]
pub struct Levels {
    pub elapsed_ms: u32,
    pub me_peak: f32,
    pub them_peak: f32,
    /// Milliseconds since the track's last callback. Large means idle or no permission (L1).
    pub me_idle_ms: u32,
    pub them_idle_ms: u32,
}

/// What a session is for. A meeting records both tracks; an idea and a voice comment (clip)
/// record the microphone only.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Type)]
pub enum SessionKind {
    Meeting,
    Idea,
    Clip,
    /// A conversation in the room: the microphone only, after verbal consent (M10).
    InPerson,
}

impl SessionKind {
    /// Only a meeting opens the system tap and writes a `_them.wav`.
    pub fn records_system_audio(self) -> bool {
        self == Self::Meeting
    }
}

#[derive(Debug, Serialize, Type)]
pub struct RecordingResult {
    pub kind: SessionKind,
    pub title: String,
    /// RFC 3339, Europe/Belgrade offset.
    pub started_at: String,
    pub me_path: String,
    /// Where the system-audio track would be. Does not exist for an idea or a clip.
    pub them_path: String,
    pub duration_ms: u32,
    pub xruns: u32,
    pub me_gaps: u32,
    pub them_gaps: u32,
    /// 16 kHz frames written per track; equal (within a frame or two) when aligned.
    pub me_frames: u32,
    pub them_frames: u32,
    /// The microphone that was actually recorded, its channel count and per-channel peaks
    /// (before the mono downmix): explains a quiet "Me" track.
    pub mic_device: String,
    pub mic_channels: u32,
    pub mic_channel_peaks: Vec<f32>,
    /// Set when the recording was kept but something went wrong after it (one track failed, or
    /// the note could not be queued). Says where the audio is.
    pub problem: Option<String>,
}

#[derive(Debug, Serialize, Type)]
pub struct RecordingStatus {
    pub active: bool,
    pub kind: Option<SessionKind>,
    pub title: Option<String>,
    pub mic_device: Option<String>,
    pub elapsed_ms: u32,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum StopMode {
    Keep,
    Discard,
}

/// Handle to a running session, kept in app state.
pub struct Active {
    mic_device: String,
    /// Set when the chosen microphone was missing and the default was used.
    mic_warning: Option<String>,
    stop_tx: mpsc::Sender<StopMode>,
    done_rx: mpsc::Receiver<Result<RecordingResult, AppError>>,
    title: String,
    kind: SessionKind,
    /// The `_me.wav` being written (the consent check reads its first seconds while it grows).
    me_path: PathBuf,
    /// A clip's target: the moment note its transcript is appended to.
    comment_target: Option<PathBuf>,
    /// Tells a clip's 10 s timer whether it is still looking at the same session.
    id: u32,
    /// The same clock the tracks are placed on: notepad lines are stamped with it.
    clock: Arc<SessionClock>,
    notepad: Mutex<Notepad>,
}

static NEXT_SESSION_ID: AtomicU32 = AtomicU32::new(1);

/// What the recorder thread reports once both devices are open.
struct Opened {
    mic_device: String,
    mic_warning: Option<String>,
    clock: Arc<SessionClock>,
    me_path: PathBuf,
}

impl Active {
    /// Runs `f` on the notepad with the session clock's current time (ms). The notepad is
    /// small and each change is one tiny file write, so holding the lock for it is fine.
    pub fn with_notepad<T>(
        &self,
        f: impl FnOnce(&mut Notepad, u32) -> Result<T, AppError>,
    ) -> Result<T, AppError> {
        let now_ms = self.clock.elapsed_ms();
        let mut pad = self.notepad.lock().map_err(|_| AppError::Internal {
            message: "notepad lock poisoned".to_owned(),
        })?;
        f(&mut pad, now_ms)
    }

    pub fn title(&self) -> &str {
        &self.title
    }

    pub fn kind(&self) -> SessionKind {
        self.kind
    }

    pub fn id(&self) -> u32 {
        self.id
    }

    pub fn me_path(&self) -> &Path {
        &self.me_path
    }

    /// The clock both tracks are placed on (the live transcript stamps its lines with it).
    pub fn clock(&self) -> Arc<SessionClock> {
        Arc::clone(&self.clock)
    }

    pub fn comment_target(&self) -> Option<&Path> {
        self.comment_target.as_deref()
    }

    /// Marks a clip as the voice comment of this note (set before the session is stored).
    pub fn with_comment_target(mut self, note: PathBuf) -> Self {
        self.comment_target = Some(note);
        self
    }

    pub fn mic_device(&self) -> &str {
        &self.mic_device
    }

    pub fn mic_warning(&self) -> Option<&str> {
        self.mic_warning.as_deref()
    }

    pub fn elapsed_ms(&self) -> u32 {
        self.clock.elapsed_ms()
    }

    /// Blocks until the files are finalized. A discard also removes the notepad sidecar.
    pub fn finish(self, mode: StopMode) -> Result<RecordingResult, AppError> {
        self.stop_tx.send(mode).map_err(|_| AppError::Internal {
            message: "recorder thread is gone".to_owned(),
        })?;
        let result = self.done_rx.recv().map_err(|_| AppError::Internal {
            message: "recorder thread ended without a result".to_owned(),
        })?;
        if mode == StopMode::Discard {
            if let Ok(pad) = self.notepad.lock() {
                pad.remove_sidecar();
            }
        }
        result
    }
}

/// `mic` is the device name to record, `None` for the system default. Only a `Meeting` opens
/// the system tap.
pub fn start(
    app: AppHandle,
    title: String,
    mic: Option<String>,
    kind: SessionKind,
) -> Result<Active, AppError> {
    let (init_tx, init_rx) = mpsc::sync_channel::<Result<Opened, AppError>>(1);
    let (stop_tx, stop_rx) = mpsc::channel();
    let (done_tx, done_rx) = mpsc::channel();

    let thread_title = title.clone();
    std::thread::Builder::new()
        .name("recorder".to_owned())
        .spawn(move || {
            let mut rig = match Rig::open(mic.as_deref(), kind) {
                Ok(rig) => rig,
                Err(e) => {
                    let _ = init_tx.send(Err(e));
                    return;
                }
            };
            let _ = init_tx.send(Ok(Opened {
                mic_device: rig.me.device_name.clone(),
                mic_warning: rig.mic_warning.clone(),
                clock: rig.clock.clone(),
                me_path: rig.me.path.clone(),
            }));
            let mode = loop {
                match stop_rx.recv_timeout(LEVEL_INTERVAL) {
                    Ok(mode) => break mode,
                    Err(RecvTimeoutError::Timeout) => rig.tick(&app),
                    // The handle was dropped without finish(): keep nothing.
                    Err(RecvTimeoutError::Disconnected) => break StopMode::Discard,
                }
            };
            let _ = done_tx.send(rig.finish(thread_title, kind, mode));
        })
        .map_err(AppError::io)?;

    let opened = init_rx.recv().map_err(|_| AppError::Internal {
        message: "recorder thread died during start".to_owned(),
    })??;
    Ok(Active {
        mic_device: opened.mic_device,
        mic_warning: opened.mic_warning,
        stop_tx,
        done_rx,
        title,
        kind,
        notepad: Mutex::new(Notepad::new(notepad::sidecar_path(&opened.me_path))),
        me_path: opened.me_path,
        comment_target: None,
        id: NEXT_SESSION_ID.fetch_add(1, Ordering::Relaxed),
        clock: opened.clock,
    })
}

/// What is feeding a track. Dropping it stops the audio.
enum Capture {
    Mic(#[allow(dead_code)] cpal::Stream),
    System(SystemTap),
    Stopped,
}

struct TrackRig {
    capture: Capture,
    shared: Arc<TrackShared>,
    writer: WriterHandle,
    path: PathBuf,
    /// Rate the writer currently expects.
    rate: u32,
    device_name: String,
    channels: u32,
}

impl TrackRig {
    fn open_mic(
        path: PathBuf,
        clock: &Arc<SessionClock>,
        wanted: Option<&str>,
    ) -> Result<(Self, Option<String>), AppError> {
        let (device, mut warning) = input::pick_mic(wanted)?;
        let first_err = match Self::open_mic_on(&device, path.clone(), clock) {
            Ok(rig) => return Ok((rig, warning)),
            Err(e) => e,
        };
        // The chosen mic would not start (a Bluetooth headset mid-switch gives OSStatus 'stop'):
        // try the other inputs before giving up, and say which one was used.
        let first_name = input::device_name(&device);
        for alt in input::other_inputs(&first_name) {
            if let Ok(rig) = Self::open_mic_on(&alt, path.clone(), clock) {
                warning = Some(format!(
                    "Microphone \"{first_name}\" would not start, recording from \"{}\"",
                    input::device_name(&alt)
                ));
                return Ok((rig, warning));
            }
        }
        Err(first_err)
    }

    fn open_mic_on(
        device: &cpal::Device,
        path: PathBuf,
        clock: &Arc<SessionClock>,
    ) -> Result<Self, AppError> {
        let rate = input::mic_rate(device)?;
        let writer = writer::spawn(&path, rate, clock.clone())?;
        let shared = Arc::new(TrackShared::default());
        let stream = match input::open_mic(device, writer.sender(), clock.clone(), shared.clone()) {
            Ok(stream) => stream,
            Err(e) => {
                discard_stub(writer, &path);
                return Err(e);
            }
        };
        Ok(Self {
            capture: Capture::Mic(stream),
            shared,
            writer,
            path,
            rate,
            device_name: input::device_name(device),
            channels: input::channel_count(device),
        })
    }

    fn open_system(path: PathBuf, clock: &Arc<SessionClock>) -> Result<Self, AppError> {
        let mut tap = SystemTap::new()?;
        let rate = tap.rate()?;
        let writer = writer::spawn(&path, rate, clock.clone())?;
        let shared = Arc::new(TrackShared::default());
        if let Err(e) = tap.start(writer.sender(), clock.clone(), shared.clone()) {
            discard_stub(writer, &path);
            return Err(e);
        }
        Ok(Self {
            capture: Capture::System(tap),
            shared,
            writer,
            path,
            rate,
            device_name: "System audio".to_owned(),
            channels: 1,
        })
    }

    /// The tap's rate follows the active output device: tell the writer when it changes.
    fn follow_tap_rate(&mut self) {
        let Capture::System(tap) = &self.capture else {
            return;
        };
        if let Ok(rate) = tap.rate() {
            if rate != self.rate {
                eprintln!("system tap rate {} -> {rate} Hz", self.rate);
                let _ = self.writer.sender().send(Msg::SetRate(rate));
                self.rate = rate;
            }
        }
    }
}

struct Rig {
    clock: Arc<SessionClock>,
    me: TrackRig,
    /// `None` for an idea or a clip: no system tap is opened.
    them: Option<TrackRig>,
    /// Where the `them` file would be (it exists only for a meeting).
    them_path: PathBuf,
    mic_warning: Option<String>,
    /// Wall-clock start in Europe/Belgrade: names the raw files and dates the note.
    started: DateTime<Tz>,
}

impl Rig {
    fn open(mic: Option<&str>, kind: SessionKind) -> Result<Self, AppError> {
        let dir = raw_dir()?;
        std::fs::create_dir_all(&dir).map_err(AppError::io)?;
        let started = Utc::now().with_timezone(&Belgrade);
        let stamp = unique_stamp(started, |s| stamp_taken(&dir, s));
        let clock = Arc::new(SessionClock::new());
        let (me, mic_warning) = TrackRig::open_mic(dir.join(format!("{stamp}_me.wav")), &clock, mic)?;
        let them_path = dir.join(format!("{stamp}_them.wav"));
        let them = if kind.records_system_audio() {
            match TrackRig::open_system(them_path.clone(), &clock) {
                Ok(t) => Some(t),
                Err(e) => {
                    // Don't leave a half-started session's file behind.
                    drop(me.capture);
                    discard_stub(me.writer, &me.path);
                    return Err(e);
                }
            }
        } else {
            None
        };
        Ok(Self {
            clock,
            me,
            them,
            them_path,
            mic_warning,
            started,
        })
    }

    fn tick(&mut self, app: &AppHandle) {
        if let Some(them) = &mut self.them {
            them.follow_tap_rate();
        }
        self.emit_levels(app);
    }

    fn emit_levels(&self, app: &AppHandle) {
        let elapsed = self.clock.elapsed_ms();
        let read = |t: &TrackRig| {
            (
                f32::from_bits(t.shared.peak.swap(0, Ordering::Relaxed)),
                elapsed.saturating_sub(t.shared.last_callback_ms.load(Ordering::Relaxed)),
            )
        };
        let (me_peak, me_idle_ms) = read(&self.me);
        let (them_peak, them_idle_ms) = self.them.as_ref().map_or((0.0, 0), read);
        let _ = Levels {
            elapsed_ms: elapsed,
            me_peak,
            them_peak,
            me_idle_ms,
            them_idle_ms,
        }
        .emit(app);
    }

    fn finish(
        mut self,
        title: String,
        kind: SessionKind,
        mode: StopMode,
    ) -> Result<RecordingResult, AppError> {
        // Stop callbacks first, then pad both tracks to the same end time.
        self.me.capture = Capture::Stopped;
        if let Some(them) = &mut self.them {
            them.capture = Capture::Stopped;
        }
        let end_rel_ns = self.clock.elapsed_ns();
        let xruns = self.me.shared.xruns.load(Ordering::Relaxed)
            + self.them.as_ref().map_or(0, |t| t.shared.xruns.load(Ordering::Relaxed));
        let mic_channel_peaks: Vec<f32> = self
            .me
            .shared
            .channel_peaks
            .iter()
            .take((self.me.channels as usize).min(input::MAX_CH))
            .map(|p| f32::from_bits(p.load(Ordering::Relaxed)))
            .collect();
        eprintln!(
            "mic '{}': {} ch, per-channel peaks {:?}",
            self.me.device_name, self.me.channels, mic_channel_peaks
        );
        let duration_ms = u32::try_from(end_rel_ns / 1_000_000).unwrap_or(u32::MAX);
        let mic_device = self.me.device_name.clone();
        let mic_channels = self.me.channels;
        let (me_path, them_path) = (self.me.path, self.them_path);
        let mic_fatal_errors = self.me.shared.fatal_errors.load(Ordering::Relaxed);
        let mic_peak = f32::from_bits(self.me.shared.mono_peak.load(Ordering::Relaxed));
        let me = self.me.writer.finish(end_rel_ns);
        let them = self.them.map(|t| t.writer.finish(end_rel_ns));
        // Judged on the written track, so it needs the writer's report. A failed writer is its
        // own problem (`combine_tracks`), not a quiet mic: it counts as loud here.
        let loud_windows = me.as_ref().map_or(u32::MAX, |r| r.loud_windows);
        let mic_issue = if mode == StopMode::Keep {
            mic_problem(mic_fatal_errors, mic_peak, loud_windows, &mic_channel_peaks, duration_ms)
        } else {
            None
        };

        if mode == StopMode::Discard {
            let _ = std::fs::remove_file(&me_path);
            let _ = std::fs::remove_file(&them_path);
        }
        let (me, them, problem) = combine_tracks(me, them, &me_path, &them_path)?;
        let problem = match (problem, mic_issue) {
            (Some(a), Some(b)) => Some(format!("{a} {b}")),
            (a, b) => a.or(b),
        };
        Ok(RecordingResult {
            kind,
            title,
            started_at: self.started.to_rfc3339(),
            me_path: path_string(&me_path),
            them_path: path_string(&them_path),
            duration_ms,
            xruns,
            me_gaps: me.gaps,
            them_gaps: them.gaps,
            me_frames: u32::try_from(me.out_frames).unwrap_or(u32::MAX),
            them_frames: u32::try_from(them.out_frames).unwrap_or(u32::MAX),
            mic_device,
            mic_channels,
            mic_channel_peaks,
            problem,
        })
    }
}

/// Fewer half-second windows at speech level than this (3 s in all) over a recording of normal
/// length means the microphone track holds almost nothing of the user. Counted on the written
/// track, not by peak: on the 2026-11-26 09:27 interview the whole input sat ~35 dB low (loudest
/// window -37 dBFS) but one click peaked at 11.5%, so a peak check (0.03) stayed quiet.
const QUIET_MIC_MIN_LOUD_WINDOWS: u32 = 6;
/// A mono peak below this with one channel far louder hints at cancelling channels (A1).
const QUIET_MIC_PEAK: f32 = 0.03;
/// Shorter recordings are not judged: a quick Start/Stop proves nothing.
const QUIET_MIC_MIN_MS: u32 = 10_000;

/// A line for the user when the microphone track cannot be trusted: stream errors that are not
/// xruns (the device may have stopped delivering), or a track that never reached speech level.
/// `None` when it looks fine. This only detects; the transcriber raises a quiet track itself.
pub(crate) fn mic_problem(
    fatal_errors: u32,
    mono_peak: f32,
    loud_windows: u32,
    channel_peaks: &[f32],
    duration_ms: u32,
) -> Option<String> {
    let mut parts: Vec<String> = Vec::new();
    if fatal_errors > 0 {
        parts.push(format!(
            "The microphone reported {fatal_errors} stream error(s); parts of your track may be silence."
        ));
    }
    if duration_ms >= QUIET_MIC_MIN_MS && loud_windows < QUIET_MIC_MIN_LOUD_WINDOWS {
        let loudest_channel = channel_peaks.iter().copied().fold(0.0_f32, f32::max);
        let mut text = format!(
            "Your microphone track is almost silent (peak {:.1}% of full scale).",
            mono_peak * 100.0
        );
        // One channel is audible but the mix is not: the channels may be cancelling (A1).
        if loudest_channel >= QUIET_MIC_PEAK && loudest_channel >= mono_peak.max(1e-6) * 4.0 {
            text.push_str(" One channel is much louder than the mix, so the channels may be cancelling.");
        }
        text.push_str(
            " If you spoke, check the input volume in System Settings > Sound > Input before the next call.",
        );
        parts.push(text);
    }
    if parts.is_empty() { None } else { Some(parts.join(" ")) }
}

/// Closes a writer whose track never started and removes its 44-byte stub file.
fn discard_stub(writer: WriterHandle, path: &Path) {
    let _ = writer.finish(0);
    let _ = std::fs::remove_file(path);
}

/// A stamp is taken when any file of that recording exists: either WAV, or the notepad sidecar
/// (a sidecar left behind by a crash would otherwise be reused by the next recording and show
/// its lines in the wrong note).
fn stamp_taken(dir: &Path, stamp: &str) -> bool {
    let me = dir.join(format!("{stamp}_me.wav"));
    me.exists() || dir.join(format!("{stamp}_them.wav")).exists() || notepad::sidecar_path(&me).exists()
}

/// Both writers' outcomes in one. A failed track never hides the other: with one healthy track
/// the recording is kept and `problem` names the failed file; only with no healthy track left is
/// it an error, and that error names every file, so nothing is stranded without a trace.
fn combine_tracks(
    me: Result<WriterReport, AppError>,
    them: Option<Result<WriterReport, AppError>>,
    me_path: &Path,
    them_path: &Path,
) -> Result<(WriterReport, WriterReport, Option<String>), AppError> {
    let (me_shown, them_shown) = (me_path.display(), them_path.display());
    match (me, them) {
        (Ok(me), None) => Ok((me, WriterReport::default(), None)),
        (Ok(me), Some(Ok(them))) => Ok((me, them, None)),
        (Ok(me), Some(Err(e))) => Ok((
            me,
            WriterReport::default(),
            Some(format!(
                "The system-audio track failed ({e}); {them_shown} may be incomplete. Your track is at {me_shown}."
            )),
        )),
        (Err(e), Some(Ok(them))) => Ok((
            WriterReport::default(),
            them,
            Some(format!(
                "The microphone track failed ({e}); {me_shown} may be incomplete. The others' track is at {them_shown}."
            )),
        )),
        (Err(e), None) => Err(AppError::capture(format!(
            "the microphone track failed ({e}); whatever was written is at {me_shown}"
        ))),
        (Err(me_err), Some(Err(them_err))) => Err(AppError::capture(format!(
            "both tracks failed (microphone: {me_err}; system audio: {them_err}); whatever was written is at {me_shown} and {them_shown}"
        ))),
    }
}

/// `YYYY-MM-DD_HHMM` in Europe/Belgrade. If that name is taken (two recordings in one minute),
/// `YYYY-MM-DD_HHMMSS`, then `..._2`, `..._3` on the seconds form.
pub(crate) fn unique_stamp(now: DateTime<Tz>, taken: impl Fn(&str) -> bool) -> String {
    let minute = now.format("%Y-%m-%d_%H%M").to_string();
    if !taken(&minute) {
        return minute;
    }
    let seconds = now.format("%Y-%m-%d_%H%M%S").to_string();
    if !taken(&seconds) {
        return seconds;
    }
    (2u32..)
        .map(|n| format!("{seconds}_{n}"))
        .find(|s| !taken(s))
        .unwrap_or(seconds)
}

fn path_string(p: &Path) -> String {
    p.to_string_lossy().into_owned()
}

/// Same raw-audio folder as meet.py.
pub(crate) fn raw_dir() -> Result<PathBuf, AppError> {
    let home = crate::paths::home_dir().ok_or_else(|| AppError::io("HOME is not set"))?;
    Ok(home.join("Meetings").join("raw"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::TimeZone;

    fn at(h: u32, m: u32, s: u32) -> DateTime<Tz> {
        Belgrade.with_ymd_and_hms(2026, 11, 19, h, m, s).unwrap()
    }

    #[test]
    fn only_a_meeting_records_system_audio() {
        assert!(SessionKind::Meeting.records_system_audio());
        assert!(!SessionKind::Idea.records_system_audio());
        assert!(!SessionKind::Clip.records_system_audio());
        assert!(!SessionKind::InPerson.records_system_audio(), "in person is the mic only");
        // The kind travels to the UI as a plain string.
        assert_eq!(serde_json::to_string(&SessionKind::Idea).unwrap(), "\"Idea\"");
    }

    #[test]
    fn stamp_is_date_and_minute_in_belgrade() {
        assert_eq!(unique_stamp(at(9, 5, 42), |_| false), "2026-11-19_0905");
        // 23:30 UTC is already the next day in Belgrade (UTC+1 in November).
        let late = Utc
            .with_ymd_and_hms(2026, 11, 19, 23, 30, 0)
            .unwrap()
            .with_timezone(&Belgrade);
        assert_eq!(unique_stamp(late, |_| false), "2026-11-20_0030");
    }

    fn report(frames: u64) -> Result<WriterReport, AppError> {
        Ok(WriterReport { out_frames: frames, gaps: 0, loud_windows: 0 })
    }

    fn broken() -> Result<WriterReport, AppError> {
        Err(AppError::io("disk full"))
    }

    // A3: before the fix `me?` ran first and `them.transpose()?` second, so one failed track
    // discarded the whole result (and the error named no file).
    #[test]
    fn one_failed_track_keeps_the_healthy_one_and_names_the_failed_file() {
        let (me, them) = (Path::new("/raw/a_me.wav"), Path::new("/raw/a_them.wav"));

        let (m, t, problem) = combine_tracks(broken(), Some(report(160)), me, them).unwrap();
        assert_eq!((m.out_frames, t.out_frames), (0, 160));
        let problem = problem.unwrap();
        assert!(problem.contains("/raw/a_me.wav") && problem.contains("/raw/a_them.wav"), "{problem}");
        assert!(problem.contains("disk full"), "{problem}");

        let (m, t, problem) = combine_tracks(report(320), Some(broken()), me, them).unwrap();
        assert_eq!((m.out_frames, t.out_frames), (320, 0));
        assert!(problem.unwrap().contains("/raw/a_them.wav"));
    }

    #[test]
    fn no_healthy_track_is_an_error_that_names_every_file() {
        let (me, them) = (Path::new("/raw/a_me.wav"), Path::new("/raw/a_them.wav"));
        let both = combine_tracks(broken(), Some(broken()), me, them).unwrap_err().to_string();
        assert!(both.contains("/raw/a_me.wav") && both.contains("/raw/a_them.wav"), "{both}");
        let mic_only = combine_tracks(broken(), None, me, them).unwrap_err().to_string();
        assert!(mic_only.contains("/raw/a_me.wav"), "{mic_only}");
    }

    #[test]
    fn healthy_tracks_have_no_problem() {
        let (me, them) = (Path::new("/raw/a_me.wav"), Path::new("/raw/a_them.wav"));
        let (m, t, problem) = combine_tracks(report(5), Some(report(6)), me, them).unwrap();
        assert_eq!((m.out_frames, t.out_frames, problem), (5, 6, None));
        let (_, t, problem) = combine_tracks(report(5), None, me, them).unwrap();
        assert_eq!((t.out_frames, problem), (0, None));
    }

    // A1 (detection) and A8: a near-silent or erroring mic used to leave no trace at all.
    #[test]
    fn a_near_silent_or_erroring_mic_is_reported() {
        let long = 60_000;
        // Healthy: speech-level windows, no errors.
        assert_eq!(mic_problem(0, 0.4, 200, &[0.5, 0.4, 0.4], long), None);
        // The M1 recording: peak 794 of 32768, one channel loud, the mix quiet.
        let quiet = mic_problem(0, 0.024, 0, &[0.3, 0.02, 0.02], long).unwrap();
        assert!(quiet.contains("almost silent") && quiet.contains("2.4%"), "{quiet}");
        assert!(quiet.contains("cancelling"), "{quiet}");
        // The 2026-11-26 interview: a click peaked at 11.5%, nothing reached speech level.
        let low = mic_problem(0, 0.115, 0, &[0.115], long).unwrap();
        assert!(low.contains("almost silent") && low.contains("input volume"), "{low}");
        assert!(!low.contains("cancelling"), "{low}");
        // Silent on every channel: no cancelling hint.
        let dead = mic_problem(0, 0.0, 0, &[0.0, 0.0], long).unwrap();
        assert!(dead.contains("almost silent") && !dead.contains("cancelling"), "{dead}");
        // A short recording is not judged.
        assert_eq!(mic_problem(0, 0.0, 0, &[0.0], 3_000), None);
        // Fatal stream errors are counted and named, even on a short recording.
        let broken = mic_problem(2, 0.4, 200, &[0.4], 3_000).unwrap();
        assert!(broken.contains("2 stream error"), "{broken}");
        // Both at once give both sentences.
        let both = mic_problem(1, 0.0, 0, &[0.0], long).unwrap();
        assert!(both.contains("stream error") && both.contains("almost silent"), "{both}");
    }

    // A9: a failed second track used to leave the first track's 44-byte file behind.
    #[test]
    fn a_discarded_stub_leaves_no_file_behind() {
        let dir = std::env::temp_dir().join(format!("muninn-stub-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("2026-11-19_0905_me.wav");
        let writer = writer::spawn(&path, 48_000, Arc::new(SessionClock::new())).unwrap();
        assert!(path.exists(), "the writer creates the file up front");
        discard_stub(writer, &path);
        assert!(!path.exists());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    // C7: only the two WAV names were checked before.
    #[test]
    fn a_leftover_sidecar_makes_the_stamp_taken() {
        let dir = std::env::temp_dir().join(format!("muninn-stamp-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        assert!(!stamp_taken(&dir, "2026-11-19_0905"));
        std::fs::write(dir.join("2026-11-19_0905_notes.json"), "[]").unwrap();
        assert!(stamp_taken(&dir, "2026-11-19_0905"), "the sidecar alone claims the stamp");
        assert!(!stamp_taken(&dir, "2026-11-19_0906"));
        assert_eq!(unique_stamp(at(9, 5, 42), |s| stamp_taken(&dir, s)), "2026-11-19_090542");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn taken_name_gets_seconds_then_a_counter() {
        let now = at(9, 5, 42);
        assert_eq!(
            unique_stamp(now, |s| s == "2026-11-19_0905"),
            "2026-11-19_090542"
        );
        assert_eq!(
            unique_stamp(now, |s| s == "2026-11-19_0905" || s == "2026-11-19_090542"),
            "2026-11-19_090542_2"
        );
    }
}
