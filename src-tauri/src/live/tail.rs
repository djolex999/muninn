//! Reads what the recorder appended to a growing WAV since the last read.
//!
//! The writer rewrites the WAV header every 2 s (`capture/writer.rs`), so the header's data size
//! lags behind the file. This reader ignores it: it finds where the samples start once, then
//! reads whole 16-bit samples up to the file's current length.

use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::PathBuf;

use crate::error::AppError;

/// The header is searched for the `data` chunk within this many bytes.
const HEADER_SCAN: usize = 512;

pub struct WavTail {
    path: PathBuf,
    /// Byte offset of the first sample, found on the first successful read.
    data_start: Option<u64>,
    read_samples: u64,
}

impl WavTail {
    pub fn new(path: PathBuf) -> Self {
        Self { path, data_start: None, read_samples: 0 }
    }

    /// Samples handed out so far (also: the session position of the next sample, at 16 kHz).
    pub fn read_samples(&self) -> u64 {
        self.read_samples
    }

    fn io(&self, e: impl std::fmt::Display) -> AppError {
        AppError::io(format!("{}: {e}", self.path.display()))
    }

    /// Opens the file and finds the sample start. `None` while the file or its header is missing.
    fn open(&mut self) -> Result<Option<(File, u64, u64)>, AppError> {
        let mut file = match File::open(&self.path) {
            Ok(f) => f,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(self.io(e)),
        };
        let len = file.metadata().map_err(|e| self.io(e))?.len();
        let start = match self.data_start {
            Some(s) => s,
            None => {
                let mut head = vec![0u8; HEADER_SCAN.min(usize::try_from(len).unwrap_or(HEADER_SCAN))];
                file.read_exact(&mut head).map_err(|e| self.io(e))?;
                let Some(pos) = head.windows(4).position(|w| w == b"data") else {
                    return Ok(None);
                };
                let start = pos as u64 + 8;
                self.data_start = Some(start);
                start
            }
        };
        Ok(Some((file, start, len)))
    }

    /// Whole samples appended since the last call, as f32 in -1..1. Empty when nothing is new.
    pub fn read_new(&mut self) -> Result<Vec<f32>, AppError> {
        let Some((mut file, start, len)) = self.open()? else {
            return Ok(Vec::new());
        };
        let from = start + self.read_samples * 2;
        let available = len.saturating_sub(from) / 2;
        if available == 0 {
            return Ok(Vec::new());
        }
        file.seek(SeekFrom::Start(from)).map_err(|e| self.io(e))?;
        let mut bytes = vec![0u8; usize::try_from(available * 2).map_err(|e| self.io(e))?];
        file.read_exact(&mut bytes).map_err(|e| self.io(e))?;
        self.read_samples += available;
        Ok(bytes
            .as_chunks::<2>()
            .0
            .iter()
            .map(|b| f32::from(i16::from_le_bytes(*b)) / 32768.0)
            .collect())
    }

    /// Forgets everything written so far: the next read starts at the file's current end.
    pub fn skip_to_end(&mut self) -> Result<(), AppError> {
        if let Some((_, start, len)) = self.open()? {
            self.read_samples = len.saturating_sub(start) / 2;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;
    use std::path::PathBuf;

    fn tmp(tag: &str) -> PathBuf {
        let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().subsec_nanos();
        let d = std::env::temp_dir().join(format!("muninn-tail-{tag}-{}-{nanos}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    fn write_wav(path: &std::path::Path, samples: &[i16]) {
        let spec = hound::WavSpec { channels: 1, sample_rate: 16_000, bits_per_sample: 16, sample_format: hound::SampleFormat::Int };
        let mut w = hound::WavWriter::create(path, spec).unwrap();
        for s in samples {
            w.write_sample(*s).unwrap();
        }
        w.finalize().unwrap();
    }

    fn append(path: &std::path::Path, bytes: &[u8]) {
        std::fs::OpenOptions::new().append(true).open(path).unwrap().write_all(bytes).unwrap();
    }

    #[test]
    fn reads_only_whole_samples_and_never_repeats() {
        let path = tmp("a").join("a_me.wav");
        write_wav(&path, &vec![1000i16; 1000]);
        append(&path, &[0x10, 0x00, 0x20]); // one whole sample and half of the next
        let mut tail = WavTail::new(path.clone());
        assert_eq!(tail.read_new().unwrap().len(), 1001);
        append(&path, &[0x00]);
        assert_eq!(tail.read_new().unwrap().len(), 1);
        assert!(tail.read_new().unwrap().is_empty());
        assert_eq!(tail.read_samples(), 1002);
    }

    #[test]
    fn missing_file_is_empty() {
        let mut tail = WavTail::new(tmp("none").join("none.wav"));
        assert!(tail.read_new().unwrap().is_empty());
    }

    #[test]
    fn values_match_hound() {
        let path = tmp("tone").join("tone.wav");
        let samples: Vec<i16> = (0..4000).map(|i| ((i as f32 * 0.05).sin() * 12_000.0) as i16).collect();
        write_wav(&path, &samples);
        let got = WavTail::new(path).read_new().unwrap();
        let want: Vec<f32> = samples.iter().map(|s| f32::from(*s) / 32768.0).collect();
        assert_eq!(got, want);
    }

    #[test]
    fn skip_to_end_drops_what_is_there() {
        let path = tmp("b").join("b.wav");
        write_wav(&path, &[5i16; 300]);
        let mut tail = WavTail::new(path.clone());
        tail.skip_to_end().unwrap();
        assert!(tail.read_new().unwrap().is_empty());
        append(&path, &[1, 0, 2, 0]);
        assert_eq!(tail.read_new().unwrap().len(), 2);
    }
}
