//! The microphone ("Ja") through cpal. System audio is capture/tap.rs.

use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::mpsc::Sender;
use std::sync::Arc;

use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};

use super::clock::SessionClock;
use super::writer::{Chunk, Msg};
use crate::error::AppError;

/// Channels tracked individually for diagnostics (the built-in MacBook mic reports 3).
pub const MAX_CH: usize = 8;

/// Written by the audio callback, read by the recorder thread. No locks.
#[derive(Default)]
pub struct TrackShared {
    /// Per-channel peak since the start (f32 bits), before the mono downmix.
    pub channel_peaks: [AtomicU32; MAX_CH],
    /// Peak since the last read, as f32 bits (non-negative floats sort like their bits).
    pub peak: AtomicU32,
    /// Session-relative ms of the latest callback; 0 until the first one.
    pub last_callback_ms: AtomicU32,
    pub xruns: AtomicU32,
    /// Peak of the mono downmix over the whole recording (f32 bits). Unlike `peak` it is never
    /// reset by the level meter, so Stop can tell a near-silent track.
    pub mono_peak: AtomicU32,
    /// Stream errors that are not xruns: after one the device may deliver nothing more, and the
    /// writer pads that stretch with silence.
    pub fatal_errors: AtomicU32,
}

pub fn device_name(device: &cpal::Device) -> String {
    device
        .description()
        .map_or_else(|_| "unknown device".to_owned(), |d| d.name().to_owned())
}

pub fn channel_count(device: &cpal::Device) -> u32 {
    mic_config(device).map_or(0, |c| u32::from(c.channels()))
}

pub fn default_mic() -> Result<cpal::Device, AppError> {
    cpal::default_host()
        .default_input_device()
        .ok_or_else(|| AppError::capture("no default input device"))
}

/// The device named `wanted`, or the system default. When a named device is not connected the
/// default is used and the second value is a one-line warning for the UI.
pub fn pick_mic(wanted: Option<&str>) -> Result<(cpal::Device, Option<String>), AppError> {
    let Some(name) = wanted else {
        return Ok((default_mic()?, None));
    };
    let host = cpal::default_host();
    let found = host
        .input_devices()
        .map_err(AppError::capture)?
        .find(|d| device_name(d) == name);
    match found {
        Some(d) => Ok((d, None)),
        None => Ok((
            default_mic()?,
            Some(missing_mic_warning(name)),
        )),
    }
}

/// Virtual inputs deliver silence, so a "working" fallback onto one is worse than an error.
/// shortcut: matched by name (cpal does not expose the transport), extend when a new one shows up.
fn is_virtual_input(name: &str) -> bool {
    let n = name.to_lowercase();
    ["teams audio", "zoom", "blackhole", "loopback", "aggregate", "soundflower", "virtual"]
        .iter()
        .any(|v| n.contains(v))
}

/// Real input devices except the one named `skip`, for falling back when it will not start.
pub fn other_inputs(skip: &str) -> Vec<cpal::Device> {
    cpal::default_host()
        .input_devices()
        .map(|it| {
            it.filter(|d| {
                let name = device_name(d);
                name != skip && !is_virtual_input(&name)
            })
            .collect()
        })
        .unwrap_or_default()
}

#[cfg(test)]
mod virtual_tests {
    use super::is_virtual_input;

    #[test]
    fn teams_is_virtual_builtin_is_not() {
        assert!(is_virtual_input("Microsoft Teams Audio"));
        assert!(!is_virtual_input("MacBook Pro Microphone"));
    }
}

fn missing_mic_warning(name: &str) -> String {
    format!("Microphone \"{name}\" is not connected, recording from the default microphone")
}

#[derive(Debug, Clone, serde::Serialize, specta::Type)]
pub struct InputDevice {
    pub name: String,
    pub is_default: bool,
}

