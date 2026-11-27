//! The live transcription thread: polls both growing WAVs, decodes windows, emits lines.
//!
//! Rules from the spec: never two Whisper models at once (the model is dropped while the note
//! pipeline is busy and the missed audio is skipped), lines live in RAM only, and Stop never
//! waits for a window (the decoder's abort flag).

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::Duration;

use serde::{Deserialize, Serialize};
use specta::Type;
use tauri_specta::Event;

use super::decoder::LiveDecoder;
use super::filters::{levels_db, next_window, RollingFilter, SessionGate, LEVEL_STEP};
use super::tail::WavTail;
use super::{WINDOW_MAX, WINDOW_MIN};
use crate::error::AppError;
use crate::transcribe::{is_silent, Segment, Speaker};

/// How often the WAVs are checked for new audio.
pub const POLL: Duration = Duration::from_secs(2);
const RATE: f64 = 16_000.0;
/// The thread sleeps in steps this long, so Stop and a busy pipeline are seen quickly.
const NAP: Duration = Duration::from_millis(20);
/// Live that starts later than this into a recording (switched on mid-call) begins at the current
/// end of the WAVs instead of transcribing the backlog.
const LIVE_EDGE_MS: u32 = 10_000;

/// One live transcript line, in session time. Also the event the notepad listens to.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Type, Event)]
pub struct LiveLine {
    /// "Ja" or "Oni".
    pub speaker: String,
    pub start_ms: u32,
    pub end_ms: u32,
    pub text: String,
}

/// Live was off between these session times (the previous note was being made).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Type, Event)]
pub struct LivePaused {
    pub from_ms: u32,
    pub to_ms: u32,
}

/// A cloud line grew: the line of `speaker` that starts at `start_ms` now reads `text`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Type, Event)]
pub struct LiveLineExtended {
    pub speaker: String,
    pub start_ms: u32,
    pub end_ms: u32,
    pub text: String,
}

/// Words still being heard (cloud only). Not stored; the newest per speaker replaces the last.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Type, Event)]
pub struct LivePartial {
    pub speaker: String,
    pub start_ms: u32,
    pub text: String,
}

/// A one-line note for the drawer ("Cloud transcript stopped (...); switching to local").
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Type, Event)]
pub struct LiveNotice {
    pub text: String,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Emitted {
    Line(LiveLine),
    Paused(LivePaused),
    Extended(LiveLineExtended),
    Partial(LivePartial),
    Notice(LiveNotice),
}

/// The session's live lines and drawer notices, shared with commands (RAM only). A fallback from
/// cloud to local keeps the same buffer, so nothing already shown is lost.
#[derive(Debug, Clone, Default)]
pub struct LiveBuffer {
    lines: Arc<Mutex<Vec<LiveLine>>>,
    notices: Arc<Mutex<Vec<String>>>,
}

impl LiveBuffer {
    fn lines(&self) -> std::sync::MutexGuard<'_, Vec<LiveLine>> {
        self.lines.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// Keeps a drawer notice ("Cloud transcript stopped …"), so a drawer opened later shows it.
    pub fn push_notice(&self, text: &str) {
        self.notices.lock().unwrap_or_else(std::sync::PoisonError::into_inner).push(text.to_owned());
    }

    pub fn notices(&self) -> Vec<String> {
        self.notices.lock().unwrap_or_else(std::sync::PoisonError::into_inner).clone()
    }

    pub fn push(&self, line: LiveLine) {
        self.lines().push(line);
    }

    /// The line of `speaker` that starts at `start_ms` now reads `text` and ends at `end_ms`.
    /// Unknown lines are left alone.
    pub fn extend(&self, speaker: &str, start_ms: u32, end_ms: u32, text: &str) {
        if let Some(line) = self.lines().iter_mut().rev().find(|l| l.speaker == speaker && l.start_ms == start_ms) {
            line.text = text.to_owned();
            line.end_ms = end_ms;
        }
    }

    pub fn all(&self) -> Vec<LiveLine> {
        self.lines().clone()
    }

