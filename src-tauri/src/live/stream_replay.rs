//! SPIKE (2026-11-25, throwaway): can local Whisper stream in near real time? Feeds a finished
//! recording in steps of `MUNINN_STREAM_STEP_MS`, re-decodes the not-yet-confirmed tail each
//! step, and confirms words once two decodes in a row agree on them ("local agreement", as in
//! whisper_streaming). Measures decode time per step, GPU load and how long after a word was
//! said it is confirmed. Run by hand; never part of the normal test run; no app code uses it.

use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicI32, Ordering};
use std::sync::Arc;
use std::time::Instant;

use whisper_rs::{FullParams, SamplingStrategy, WhisperState, WhisperVadParams};

use super::filters::SessionGate;
use crate::transcribe::{build_prompt, is_silent, load_context, new_state, normalize, Language, Speaker};

const RATE: usize = 16_000;

fn env(name: &str) -> String {
    std::env::var(name).unwrap_or_else(|_| panic!("set {name}"))
}

fn env_or(name: &str, default: &str) -> String {
    std::env::var(name).unwrap_or_else(|_| default.to_owned())
}

fn read_all(path: &Path, max_s: usize) -> Vec<f32> {
    let mut r = hound::WavReader::open(path).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
    r.samples::<i16>().take(max_s * RATE).map(|s| f32::from(s.unwrap()) / 32768.0).collect()
}

/// One hypothesis word with its estimated end time in session seconds.
#[derive(Clone)]
struct Word {
    norm: String,
    text: String,
    end_s: f64,
}

struct Cfg {
    prompt: String,
    vad: String,
    audio_ctx: i32,
    use_vad: bool,
}

/// Decodes `audio` (starting at `offset_s`) into words with end times spread over each segment.
fn decode_words(state: &mut WhisperState, cfg: &Cfg, audio: &[f32], offset_s: f64) -> Vec<Word> {
    let mut params = FullParams::new(SamplingStrategy::Greedy { best_of: 1 });
    params.set_no_context(true);
    params.set_language(Language::Sr.code());
    if !cfg.prompt.is_empty() {
        params.set_initial_prompt(&cfg.prompt);
    }
    if cfg.use_vad {
        params.set_vad_model_path(Some(&cfg.vad));
        params.enable_vad(true);
        params.set_vad_params(WhisperVadParams::default());
    }
    if cfg.audio_ctx > 0 {
        params.set_audio_ctx(cfg.audio_ctx);
    }
    params.set_print_progress(false);
    params.set_print_realtime(false);
    params.set_print_special(false);
    params.set_print_timestamps(false);
    let pct = Arc::new(AtomicI32::new(0));
    params.set_progress_callback_safe(move |p: i32| pct.store(p, Ordering::Relaxed));
    let abort = Arc::new(AtomicBool::new(false));
    let abort_cb: Box<dyn FnMut() -> bool> = Box::new(move || abort.load(Ordering::Relaxed));
    params.set_abort_callback_safe::<_, Box<dyn FnMut() -> bool>>(abort_cb);
    if state.full(params, audio).is_err() {
        return Vec::new();
    }
    let mut words = Vec::new();
    for i in 0..state.full_n_segments() {
        let Some(seg) = state.get_segment(i) else { continue };
        if seg.no_speech_probability() > 0.6 {
            continue;
        }
        let Ok(text) = seg.to_str_lossy() else { continue };
        let (t0, t1) = (seg.start_timestamp() as f64 / 100.0 + offset_s, seg.end_timestamp() as f64 / 100.0 + offset_s);
        let parts: Vec<&str> = text.split_whitespace().collect();
        let n = parts.len().max(1) as f64;
        for (k, w) in parts.iter().enumerate() {
            let norm = normalize(w);
            if norm.is_empty() {
                continue;
            }
            words.push(Word { norm, text: (*w).to_owned(), end_s: t0 + (t1 - t0) * (k as f64 + 1.0) / n });
        }
    }
    words
}

struct Track {
    secs: Vec<f64>,
    latencies: Vec<f64>,
    /// How old the newest word shown is when a decode finishes (grey partial text).
    partial: Vec<f64>,
    lines: Vec<String>,
}

