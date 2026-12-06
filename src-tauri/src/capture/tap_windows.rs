//! System audio ("Oni") on Windows via WASAPI process loopback (`wasapi` 0.28.0).
//! Same public API and semantics as the macOS `tap.rs`: `new`, `rate`, `start`, Drop stops.
//!
//! The loopback client targets Muninn's own pid in EXCLUDE_TARGET_PROCESS_TREE mode: every app's
//! audio except Muninn's. It is a virtual device (VIRTUAL_AUDIO_DEVICE_PROCESS_LOOPBACK) fed from
//! the audio sessions of the processes, not from one output endpoint, so switching the output
//! device mid-call does not move or silence the capture (the Windows side of lesson L1).
//! Needs Windows 10 version 2004 (build 19041) or later.
//!
//! Threading: one dedicated thread owns every COM object (MTA, as the wasapi docs ask; COM
//! interfaces never cross threads). `new()` activates and initializes the client there so an
//! unsupported Windows fails at once; `start()` hands the sinks over and starts the stream;
//! Drop sets a stop flag and joins the thread, which stops the stream.
//!
//! Timing: event driven with a short wait timeout. Like the Mac tap, nothing plays means NO
//! packets (lesson L1), so a timeout is normal: chunks carry their QPC capture time (the clock
//! cpal uses for the mic on Windows) and the writer pads the gaps with silence.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, Sender, SyncSender};
use std::sync::Arc;
use std::thread::JoinHandle;

use wasapi::{
    initialize_mta, AudioCaptureClient, AudioClient, Direction, Handle, SampleType, StreamMode,
    WaveFormat,
};

use super::clock::SessionClock;
use super::input::TrackShared;
use super::loopback_math::{f32le_to_mono, is_glitch, packet_capture_ns, qpc_to_ns};
use super::writer::{Chunk, Msg};
use crate::error::AppError;

/// Fixed format we ask for; WASAPI converts to it (AUTOCONVERTPCM). Process loopback has no
/// GetMixFormat, so the rate cannot follow the device and never changes.
const RATE: u32 = 48_000;
const CHANNELS: usize = 2;
const BLOCK_ALIGN: usize = CHANNELS * 4;
/// Shared-mode buffer, 100 ns units (200 ms). Large enough that the timeout poll below keeps up
/// even if the engine never signals the event.
const BUFFER_HNS: i64 = 2_000_000;
/// Event wait; on timeout the packet queue is polled anyway and the stop flag checked.
const WAIT_MS: u32 = 50;

#[link(name = "kernel32")]
extern "system" {
    fn QueryPerformanceCounter(count: *mut i64) -> i32;
    fn QueryPerformanceFrequency(frequency: *mut i64) -> i32;
}

fn qpc_frequency() -> i64 {
    let mut f = 0_i64;
    // SAFETY: plain out-parameter; cannot fail on Windows XP or later.
    unsafe { QueryPerformanceFrequency(&mut f) };
    f
}

fn qpc_now_ns(frequency: i64) -> u64 {
    let mut c = 0_i64;
    // SAFETY: plain out-parameter; cannot fail on Windows XP or later.
    unsafe { QueryPerformanceCounter(&mut c) };
    qpc_to_ns(c, frequency)
}

struct Sinks {
    tx: Sender<Msg>,
    clock: Arc<SessionClock>,
    shared: Arc<TrackShared>,
}

type StartCmd = (Sinks, SyncSender<Result<(), AppError>>);

pub struct SystemTap {
    /// `None` once started (or while dropping): the thread then only watches `stop`.
    start_tx: Option<SyncSender<StartCmd>>,
    stop: Arc<AtomicBool>,
    join: Option<JoinHandle<()>>,
}

impl SystemTap {
    /// Activate and initialize the loopback client (does not start audio yet).
    pub fn new() -> Result<Self, AppError> {
        let stop = Arc::new(AtomicBool::new(false));
        let (ready_tx, ready_rx) = mpsc::sync_channel::<Result<(), AppError>>(1);
        let (start_tx, start_rx) = mpsc::sync_channel::<StartCmd>(1);
        let thread_stop = stop.clone();
        let join = std::thread::Builder::new()
            .name("system-tap".to_owned())
            .spawn(move || run(&ready_tx, &start_rx, &thread_stop))
            .map_err(AppError::io)?;
        let ready = ready_rx.recv().map_err(|_| AppError::Internal {
            message: "system tap thread died during setup".to_owned(),
        });
        let tap = Self {
            start_tx: Some(start_tx),
            stop,
            join: Some(join),
        };
        // On error `tap` drops here, which joins the (already finished) thread.
        ready??;
        Ok(tap)
    }

    /// The fixed rate we requested; process loopback converts every source to it.
    pub fn rate(&self) -> Result<u32, AppError> {
        Ok(RATE)
    }