    /// Lines that were still being spoken within the last `minutes` before `now_ms` (by their
    /// end, so a long line that is still going counts).
    pub fn last_minutes(&self, now_ms: u32, minutes: u32) -> Vec<LiveLine> {
        let from = now_ms.saturating_sub(minutes * 60_000);
        self.lines().iter().filter(|l| l.end_ms >= from).cloned().collect()
    }
}

/// What the thread does on this turn.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Step {
    Decode,
    Load,
    Unload,
    Wait,
}

pub fn decide(pipeline_busy: bool, loaded: bool) -> Step {
    match (pipeline_busy, loaded) {
        (true, true) => Step::Unload,
        (true, false) => Step::Wait,
        (false, false) => Step::Load,
        (false, true) => Step::Decode,
    }
}

/// A loaded live model (the real one, or a test fake).
pub trait Decode: Send {
    fn decode(&mut self, speaker: Speaker, audio: &[f32], offset_s: f64) -> Result<Vec<Segment>, AppError>;
}

impl Decode for LiveDecoder {
    fn decode(&mut self, speaker: Speaker, audio: &[f32], offset_s: f64) -> Result<Vec<Segment>, AppError> {
        LiveDecoder::decode(self, speaker, audio, offset_s)
    }
}

/// Everything the thread needs from the outside world.
pub struct Hooks<D: Decode> {
    pub me: PathBuf,
    pub them: PathBuf,
    /// The Whisper initial prompt (for the prompt-echo filter).
    pub prompt: String,
    /// Loads the model; it must stop decoding when the given flag is set.
    pub load: Box<dyn FnMut(Arc<AtomicBool>) -> Result<D, AppError> + Send>,
    /// True while the note pipeline runs a job: live must hold no model then.
    pub busy: Arc<dyn Fn() -> bool + Send + Sync>,
    pub now_ms: Box<dyn Fn() -> u32 + Send>,
    pub emit: Box<dyn Fn(Emitted) + Send>,
    pub poll: Duration,
    /// Lines already shown (a fallback from cloud), kept in place; `None` starts empty.
    pub buffer: Option<LiveBuffer>,
}

struct Track {
    speaker: Speaker,
    tail: WavTail,
    /// Audio read but not yet decoded; its first sample is at `pending_at` (session samples).
    pending: Vec<f32>,
    pending_at: u64,
    gate: Option<SessionGate>,
    filter: RollingFilter,
}

impl Track {
    fn new(speaker: Speaker, path: PathBuf, prompt: &str) -> Self {
        Self {
            speaker,
            tail: WavTail::new(path),
            pending: Vec::new(),
            pending_at: 0,
            gate: (speaker == Speaker::Me).then(SessionGate::new),
            filter: RollingFilter::with_prompt(prompt),
        }
    }

    fn skip_to_end(&mut self) -> Result<(), AppError> {
        self.tail.skip_to_end()?;
        self.pending.clear();
        self.pending_at = self.tail.read_samples();
        Ok(())
    }

    /// The next window ready to decode, with its start in seconds.
    fn next(&mut self) -> Result<Option<(Vec<f32>, f64)>, AppError> {
        self.pending.extend(self.tail.read_new()?);
        let levels = levels_db(&self.pending);
        let Some(end) = next_window(&levels, 0, WINDOW_MIN, WINDOW_MAX) else {
            return Ok(None);
        };
        let n = end * LEVEL_STEP;
        let window: Vec<f32> = self.pending.drain(..n).collect();
        let at = self.pending_at as f64 / RATE;
        self.pending_at += n as u64;
        Ok(Some((window, at)))
    }
}

fn label(speaker: Speaker) -> String {
    speaker.label().to_owned()
}

fn ms(seconds: f64) -> u32 {
    (seconds * 1000.0).round().clamp(0.0, f64::from(u32::MAX)) as u32
}

/// Handle to the running thread.
pub struct LiveHandle {
    stop: Arc<AtomicBool>,
    abort: Arc<AtomicBool>,
    buffer: LiveBuffer,
    thread: Option<JoinHandle<()>>,
}

