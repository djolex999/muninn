//! A recording session. One recorder thread owns both cpal streams (so `Stream` never has to be
//! `Send`), emits level events and performs stop/discard. State lives here, in Rust; the webview
//! only displays it.

use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;
use std::sync::mpsc::{self, RecvTimeoutError};
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use specta::Type;
use tauri::AppHandle;
use tauri_specta::Event;

use super::clock::SessionClock;
use super::input::{self, TrackShared};
use super::tap::SystemTap;
use super::writer::{self, Msg, WriterHandle};
use crate::error::AppError;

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

#[derive(Debug, Serialize, Type)]
pub struct RecordingResult {
    pub title: String,
    pub me_path: String,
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
}

#[derive(Debug, Serialize, Type)]
pub struct RecordingStatus {
    pub active: bool,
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
    stop_tx: mpsc::Sender<StopMode>,
    done_rx: mpsc::Receiver<Result<RecordingResult, AppError>>,
    title: String,
    started: Instant,
}

impl Active {
    pub fn title(&self) -> &str {
        &self.title
    }

    pub fn mic_device(&self) -> &str {
        &self.mic_device
    }

    pub fn elapsed_ms(&self) -> u32 {
        u32::try_from(self.started.elapsed().as_millis()).unwrap_or(u32::MAX)
    }

    /// Blocks until the files are finalized.
    pub fn finish(self, mode: StopMode) -> Result<RecordingResult, AppError> {
        self.stop_tx.send(mode).map_err(|_| AppError::Internal {
            message: "recorder thread is gone".to_owned(),
        })?;
        self.done_rx.recv().map_err(|_| AppError::Internal {
            message: "recorder thread ended without a result".to_owned(),
        })?
    }
}

pub fn start(app: AppHandle, title: String) -> Result<Active, AppError> {
    let (init_tx, init_rx) = mpsc::sync_channel::<Result<String, AppError>>(1);
    let (stop_tx, stop_rx) = mpsc::channel();
    let (done_tx, done_rx) = mpsc::channel();

    let thread_title = title.clone();
    std::thread::Builder::new()
        .name("recorder".to_owned())
        .spawn(move || {
            let mut rig = match Rig::open() {
                Ok(rig) => rig,
                Err(e) => {
                    let _ = init_tx.send(Err(e));
                    return;
                }
            };
            let _ = init_tx.send(Ok(rig.me.device_name.clone()));
            let mode = loop {
                match stop_rx.recv_timeout(LEVEL_INTERVAL) {
                    Ok(mode) => break mode,
                    Err(RecvTimeoutError::Timeout) => rig.tick(&app),
                    // The handle was dropped without finish(): keep nothing.
                    Err(RecvTimeoutError::Disconnected) => break StopMode::Discard,
                }
            };
            let _ = done_tx.send(rig.finish(thread_title, mode));
        })
        .map_err(AppError::io)?;

    let mic_device = init_rx.recv().map_err(|_| AppError::Internal {
        message: "recorder thread died during start".to_owned(),
    })??;
    Ok(Active {
        mic_device,
        stop_tx,
        done_rx,
        title,
        started: Instant::now(),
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
    fn open_mic(path: PathBuf, clock: &Arc<SessionClock>) -> Result<Self, AppError> {
        let device = input::default_mic()?;
        let rate = input::mic_rate(&device)?;
        let writer = writer::spawn(&path, rate, clock.clone())?;
        let shared = Arc::new(TrackShared::default());
        let stream = input::open_mic(&device, writer.sender(), clock.clone(), shared.clone())?;
        Ok(Self {
            capture: Capture::Mic(stream),
            shared,
            writer,
            path,
            rate,
            device_name: input::device_name(&device),
            channels: input::channel_count(&device),
        })
    }

    fn open_system(path: PathBuf, clock: &Arc<SessionClock>) -> Result<Self, AppError> {
        let mut tap = SystemTap::new()?;
        let rate = tap.rate()?;
        let writer = writer::spawn(&path, rate, clock.clone())?;
        let shared = Arc::new(TrackShared::default());
        tap.start(writer.sender(), clock.clone(), shared.clone())?;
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
    them: TrackRig,
}

impl Rig {
    fn open() -> Result<Self, AppError> {
        let dir = raw_dir()?;
        std::fs::create_dir_all(&dir).map_err(AppError::io)?;
        let stamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| d.as_secs());
        let clock = Arc::new(SessionClock::new());
        let me = TrackRig::open_mic(dir.join(format!("{stamp}_me.wav")), &clock)?;
        let them = match TrackRig::open_system(dir.join(format!("{stamp}_them.wav")), &clock) {
            Ok(t) => t,
            Err(e) => {
                // Don't leave a half-started session's file behind.
                drop(me.capture);
                let _ = me.writer.finish(0);
                let _ = std::fs::remove_file(&me.path);
                return Err(e);
            }
        };
        Ok(Self { clock, me, them })
    }

    fn tick(&mut self, app: &AppHandle) {
        self.them.follow_tap_rate();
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
        let (them_peak, them_idle_ms) = read(&self.them);
        let _ = Levels {
            elapsed_ms: elapsed,
            me_peak,
            them_peak,
            me_idle_ms,
            them_idle_ms,
        }
        .emit(app);
    }

    fn finish(mut self, title: String, mode: StopMode) -> Result<RecordingResult, AppError> {
        // Stop callbacks first, then pad both tracks to the same end time.
        self.me.capture = Capture::Stopped;
        self.them.capture = Capture::Stopped;
        let end_rel_ns = self.clock.elapsed_ns();
        let xruns =
            self.me.shared.xruns.load(Ordering::Relaxed) + self.them.shared.xruns.load(Ordering::Relaxed);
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
        let mic_device = self.me.device_name.clone();
        let mic_channels = self.me.channels;
        let (me_path, them_path) = (self.me.path, self.them.path);
        let me = self.me.writer.finish(end_rel_ns);
        let them = self.them.writer.finish(end_rel_ns);

        if mode == StopMode::Discard {
            let _ = std::fs::remove_file(&me_path);
            let _ = std::fs::remove_file(&them_path);
        }
        let (me, them) = (me?, them?);
        Ok(RecordingResult {
            title,
            me_path: path_string(&me_path),
            them_path: path_string(&them_path),
            duration_ms: u32::try_from(end_rel_ns / 1_000_000).unwrap_or(u32::MAX),
            xruns,
            me_gaps: me.gaps,
            them_gaps: them.gaps,
            me_frames: u32::try_from(me.out_frames).unwrap_or(u32::MAX),
            them_frames: u32::try_from(them.out_frames).unwrap_or(u32::MAX),
            mic_device,
            mic_channels,
            mic_channel_peaks,
        })
    }
}

fn path_string(p: &Path) -> String {
    p.to_string_lossy().into_owned()
}

/// Same raw-audio folder as meet.py.
fn raw_dir() -> Result<PathBuf, AppError> {
    let home = std::env::var_os("HOME").ok_or_else(|| AppError::io("HOME is not set"))?;
    Ok(PathBuf::from(home).join("Meetings").join("raw"))
}
