//! P0 measurement: feeds a finished recording through the live path as if it were live.
//! Run by hand (see `live_replay`); never part of the normal test run.

use std::path::{Path, PathBuf};
use std::time::Instant;

use super::decoder::{CallLanguage, LiveDecoder};
use super::filters::{levels_db, next_window, RollingFilter, SessionGate, LEVEL_STEP};
use crate::transcribe::{fmt_ts, is_silent, normalize, Language, Segment, Speaker};

const RATE: usize = 16_000;

fn env(name: &str) -> String {
    std::env::var(name).unwrap_or_else(|_| panic!("set {name}"))
}

fn read_all(path: &Path, max_s: usize) -> Vec<f32> {
    let mut r = hound::WavReader::open(path).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
    r.samples::<i16>().take(max_s * RATE).map(|s| f32::from(s.unwrap()) / 32768.0).collect()
}

fn rss_mb() -> f64 {
    let out = std::process::Command::new("/bin/ps")
        .args(["-o", "rss=", "-p", &std::process::id().to_string()])
        .output()
        .expect("ps");
    String::from_utf8_lossy(&out.stdout).trim().parse::<f64>().unwrap_or(0.0) / 1024.0
}

/// Window boundaries in samples for one mode: a fixed length in seconds, or `pause`.
fn windows(audio: &[f32], mode: &str) -> Vec<(usize, usize)> {
    let mut out = Vec::new();
    if mode == "pause" {
        let levels = levels_db(audio);
        let lim = |name: &str, default: usize| std::env::var(name).ok().and_then(|v| v.parse().ok()).unwrap_or(default);
        let (min, max) = (lim("MUNINN_LIVE_PAUSE_MIN", 100), lim("MUNINN_LIVE_PAUSE_MAX", 300));
        let mut start = 0;
        while let Some(end) = next_window(&levels, start, min, max) {
            out.push((start * LEVEL_STEP, end * LEVEL_STEP));
            start = end;
        }
        if start * LEVEL_STEP < audio.len() {
            out.push((start * LEVEL_STEP, audio.len()));
        }
    } else {
        let n: usize = mode.parse::<usize>().expect("window seconds") * RATE;
        let mut s = 0;
        while s < audio.len() {
            out.push((s, (s + n).min(audio.len())));
            s += n;
        }
    }
    out
}

struct Run {
    secs: Vec<f64>,
    lines: Vec<Segment>,
}

/// Both tracks' windows in the order a live call has them ready: the language settles on both.
fn run_call(dec: &mut LiveDecoder, me: &[f32], them: &[f32], mode: &str) -> Run {
    let mut gate = SessionGate::new();
    let mut filters = [RollingFilter::new(), RollingFilter::new()];
    let mut run = Run { secs: Vec::new(), lines: Vec::new() };
    let mut order: Vec<(usize, usize, Speaker)> = windows(me, mode).into_iter().map(|(a, b)| (a, b, Speaker::Me)).collect();
    order.extend(windows(them, mode).into_iter().map(|(a, b)| (a, b, Speaker::Others)));
    order.sort_by_key(|w| w.1);
    for (a, b, speaker) in order {
        let (audio, filter) = if speaker == Speaker::Me { (me, 0) } else { (them, 1) };
        let mut w = audio[a..b].to_vec();
        if is_silent(&w) || (speaker == Speaker::Me && !gate.apply(&mut w)) {
            continue;
        }
        let t = Instant::now();
        let segs = dec.decode(speaker, &w, a as f64 / RATE as f64).expect("decode");
        run.secs.push(t.elapsed().as_secs_f64());
        run.lines.extend(filters[filter].push(segs));
    }
    run
}

/// Lines whose normalized text appears 4 or more times: a loop that got through.
fn loop_lines(lines: &[Segment]) -> usize {
    let mut counts = std::collections::HashMap::<String, usize>::new();
    for l in lines {
        *counts.entry(normalize(&l.text)).or_default() += 1;
    }
    counts.values().filter(|&&c| c >= 4).sum()
}

fn p95(v: &mut [f64]) -> f64 {
    if v.is_empty() {
        return 0.0;
    }
    v.sort_by(f64::total_cmp);
    v[(v.len() - 1) * 95 / 100]
}

/// `MUNINN_LIVE_ME`, `MUNINN_LIVE_THEM`: the two WAVs. `MUNINN_LIVE_MODELS`: comma list of model
/// paths. `MUNINN_LIVE_VAD`: the Silero model. `MUNINN_LIVE_WINDOWS`: e.g. `10,15,30,pause`.
/// `MUNINN_LIVE_MINUTES`: excerpt length (default 20). `MUNINN_LIVE_PAUSE_MIN` / `_MAX`: the pause
/// window's limits in 0.1 s levels (default 100 / 300). `MUNINN_LANG`: `en`, `auto` or `sr` (the
/// default; the 2026-11-26 09:27 interview was English, the app on Auto). Prints one row per model and window; the
/// text goes to `$TMPDIR/live_replay_<model>_<window>.txt`.
#[test]
#[ignore = "needs real recordings and models; run by hand for P0"]
fn live_replay() {
    let minutes: usize = std::env::var("MUNINN_LIVE_MINUTES").ok().and_then(|m| m.parse().ok()).unwrap_or(20);
    let me = read_all(Path::new(&env("MUNINN_LIVE_ME")), minutes * 60);
    let them = read_all(Path::new(&env("MUNINN_LIVE_THEM")), minutes * 60);
    let audio_s = me.len().max(them.len()) as f64 / RATE as f64;
    let vad = PathBuf::from(env("MUNINN_LIVE_VAD"));
    let vocabulary: Vec<String> = Vec::new();
    let lang = match std::env::var("MUNINN_LANG").as_deref() {
        Ok("en") => Language::En,
        Ok("auto") => Language::Auto,
        _ => Language::Sr,
    };
    println!("audio {audio_s:.0} s | model | window | load s | windows | mean s | p95 s | decode/audio | rss MB | lines | loop lines");
    for model in env("MUNINN_LIVE_MODELS").split(',') {
        let name = Path::new(model).file_stem().unwrap().to_string_lossy().into_owned();
        for mode in env("MUNINN_LIVE_WINDOWS").split(',') {
            let t = Instant::now();
            let mut dec = LiveDecoder::load(Path::new(model), &vad, CallLanguage::shared(lang), &vocabulary, std::sync::Arc::default()).expect("load");
            let load_s = t.elapsed().as_secs_f64();
            let mut run = run_call(&mut dec, &me, &them, mode);
            let rss = rss_mb();
            drop(dec);
            let total: f64 = run.secs.iter().sum();
            let n = run.secs.len();
            let mean = if n == 0 { 0.0 } else { total / n as f64 };
            let mut lines = run.lines;
            lines.sort_by(|x, y| x.start_s.total_cmp(&y.start_s));
            let loops = loop_lines(&lines);
            println!(
                "{name} | {mode} | {load_s:.1} | {n} | {mean:.2} | {:.2} | {:.3} | {rss:.0} | {} | {loops}",
                p95(&mut run.secs),
                total / audio_s,
                lines.len()
            );
            let text: String = lines
                .iter()
                .map(|l| format!("[{}] {}: {}\n", fmt_ts(l.start_s), l.label_in(crate::labels::Labels::Sr), l.text))
                .collect();
            let tag = std::env::var("MUNINN_LIVE_TAG").unwrap_or_default();
            let out = std::env::temp_dir().join(format!("live_replay_{name}_{mode}{tag}.txt"));
            std::fs::write(&out, text).expect("write text");
        }
    }
}
