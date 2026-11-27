//! Manual check (plan Task 7): the app's own cloud module against real Speechmatics. Two writer
//! threads grow temp WAVs from a recording at real speed, exactly as the recorder would, and the
//! delay from "audio written" to "final text received" is measured. Run by hand:
//!
//! `MUNINN_LIVE_ME=… MUNINN_LIVE_THEM=… cargo test --release --lib cloud_replay -- --ignored --nocapture`
//!
//! The key is read from the Keychain item made with `security add-generic-password -a muninn -s
//! muninn-speechmatics` (the app's own item is only written from Settings). It is never printed.
//!
//! Measured 2026-11-26 on the first 5 min of the 2026-11-23 19:57 call: 50 lines from 593 finals,
//! final delay p50 1.32 s, p95 3.26 s, 637 partial events, 600 s streamed (both tracks), no
//! failure. The standalone script measured p50 1.09 s on the same audio.

use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use super::cloud::{spawn_cloud, CloudHooks};
use super::speechmatics::URL;
use super::worker::Emitted;
use crate::transcribe::Language;

const RATE: usize = 16_000;

fn read_pcm(path: &Path, seconds: usize) -> Vec<u8> {
    let mut r = hound::WavReader::open(path).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
    r.samples::<i16>().take(seconds * RATE).flat_map(|s| s.unwrap().to_le_bytes()).collect()
}

/// Starts a thread that grows `dst` with `pcm` at real speed, 100 ms at a time from `t0`.
fn grow(dst: PathBuf, pcm: Vec<u8>, t0: Instant) -> std::thread::JoinHandle<()> {
    let spec = hound::WavSpec { channels: 1, sample_rate: 16_000, bits_per_sample: 16, sample_format: hound::SampleFormat::Int };
    hound::WavWriter::create(&dst, spec).unwrap().finalize().unwrap();
    std::thread::spawn(move || {
        let step = RATE * 2 / 10;
        for (i, chunk) in pcm.chunks(step).enumerate() {
            let due = t0 + Duration::from_millis(100 * (i as u64 + 1));
            if let Some(wait) = due.checked_duration_since(Instant::now()) {
                std::thread::sleep(wait);
            }
            std::fs::OpenOptions::new().append(true).open(&dst).unwrap().write_all(chunk).unwrap();
        }
    })
}

fn keychain_key() -> Option<String> {
    let out = std::process::Command::new("/usr/bin/security")
        .args(["find-generic-password", "-a", "muninn", "-s", "muninn-speechmatics", "-w"])
        .output()
        .ok()?;
    let key = String::from_utf8(out.stdout).ok()?.trim().to_owned();
    (!key.is_empty()).then_some(key)
}

fn pct(v: &mut [f64], p: usize) -> f64 {
    if v.is_empty() {
        return f64::NAN;
    }
    v.sort_by(f64::total_cmp);
    v[(v.len() - 1) * p / 100]
}

#[test]
#[ignore = "network + Speechmatics key + real recordings; run by hand"]
fn cloud_replay() {
    let minutes: usize = std::env::var("MUNINN_LIVE_MINUTES").ok().and_then(|m| m.parse().ok()).unwrap_or(5);
    let me = read_pcm(Path::new(&std::env::var("MUNINN_LIVE_ME").expect("MUNINN_LIVE_ME")), minutes * 60);
    let them = read_pcm(Path::new(&std::env::var("MUNINN_LIVE_THEM").expect("MUNINN_LIVE_THEM")), minutes * 60);
    let dir = std::env::temp_dir().join(format!("muninn-cloud-replay-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let t0 = Instant::now() + Duration::from_millis(300);
    let finals: Arc<Mutex<Vec<f64>>> = Arc::default();
    let partials: Arc<Mutex<Vec<f64>>> = Arc::default();
    let fail: Arc<Mutex<Option<String>>> = Arc::default();
    let (f, p, fl) = (Arc::clone(&finals), Arc::clone(&partials), Arc::clone(&fail));
    let handle = spawn_cloud(CloudHooks {
        me: dir.join("r_me.wav"),
        them: dir.join("r_them.wav"),
        url: URL.to_owned(),
        key: Box::new(|| Ok(keychain_key())),
        lang: Language::Sr,
        emit: Arc::new(move |ev| {
            let now = t0.elapsed().as_secs_f64();
            match ev {
                Emitted::Line(l) => f.lock().unwrap().push(now - f64::from(l.end_ms) / 1000.0),
                Emitted::Extended(x) => f.lock().unwrap().push(now - f64::from(x.end_ms) / 1000.0),
                Emitted::Partial(_) => p.lock().unwrap().push(now),
                _ => {}
            }
        }),
        on_fail: Box::new(move |reason| *fl.lock().unwrap() = Some(reason)),
        buffer: None,
    });
    let a = grow(dir.join("r_me.wav"), me, t0);
    let b = grow(dir.join("r_them.wav"), them, t0);
    a.join().unwrap();
    b.join().unwrap();
    std::thread::sleep(Duration::from_secs(2));
    let lines = handle.buffer().all().len();
    let secs = handle.streamed_seconds();
    handle.stop();
    let mut fv = finals.lock().unwrap().clone();
    println!(
        "lines {lines} | finals {} | final delay p50 {:.2}s p95 {:.2}s | partial events {} | streamed {:.0}s | failure {:?}",
        fv.len(),
        pct(&mut fv, 50),
        pct(&mut fv, 95),
        partials.lock().unwrap().len(),
        secs,
        fail.lock().unwrap()
    );
    assert!(fail.lock().unwrap().is_none(), "the cloud run failed");
    assert!(lines > 0, "no lines came back");
}
