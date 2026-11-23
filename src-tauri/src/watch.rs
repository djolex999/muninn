//! Watch mode (M9): a RAM-only ring buffer of the last N seconds of system audio, so a moment
//! that is already over can still be saved. The audio never touches the disk until the user saves
//! a moment (`moment.rs` writes the one WAV).
//!
//! It has a global Core Audio tap of its own, owned by one consumer thread (like the recorder).
//! The ring is indexed by capture time, exactly like `capture/writer.rs` does for files: an idle
//! output device produces NO callbacks (L1), so gaps are filled with silence, and a dump pads up to
//! "now". Otherwise "the last 90 s" would be shorter than 90 s and out of order.
//!
//! Watch mode is off at every launch. It suspends while a meeting recording runs (a second global
//! tap at the same time is untested, and the meeting already has the audio) and resumes with an
//! empty buffer afterwards.

use std::sync::mpsc::{self, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use rubato::audioadapter_buffers::direct::InterleavedSlice;
use rubato::{Fft, FixedSync, Resampler};
use serde::Serialize;
use specta::Type;
use tauri::{AppHandle, Manager};

use crate::capture::clock::SessionClock;
use crate::capture::input::TrackShared;
use crate::capture::tap::SystemTap;
use crate::capture::writer::{Chunk, Msg, OUT_RATE};
use crate::error::AppError;
use crate::notify::notify;
use crate::shortcut::{self, Action};
use crate::state::AppState;

/// Resampler input chunk, in frames (the writer's size).
const CHUNK: usize = 1024;
/// A hole smaller than this is jitter, not a gap (milliseconds), as in the writer.
const GAP_TOLERANCE_MS: u64 = 20;
/// Silence is fed in blocks of this many input frames, never allocated in one piece.
const SILENCE_BLOCK: usize = 8192;
/// This many placing errors in a row make the buffer count as failing.
const FAILING_AFTER: u32 = 3;
/// How often the consumer checks that the tap's rate did not change (an output switch).
const RATE_POLL: Duration = Duration::from_millis(500);

// ---------- the ring ----------

/// A fixed-size circular buffer of 16 kHz mono samples. `total` counts every sample ever pushed
/// (silence included), so `total % cap` is the write position and `min(total, cap)` the length.
pub struct Ring {
    buf: Vec<i16>,
    total: u64,
}

impl Ring {
    pub fn new(capacity: usize) -> Self {
        Self {
            buf: vec![0; capacity.max(1)],
            total: 0,
        }
    }

    pub fn capacity(&self) -> usize {
        self.buf.len()
    }

    pub fn len(&self) -> usize {
        usize::try_from(self.total).map_or(self.buf.len(), |t| t.min(self.buf.len()))
    }

    #[cfg(test)]
    pub fn is_empty(&self) -> bool {
        self.total == 0
    }

    pub fn clear(&mut self) {
        self.total = 0;
    }

    pub fn push(&mut self, samples: &[i16]) {
        let cap = self.buf.len();
        // Only the last `cap` samples can survive.
        let samples = if samples.len() > cap {
            let skip = samples.len() - cap;
            self.total += skip as u64;
            &samples[skip..]
        } else {
            samples
        };
        let mut pos = (self.total % cap as u64) as usize;
        let mut rest = samples;
        while !rest.is_empty() {
            let n = rest.len().min(cap - pos);
            self.buf[pos..pos + n].copy_from_slice(&rest[..n]);
            pos = (pos + n) % cap;
            rest = &rest[n..];
        }
        self.total += samples.len() as u64;
    }

    /// `n` samples of silence (only the last `capacity` of them can matter).
    pub fn push_silence(&mut self, n: u64) {
        let keep = n.min(self.buf.len() as u64);
        self.total += n - keep;
        let zeros = [0i16; 4096];
        let mut left = keep as usize;
        while left > 0 {
            let step = left.min(zeros.len());
            self.push(&zeros[..step]);
            left -= step;
        }
    }

    /// The buffered samples, oldest first: the last `min(total, capacity)` pushed.
    pub fn snapshot(&self) -> Vec<i16> {
        let cap = self.buf.len();
        let len = self.len();
        let end = (self.total % cap as u64) as usize;
        let start = (end + cap - len % cap) % cap;
        if len < cap {
            // Not wrapped yet: `start` is 0 and the data is `0..len`.
            return self.buf[..len].to_vec();
        }
        let mut out = Vec::with_capacity(cap);
        out.extend_from_slice(&self.buf[start..]);
        out.extend_from_slice(&self.buf[..start]);
        out
    }
}

// ---------- placing system audio on the ring ----------

fn new_resampler(in_rate: u32) -> Result<Fft<f32>, AppError> {
    Fft::<f32>::new(in_rate as usize, OUT_RATE as usize, CHUNK, 1, FixedSync::Input)
        .map_err(AppError::capture)
}

/// Resamples the tap's chunks to 16 kHz mono i16 and keeps them on the ring, placed by capture time.
pub struct Core {
    ring: Ring,
    resampler: Fft<f32>,
    in_rate: u64,
    /// Input frames fed so far, including padding.
    consumed_in: u64,
    pending: Vec<f32>,
    out: Vec<f32>,
    /// Resampler start-up delay still to drop from the output.
    skip_out: usize,
    clock: Arc<SessionClock>,
    /// When the buffer last started empty (start, resize): `buffered_s` counts from here.
    since: Instant,
    /// Resampler/placing errors in a row, and the last one's text (E11).
    failures: u32,
    last_error: Option<String>,
}

impl Core {
    /// Notes the outcome of a `place` or `set_rate`. A success ends a streak of errors. Returns
    /// true on the error that makes the buffer count as failing (so the caller logs it once).
    pub fn record(&mut self, result: Result<(), AppError>) -> bool {
        match result {
            Ok(()) => {
                self.failures = 0;
                self.last_error = None;
                false
            }
            Err(e) => {
                self.failures = self.failures.saturating_add(1);
                self.last_error = Some(e.to_string());
                self.failures == FAILING_AFTER
            }
        }
    }

    /// Several errors in a row: what is in the ring is no longer the real system audio.
    pub fn failing(&self) -> bool {
        self.failures >= FAILING_AFTER
    }

    pub fn new(seconds: u32, in_rate: u32, clock: Arc<SessionClock>) -> Result<Self, AppError> {
        let resampler = new_resampler(in_rate)?;
        let skip_out = resampler.output_delay();
        Ok(Self {
            ring: Ring::new(seconds as usize * OUT_RATE as usize),
            resampler,
            in_rate: u64::from(in_rate),
            consumed_in: 0,
            pending: Vec::with_capacity(CHUNK * 4),
            out: Vec::new(),
            skip_out,
            clock,
            since: Instant::now(),
            failures: 0,
            last_error: None,
        })
    }

    /// A new length empties the buffer (it held the old length's worth).
    pub fn resize(&mut self, seconds: u32) {
        self.ring = Ring::new(seconds as usize * OUT_RATE as usize);
        self.since = Instant::now();
    }

    pub fn seconds(&self) -> u32 {
        u32::try_from(self.ring.capacity() / OUT_RATE as usize).unwrap_or(u32::MAX)
    }

    /// Whole seconds in the buffer: the time since it started, up to its length.
    pub fn buffered_s(&self) -> u32 {
        if self.failing() {
            // Honest status: nothing real is being buffered.
            return 0;
        }
        u32::try_from(self.since.elapsed().as_secs()).unwrap_or(u32::MAX).min(self.seconds())
    }

    /// The device rate changed (e.g. the output switched to AirPods): keep the timeline, rebuild
    /// the resampler (dropping less than one chunk of buffered input).
    pub fn set_rate(&mut self, new_rate: u32) -> Result<(), AppError> {
        if u64::from(new_rate) == self.in_rate || new_rate == 0 {
            return Ok(());
        }
        self.consumed_in = self.consumed_in * u64::from(new_rate) / self.in_rate;
        self.in_rate = u64::from(new_rate);
        self.reset_resampler()
    }

    fn reset_resampler(&mut self) -> Result<(), AppError> {
        self.pending.clear();
        self.resampler = new_resampler(self.in_rate as u32)?;
        self.skip_out = self.resampler.output_delay();
        Ok(())
    }

    fn frames_at(&self, rel_ns: u64) -> u64 {
        u64::try_from(u128::from(rel_ns) * u128::from(self.in_rate) / 1_000_000_000).unwrap_or(u64::MAX)
    }

    pub fn place(&mut self, chunk: &Chunk) -> Result<(), AppError> {
        let expected = self.frames_at(self.clock.rel_ns(chunk.capture_ns));
        let tolerance = self.in_rate * GAP_TOLERANCE_MS / 1000;
        if expected > self.consumed_in + tolerance {
            self.pad(expected - self.consumed_in)?;
        }
        self.feed(&chunk.frames)
    }

    fn pad(&mut self, frames: u64) -> Result<(), AppError> {
        let ring_in_frames = self.ring.capacity() as u64 * self.in_rate / u64::from(OUT_RATE);
        if frames >= ring_in_frames {
            // The whole ring is silence: do not run minutes of zeros through the resampler.
            self.ring.push_silence(self.ring.capacity() as u64);
            self.consumed_in += frames;
            return self.reset_resampler();
        }
        let silence = [0.0_f32; SILENCE_BLOCK];
        let mut left = frames;
        while left > 0 {
            let n = usize::try_from(left).unwrap_or(SILENCE_BLOCK).min(SILENCE_BLOCK);
            self.feed(&silence[..n])?;
            left -= n as u64;
        }
        Ok(())
    }

    fn feed(&mut self, samples: &[f32]) -> Result<(), AppError> {
        self.pending.extend_from_slice(samples);
        self.consumed_in += samples.len() as u64;
        while self.pending.len() >= self.resampler.input_frames_next() {
            self.process_one()?;
        }
        Ok(())
    }

    fn process_one(&mut self) -> Result<(), AppError> {
        let need = self.resampler.input_frames_next();
        let out_cap = self.resampler.output_frames_max();
        if self.out.len() < out_cap {
            self.out.resize(out_cap, 0.0);
        }
        let (n_in, n_out) = {
            let input =
                InterleavedSlice::new(&self.pending[..need], 1, need).map_err(AppError::capture)?;
            let mut output = InterleavedSlice::new_mut(&mut self.out[..out_cap], 1, out_cap)
                .map_err(AppError::capture)?;
            self.resampler
                .process_into_buffer(&input, &mut output, None)
                .map_err(AppError::capture)?
        };
        self.pending.drain(..n_in);
        let skip = self.skip_out.min(n_out);
        self.skip_out -= skip;
        let samples: Vec<i16> = self.out[skip..n_out]
            .iter()
            .map(|s| (s.clamp(-1.0, 1.0) * f32::from(i16::MAX)) as i16)
            .collect();
        self.ring.push(&samples);
        Ok(())
    }

    /// The buffer as of `now_rel_ns` on the session clock: silence is added up to that time, then
    /// the last `capacity` samples, oldest first. Shorter than the ring only while it is still filling.
    pub fn dump_at(&mut self, now_rel_ns: u64) -> Result<Vec<i16>, AppError> {
        if self.failing() {
            return Err(AppError::Capture {
                message: format!(
                    "Watch mode lost the system audio ({}). Turn it off and on again.",
                    self.last_error.as_deref().unwrap_or("unknown error")
                ),
            });
        }
        let expected = self.frames_at(now_rel_ns);
        if expected > self.consumed_in {
            self.pad(expected - self.consumed_in)?;
        }
        Ok(self.ring.snapshot())
    }

    pub fn dump(&mut self) -> Result<Vec<i16>, AppError> {
        let now = self.clock.elapsed_ns();
        self.dump_at(now)
    }
}

// ---------- the consumer thread ----------

struct Running {
    core: Arc<Mutex<Core>>,
    stop: Sender<()>,
    join: JoinHandle<()>,
}

impl Running {
    /// Opens the tap on a thread of its own (the tap is not `Send`) and waits until audio runs.
    fn start(seconds: u32) -> Result<Self, AppError> {
        let (init_tx, init_rx) = mpsc::sync_channel::<Result<Arc<Mutex<Core>>, AppError>>(1);
        let (stop_tx, stop_rx) = mpsc::channel::<()>();
        let join = std::thread::Builder::new()
            .name("watch".to_owned())
            .spawn(move || {
                let clock = Arc::new(SessionClock::new());
                let opened = open_tap(seconds, &clock);
                let (tap, core, rx) = match opened {
                    Ok(o) => o,
                    Err(e) => {
                        let _ = init_tx.send(Err(e));
                        return;
                    }
                };
                let _ = init_tx.send(Ok(core.clone()));
                let mut last_poll = Instant::now();
                let mut rate = tap.rate().unwrap_or(0);
                // Runs until a stop is sent (or the handle is dropped).
                while matches!(stop_rx.try_recv(), Err(mpsc::TryRecvError::Empty)) {
                    let msg = rx.recv_timeout(Duration::from_millis(100));
                    let mut core = lock(&core);
                    match msg {
                        Ok(Msg::Chunk(c)) => {
                            let placed = core.place(&c);
                            if core.record(placed) {
                                eprintln!("watch mode lost the system audio: {:?}", core.last_error);
                            }
                        }
                        Ok(Msg::SetRate(r)) => {
                            let set = core.set_rate(r);
                            if core.record(set) {
                                eprintln!("watch mode lost the system audio: {:?}", core.last_error);
                            }
                        }
                        Ok(Msg::Finish { .. }) | Err(RecvTimeoutError::Timeout) => {}
                        Err(RecvTimeoutError::Disconnected) => break,
                    }
                    if last_poll.elapsed() >= RATE_POLL {
                        last_poll = Instant::now();
                        if let Ok(now) = tap.rate() {
                            if now != rate {
                                eprintln!("watch tap rate {rate} -> {now} Hz");
                                rate = now;
                                let set = core.set_rate(now);
                                if core.record(set) {
                                    eprintln!("watch mode lost the system audio: {:?}", core.last_error);
                                }
                            }
                        }
                    }
                }
                // Dropping the tap stops the audio; the buffer goes when the last Arc does.
                drop(tap);
            })
            .map_err(AppError::io)?;
        let core = init_rx.recv().map_err(|_| AppError::Internal {
            message: "watch thread died during start".to_owned(),
        })??;
        Ok(Self {
            core,
            stop: stop_tx,
            join,
        })
    }

    /// Stops the tap and drops the buffer.
    fn stop(self) {
        let _ = self.stop.send(());
        let _ = self.join.join();
        lock(&self.core).clear();
    }
}

type Opened = (SystemTap, Arc<Mutex<Core>>, mpsc::Receiver<Msg>);

fn open_tap(seconds: u32, clock: &Arc<SessionClock>) -> Result<Opened, AppError> {
    let mut tap = SystemTap::new()?;
    let rate = tap.rate()?;
    let core = Arc::new(Mutex::new(Core::new(seconds, rate, clock.clone())?));
    let (tx, rx) = mpsc::channel();
    tap.start(tx, clock.clone(), Arc::new(TrackShared::default()))?;
    Ok((tap, core, rx))
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    // A panic in the consumer must not take the popover's status call down with it.
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Core {
    /// Forgets the audio (the buffer is zeroed lazily: `total` is what counts).
    fn clear(&mut self) {
        self.ring.clear();
    }
}

// ---------- app state and commands ----------

#[derive(Default)]
struct Inner {
    /// The user's switch.
    wanted: bool,
    /// A meeting recording runs: the tap is closed although `wanted` is true.
    suspended: bool,
    /// A meeting start or recording owns the system tap (set by `suspend`, cleared by `resume`),
    /// even while the switch is off or the meeting is still opening its devices.
    meeting: bool,
    running: Option<Running>,
}

impl Inner {
    /// A meeting takes over the tap: returns ours so the caller can stop it.
    fn begin_meeting(&mut self) -> Option<Running> {
        self.meeting = true;
        if self.wanted {
            self.suspended = true;
        }
        self.running.take()
    }

    /// Whether turning the switch on must stay paused (no second tap next to the meeting's).
    fn pause_on_enable(&self, meeting_recording: bool) -> bool {
        self.meeting || meeting_recording
    }
}

/// Watch mode's state, kept in `AppState`. `op` serializes the slow operations (opening the tap can
/// wait on a permission dialog) so that `inner` is only ever held for an instant.
#[derive(Default)]
pub struct WatchState {
    op: Mutex<()>,
    inner: Mutex<Inner>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Type)]
pub struct WatchStatus {
    /// The user's switch.
    pub on: bool,
    /// On, but paused because a meeting is being recorded.
    pub suspended: bool,
    /// The buffer length (`moment_seconds`).
    pub seconds: u32,
    /// How much of it is filled.
    pub buffered_s: u32,
}

fn watch_state(app: &AppHandle) -> tauri::State<'_, AppState> {
    app.state::<AppState>()
}