impl LiveHandle {
    pub fn buffer(&self) -> LiveBuffer {
        self.buffer.clone()
    }

    /// Tells the thread to stop (and abort a running window) without waiting for it.
    pub fn signal(&self) {
        self.stop.store(true, Ordering::SeqCst);
        self.abort.store(true, Ordering::SeqCst);
    }

    /// Stops the thread and waits for it; the model is dropped before this returns.
    #[cfg(test)]
    pub fn stop(self) {
        drop(self);
    }
}

impl Drop for LiveHandle {
    /// A handle that is replaced or dropped never leaves a thread holding a model.
    fn drop(&mut self) {
        self.signal();
        if let Some(t) = self.thread.take() {
            if t.join().is_err() {
                eprintln!("live transcript thread panicked");
            }
        }
    }
}

pub fn spawn<D: Decode + 'static>(hooks: Hooks<D>) -> LiveHandle {
    let stop = Arc::new(AtomicBool::new(false));
    let abort = Arc::new(AtomicBool::new(false));
    let buffer = hooks.buffer.clone().unwrap_or_default();
    let (s, a, b) = (Arc::clone(&stop), Arc::clone(&abort), buffer.clone());
    let thread = std::thread::Builder::new()
        .name("live".to_owned())
        .spawn(move || {
            // A note job that starts mid-window must not wait for the window: abort it.
            let (ws, wa, busy) = (Arc::clone(&s), Arc::clone(&a), Arc::clone(&hooks.busy));
            let watcher = std::thread::Builder::new().name("live-watch".to_owned()).spawn(move || {
                while !ws.load(Ordering::SeqCst) {
                    if busy() {
                        wa.store(true, Ordering::SeqCst);
                    }
                    std::thread::sleep(NAP);
                }
            });
            run(hooks, &s, &a, &b);
            s.store(true, Ordering::SeqCst);
            if let Ok(w) = watcher {
                let _ = w.join();
            }
        })
        .map_err(|e| eprintln!("live transcript not started: {e}"))
        .ok();
    LiveHandle { stop, abort, buffer, thread }
}

fn run<D: Decode>(mut h: Hooks<D>, stop: &AtomicBool, abort: &Arc<AtomicBool>, buffer: &LiveBuffer) {
    let mut tracks = [
        Track::new(Speaker::Me, h.me.clone(), &h.prompt),
        Track::new(Speaker::Others, h.them.clone(), &h.prompt),
    ];
    let mut decoder: Option<D> = None;
    let mut paused_from: Option<u32> = None;
    let mut first_load = true;
    while !stop.load(Ordering::SeqCst) {
        match decide((h.busy)(), decoder.is_some()) {
            Step::Unload | Step::Wait => {
                decoder = None;
                paused_from.get_or_insert_with(|| (h.now_ms)());
            }
            Step::Load => match (h.load)(Arc::clone(abort)) {
                Ok(d) => {
                    decoder = Some(d);
                    if std::mem::take(&mut first_load) && paused_from.is_none() && (h.now_ms)() > LIVE_EDGE_MS {
                        for t in &mut tracks {
                            if let Err(e) = t.skip_to_end() {
                                eprintln!("live transcript: {e}");
                            }
                        }
                    }
                    if let Some(from_ms) = paused_from.take() {
                        for t in &mut tracks {
                            if let Err(e) = t.skip_to_end() {
                                eprintln!("live transcript: {e}");
                            }
                        }
                        (h.emit)(Emitted::Paused(LivePaused { from_ms, to_ms: (h.now_ms)() }));
                    }
                }
                Err(e) => {
                    eprintln!("live transcript: model not loaded: {e}");
                    return;
                }
            },
            Step::Decode => {
                if let Some(d) = decoder.as_mut() {
                    for t in &mut tracks {
                        if let Err(e) = decode_ready(t, d, stop, abort, &*h.busy, buffer, &h.emit) {
                            eprintln!("live transcript: {e}");
                        }
                    }
                }
            }
        }
        nap(h.poll, stop, &*h.busy, decoder.is_some());
    }
}