    pub fn start(
        &mut self,
        tx: Sender<Msg>,
        clock: Arc<SessionClock>,
        shared: Arc<TrackShared>,
    ) -> Result<(), AppError> {
        let start_tx = self
            .start_tx
            .take()
            .ok_or_else(|| AppError::capture("system tap already started"))?;
        let (ack_tx, ack_rx) = mpsc::sync_channel(1);
        let dead = || AppError::Internal {
            message: "system tap thread died".to_owned(),
        };
        start_tx
            .send((Sinks { tx, clock, shared }, ack_tx))
            .map_err(|_| dead())?;
        ack_rx.recv().map_err(|_| dead())?
    }
}

impl Drop for SystemTap {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        // Not started: closing the channel ends the thread's wait for `start`.
        self.start_tx = None;
        if let Some(join) = self.join.take() {
            let _ = join.join();
        }
    }
}

struct Opened {
    client: AudioClient,
    capture: AudioCaptureClient,
    event: Handle,
}

fn open() -> Result<Opened, AppError> {
    initialize_mta()
        .ok()
        .map_err(|e| AppError::capture(format!("COM init for system audio failed: {e}")))?;
    let mut client = AudioClient::new_application_loopback_client(std::process::id(), false)
        .map_err(|e| {
            AppError::capture(format!(
                "system audio capture needs Windows 10 version 2004 (build 19041) or later; \
                 process loopback could not be opened: {e}"
            ))
        })?;
    let format = WaveFormat::new(32, 32, SampleType::Float, RATE as usize, CHANNELS, None);
    let mode = StreamMode::EventsShared {
        autoconvert: true,
        buffer_duration_hns: BUFFER_HNS,
    };
    client
        .initialize_client(&format, Direction::Capture, mode, None)
        .map_err(|e| AppError::capture(format!("initialize system audio loopback: {e}")))?;
    let event = client.set_get_eventhandle().map_err(AppError::capture)?;
    let capture = client.get_audiocaptureclient().map_err(AppError::capture)?;
    Ok(Opened {
        client,
        capture,
        event,
    })
}

fn run(
    ready: &SyncSender<Result<(), AppError>>,
    start_rx: &Receiver<StartCmd>,
    stop: &AtomicBool,
) {
    let opened = match open() {
        Ok(o) => o,
        Err(e) => {
            let _ = ready.send(Err(e));
            return;
        }
    };
    let _ = ready.send(Ok(()));
    // Err: the tap was dropped before start.
    let Ok((sinks, ack)) = start_rx.recv() else {
        return;
    };
    if let Err(e) = opened.client.start_stream() {
        let _ = ack.send(Err(AppError::capture(format!("start system audio loopback: {e}"))));
        return;
    }
    let _ = ack.send(Ok(()));
    capture_loop(&opened, &sinks, stop);
    let _ = opened.client.stop_stream();
}

fn capture_loop(o: &Opened, s: &Sinks, stop: &AtomicBool) {
    let frequency = qpc_frequency();
    let mut buf: Vec<u8> = Vec::new();
    while !stop.load(Ordering::Relaxed) {
        // A timeout is normal (nothing playing, lesson L1); drain whatever is queued either way.
        let _ = o.event.wait_for_event(WAIT_MS);
        loop {
            let frames = match o.capture.get_next_packet_size() {
                Ok(Some(n)) if n > 0 => n as usize,
                Ok(_) => break,
                Err(e) => return fail(s, &e),
            };
            buf.resize(frames * BLOCK_ALIGN, 0);
            let (got, info) = match o.capture.read_from_device(&mut buf) {
                Ok(r) => r,
                Err(e) => return fail(s, &e),
            };
            if got == 0 {
                break;
            }
            let now_ns = qpc_now_ns(frequency);
            s.clock.anchor_at(now_ns);
            if is_glitch(info.flags.data_discontinuity, info.index) {
                s.shared.xruns.fetch_add(1, Ordering::Relaxed);
            }
            // Silent packets arrive as zeros (wasapi fills them) and keep the timeline.
            let mono = f32le_to_mono(&buf[..got as usize * BLOCK_ALIGN], CHANNELS);
            let capture_ns = packet_capture_ns(
                info.timestamp,
                info.flags.timestamp_error,
                now_ns,
                mono.len(),
                RATE,
            );
            let peak = mono.iter().fold(0.0_f32, |m, x| m.max(x.abs()));
            s.shared.peak.fetch_max(peak.to_bits(), Ordering::Relaxed);
            s.shared
                .last_callback_ms
                .store(s.clock.elapsed_ms().max(1), Ordering::Relaxed);
            // A dead writer is reported when the recording stops.
            let _ = s.tx.send(Msg::Chunk(Chunk {
                capture_ns,
                frames: mono,
            }));
        }
    }
}

/// A capture error ends this tap; the writer pads the rest with silence until Stop.
fn fail(s: &Sinks, e: &wasapi::WasapiError) {
    s.shared.fatal_errors.fetch_add(1, Ordering::Relaxed);
    eprintln!("system audio loopback stopped: {e}");
}