/// Input devices for the settings picker; the system default is flagged.
pub fn list_devices() -> Result<Vec<InputDevice>, AppError> {
    let host = cpal::default_host();
    let default = host.default_input_device().map(|d| device_name(&d));
    let mut out: Vec<InputDevice> = Vec::new();
    for d in host.input_devices().map_err(AppError::capture)? {
        let name = device_name(&d);
        if out.iter().any(|o| o.name == name) {
            continue;
        }
        out.push(InputDevice {
            is_default: default.as_deref() == Some(name.as_str()),
            name,
        });
    }
    Ok(out)
}

fn mic_config(device: &cpal::Device) -> Result<cpal::SupportedStreamConfig, AppError> {
    let config = device.default_input_config().map_err(AppError::capture)?;
    if config.sample_format() != cpal::SampleFormat::F32 {
        return Err(AppError::capture(format!(
            "unsupported sample format {}",
            config.sample_format()
        )));
    }
    Ok(config)
}

/// Device sample rate the stream will deliver.
pub fn mic_rate(device: &cpal::Device) -> Result<u32, AppError> {
    mic_config(device).map(|c| c.sample_rate())
}

/// 'stop' (1937010544): macOS itself cannot run the mic (coreaudiod wedged; ffmpeg hangs on it
/// too), nothing the app can fix. Say what does.
fn mic_start_error(e: cpal::Error) -> AppError {
    let text = e.to_string();
    if text.contains("1937010544") {
        return AppError::capture(
            "The microphone will not start: macOS audio is stuck. Run `sudo killall coreaudiod` in Terminal (or restart the Mac), then try again.",
        );
    }
    AppError::capture(text)
}

pub fn open_mic(
    device: &cpal::Device,
    tx: Sender<Msg>,
    clock: Arc<SessionClock>,
    shared: Arc<TrackShared>,
) -> Result<cpal::Stream, AppError> {
    let config = mic_config(device)?;
    let channels = usize::from(config.channels());

    let cb_shared = shared.clone();
    let stream = device
        .build_input_stream(
            config.into(),
            move |data: &[f32], info: &cpal::InputCallbackInfo| {
                let ts = info.timestamp();
                clock.anchor_at(u64::try_from(ts.callback.as_nanos()).unwrap_or(0));

                // Light work only: downmix to mono and take the peak. No I/O, no resampling.
                let mut peak = 0.0_f32;
                let mut ch_peaks = [0.0_f32; MAX_CH];
                let frames: Vec<f32> = data
                    .chunks_exact(channels)
                    .map(|f| {
                        let mut sum = 0.0_f32;
                        for (c, s) in f.iter().enumerate() {
                            sum += s;
                            if c < MAX_CH {
                                ch_peaks[c] = ch_peaks[c].max(s.abs());
                            }
                        }
                        let m = sum / channels as f32;
                        peak = peak.max(m.abs());
                        m
                    })
                    .collect();
                for (c, p) in ch_peaks.iter().enumerate().take(channels.min(MAX_CH)) {
                    cb_shared.channel_peaks[c].fetch_max(p.to_bits(), Ordering::Relaxed);
                }
                cb_shared.peak.fetch_max(peak.to_bits(), Ordering::Relaxed);
                cb_shared.mono_peak.fetch_max(peak.to_bits(), Ordering::Relaxed);
                cb_shared
                    .last_callback_ms
                    .store(clock.elapsed_ms().max(1), Ordering::Relaxed);
                // A dead writer is reported when the recording stops.
                let _ = tx.send(Msg::Chunk(Chunk {
                    capture_ns: u64::try_from(ts.capture.as_nanos()).unwrap_or(0),
                    frames,
                }));
            },
            move |e: cpal::Error| {
                // Counted, not printed: Stop reports it to the user (`mic_problem` in session.rs).
                let counter = if e.kind() == cpal::ErrorKind::Xrun { &shared.xruns } else { &shared.fatal_errors };
                counter.fetch_add(1, Ordering::Relaxed);
            },
            None,
        )
        .map_err(AppError::capture)?;
    stream.play().map_err(mic_start_error)?;
    Ok(stream)
}
