//! Per-track writer thread: place chunks on the session timeline (padding gaps with silence,
//! see lesson L1), resample to 16 kHz mono and stream to a WAV file. Never holds the recording
//! in memory.

use std::fs::File;
use std::io::BufWriter;
use std::path::Path;
use std::sync::mpsc::{Receiver, Sender};
use std::sync::Arc;
use std::thread::JoinHandle;

use hound::{SampleFormat, WavSpec, WavWriter};
use rubato::audioadapter_buffers::direct::InterleavedSlice;
use rubato::{Fft, FixedSync, Resampler};

use super::clock::SessionClock;
use crate::error::AppError;

pub const OUT_RATE: u32 = 16_000;
/// Resampler input chunk, in frames.
const CHUNK: usize = 1024;
/// A hole smaller than this is jitter, not a gap (milliseconds).
const GAP_TOLERANCE_MS: u64 = 20;
/// Rewrite the WAV header this often so a crash leaves a readable file.
const FLUSH_EVERY_OUT_FRAMES: u64 = OUT_RATE as u64 * 2;
/// Silence is fed in blocks of this many input frames, never allocated in one piece.
const SILENCE_BLOCK: usize = 8192;

pub struct Chunk {
    /// Stream-clock capture time of the first frame, nanoseconds.
    pub capture_ns: u64,
    /// Mono samples at the device rate.
    pub frames: Vec<f32>,
}

pub enum Msg {
    Chunk(Chunk),
    /// The device rate changed (e.g. the output switched to AirPods): later chunks are at this rate.
    SetRate(u32),
    /// Pad to this session-relative time, flush the resampler, finalize the file.
    Finish { end_rel_ns: u64 },
}

#[derive(Debug, Clone, Copy, Default)]
pub struct WriterReport {
    pub out_frames: u64,
    /// Gaps (idle device, lost callbacks) that were padded with silence.
    pub gaps: u32,
    /// Half-second windows of the written track at speech level (`LOUD_WINDOW_RMS` or more).
    /// A one-sample click cannot raise it, unlike a peak.
    pub loud_windows: u32,
}

/// Output frames per level window (0.5 s at 16 kHz).
const LEVEL_WINDOW: u32 = 8_000;
/// RMS of a window counted as loud: -30 dBFS. Speech into a working mic sits near -17.
const LOUD_WINDOW_RMS: f32 = 0.031_6;

pub struct WriterHandle {
    tx: Sender<Msg>,
    join: JoinHandle<Result<WriterReport, AppError>>,
}

impl WriterHandle {
    pub fn sender(&self) -> Sender<Msg> {
        self.tx.clone()
    }

    pub fn finish(self, end_rel_ns: u64) -> Result<WriterReport, AppError> {
        // If the thread already died its error is in `join`.
        let _ = self.tx.send(Msg::Finish { end_rel_ns });
        self.join
            .join()
            .map_err(|_| AppError::Internal {
                message: "writer thread panicked".to_owned(),
            })?
    }
}

pub fn spawn(
    path: &Path,
    in_rate: u32,
    clock: Arc<SessionClock>,
) -> Result<WriterHandle, AppError> {
    let writer = TrackWriter::new(path, in_rate)?;
    let (tx, rx) = std::sync::mpsc::channel();
    let join = std::thread::Builder::new()
        .name("track-writer".to_owned())
        .spawn(move || run(writer, &rx, &clock))
        .map_err(AppError::io)?;
    Ok(WriterHandle { tx, join })
}

fn run(
    mut w: TrackWriter,
    rx: &Receiver<Msg>,
    clock: &SessionClock,
) -> Result<WriterReport, AppError> {
    while let Ok(msg) = rx.recv() {
        match msg {
            Msg::Chunk(c) => w.place(&c, clock)?,
            Msg::SetRate(rate) => w.set_rate(rate)?,
            Msg::Finish { end_rel_ns } => {
                w.pad_to(end_rel_ns)?;
                return w.finish();
            }
        }
    }
    // Channel closed without Finish (recorder dropped): still leave a valid file.
    w.finish()
}

fn new_resampler(in_rate: u32) -> Result<Fft<f32>, AppError> {
    Fft::<f32>::new(in_rate as usize, OUT_RATE as usize, CHUNK, 1, FixedSync::Input)
        .map_err(AppError::capture)
}

struct TrackWriter {
    wav: WavWriter<BufWriter<File>>,
    resampler: Fft<f32>,
    in_rate: u64,
    /// Input frames fed so far, including padding.
    consumed_in: u64,
    pending: Vec<f32>,
    out: Vec<f32>,
    /// Resampler start-up delay still to drop from the output.
    skip_out: usize,
    written_out: u64,
    since_flush: u64,
    /// While finishing: never write past this many output frames.
    limit_out: Option<u64>,
    gaps: u32,
    /// Sum of squares and sample count of the level window being filled.
    window_sq: f32,
    window_n: u32,
    loud_windows: u32,
}