/// Decodes every window this track has ready.
#[allow(clippy::too_many_arguments)]
fn decode_ready<D: Decode>(
    t: &mut Track,
    d: &mut D,
    stop: &AtomicBool,
    abort: &AtomicBool,
    busy: &(dyn Fn() -> bool + Send + Sync),
    buffer: &LiveBuffer,
    emit: &dyn Fn(Emitted),
) -> Result<(), AppError> {
    while !stop.load(Ordering::SeqCst) {
        if busy() {
            return Ok(());
        }
        // The watcher sets abort when the pipeline gets busy; a new window starts clean.
        abort.store(false, Ordering::SeqCst);
        let Some((mut window, at)) = t.next()? else {
            return Ok(());
        };
        if is_silent(&window) {
            continue;
        }
        if let Some(g) = t.gate.as_mut() {
            if !g.apply(&mut window) {
                continue;
            }
        }
        let segs = d.decode(t.speaker, &window, at)?;
        for seg in t.filter.push(segs) {
            let line = LiveLine { speaker: label(seg.speaker), start_ms: ms(seg.start_s), end_ms: ms(seg.end_s), text: seg.text };
            buffer.push(line.clone());
            emit(Emitted::Line(line));
        }
    }
    Ok(())
}

/// Sleeps up to `total`; wakes early on Stop, and on a busy pipeline while a model is loaded.
fn nap(total: Duration, stop: &AtomicBool, busy: &(dyn Fn() -> bool + Send + Sync), loaded: bool) {
    let mut left = total;
    while !left.is_zero() && !stop.load(Ordering::SeqCst) && !(loaded && busy()) {
        let step = left.min(NAP);
        std::thread::sleep(step);
        left -= step;
    }
}