fn meeting_running(app: &AppHandle) -> bool {
    watch_state(app)
        .recording
        .lock()
        .is_ok_and(|g| g.as_ref().is_some_and(|a| a.kind().records_system_audio()))
}

pub fn status(app: &AppHandle) -> WatchStatus {
    let state = watch_state(app);
    let seconds = state.settings_snapshot().moment_seconds;
    let inner = lock(&state.watch.inner);
    WatchStatus {
        on: inner.wanted,
        suspended: inner.wanted && inner.suspended,
        seconds,
        buffered_s: inner.running.as_ref().map_or(0, |r| lock(&r.core).buffered_s()),
    }
}

pub fn is_on(app: &AppHandle) -> bool {
    lock(&watch_state(app).watch.inner).wanted
}

/// Turns watch mode on or off. Blocking: call from a blocking worker.
pub fn set_mode(app: &AppHandle, on: bool) -> Result<WatchStatus, AppError> {
    let state = watch_state(app);
    let _op = lock(&state.watch.op);
    let settings = state.settings_snapshot();
    if on {
        if lock(&state.watch.inner).wanted {
            return Ok(status(app));
        }
        // With a meeting recording, watch mode is on but paused: no second tap.
        let suspended = lock(&state.watch.inner).pause_on_enable(meeting_running(app));
        let running = if suspended {
            None
        } else {
            Some(Running::start(settings.moment_seconds)?)
        };
        {
            let mut inner = lock(&state.watch.inner);
            inner.wanted = true;
            inner.suspended = suspended;
            inner.running = running;
        }
        // Moments need Screen Recording for their screenshot: say so once if it is off (M20).
        crate::moment::check_screen_access(app);
        // The shortcut exists only while watch mode is on. Failing to register it (another app holds
        // it) leaves the button working, so the switch still turns on.
        if let Err(e) = shortcut::register_action(app, &settings.moment_shortcut, Action::SaveMoment) {
            eprintln!("save-moment shortcut not registered: {e}");
            notify(app, &format!("Watch mode is on, but the shortcut is taken: {e}"));
        }
    } else {
        let running = {
            let mut inner = lock(&state.watch.inner);
            inner.wanted = false;
            inner.suspended = false;
            inner.running.take()
        };
        if let Some(r) = running {
            r.stop();
        }
        if let Err(e) = shortcut::unregister(app, &settings.moment_shortcut) {
            eprintln!("save-moment shortcut not unregistered: {e}");
        }
    }
    Ok(status(app))
}