impl TrackWriter {
    fn new(path: &Path, in_rate: u32) -> Result<Self, AppError> {
        let spec = WavSpec {
            channels: 1,
            sample_rate: OUT_RATE,
            bits_per_sample: 16,
            sample_format: SampleFormat::Int,
        };
        let wav = WavWriter::create(path, spec).map_err(AppError::io)?;
        let resampler = new_resampler(in_rate)?;
        let skip_out = resampler.output_delay();
        Ok(Self {
            wav,
            resampler,
            in_rate: u64::from(in_rate),
            consumed_in: 0,
            pending: Vec::with_capacity(CHUNK * 4),
            out: Vec::new(),
            skip_out,
            written_out: 0,
            since_flush: 0,
            limit_out: None,
            gaps: 0,
            window_sq: 0.0,
            window_n: 0,
            loud_windows: 0,
        })
    }

    /// Keep the timeline while the input rate changes: input frames already counted are rescaled
    /// to the new rate and the resampler is rebuilt (dropping < 1 chunk of buffered input).
    fn set_rate(&mut self, new_rate: u32) -> Result<(), AppError> {
        if u64::from(new_rate) == self.in_rate || new_rate == 0 {
            return Ok(());
        }
        self.consumed_in = self.consumed_in * u64::from(new_rate) / self.in_rate;
        self.in_rate = u64::from(new_rate);
        self.pending.clear();
        self.resampler = new_resampler(new_rate)?;
        self.skip_out = self.resampler.output_delay();
        Ok(())
    }

    fn frames_at(&self, rel_ns: u64) -> u64 {
        u64::try_from(u128::from(rel_ns) * u128::from(self.in_rate) / 1_000_000_000)
            .unwrap_or(u64::MAX)
    }

    fn place(&mut self, chunk: &Chunk, clock: &SessionClock) -> Result<(), AppError> {
        let expected = self.frames_at(clock.rel_ns(chunk.capture_ns));
        let tolerance = self.in_rate * GAP_TOLERANCE_MS / 1000;
        if expected > self.consumed_in + tolerance {
            self.gaps += 1;
            self.pad(expected - self.consumed_in)?;
        }
        self.feed(&chunk.frames)
    }

    fn pad_to(&mut self, end_rel_ns: u64) -> Result<(), AppError> {
        let expected = self.frames_at(end_rel_ns);
        if expected > self.consumed_in {
            self.pad(expected - self.consumed_in)?;
        }
        Ok(())
    }

    fn pad(&mut self, frames: u64) -> Result<(), AppError> {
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
        for i in skip..n_out {
            if self.limit_out.is_some_and(|l| self.written_out >= l) {
                break;
            }
            let s = self.out[i].clamp(-1.0, 1.0);
            self.wav
                .write_sample((s * f32::from(i16::MAX)) as i16)
                .map_err(AppError::io)?;
            self.written_out += 1;
            self.since_flush += 1;
            self.window_sq += s * s;
            self.window_n += 1;
            if self.window_n == LEVEL_WINDOW {
                if (self.window_sq / LEVEL_WINDOW as f32).sqrt() >= LOUD_WINDOW_RMS {
                    self.loud_windows += 1;
                }
                self.window_sq = 0.0;
                self.window_n = 0;
            }
        }
        if self.since_flush >= FLUSH_EVERY_OUT_FRAMES {
            self.wav.flush().map_err(AppError::io)?;
            self.since_flush = 0;
        }
        Ok(())
    }

