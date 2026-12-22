//! Echo: without headphones the mic also records the others from the speakers, and Whisper writes
//! their words again as the user's. `transcribe::drop_bleed` compares the texts, which misses short
//! lines and echoes Whisper heard differently. This compares the sound: an echo gets louder and
//! softer exactly with the others' track, a fraction of a second later and much quieter.
//!
//! Measured 2026-12-22 on every recorded call: with speakers 80 to 99% of the moments the others
//! talk follow at `FOLLOWS` or more, with headphones 0%. In a 10-minute piece with speakers the
//! user's 135 lines were 134 echoes (the text filter found 100).

use std::path::Path;

use crate::transcribe::{Segment, Speaker};

/// Loudness is compared in steps of this many samples (20 ms at 16 kHz).
const STEP: usize = 320;
const STEPS_PER_S: f64 = 50.0;
/// The echo arrives at most this many steps (0.3 s) after the others' track.
const MAX_LAG: usize = 15;
/// Lowest correlation of the two loudness curves (in dB) that counts as following.
const FOLLOWS: f32 = 0.7;
/// An echo is at least this much quieter in the mic than on the others' track (dB). A louder one
/// is left to the text filter: at that level it could be the user.
const QUIETER_DB: f32 = 6.0;
/// The mic this much louder than the echo can get (dB), for `OWN_VOICE_STEPS` in all, is the user
/// talking over it: the line stays.
const OWN_VOICE_DB: f32 = 6.0;
const OWN_VOICE_STEPS: usize = 15;
/// A line shorter than this is judged with the sound right after it too (0.5 s): a curve of a few
/// steps follows anything.
const MIN_STEPS: usize = 25;
/// The call as a whole is checked in pieces of 3 s, where the others are louder than `TALK_DB`; at
/// least this share of them must follow before any line is judged, so a chance match in a call
/// with headphones never costs the user a line.
const PIECE: usize = 150;
const TALK_DB: f32 = -45.0;
const CALL_SHARE: f64 = 0.1;

/// The loudness of a mono 16-bit WAV in dB, one value per `STEP`. Read as a stream: an hour-long
/// track is never in memory. `None` when it cannot be read (then nothing is dropped).
fn loudness(wav: &Path) -> Option<Vec<f32>> {
    let mut reader = hound::WavReader::open(wav).ok()?;
    let mut out = Vec::with_capacity(reader.len() as usize / STEP + 1);
    let (mut sum, mut n) = (0.0f64, 0usize);
    for sample in reader.samples::<i16>() {
        let s = f64::from(sample.ok()?) / 32768.0;
        sum += s * s;
        n += 1;
        if n == STEP {
            out.push(20.0 * ((sum / STEP as f64).sqrt() + 1e-4).log10() as f32);
            (sum, n) = (0.0, 0);
        }
    }
    Some(out)
}

fn mean(v: &[f32]) -> f32 {
    v.iter().sum::<f32>() / v.len().max(1) as f32
}

/// How well `a` follows `b` (Pearson correlation); 0 when either is flat.
fn correlation(a: &[f32], b: &[f32]) -> f32 {
    let (ma, mb) = (mean(a), mean(b));
    let (mut ab, mut aa, mut bb) = (0.0f32, 0.0f32, 0.0f32);
    for (x, y) in a.iter().zip(b) {
        ab += (x - ma) * (y - mb);
        aa += (x - ma) * (x - ma);
        bb += (y - mb) * (y - mb);
    }
    if aa <= f32::EPSILON || bb <= f32::EPSILON { 0.0 } else { ab / (aa * bb).sqrt() }
}

fn percentile(v: &[f32], share: f64) -> f32 {
    let mut v = v.to_vec();
    v.sort_by(f32::total_cmp);
    v.get(((v.len().saturating_sub(1)) as f64 * share) as usize).copied().unwrap_or(f32::MIN)
}

/// Whether the mic between two steps is only the others' track played by the speakers.
fn is_echo(mic: &[f32], them: &[f32], from: usize, to: usize) -> bool {
    let to = to.max(from + MIN_STEPS).min(mic.len()).min(them.len());
    if from < MAX_LAG || from + MIN_STEPS > to {
        return false;
    }
    let heard = &mic[from..to];
    let (follows, played) = (0..=MAX_LAG)
        .map(|lag| &them[from - lag..to - lag])
        .map(|played| (correlation(heard, played), played))
        .max_by(|a, b| a.0.total_cmp(&b.0))
        .unwrap_or((0.0, &[]));
    let quieter = mean(played) - mean(heard);
    if follows < FOLLOWS || quieter < QUIETER_DB {
        return false;
    }
    // The typical distance, not the mean one: the user's own words must not move it.
    let distance = percentile(&heard.iter().zip(played).map(|(h, p)| h - p).collect::<Vec<_>>(), 0.5);
    let loudest_echo = percentile(played, 0.95) + distance;
    heard.iter().filter(|h| **h > loudest_echo + OWN_VOICE_DB).count() < OWN_VOICE_STEPS
}

