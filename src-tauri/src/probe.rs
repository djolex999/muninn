//! Temporary M0 permission smoke test, replaced by real capture at M1.
//!
//! Opens the default input (mic) and a loopback tap on the default output (system audio) for
//! 1.5 s (mic) and 6 s (tap) and reports the peak level. Core Audio reports success even when permission is
//! denied; the only symptom is all-zero buffers, so `peak == 0.0` with `frames > 0` means
//! "denied or silence".

use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use serde::Serialize;
use specta::Type;

use crate::error::AppError;

const MIC_DURATION: Duration = Duration::from_millis(1500);
/// Longer for the tap: its permission dialog may be on screen while we wait.
const SYSTEM_DURATION: Duration = Duration::from_secs(6);

#[derive(Debug, Default, Serialize, Type)]
pub struct ProbeTrack {
    pub device: Option<String>,
    pub frames: u32,
    pub peak: f32,
    /// Non-fatal buffer under/overruns reported by Core Audio during the probe.
    pub xruns: u32,
    pub error: Option<String>,
}

#[derive(Debug, Serialize, Type)]
pub struct ProbeReport {
    pub mic: ProbeTrack,
    pub system: ProbeTrack,
}

fn run_probe(device: Option<cpal::Device>, system: bool, chime: bool) -> ProbeTrack {
    let duration = if system { SYSTEM_DURATION } else { MIC_DURATION };
    let mut track = ProbeTrack::default();
    let Some(device) = device else {
        track.error = Some("no default device".to_owned());
        return track;
    };
    track.device = device.id().ok().map(|id| id.to_string());

    // A loopback tap is built by calling build_input_stream on an *output* device.
    let config = if system {
        device.default_output_config()
    } else {
        device.default_input_config()
    };
    let config = match config {
        Ok(c) => c,
        Err(e) => {
            track.error = Some(format!("config: {e}"));
            return track;
        }
    };
    if config.sample_format() != cpal::SampleFormat::F32 {
        track.error = Some(format!("unexpected sample format {}", config.sample_format()));
        return track;
    }

    let peak_bits = Arc::new(AtomicU32::new(0));
    let frames = Arc::new(AtomicU32::new(0));
    let xruns = Arc::new(AtomicU32::new(0));
    let stream_error: Arc<Mutex<Option<String>>> = Arc::new(Mutex::new(None));

    let (cb_peak, cb_frames, cb_err) = (peak_bits.clone(), frames.clone(), stream_error.clone());
    let cb_xruns = xruns.clone();
    let stream = device.build_input_stream(
        config.into(),
        move |data: &[f32], _: &_| {
            // Non-negative f32 bit patterns sort like the floats, so fetch_max works.
            let local = data.iter().fold(0.0_f32, |m, s| m.max(s.abs()));
            cb_peak.fetch_max(local.to_bits(), Ordering::Relaxed);
            cb_frames.fetch_add(u32::try_from(data.len()).unwrap_or(u32::MAX), Ordering::Relaxed);
        },
        move |e: cpal::Error| {
            if e.kind() == cpal::ErrorKind::Xrun {
                cb_xruns.fetch_add(1, Ordering::Relaxed);
            } else if let Ok(mut slot) = cb_err.lock() {
                *slot = Some(e.to_string());
            }
        },
        None,
    );
    let stream = match stream {
        Ok(s) => s,
        Err(e) => {
            track.error = Some(format!("build stream: {e}"));
            return track;
        }
    };
    if let Err(e) = stream.play() {
        track.error = Some(format!("play: {e}"));
        return track;
    }
    if system && chime {
        // An idle output device may produce no tap callbacks at all, so make our own sound.
        // Our own process is included in a global/unfiltered tap.
        std::thread::spawn(|| {
            for _ in 0..4 {
                let _ = std::process::Command::new("/usr/bin/afplay")
                    .arg("/System/Library/Sounds/Glass.aiff")
                    .status();
            }
        });
    }
    std::thread::sleep(duration);
    drop(stream);

    track.frames = frames.load(Ordering::Relaxed);
    track.peak = f32::from_bits(peak_bits.load(Ordering::Relaxed));
    track.xruns = xruns.load(Ordering::Relaxed);
    track.error = stream_error.lock().ok().and_then(|mut slot| slot.take());
    track
}

#[tauri::command]
#[specta::specta]
pub async fn permission_probe(chime: bool) -> Result<ProbeReport, AppError> {
    tauri::async_runtime::spawn_blocking(move || {
        let host = cpal::default_host();
        ProbeReport {
            mic: run_probe(host.default_input_device(), false, false),
            system: run_probe(host.default_output_device(), true, chime),
        }
    })
    .await
    .map_err(|e| AppError::Internal {
        message: e.to_string(),
    })
}