/// A meeting recording is about to open its own tap: close ours and drop the buffer.
pub fn suspend(app: &AppHandle) {
    let state = watch_state(app);
    let _op = lock(&state.watch.op);
    let running = {
        lock(&state.watch.inner).begin_meeting()
    };
    if let Some(r) = running {
        r.stop();
    }
}

/// The meeting recording ended: open the tap again (an empty buffer) if the switch is still on.
pub fn resume(app: &AppHandle) {
    let state = watch_state(app);
    let _op = lock(&state.watch.op);
    {
        let mut inner = lock(&state.watch.inner);
        inner.meeting = false;
        if !inner.wanted || !inner.suspended {
            return;
        }
    }
    match Running::start(state.settings_snapshot().moment_seconds) {
        Ok(r) => {
            let mut inner = lock(&state.watch.inner);
            inner.suspended = false;
            inner.running = Some(r);
        }
        Err(e) => {
            // Stay paused rather than pretend: the popover shows "paused", the user can toggle.
            eprintln!("watch mode could not resume: {e}");
            notify(app, &format!("Watch mode could not resume: {e}"));
        }
    }
}

/// A new buffer length (settings): empties the running buffer.
pub fn resize(app: &AppHandle, seconds: u32) {
    let state = watch_state(app);
    let inner = lock(&state.watch.inner);
    if let Some(r) = &inner.running {
        lock(&r.core).resize(seconds);
    }
}

