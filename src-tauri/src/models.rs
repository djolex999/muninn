//! First-run model download: the Whisper model and the VAD model, into `<app data>/models/`.
//!
//! Each file streams to `<name>.part` while a SHA-256 is computed on the fly; only a matching hash
//! is renamed to the final name. Any failure, cancel or mismatch deletes the `.part`.

use std::fs::{self, File};
use std::io::{BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use futures_util::StreamExt;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use specta::Type;
use tauri::{AppHandle, Manager};
use tauri_specta::Event;

use crate::error::AppError;

pub struct ModelSpec {
    pub name: &'static str,
    pub url: &'static str,
    pub size: u64,
    pub sha256: &'static str,
}

/// Quantized (q5): about 1.1 GB less peak memory than the full file, about 95% the same words on
/// one Serbian and one English call (measured 2026-12-22).
pub const TURBO: ModelSpec = ModelSpec {
    name: "ggml-large-v3-turbo-q5_0.bin",
    url: "https://huggingface.co/ggerganov/whisper.cpp/resolve/main/ggml-large-v3-turbo-q5_0.bin",
    size: 574_041_195,
    sha256: "394221709cd5ad1f40c46e6031ca61bce88931e6e088c188294c6d5a55ffa7e2",
};

pub const VAD: ModelSpec = ModelSpec {
    name: "ggml-silero-v5.1.2.bin",
    url: "https://huggingface.co/ggml-org/whisper-vad/resolve/main/ggml-silero-v5.1.2.bin",
    size: 885_098,
    sha256: "29940d98d42b91fbd05ce489f3ecf7c72f0a42f027e4875919a28fb4c04ea2cf",
};

/// Speaker diarization (M15): pyannote segmentation. Optional: transcription works without it.
pub const SEGMENTATION: ModelSpec = ModelSpec {
    name: "pyannote-segmentation-3-0.onnx",
    url: "https://huggingface.co/csukuangfj/sherpa-onnx-pyannote-segmentation-3-0/resolve/main/model.onnx",
    size: 5_992_913,
    sha256: "220ad67ca923bef2fa91f2390c786097bf305bceb5e261d4af67b38e938e1079",
};

/// Speaker diarization (M15): speaker embedding. The "recongition" typo is in the real URL.
pub const EMBEDDING: ModelSpec = ModelSpec {
    name: "wespeaker_en_voxceleb_resnet34_LM.onnx",
    url: "https://github.com/k2-fsa/sherpa-onnx/releases/download/speaker-recongition-models/wespeaker_en_voxceleb_resnet34_LM.onnx",
    size: 26_530_550,
    sha256: "e9848563da86f263117134dfd7ad63c92355b37de492b55e325400c9d9c39012",
};

/// Every model the download flow fetches. The optional speaker models go last, so a blocked URL
/// for them can never stop the Whisper download.
const ALL: [&ModelSpec; 4] = [&VAD, &TURBO, &SEGMENTATION, &EMBEDDING];

/// Progress is emitted at most this often (~10 Hz); the final event of a file always goes out.
const PROGRESS_INTERVAL: Duration = Duration::from_millis(100);

#[derive(Debug, Clone, Serialize, Deserialize, Type, Event)]
pub struct DownloadProgress {
    pub file: String,
    /// u32 holds 4.29 GB, enough for both models.
    pub downloaded_bytes: u32,
    pub total_bytes: u32,
    pub done: bool,
}

#[derive(Debug, Serialize, Type)]
pub struct ModelsStatus {
    pub turbo_present: bool,
    pub vad_present: bool,
    /// Both speaker (voice split) models are on disk.
    pub voices_present: bool,
    pub dir: String,
    pub downloading: bool,
}

/// Shared between commands: one download at a time, cancellable.
#[derive(Default)]
pub struct DownloadControl {
    running: AtomicBool,
    cancel: AtomicBool,
}

/// Clears `running` on every exit path, including panics.
struct RunningGuard<'a>(&'a DownloadControl);

impl<'a> RunningGuard<'a> {
    fn acquire(ctl: &'a DownloadControl) -> Result<Self, AppError> {
        if ctl.running.swap(true, Ordering::SeqCst) {
            return Err(AppError::DownloadInProgress);
        }
        ctl.cancel.store(false, Ordering::SeqCst);
        Ok(Self(ctl))
    }
}

impl Drop for RunningGuard<'_> {
    fn drop(&mut self) {
        self.0.running.store(false, Ordering::SeqCst);
    }
}