/// Path of the other track for a `_me.wav`.
pub fn them_path(me: &Path) -> PathBuf {
    let name = me.file_name().map(|n| n.to_string_lossy().replace("_me.wav", "_them.wav")).unwrap_or_default();
    me.with_file_name(name)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::AtomicUsize;
    use std::time::{Duration, Instant};

    fn tmp(tag: &str) -> PathBuf {
        let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().subsec_nanos();
        let d = std::env::temp_dir().join(format!("muninn-live-{tag}-{}-{nanos}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    /// `secs` of a loud tone with no pauses, 16 kHz mono i16.
    fn tone_wav(path: &Path, secs: usize) {
        let spec = hound::WavSpec { channels: 1, sample_rate: 16_000, bits_per_sample: 16, sample_format: hound::SampleFormat::Int };
        let mut w = hound::WavWriter::create(path, spec).unwrap();
        for i in 0..secs * 16_000 {
            w.write_sample(((i as f32 * 0.07).sin() * 9_000.0) as i16).unwrap();
        }
        w.finalize().unwrap();
    }

    fn line(start_ms: u32) -> LiveLine {
        LiveLine { speaker: "Oni".to_owned(), start_ms, end_ms: start_ms + 1_000, text: "x".to_owned() }
    }

    #[test]
    fn extend_replaces_the_text_of_that_line_only() {
        let buf = LiveBuffer::default();
        buf.push(LiveLine { speaker: "Ja".into(), start_ms: 1_000, end_ms: 2_000, text: "Zdravo".into() });
        buf.push(LiveLine { speaker: "Oni".into(), start_ms: 1_000, end_ms: 1_500, text: "Dobar".into() });
        buf.extend("Oni", 1_000, 2_400, "Dobar dan");
        let all = buf.all();
        assert_eq!((all[0].text.as_str(), all[0].end_ms), ("Zdravo", 2_000), "the other speaker's line is untouched");
        assert_eq!((all[1].text.as_str(), all[1].end_ms), ("Dobar dan", 2_400));
        buf.extend("Oni", 9_999, 10_000, "nothing");
        assert_eq!(buf.all(), all, "an unknown line is a no-op");
    }

    #[test]
    fn last_minutes_keeps_a_long_line_that_is_still_going() {
        let buf = LiveBuffer::default();
        buf.push(LiveLine { speaker: "Oni".into(), start_ms: 2 * 60_000, end_ms: 8 * 60_000, text: "dugo".into() });
        assert_eq!(buf.last_minutes(9 * 60_000, 5).len(), 1, "it ended 1 minute ago");
    }

    #[test]
    fn a_local_run_continues_in_the_buffer_it_is_given() {
        let dir = tmp("keep");
        tone_wav(&dir.join("k_them.wav"), 20);
        let earlier = LiveBuffer::default();
        earlier.push(line(1_000));
        earlier.push_notice("Cloud transcript stopped (test); switching to local");
        let handle = spawn(Hooks {
            me: dir.join("k_me.wav"),
            them: dir.join("k_them.wav"),
            prompt: String::new(),
            load: Box::new(move |_| Ok(OneLine(Arc::new(AtomicUsize::new(0))))),
            busy: Arc::new(|| false),
            now_ms: Box::new(|| 0),
            emit: Box::new(|_| {}),
            poll: Duration::from_millis(20),
            buffer: Some(earlier.clone()),
        });
        let buf = handle.buffer();
        wait_for(|| buf.all().len() >= 2);
        handle.stop();
        assert_eq!(buf.all()[0].start_ms, 1_000, "the cloud's lines are still there");
        assert_eq!(earlier.notices().len(), 1, "same buffer, notices included");
    }

    #[test]
    fn notices_are_kept_in_order() {
        let buf = LiveBuffer::default();
        buf.push_notice("a");
        buf.push_notice("b");
        assert_eq!(buf.notices(), ["a", "b"]);
    }

    #[test]
    fn decide_covers_all_four_cases() {
        assert_eq!(decide(true, true), Step::Unload);
        assert_eq!(decide(true, false), Step::Wait);
        assert_eq!(decide(false, false), Step::Load);
        assert_eq!(decide(false, true), Step::Decode);
    }

    #[test]
    fn last_minutes_returns_only_the_window() {
        let buf = LiveBuffer::default();
        for m in [0u32, 4, 6, 9] {
            buf.push(line(m * 60_000));
        }
        let got: Vec<u32> = buf.last_minutes(10 * 60_000, 5).iter().map(|l| l.start_ms / 60_000).collect();
        assert_eq!(got, [6, 9]);
        assert_eq!(buf.all().len(), 4);
    }

    /// Returns one segment per window; counts calls.
    struct OneLine(Arc<AtomicUsize>);
    impl Decode for OneLine {
        fn decode(&mut self, speaker: Speaker, _audio: &[f32], offset_s: f64) -> Result<Vec<Segment>, AppError> {
            self.0.fetch_add(1, Ordering::SeqCst);
            Ok(vec![Segment { start_s: offset_s, end_s: offset_s + 2.0, speaker, text: "Dobar dan svima.".to_owned(), voice: None }])
        }
    }

    /// Blocks inside `decode` until the abort flag is set.
    struct Slow { abort: Arc<AtomicBool>, entered: Arc<AtomicBool>, dropped: Arc<AtomicBool> }
    impl Drop for Slow {
        fn drop(&mut self) {
            self.dropped.store(true, Ordering::SeqCst);
        }
    }
    impl Decode for Slow {
        fn decode(&mut self, _: Speaker, _: &[f32], _: f64) -> Result<Vec<Segment>, AppError> {
            self.entered.store(true, Ordering::SeqCst);
            while !self.abort.load(Ordering::SeqCst) {
                std::thread::sleep(Duration::from_millis(5));
            }
            Ok(Vec::new())
        }
    }

    fn wait_for(cond: impl Fn() -> bool) {
        let t = Instant::now();
        while !cond() {
            assert!(t.elapsed() < Duration::from_secs(5), "timed out");
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    #[test]
    fn a_window_reaches_the_buffer_and_the_event() {
        let dir = tmp("flow");
        tone_wav(&dir.join("x_them.wav"), 20);
        let calls = Arc::new(AtomicUsize::new(0));
        let emitted = Arc::new(Mutex::new(Vec::<Emitted>::new()));
        let (c, e) = (Arc::clone(&calls), Arc::clone(&emitted));
        let handle = spawn(Hooks {
            me: dir.join("x_me.wav"),
            them: dir.join("x_them.wav"),
            prompt: String::new(),
            load: Box::new(move |_abort| Ok(OneLine(Arc::clone(&c)))),
            busy: Arc::new(|| false),
            now_ms: Box::new(|| 0),
            emit: Box::new(move |ev| e.lock().unwrap().push(ev)),
            poll: Duration::from_millis(20),
            buffer: None,
        });
        let buf = handle.buffer();
        wait_for(|| !buf.all().is_empty());
        handle.stop();
        assert_eq!(buf.all()[0].speaker, "Oni");
        assert_eq!(buf.all()[0].start_ms, 0);
        assert!(emitted.lock().unwrap().iter().any(|e| matches!(e, Emitted::Line(_))));
        assert!(calls.load(Ordering::SeqCst) >= 1);
    }

    #[test]
    fn stop_returns_quickly_with_a_slow_decoder() {
        let dir = tmp("slow");
        tone_wav(&dir.join("y_them.wav"), 20);
        let entered = Arc::new(AtomicBool::new(false));
        let en = Arc::clone(&entered);
        let handle = spawn(Hooks {
            me: dir.join("y_me.wav"),
            them: dir.join("y_them.wav"),
            prompt: String::new(),
            load: Box::new(move |abort| Ok(Slow { abort, entered: Arc::clone(&en), dropped: Arc::default() })),
            busy: Arc::new(|| false),
            now_ms: Box::new(|| 0),
            emit: Box::new(|_| {}),
            poll: Duration::from_millis(20),
            buffer: None,
        });
        wait_for(|| entered.load(Ordering::SeqCst));
        let t = Instant::now();
        handle.stop();
        assert!(t.elapsed() < Duration::from_secs(1), "stop took {:?}", t.elapsed());
    }

    #[test]
    fn a_busy_pipeline_pauses_then_resumes_at_the_live_edge() {
        let dir = tmp("pause");
        tone_wav(&dir.join("z_them.wav"), 20);
        let busy = Arc::new(AtomicBool::new(true));
        let emitted = Arc::new(Mutex::new(Vec::<Emitted>::new()));
        let (b, e) = (Arc::clone(&busy), Arc::clone(&emitted));
        let loads = Arc::new(AtomicUsize::new(0));
        let l = Arc::clone(&loads);
        let handle = spawn(Hooks {
            me: dir.join("z_me.wav"),
            them: dir.join("z_them.wav"),
            prompt: String::new(),
            load: Box::new(move |_| {
                l.fetch_add(1, Ordering::SeqCst);
                Ok(OneLine(Arc::new(AtomicUsize::new(0))))
            }),
            busy: Arc::new(move || b.load(Ordering::SeqCst)),
            now_ms: Box::new(|| 20_000),
            emit: Box::new(move |ev| e.lock().unwrap().push(ev)),
            poll: Duration::from_millis(20),
            buffer: None,
        });
        std::thread::sleep(Duration::from_millis(150));
        assert_eq!(loads.load(Ordering::SeqCst), 0, "no model while the pipeline is busy");
        busy.store(false, Ordering::SeqCst);
        wait_for(|| loads.load(Ordering::SeqCst) == 1);
        std::thread::sleep(Duration::from_millis(150));
        let buf = handle.buffer();
        handle.stop();
        assert!(buf.all().is_empty(), "audio written before the resume is skipped");
        assert!(emitted.lock().unwrap().iter().any(|e| matches!(e, Emitted::Paused(_))));
    }

    #[test]
    fn a_late_start_begins_at_the_live_edge() {
        let dir = tmp("late");
        tone_wav(&dir.join("l_them.wav"), 20);
        let loaded = Arc::new(AtomicBool::new(false));
        let ld = Arc::clone(&loaded);
        let handle = spawn(Hooks {
            me: dir.join("l_me.wav"),
            them: dir.join("l_them.wav"),
            prompt: String::new(),
            load: Box::new(move |_| {
                ld.store(true, Ordering::SeqCst);
                Ok(OneLine(Arc::new(AtomicUsize::new(0))))
            }),
            busy: Arc::new(|| false),
            now_ms: Box::new(|| 40 * 60_000),
            emit: Box::new(|_| {}),
            poll: Duration::from_millis(20),
            buffer: None,
        });
        wait_for(|| loaded.load(Ordering::SeqCst));
        std::thread::sleep(Duration::from_millis(150));
        let buf = handle.buffer();
        handle.stop();
        assert!(buf.all().is_empty(), "40 minutes in, the old audio is not transcribed");
    }

    #[test]
    fn a_pipeline_job_mid_decode_aborts_and_unloads_quickly() {
        let dir = tmp("busy-mid");
        tone_wav(&dir.join("m_them.wav"), 20);
        let (entered, dropped) = (Arc::new(AtomicBool::new(false)), Arc::new(AtomicBool::new(false)));
        let busy = Arc::new(AtomicBool::new(false));
        let (en, dr, b) = (Arc::clone(&entered), Arc::clone(&dropped), Arc::clone(&busy));
        let handle = spawn(Hooks {
            me: dir.join("m_me.wav"),
            them: dir.join("m_them.wav"),
            prompt: String::new(),
            load: Box::new(move |abort| Ok(Slow { abort, entered: Arc::clone(&en), dropped: Arc::clone(&dr) })),
            busy: Arc::new(move || b.load(Ordering::SeqCst)),
            now_ms: Box::new(|| 0),
            emit: Box::new(|_| {}),
            poll: Duration::from_secs(2),
            buffer: None,
        });
        wait_for(|| entered.load(Ordering::SeqCst));
        let t = Instant::now();
        busy.store(true, Ordering::SeqCst);
        wait_for(|| dropped.load(Ordering::SeqCst));
        assert!(t.elapsed() < Duration::from_millis(500), "model dropped after {:?}", t.elapsed());
        handle.stop();
    }

    #[test]
    fn dropping_the_handle_stops_the_thread() {
        let dir = tmp("drop");
        tone_wav(&dir.join("d_them.wav"), 20);
        let (entered, dropped) = (Arc::new(AtomicBool::new(false)), Arc::new(AtomicBool::new(false)));
        let (en, dr) = (Arc::clone(&entered), Arc::clone(&dropped));
        let handle = spawn(Hooks {
            me: dir.join("d_me.wav"),
            them: dir.join("d_them.wav"),
            prompt: String::new(),
            load: Box::new(move |abort| Ok(Slow { abort, entered: Arc::clone(&en), dropped: Arc::clone(&dr) })),
            busy: Arc::new(|| false),
            now_ms: Box::new(|| 0),
            emit: Box::new(|_| {}),
            poll: Duration::from_millis(20),
            buffer: None,
        });
        wait_for(|| entered.load(Ordering::SeqCst));
        drop(handle);
        assert!(dropped.load(Ordering::SeqCst), "the model is gone when the handle is dropped");
    }

    #[test]
    fn signal_then_stop_ends_the_thread() {
        let dir = tmp("signal");
        tone_wav(&dir.join("s_them.wav"), 20);
        let entered = Arc::new(AtomicBool::new(false));
        let en = Arc::clone(&entered);
        let handle = spawn(Hooks {
            me: dir.join("s_me.wav"),
            them: dir.join("s_them.wav"),
            prompt: String::new(),
            load: Box::new(move |abort| Ok(Slow { abort, entered: Arc::clone(&en), dropped: Arc::default() })),
            busy: Arc::new(|| false),
            now_ms: Box::new(|| 0),
            emit: Box::new(|_| {}),
            poll: Duration::from_millis(20),
            buffer: None,
        });
        wait_for(|| entered.load(Ordering::SeqCst));
        handle.signal();
        let t = Instant::now();
        handle.stop();
        assert!(t.elapsed() < Duration::from_millis(500));
    }
}