    fn finish(mut self) -> Result<WriterReport, AppError> {
        // Output length that the input timeline calls for; the resampler lags by its delay.
        let target = self.consumed_in * u64::from(OUT_RATE) / self.in_rate;
        self.limit_out = Some(target);
        let mut guard = 0;
        while self.written_out < target && guard < 64 {
            let need = self.resampler.input_frames_next();
            if self.pending.len() < need {
                self.pending.resize(need, 0.0);
            }
            self.process_one()?;
            guard += 1;
        }
        self.wav.finalize().map_err(AppError::io)?;
        Ok(WriterReport {
            out_frames: self.written_out,
            gaps: self.gaps,
            loud_windows: self.loud_windows,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Feed `secs` of a 440 Hz tone starting at stream time `start_ns`, in 10 ms chunks.
    /// `jitter_ns` perturbs each chunk's capture time deterministically.
    fn feed_tone(
        w: &mut TrackWriter,
        clock: &SessionClock,
        rate: u32,
        base_ns: u64,
        start_ns: u64,
        secs: u32,
        jitter_ns: i64,
    ) {
        let per_chunk = (rate / 100) as usize;
        let chunks = secs * 100;
        for c in 0..chunks {
            let t0 = start_ns + u64::from(c) * 10_000_000;
            let jitter = if c % 2 == 0 { jitter_ns } else { -jitter_ns };
            let capture_ns = u64::try_from(i64::try_from(base_ns + t0).unwrap() + jitter).unwrap();
            let frames: Vec<f32> = (0..per_chunk)
                .map(|i| {
                    let n = u64::from(c) * per_chunk as u64 + i as u64;
                    let phase = (start_ns as f64 / 1e9) * f64::from(rate) + n as f64;
                    (0.5 * (2.0 * std::f64::consts::PI * 440.0 * phase / f64::from(rate)).sin())
                        as f32
                })
                .collect();
            w.place(&Chunk { capture_ns, frames }, clock).unwrap();
        }
    }

    fn read_wav(path: &Path) -> Vec<i16> {
        hound::WavReader::open(path)
            .unwrap()
            .samples::<i16>()
            .map(Result::unwrap)
            .collect()
    }

    fn rms(s: &[i16]) -> f64 {
        (s.iter().map(|&x| f64::from(x).powi(2)).sum::<f64>() / s.len() as f64).sqrt()
    }

    /// 1 s of tone, a 5 s hole (idle tap), 1 s of tone, finish at 7 s.
    fn run(rate: u32, jitter_ns: i64) -> Vec<i16> {
        let dir = std::env::temp_dir().join(format!("muninn-test-{rate}-{jitter_ns}"));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("t.wav");
        let clock = SessionClock::new();
        let base = 5_000_000_000_u64; // arbitrary stream-clock origin
        clock.anchor_exact(base, 0);
        let mut w = TrackWriter::new(&path, rate).unwrap();
        feed_tone(&mut w, &clock, rate, base, 0, 1, jitter_ns);
        feed_tone(&mut w, &clock, rate, base, 6_000_000_000, 1, jitter_ns);
        w.pad_to(7_000_000_000).unwrap();
        let report = w.finish().unwrap();
        let samples = read_wav(&path);
        assert_eq!(samples.len() as u64, report.out_frames);
        samples
    }

    #[test]
    fn only_speech_level_windows_count_as_loud() {
        let dir = std::env::temp_dir().join("muninn-test-loud-windows");
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("t.wav");
        let clock = SessionClock::new();
        let base = 5_000_000_000_u64;
        clock.anchor_exact(base, 0);
        let mut w = TrackWriter::new(&path, 48_000).unwrap();
        // 2 s of tone at amplitude 0.5 (-9 dBFS RMS), then 3 s of a lone click in silence.
        feed_tone(&mut w, &clock, 48_000, base, 0, 2, 0);
        let mut click = vec![0.0_f32; 480];
        click[10] = 0.9;
        w.place(&Chunk { capture_ns: base + 2_000_000_000, frames: click }, &clock).unwrap();
        w.pad_to(5_000_000_000).unwrap();
        let report = w.finish().unwrap();
        assert!((3..=4).contains(&report.loud_windows), "{}", report.loud_windows);
    }

    #[test]
    fn gap_is_padded_and_length_matches_timeline() {
        for rate in [48_000, 44_100] {
            let s = run(rate, 0);
            let expected = 7 * 16_000;
            assert!(
                s.len().abs_diff(expected) <= 2,
                "rate {rate}: {} frames, expected {expected}",
                s.len()
            );
            // 1.2 s..5.8 s is inside the hole: silent. 0.2..0.8 s and 6.2..6.8 s have the tone.
            assert!(rms(&s[19_200..92_800]) < 1.0, "rate {rate}: hole not silent");
            assert!(rms(&s[3_200..12_800]) > 5_000.0, "rate {rate}: first tone missing");
            assert!(rms(&s[99_200..108_800]) > 5_000.0, "rate {rate}: second tone missing");
        }
    }

    #[test]
    fn rate_change_keeps_timeline() {
        let dir = std::env::temp_dir().join("muninn-test-rate");
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("t.wav");
        let clock = SessionClock::new();
        let base = 2_000_000_000_u64;
        clock.anchor_exact(base, 0);
        let mut w = TrackWriter::new(&path, 48_000).unwrap();
        feed_tone(&mut w, &clock, 48_000, base, 0, 2, 0); // 0..2 s at 48 kHz
        w.set_rate(24_000).unwrap(); // output switches to a 24 kHz device
        feed_tone(&mut w, &clock, 24_000, base, 2_000_000_000, 2, 0); // 2..4 s at 24 kHz
        w.pad_to(4_000_000_000).unwrap();
        let report = w.finish().unwrap();
        assert_eq!(report.gaps, 0);
        assert!(report.out_frames.abs_diff(64_000) <= 4, "{}", report.out_frames);
        let s = read_wav(&path);
        assert!(rms(&s[40_000..56_000]) > 5_000.0, "tone after rate change missing");
    }

    #[test]
    fn timestamp_jitter_does_not_create_gaps() {
        let dir = std::env::temp_dir().join("muninn-test-jitter");
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("t.wav");
        let clock = SessionClock::new();
        clock.anchor_exact(1_000_000_000, 0);
        let mut w = TrackWriter::new(&path, 48_000).unwrap();
        // 3 s continuous, chunks wobbling by +-4 ms.
        feed_tone(&mut w, &clock, 48_000, 1_000_000_000, 0, 3, 4_000_000);
        w.pad_to(3_000_000_000).unwrap();
        let report = w.finish().unwrap();
        assert_eq!(report.gaps, 0, "jitter within tolerance must not pad");
        assert!(report.out_frames.abs_diff(48_000) <= 2, "{}", report.out_frames);
    }
}