/// Lets an event through at most once per interval. Takes the time as an argument so tests do not sleep.
pub struct Throttle {
    interval: Duration,
    last: Option<Instant>,
}

impl Throttle {
    pub fn new(interval: Duration) -> Self {
        Self { interval, last: None }
    }

    pub fn ready(&mut self, now: Instant) -> bool {
        match self.last {
            Some(last) if now.duration_since(last) < self.interval => false,
            _ => {
                self.last = Some(now);
                true
            }
        }
    }
}

pub fn models_dir(app: &AppHandle) -> Result<PathBuf, AppError> {
    let base = app.path().app_data_dir().map_err(AppError::io)?;
    Ok(base.join("models"))
}

/// Present means: the final file exists and its size matches. No rehash (large files) on every start.
pub fn is_present(dir: &Path, spec: &ModelSpec) -> bool {
    fs::metadata(dir.join(spec.name)).is_ok_and(|m| m.is_file() && m.len() == spec.size)
}

/// Both speaker models (segmentation and embedding) are present, so voice split can run.
pub fn voices_present(dir: &Path) -> bool {
    is_present(dir, &SEGMENTATION) && is_present(dir, &EMBEDDING)
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// SHA-256 of a file, streamed in 1 MiB reads.
pub fn hash_file(path: &Path) -> Result<String, AppError> {
    let mut reader = BufReader::new(File::open(path).map_err(AppError::io)?);
    let mut hasher = Sha256::new();
    let mut buf = vec![0u8; 1 << 20];
    loop {
        let n = reader.read(&mut buf).map_err(AppError::io)?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    Ok(hex(&hasher.finalize()))
}

/// Compare the streamed hash; rename `.part` to the final name on a match, delete it otherwise.
pub fn finish_part(part: &Path, dest: &Path, actual: &str, expected: &str) -> Result<(), AppError> {
    if !actual.eq_ignore_ascii_case(expected) {
        let _ = fs::remove_file(part);
        return Err(AppError::Download {
            message: format!(
                "checksum mismatch for {} (expected {expected}, got {actual})",
                dest.file_name().map(|n| n.to_string_lossy()).unwrap_or_default()
            ),
        });
    }
    fs::rename(part, dest).map_err(|e| {
        let _ = fs::remove_file(part);
        AppError::io(e)
    })
}

fn clamp_u32(n: u64) -> u32 {
    u32::try_from(n).unwrap_or(u32::MAX)
}

/// Download one model into `dir`. Skips it when already present. `emit` receives throttled progress.
pub async fn download_one(
    client: &reqwest::Client,
    dir: &Path,
    spec: &ModelSpec,
    cancel: &AtomicBool,
    mut emit: impl FnMut(DownloadProgress),
) -> Result<(), AppError> {
    let dest = dir.join(spec.name);
    let progress = |downloaded: u64, done: bool| DownloadProgress {
        file: spec.name.to_owned(),
        downloaded_bytes: clamp_u32(downloaded),
        total_bytes: clamp_u32(spec.size),
        done,
    };
    if is_present(dir, spec) {
        emit(progress(spec.size, true));
        return Ok(());
    }
    fs::create_dir_all(dir).map_err(AppError::io)?;
    let part = dir.join(format!("{}.part", spec.name));

    let result = stream_to_part(client, spec, &part, cancel, |n| emit(progress(n, false))).await;
    let actual = match result {
        Ok(actual) => actual,
        Err(e) => {
            let _ = fs::remove_file(&part);
            return Err(e);
        }
    };
    finish_part(&part, &dest, &actual, spec.sha256)?;
    emit(progress(spec.size, true));
    Ok(())
}

/// Stream the body into `part`, returning the SHA-256 hex of what was written.
async fn stream_to_part(
    client: &reqwest::Client,
    spec: &ModelSpec,
    part: &Path,
    cancel: &AtomicBool,
    mut on_progress: impl FnMut(u64),
) -> Result<String, AppError> {
    let response = client
        .get(spec.url)
        .send()
        .await
        .and_then(|r| r.error_for_status())
        .map_err(|e| AppError::Download {
            message: format!("{}: {e}", spec.name),
        })?;
    let mut file = File::create(part).map_err(AppError::io)?;
    let mut hasher = Sha256::new();
    let mut throttle = Throttle::new(PROGRESS_INTERVAL);
    let mut downloaded: u64 = 0;
    let mut stream = response.bytes_stream();
    while let Some(chunk) = stream.next().await {
        if cancel.load(Ordering::SeqCst) {
            return Err(AppError::DownloadCancelled);
        }
        let chunk = chunk.map_err(|e| AppError::Download {
            message: format!("{}: {e}", spec.name),
        })?;
        file.write_all(&chunk).map_err(AppError::io)?;
        hasher.update(&chunk);
        downloaded += chunk.len() as u64;
        if throttle.ready(Instant::now()) {
            on_progress(downloaded);
        }
    }
    file.flush().map_err(AppError::io)?;
    Ok(hex(&hasher.finalize()))
}

fn build_client() -> Result<reqwest::Client, AppError> {
    reqwest::Client::builder()
        .connect_timeout(Duration::from_secs(20))
        // No total timeout (574 MB on a slow line), but a stalled connection fails.
        .read_timeout(Duration::from_secs(60))
        .build()
        .map_err(|e| AppError::Download {
            message: e.to_string(),
        })
}

pub fn status(app: &AppHandle, ctl: &DownloadControl) -> Result<ModelsStatus, AppError> {
    let dir = models_dir(app)?;
    Ok(ModelsStatus {
        turbo_present: is_present(&dir, &TURBO),
        vad_present: is_present(&dir, &VAD),
        voices_present: voices_present(&dir),
        dir: dir.to_string_lossy().into_owned(),
        downloading: ctl.running.load(Ordering::SeqCst),
    })
}

/// Every model file, sequentially. Refuses a concurrent second call.
pub async fn download_all(app: &AppHandle, ctl: &DownloadControl) -> Result<(), AppError> {
    let _guard = RunningGuard::acquire(ctl)?;
    let dir = models_dir(app)?;
    let client = build_client()?;
    for spec in ALL {
        download_one(&client, &dir, spec, &ctl.cancel, |p| {
            // A UI that missed one progress event loses nothing: ignore emit failures.
            let _ = p.emit(app);
        })
        .await?;
    }
    Ok(())
}

pub fn cancel(ctl: &DownloadControl) {
    ctl.cancel.store(true, Ordering::SeqCst);
}

/// Rehash the files that are present (slow for the turbo model). Errors on the first mismatch.
pub fn verify(app: &AppHandle) -> Result<(), AppError> {
    let dir = models_dir(app)?;
    for spec in ALL {
        if !is_present(&dir, spec) {
            continue;
        }
        let actual = hash_file(&dir.join(spec.name))?;
        if !actual.eq_ignore_ascii_case(spec.sha256) {
            return Err(AppError::Download {
                message: format!("{} is corrupt (checksum mismatch): download it again", spec.name),
            });
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// sha256("abc"), a standard test vector.
    const ABC_SHA: &str = "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad";

    fn temp_dir(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("muninn-models-{tag}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).expect("temp dir");
        dir
    }

    #[test]
    fn hash_file_matches_known_vector() {
        let dir = temp_dir("hash");
        let f = dir.join("abc.bin");
        fs::write(&f, b"abc").expect("write");
        assert_eq!(hash_file(&f).expect("hash"), ABC_SHA);
        fs::remove_dir_all(dir).ok();
    }

    #[test]
    fn hash_file_streams_across_buffer_boundary() {
        // 2.5 MiB of zeros crosses the 1 MiB read size; compare against hashing it in one go.
        let dir = temp_dir("big");
        let f = dir.join("zeros.bin");
        let data = vec![0u8; 2 * (1 << 20) + (1 << 19)];
        fs::write(&f, &data).expect("write");
        assert_eq!(hash_file(&f).expect("hash"), hex(&Sha256::digest(&data)));
        fs::remove_dir_all(dir).ok();
    }

    #[test]
    fn mismatch_deletes_part_and_leaves_no_final_file() {
        let dir = temp_dir("mismatch");
        let part = dir.join("m.bin.part");
        let dest = dir.join("m.bin");
        fs::write(&part, b"abc").expect("write");
        let actual = hash_file(&part).expect("hash");
        let err = finish_part(&part, &dest, &actual, &"0".repeat(64)).expect_err("must fail");
        assert!(matches!(err, AppError::Download { .. }));
        assert!(!part.exists(), ".part must be deleted");
        assert!(!dest.exists(), "final file must not exist");
        fs::remove_dir_all(dir).ok();
    }

    #[test]
    fn match_renames_part_to_final() {
        let dir = temp_dir("match");
        let part = dir.join("m.bin.part");
        let dest = dir.join("m.bin");
        fs::write(&part, b"abc").expect("write");
        finish_part(&part, &dest, ABC_SHA, &ABC_SHA.to_uppercase()).expect("ok");
        assert!(!part.exists());
        assert_eq!(fs::read(&dest).expect("read"), b"abc");
        fs::remove_dir_all(dir).ok();
    }

    #[test]
    fn present_requires_matching_size() {
        let dir = temp_dir("present");
        assert!(!is_present(&dir, &VAD));
        fs::write(dir.join(VAD.name), b"short").expect("write");
        assert!(!is_present(&dir, &VAD), "wrong size is not present");
        let f = File::create(dir.join(VAD.name)).expect("create");
        f.set_len(VAD.size).expect("set_len");
        assert!(is_present(&dir, &VAD));
        fs::remove_dir_all(dir).ok();
    }

    #[test]
    fn voices_present_needs_both_files() {
        let dir = temp_dir("voices");
        assert!(!voices_present(&dir), "empty dir has no voices");
        let seg = File::create(dir.join(SEGMENTATION.name)).expect("create");
        seg.set_len(SEGMENTATION.size).expect("set_len");
        drop(seg);
        assert!(!voices_present(&dir), "segmentation alone is not enough");
        let emb = File::create(dir.join(EMBEDDING.name)).expect("create");
        emb.set_len(EMBEDDING.size).expect("set_len");
        drop(emb);
        assert!(voices_present(&dir), "both files present");
        fs::remove_file(dir.join(EMBEDDING.name)).expect("remove");
        assert!(!voices_present(&dir), "one missing is not enough");
        fs::remove_dir_all(dir).ok();
    }

    #[test]
    fn throttle_limits_to_interval() {
        let mut t = Throttle::new(Duration::from_millis(100));
        let t0 = Instant::now();
        assert!(t.ready(t0), "first event passes");
        assert!(!t.ready(t0 + Duration::from_millis(10)));
        assert!(!t.ready(t0 + Duration::from_millis(99)));
        assert!(t.ready(t0 + Duration::from_millis(100)));
        assert!(!t.ready(t0 + Duration::from_millis(150)));
        assert!(t.ready(t0 + Duration::from_millis(200)));
    }

    #[test]
    fn second_concurrent_download_is_refused() {
        let ctl = DownloadControl::default();
        let first = RunningGuard::acquire(&ctl).expect("first");
        assert!(matches!(
            RunningGuard::acquire(&ctl),
            Err(AppError::DownloadInProgress)
        ));
        drop(first);
        assert!(RunningGuard::acquire(&ctl).is_ok(), "free again after the first ends");
    }

    /// Really downloads the 885 KB VAD model. Run with:
    /// `cargo test --manifest-path src-tauri/Cargo.toml -- --ignored vad`
    #[test]
    #[ignore = "network: downloads 885 KB from Hugging Face"]
    fn vad_download_verifies_sha256() {
        let dir = temp_dir("vad-net");
        let cancel = AtomicBool::new(false);
        let mut events = Vec::new();
        let client = build_client().expect("client");
        tauri::async_runtime::block_on(download_one(&client, &dir, &VAD, &cancel, |p| {
            events.push(p)
        }))
        .expect("download");
        let dest = dir.join(VAD.name);
        assert_eq!(fs::metadata(&dest).expect("final file").len(), VAD.size);
        assert_eq!(hash_file(&dest).expect("hash"), VAD.sha256);
        assert!(!dir.join(format!("{}.part", VAD.name)).exists());
        assert!(events.last().is_some_and(|p| p.done), "last event is done");
        fs::remove_dir_all(dir).ok();
    }

    #[test]
    #[ignore = "network: serves a wrong hash on purpose via a hash mismatch against TURBO's checksum"]
    fn vad_with_wrong_checksum_is_rejected_and_cleaned_up() {
        let dir = temp_dir("vad-bad");
        let cancel = AtomicBool::new(false);
        let client = build_client().expect("client");
        let wrong = ModelSpec {
            name: VAD.name,
            url: VAD.url,
            size: VAD.size,
            sha256: TURBO.sha256,
        };
        let err = tauri::async_runtime::block_on(download_one(&client, &dir, &wrong, &cancel, |_| {}))
            .expect_err("must fail");
        assert!(matches!(err, AppError::Download { .. }));
        assert!(!dir.join(VAD.name).exists());
        assert!(!dir.join(format!("{}.part", VAD.name)).exists());
        fs::remove_dir_all(dir).ok();
    }
}