/// Whether this call was played through speakers at all (`CALL_SHARE`).
fn call_echoes(mic: &[f32], them: &[f32]) -> bool {
    let end = mic.len().min(them.len());
    let (mut talking, mut following) = (0usize, 0usize);
    let mut at = MAX_LAG;
    while at + PIECE <= end {
        if mean(&them[at..at + PIECE]) > TALK_DB {
            talking += 1;
            following += usize::from(is_echo(mic, them, at, at + PIECE));
        }
        at += PIECE;
    }
    talking > 0 && following as f64 / talking as f64 >= CALL_SHARE
}

fn drop_echo_in(segments: Vec<Segment>, mic: &[f32], them: &[f32]) -> Vec<Segment> {
    if !call_echoes(mic, them) {
        return segments;
    }
    let step = |s: f64| (s.max(0.0) * STEPS_PER_S) as usize;
    segments
        .into_iter()
        .filter(|s| s.speaker != Speaker::Me || !is_echo(mic, them, step(s.start_s), step(s.end_s)))
        .collect()
}

/// Drops the mic lines that are the others from the speakers. `segments` are the mic track's.
pub fn drop_echo(segments: Vec<Segment>, me_wav: &Path, them_wav: &Path) -> Vec<Segment> {
    match (loudness(me_wav), loudness(them_wav)) {
        (Some(mic), Some(them)) => {
            let before = segments.len();
            let kept = drop_echo_in(segments, &mic, &them);
            if kept.len() < before {
                eprintln!("echo: {} of {before} mic lines were the speakers", before - kept.len());
            }
            kept
        }
        _ => segments,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Speech-like loudness: syllables of changing height, repeatable, different per seed.
    fn talk(steps: usize, seed: u32) -> Vec<f32> {
        let mut x = seed;
        let mut level = -30.0;
        (0..steps)
            .map(|i| {
                if i % 8 == 0 {
                    x = x.wrapping_mul(1_103_515_245).wrapping_add(12_345);
                    level = -20.0 - ((x >> 16) % 40) as f32;
                }
                level
            })
            .collect()
    }

    /// The mic hears `them` 40 ms later and 35 dB quieter, over room noise.
    fn speakers(them: &[f32]) -> Vec<f32> {
        (0..them.len()).map(|i| (them[i.saturating_sub(2)] - 35.0).max(-78.0)).collect()
    }

    fn line(start_s: f64, end_s: f64) -> Segment {
        Segment { start_s, end_s, speaker: Speaker::Me, text: "x".to_owned(), voice: None }
    }

    #[test]
    fn an_echo_goes_whatever_was_transcribed_and_the_users_words_stay() {
        let them = talk(3_000, 7);
        let mut mic = speakers(&them);
        // 20-23 s: the user talks, over the others. 40-41 s: the user cuts into a long echo.
        mic[1_000..1_150].copy_from_slice(&talk(150, 99));
        mic[2_000..2_050].fill(-22.0);
        let lines = vec![line(5.0, 5.6), line(8.0, 15.0), line(20.0, 23.0), line(35.0, 45.0), line(50.0, 58.0)];
        let kept: Vec<f64> = drop_echo_in(lines, &mic, &them).iter().map(|s| s.start_s).collect();
        assert_eq!(kept, [20.0, 35.0]);
    }

    #[test]
    fn with_headphones_nothing_is_judged() {
        let them = talk(3_000, 7);
        let mut mic = talk(3_000, 42);
        // One second that happens to follow, as an echo would.
        for i in 500..550 {
            mic[i] = them[i - 2] - 35.0;
        }
        assert_eq!(drop_echo_in(vec![line(10.0, 11.0), line(20.0, 25.0)], &mic, &them).len(), 2);
    }

    #[test]
    fn an_unreadable_track_or_a_line_past_the_end_drops_nothing() {
        let them = talk(500, 7);
        assert_eq!(drop_echo_in(vec![line(0.0, 0.1), line(90.0, 95.0)], &speakers(&them), &them).len(), 2);
        let none = Path::new("/no/such.wav");
        assert_eq!(drop_echo(vec![line(1.0, 2.0)], none, none).len(), 1);
    }

    /// Which mic lines of a real call go and which stay, with the text (nothing is written):
    /// `MUNINN_ME_WAV=.. MUNINN_THEM_WAV=.. MUNINN_LANG=sr cargo test --release real_call_echo -- --ignored --nocapture`
    #[test]
    #[ignore = "needs the real models and a recorded call"]
    fn real_call_echo() {
        let env = |k: &str| std::env::var(k).unwrap_or_else(|_| panic!("set {k}"));
        let home = std::path::PathBuf::from(env("HOME"));
        let (model, vad) = crate::pipeline::locate_models(&home.join("Library/Application Support/com.growthqlab.muninn/models")).expect("models");
        let (me, them) = (std::path::PathBuf::from(env("MUNINN_ME_WAV")), std::path::PathBuf::from(env("MUNINN_THEM_WAV")));
        let lang = if env("MUNINN_LANG") == "en" { crate::transcribe::Language::En } else { crate::transcribe::Language::Sr };
        let cancel = std::sync::atomic::AtomicBool::new(false);
        let lines = crate::transcribe::transcribe_track(&model, &vad, &me, Speaker::Me, lang, &[], |_| {}, &cancel).expect("transcribe");
        let kept = drop_echo(lines.clone(), &me, &them);
        for l in &lines {
            let mark = if kept.contains(l) { "KEPT" } else { "echo" };
            println!("{mark} {:.1}-{:.1} {}", l.start_s, l.end_s, l.text);
        }
    }
}