/// Streams one track: step, re-decode the unconfirmed buffer, confirm the agreed prefix.
fn stream_track(state: &mut WhisperState, cfg: &Cfg, audio: &[f32], speaker: Speaker, step: usize, max_buf: usize) -> Track {
    let mut out = Track { secs: Vec::new(), latencies: Vec::new(), partial: Vec::new(), lines: Vec::new() };
    let mut gate = (speaker == Speaker::Me).then(SessionGate::new);
    let mut buf: Vec<f32> = Vec::new();
    let mut buf_start = 0usize; // session sample of buf[0]
    let mut prev: Vec<Word> = Vec::new();
    let mut pos = 0usize;
    while pos < audio.len() {
        let end = (pos + step).min(audio.len());
        let mut chunk = audio[pos..end].to_vec();
        if let Some(g) = gate.as_mut() {
            if !g.apply(&mut chunk) {
                chunk.fill(0.0);
            }
        }
        buf.extend(chunk);
        pos = end;
        let now_s = pos as f64 / RATE as f64;
        if is_silent(&buf) {
            // Nothing said: drop the silence so the buffer does not grow.
            buf_start += buf.len();
            buf.clear();
            prev.clear();
            continue;
        }
        let t = Instant::now();
        let cur = decode_words(state, cfg, &buf, buf_start as f64 / RATE as f64);
        let took = t.elapsed().as_secs_f64();
        out.secs.push(took);
        if let Some(last) = cur.last() {
            out.partial.push(now_s + took - last.end_s);
        }
        // Local agreement: the common prefix of this decode and the previous one is confirmed.
        let agreed = cur.iter().zip(prev.iter()).take_while(|(a, b)| a.norm == b.norm).count();
        let forced = buf.len() >= max_buf;
        let commit_n = if forced { cur.len().saturating_sub(2).max(agreed) } else { agreed };
        if commit_n > 0 {
            let commit = &cur[..commit_n];
            for w in commit {
                out.latencies.push(now_s + took - w.end_s);
            }
            out.lines.push(format!(
                "[{:6.1}] {}: {}",
                commit[0].end_s,
                speaker.label(),
                commit.iter().map(|w| w.text.as_str()).collect::<Vec<_>>().join(" ")
            ));
            // Drop the confirmed audio; what follows is re-decoded from there.
            let cut_s = commit[commit_n - 1].end_s;
            let cut = ((cut_s * RATE as f64) as usize).saturating_sub(buf_start).min(buf.len());
            buf.drain(..cut);
            buf_start += cut;
            prev = cur[commit_n..].to_vec();
        } else {
            prev = cur;
        }
    }
    out
}

fn pct(v: &mut [f64], p: usize) -> f64 {
    if v.is_empty() {
        return 0.0;
    }
    v.sort_by(f64::total_cmp);
    v[(v.len() - 1) * p / 100]
}

/// `MUNINN_LIVE_ME`, `MUNINN_LIVE_THEM`, `MUNINN_LIVE_VAD` as in `live_replay`. `MUNINN_STREAM_MODEL`:
/// one model path. `MUNINN_STREAM_STEPS_MS` (default `1000,2000`), `MUNINN_STREAM_MAX_S` (default 15),
/// `MUNINN_STREAM_AUDIO_CTX` (0 = full encoder; e.g. 768 shrinks it for short audio),
/// `MUNINN_STREAM_USE_VAD` (1/0), `MUNINN_LIVE_MINUTES` (default 5).
#[test]
#[ignore = "spike: needs real recordings and a model; run by hand"]
fn live_stream_replay() {
    let minutes: usize = env_or("MUNINN_LIVE_MINUTES", "5").parse().unwrap();
    let me = read_all(Path::new(&env("MUNINN_LIVE_ME")), minutes * 60);
    let them = read_all(Path::new(&env("MUNINN_LIVE_THEM")), minutes * 60);
    let audio_s = me.len().max(them.len()) as f64 / RATE as f64;
    let model = env("MUNINN_STREAM_MODEL");
    let cfg = Cfg {
        prompt: build_prompt(Language::Sr, &[]),
        vad: env("MUNINN_LIVE_VAD"),
        audio_ctx: env_or("MUNINN_STREAM_AUDIO_CTX", "0").parse().unwrap(),
        use_vad: env_or("MUNINN_STREAM_USE_VAD", "1") == "1",
    };
    let max_buf = env_or("MUNINN_STREAM_MAX_S", "15").parse::<usize>().unwrap() * RATE;
    let ctx = load_context(Path::new(&model)).expect("model");
    let mut st_me = new_state(&ctx).expect("state");
    let mut st_them = new_state(&ctx).expect("state");
    let name = Path::new(&model).file_stem().unwrap().to_string_lossy().into_owned();
    println!("audio {audio_s:.0} s | model | step ms | audio_ctx | vad | decodes | mean s | p95 s | load | partial p50 s | partial p95 s | confirm p50 s | confirm p95 s | loop lines");
    for step_ms in env_or("MUNINN_STREAM_STEPS_MS", "1000,2000").split(',') {
        let step = step_ms.parse::<usize>().unwrap() * RATE / 1000;
        let mut a = stream_track(&mut st_me, &cfg, &me, Speaker::Me, step, max_buf);
        let b = stream_track(&mut st_them, &cfg, &them, Speaker::Others, step, max_buf);
        a.secs.extend(b.secs);
        a.latencies.extend(b.latencies);
        a.partial.extend(b.partial);
        let total: f64 = a.secs.iter().sum();
        let n = a.secs.len();
        let mut lines = a.lines;
        lines.extend(b.lines);
        lines.sort();
        let mut counts = std::collections::HashMap::<String, usize>::new();
        for l in &lines {
            let text = l.split_once(": ").map_or("", |(_, t)| t);
            *counts.entry(normalize(text)).or_default() += 1;
        }
        let loops: usize = counts.iter().filter(|(k, c)| **c >= 4 && k.len() >= 6).map(|(_, c)| c).sum();
        println!(
            "{name} | {step_ms} | {} | {} | {n} | {:.2} | {:.2} | {:.3} | {:.1} | {:.1} | {:.1} | {:.1} | {loops}",
            cfg.audio_ctx,
            cfg.use_vad,
            if n == 0 { 0.0 } else { total / n as f64 },
            pct(&mut a.secs, 95),
            total / audio_s,
            pct(&mut a.partial, 50),
            pct(&mut a.partial, 95),
            pct(&mut a.latencies, 50),
            pct(&mut a.latencies, 95),
        );
        let out = std::env::temp_dir().join(format!("live_stream_{name}_{step_ms}_ctx{}.txt", cfg.audio_ctx));
        std::fs::write(&out, lines.join("\n")).expect("write");
    }
}