/// Copies the buffer out now, padded with silence up to this moment (see `Core::dump_at`).
pub fn dump(app: &AppHandle) -> Result<Vec<i16>, AppError> {
    let state = watch_state(app);
    let core = {
        let inner = lock(&state.watch.inner);
        if !inner.wanted {
            return Err(AppError::Capture {
                message: "Watch mode is off".to_owned(),
            });
        }
        match &inner.running {
            Some(r) => r.core.clone(),
            None => {
                return Err(AppError::Capture {
                    message: "Watch mode is paused while a recording runs".to_owned(),
                })
            }
        }
    };
    let samples = lock(&core).dump()?;
    Ok(samples)
}

/// Turns watch mode on or off (the popover's switch).
#[tauri::command]
#[specta::specta]
pub async fn set_watch_mode(app: AppHandle, on: bool) -> Result<WatchStatus, AppError> {
    tauri::async_runtime::spawn_blocking(move || set_mode(&app, on))
        .await
        .map_err(|e| AppError::Internal {
            message: e.to_string(),
        })?
}

#[tauri::command]
#[specta::specta]
pub fn watch_status(app: AppHandle) -> WatchStatus {
    status(&app)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A counter signal: sample `i` has the value `i % 30000`.
    fn counter(range: std::ops::Range<usize>) -> Vec<i16> {
        range.map(|i| (i % 30_000) as i16).collect()
    }

    #[test]
    fn a_ring_that_has_not_wrapped_returns_what_it_got() {
        let mut ring = Ring::new(10);
        assert!(ring.is_empty());
        assert_eq!(ring.snapshot(), Vec::<i16>::new());
        ring.push(&[1, 2, 3]);
        assert_eq!((ring.len(), ring.snapshot()), (3, vec![1, 2, 3]));
    }

    #[test]
    fn a_ring_wraps_and_keeps_the_newest_samples_in_order() {
        let mut ring = Ring::new(10);
        ring.push(&counter(0..7));
        ring.push(&counter(7..13)); // wraps
        assert_eq!(ring.len(), 10);
        assert_eq!(ring.snapshot(), counter(3..13));
        // Many small pushes, then an exact multiple of the size.
        for i in 13..40 {
            ring.push(&[i as i16]);
        }
        assert_eq!(ring.snapshot(), counter(30..40));
        ring.push(&counter(40..50));
        assert_eq!(ring.snapshot(), counter(40..50), "exactly one full turn");
    }

    #[test]
    fn a_push_larger_than_the_ring_keeps_only_the_tail() {
        let mut ring = Ring::new(8);
        ring.push(&counter(0..5));
        ring.push(&counter(5..105));
        assert_eq!(ring.snapshot(), counter(97..105));
    }

    #[test]
    fn the_dump_is_exactly_the_last_n_seconds_of_a_counter_signal() {
        // 16 kHz, 3 s ring, 7.25 s of signal pushed in uneven pieces.
        let n = 3 * 16_000;
        let total = 7 * 16_000 + 4_000;
        let mut ring = Ring::new(n);
        let mut at = 0;
        for step in [1usize, 333, 4_096, 15_999, 20_000, 5_000].iter().cycle() {
            let end = (at + step).min(total);
            ring.push(&counter(at..end));
            at = end;
            if at == total {
                break;
            }
        }
        assert_eq!(ring.snapshot(), counter(total - n..total));
    }

    #[test]
    fn silence_over_a_gap_keeps_the_order_and_the_length() {
        let mut ring = Ring::new(100);
        ring.push(&counter(1..41)); // 40 samples of signal (never 0)
        ring.push_silence(30);
        ring.push(&counter(1..11));
        let snap = ring.snapshot();
        assert_eq!(snap.len(), 80);
        assert_eq!(&snap[..40], &counter(1..41)[..]);
        assert!(snap[40..70].iter().all(|&s| s == 0));
        assert_eq!(&snap[70..], &counter(1..11)[..]);
        // A gap longer than the ring wipes it: all silence, still the full length.
        ring.push_silence(1_000_000);
        assert_eq!(ring.snapshot(), vec![0; 100]);
        // Silence in two blocks of the internal size.
        ring.clear();
        ring.push(&[5, 5]);
        ring.push_silence(5_000);
        assert_eq!(ring.snapshot(), vec![0; 100]);
    }

    // ----- Core: resampling, placement by time, rate changes, resize -----

    fn clock() -> Arc<SessionClock> {
        let c = Arc::new(SessionClock::new());
        c.anchor_exact(0, 0);
        c
    }

    /// `secs` of constant 0.5 at `rate`, captured at `at_s` seconds on the session clock.
    fn dc(rate: u32, at_s: f64, secs: f64) -> Chunk {
        Chunk {
            capture_ns: (at_s * 1e9) as u64,
            frames: vec![0.5; (f64::from(rate) * secs) as usize],
        }
    }

    const HALF: i16 = (0.5 * 32767.0) as i16;

    fn near_half(s: i16) -> bool {
        (i32::from(s) - i32::from(HALF)).abs() < i32::from(HALF) / 20
    }

    #[test]
    fn audio_is_placed_by_capture_time_and_gaps_become_silence() {
        let mut core = Core::new(10, 48_000, clock()).unwrap();
        core.place(&dc(48_000, 0.0, 1.0)).unwrap();
        // The device was idle for 2 s (L1: no callbacks), then played 1 s again.
        core.place(&dc(48_000, 3.0, 1.0)).unwrap();
        let snap = core.dump_at(4_000_000_000).unwrap();
        // 4 s on the timeline, minus the resampler's lag of at most a chunk.
        assert!((snap.len() as i64 - 64_000).abs() < 2_200, "{}", snap.len());
        // The first second is signal (skip the filter's edge), the gap is silence, then signal again.
        assert!(snap[2_000..14_000].iter().all(|&s| near_half(s)), "first second");
        assert!(snap[18_000..46_000].iter().all(|&s| s.abs() < 200), "gap");
        assert!(snap[50_000..60_000].iter().all(|&s| near_half(s)), "second signal");
    }

    #[test]
    fn a_dump_pads_with_silence_up_to_now() {
        let mut core = Core::new(10, 48_000, clock()).unwrap();
        core.place(&dc(48_000, 0.0, 1.0)).unwrap();
        // Nothing arrived for 5 s: a dump at t = 6 s still has 6 s, the last 5 of them silent.
        let snap = core.dump_at(6_000_000_000).unwrap();
        assert!((snap.len() as i64 - 96_000).abs() < 2_200, "{}", snap.len());
        assert!(snap[snap.len() - 70_000..].iter().all(|&s| s.abs() < 200));
        assert!(near_half(snap[8_000]));
    }

    #[test]
    fn a_long_idle_stretch_is_a_full_silent_ring_without_resampling_it() {
        let mut core = Core::new(60, 48_000, clock()).unwrap();
        core.place(&dc(48_000, 0.0, 1.0)).unwrap();
        // An hour of nothing: the 60 s ring is all silence, and the call returns at once.
        let t = Instant::now();
        let snap = core.dump_at(3_600_000_000_000).unwrap();
        assert!(t.elapsed() < Duration::from_secs(2));
        assert_eq!(snap, vec![0; 60 * 16_000]);
        // And it still works afterwards.
        core.place(&dc(48_000, 3_600.0, 1.0)).unwrap();
        let snap = core.dump_at(3_601_000_000_000).unwrap();
        assert_eq!(snap.len(), 60 * 16_000);
        assert!(near_half(snap[snap.len() - 6_000]));
    }

    #[test]
    fn a_rate_change_mid_stream_keeps_the_timeline() {
        let mut core = Core::new(10, 48_000, clock()).unwrap();
        core.place(&dc(48_000, 0.0, 1.0)).unwrap();
        core.set_rate(44_100).unwrap();
        core.place(&dc(44_100, 1.0, 1.0)).unwrap();
        let snap = core.dump_at(2_000_000_000).unwrap();
        assert!((snap.len() as i64 - 32_000).abs() < 2_200, "{}", snap.len());
        assert!(near_half(snap[8_000]), "before the switch");
        assert!(near_half(snap[snap.len() - 8_000]), "after the switch");
        // Same rate again and a zero rate change nothing.
        core.set_rate(44_100).unwrap();
        core.set_rate(0).unwrap();
    }

    #[test]
    fn a_dump_shorter_than_the_ring_while_it_fills() {
        let mut core = Core::new(90, 48_000, clock()).unwrap();
        core.place(&dc(48_000, 0.0, 2.0)).unwrap();
        let snap = core.dump_at(2_000_000_000).unwrap();
        assert!(snap.len() < 3 * 16_000 && snap.len() > 28_000, "{}", snap.len());
    }

    #[test]
    fn repeated_placing_errors_are_reported_instead_of_a_silent_buffer() {
        // E11: three errors in a row: status stops claiming a buffer and a dump says why.
        let mut core = Core::new(10, 48_000, clock()).unwrap();
        core.place(&dc(48_000, 0.0, 2.0)).unwrap();
        let err = || Err(AppError::Capture { message: "resampler".to_owned() });
        assert!(!core.record(err()) && !core.record(err()), "not failing yet");
        assert!(!core.failing());
        assert!(core.record(err()), "the third error is reported once");
        assert!(!core.record(err()), "and not again");
        assert!(core.failing());
        assert_eq!(core.buffered_s(), 0);
        let e = core.dump_at(2_000_000_000).unwrap_err().to_string();
        assert!(e.contains("resampler"), "{e}");
        // One success ends the streak.
        core.record(Ok(()));
        assert!(!core.failing());
        assert!(core.dump_at(2_000_000_000).is_ok());
    }

    #[test]
    fn a_meeting_starting_blocks_a_second_tap_even_with_the_switch_off() {
        // E7: the meeting is still opening its devices (not recording yet), watch mode was off.
        let mut inner = Inner::default();
        assert!(!inner.pause_on_enable(false), "idle: turning on opens the tap");
        assert!(inner.begin_meeting().is_none());
        assert!(inner.pause_on_enable(false), "a flip now must stay paused");
        // With the switch on, the meeting pauses it as before.
        let mut on = Inner { wanted: true, ..Inner::default() };
        on.begin_meeting();
        assert!(on.suspended);
        // A recording that is already in state also pauses it.
        assert!(Inner::default().pause_on_enable(true));
    }

    #[test]
    fn resume_clears_the_meeting_flag_even_when_the_switch_is_off() {
        let src = include_str!("watch.rs").split("\n#[cfg(test)]\nmod tests").next().unwrap_or_default();
        let resume = src.split("pub fn resume(").nth(1).unwrap_or_default();
        let first = resume.split("if !inner.wanted").next().unwrap_or_default();
        assert!(first.contains("inner.meeting = false"), "cleared before the early return");
    }

    #[test]
    fn resizing_changes_the_length_and_clears_the_buffer() {
        let mut core = Core::new(60, 48_000, clock()).unwrap();
        core.place(&dc(48_000, 0.0, 2.0)).unwrap();
        assert!(!core.ring.is_empty());
        core.resize(180);
        assert_eq!(core.seconds(), 180);
        assert!(core.ring.is_empty());
        assert_eq!(core.ring.snapshot(), Vec::<i16>::new());
        assert_eq!(core.buffered_s(), 0);
        // The 180 s ring is 5.8 MB of i16.
        assert_eq!(core.ring.capacity() * 2, 5_760_000);
    }
}
