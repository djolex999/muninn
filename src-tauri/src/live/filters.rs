//! Session-level versions of the post-Stop filters in `transcribe.rs`, for short live windows.
//!
//! The post-Stop pass judges a whole track at once (`gate_quiet` takes the track's 95th
//! percentile). A live window of 10 to 30 s can hold nothing but speaker bleed, so it cannot be
//! its own reference (L15): the gate here keeps a running reference over the whole session, and
//! the repeat filters remember what was already emitted, because a loop arrives split across
//! windows and lines already shown cannot be taken back.

use crate::transcribe::{
    drop_hallucinations, drop_repeats, drop_split_loops, normalize, Segment, GATE_BELOW_DB, GATE_MIN_REF_DB,
    REPEAT_MIN_CHARS, REPEAT_WINDOW, SPLIT_LOOP_GAP_S,
};

/// Half a second at 16 kHz: the gate judges audio in chunks of this size (same as `gate_quiet`).
pub const GATE_CHUNK: usize = 8_000;
/// Before the session has a speech reference, only chunks at least this loud are decoded.
/// In place for every P0 replay (table at `live::LIVE_MODEL`): no Whisper loop of the L15 kind.
pub const GATE_FLOOR_DB: f32 = -45.0;
/// Chunks of speech (at or above `GATE_MIN_REF_DB`) needed before the reference is trusted.
/// Used in every P0 replay (table at `live::LIVE_MODEL`).
pub const GATE_MIN_SPEECH_WINDOWS: usize = 10;
/// How many recent lines the rolling filter remembers.
pub const ROLLING_KEEP: usize = 40;
/// A short line seen this many times within `SPLIT_LOOP_GAP_S` is a loop from then on.
const LOOP_SEEN: usize = 2;
/// One level per 0.1 s at 16 kHz, for `next_window`.
pub const LEVEL_STEP: usize = 1_600;
/// A level under this is a pause. With `PAUSE_LEVELS` it set the window cuts in the P0 replays
/// (table at `live::LIVE_MODEL`).
pub const PAUSE_DB: f32 = -45.0;
/// A pause is this many levels (0.4 s) in a row.
pub const PAUSE_LEVELS: usize = 4;

/// RMS level of `w` in dBFS.
pub fn rms_db(w: &[f32]) -> f32 {
    if w.is_empty() {
        return -180.0;
    }
    let rms = (w.iter().map(|s| s * s).sum::<f32>() / w.len() as f32).sqrt();
    20.0 * rms.max(1e-9).log10()
}

/// The mic gate for live windows, with a reference that grows over the session.
#[derive(Debug, Default)]
pub struct SessionGate {
    speech_dbs: Vec<f32>,
}

impl SessionGate {
    pub fn new() -> Self {
        Self::default()
    }

    fn reference(&self) -> Option<f32> {
        if self.speech_dbs.len() < GATE_MIN_SPEECH_WINDOWS {
            return None;
        }
        let mut sorted = self.speech_dbs.clone();
        sorted.sort_by(f32::total_cmp);
        Some(sorted[(sorted.len() - 1) * 95 / 100])
    }

    /// True when this half-second chunk should be decoded. Quiet chunks never feed the reference.
    pub fn admit(&mut self, chunk: &[f32]) -> bool {
        let db = rms_db(chunk);
        let ok = match self.reference() {
            Some(r) => db >= r - GATE_BELOW_DB,
            None => db >= GATE_FLOOR_DB,
        };
        if db >= GATE_MIN_REF_DB {
            self.speech_dbs.push(db);
        }
        ok
    }

    /// Zeroes every chunk of `audio` that is not admitted and not next to an admitted one (word
    /// endings survive, as in `gate_quiet`). False when nothing is left to decode.
    pub fn apply(&mut self, audio: &mut [f32]) -> bool {
        let loud: Vec<bool> = audio.chunks(GATE_CHUNK).map(|c| self.admit(c)).collect();
        if !loud.iter().any(|&l| l) {
            return false;
        }
        for (i, chunk) in audio.chunks_mut(GATE_CHUNK).enumerate() {
            let near = loud[i.saturating_sub(1)..=(i + 1).min(loud.len() - 1)].iter().any(|&l| l);
            if !near {
                chunk.fill(0.0);
            }
        }
        true
    }
}

/// A line of at least this many words, made of at least `ECHO_MIN_HITS` prompt words that are at
/// least `ECHO_SHARE` of its words, is Whisper repeating its own initial prompt. Measured in the
/// P0 replays (table at `live::LIVE_MODEL`): 13 echo lines to 2 at 5-15 s, 4 to 1 at 10-30 s. Seen in P0
/// (2026-11-24 replay of the 19:57 call): "Top 10. js, Supabase, deploy, klijent, rok." 13 times
/// with 5 to 15 s windows, from the prompt's "Next.js, Supabase, deploy, klijent, rok".
const ECHO_MIN_WORDS: usize = 4;
const ECHO_MIN_HITS: usize = 3;
const ECHO_SHARE: f32 = 0.7;

/// Drops hallucinations, repeats, loops and prompt echoes from live windows, remembering earlier
/// windows.
#[derive(Debug, Default)]
pub struct RollingFilter {
    /// Normalized text and end time of recent lines, dropped ones included, so a loop stays out.
    seen: Vec<(String, f64)>,
    /// Normalized words of the Whisper initial prompt.
    prompt_words: std::collections::HashSet<String>,
}

impl RollingFilter {
    #[cfg(test)]
    pub fn new() -> Self {
        Self::default()
    }

    /// A filter that also drops lines echoing `prompt` (the Whisper initial prompt).
    pub fn with_prompt(prompt: &str) -> Self {
        Self { seen: Vec::new(), prompt_words: normalize(prompt).split(' ').map(str::to_owned).collect() }
    }

    fn echoes_prompt(&self, norm: &str) -> bool {
        let words: Vec<&str> = norm.split(' ').collect();
        let hits = words.iter().filter(|w| self.prompt_words.contains(**w)).count();
        words.len() >= ECHO_MIN_WORDS && hits >= ECHO_MIN_HITS && hits as f32 >= ECHO_SHARE * words.len() as f32
    }

    /// The lines of `new` worth showing.
    pub fn push(&mut self, new: Vec<Segment>) -> Vec<Segment> {
        let batch = drop_split_loops(drop_repeats(drop_hallucinations(new)));
        let mut out = Vec::new();
        for seg in batch {
            let norm = normalize(&seg.text);
            if norm.is_empty() || self.echoes_prompt(&norm) {
                continue;
            }
            let repeat = if norm.chars().count() >= REPEAT_MIN_CHARS {
                self.seen.iter().rev().take(REPEAT_WINDOW).any(|(n, _)| *n == norm)
            } else {
                self.seen
                    .iter()
                    .filter(|(n, end)| *n == norm && seg.start_s - end <= SPLIT_LOOP_GAP_S)
                    .count()
                    >= LOOP_SEEN
            };
            self.seen.push((norm, seg.end_s));
            if self.seen.len() > ROLLING_KEEP {
                self.seen.remove(0);
            }
            if !repeat {
                out.push(seg);
            }
        }
        out
    }
}

/// One RMS level (dBFS) per `LEVEL_STEP` samples; a trailing partial step is left out.
pub fn levels_db(audio: &[f32]) -> Vec<f32> {
    audio.as_chunks::<LEVEL_STEP>().0.iter().map(|c| rms_db(c)).collect()
}

/// Where the next live window that starts at level `start` ends (exclusive level index): in the
/// middle of the first pause after `min_len` levels, else at `max_len`. `None` while there is
/// not yet enough audio to decide.
pub fn next_window(levels_db: &[f32], start: usize, min_len: usize, max_len: usize) -> Option<usize> {
    let avail = levels_db.len().saturating_sub(start);
    if avail < min_len {
        return None;
    }
    let search_end = levels_db.len().min(start + max_len);
    let mut i = start + min_len;
    while i + PAUSE_LEVELS <= search_end {
        if levels_db[i..i + PAUSE_LEVELS].iter().all(|&l| l < PAUSE_DB) {
            return Some(i + PAUSE_LEVELS / 2);
        }
        i += 1;
    }
    (avail >= max_len).then_some(start + max_len)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::transcribe::{Segment, Speaker};

    /// Half a second at 16 kHz with this RMS level in dBFS.
    fn window_at(db: f32) -> Vec<f32> {
        let amp = 10f32.powf(db / 20.0) * std::f32::consts::SQRT_2;
        (0..GATE_CHUNK).map(|i| amp * (i as f32 * 0.3).sin()).collect()
    }

    fn seg(start_s: f64, text: &str) -> Segment {
        Segment { start_s, end_s: start_s + 1.5, speaker: Speaker::Others, text: text.to_owned(), voice: None }
    }

    #[test]
    fn gate_drops_murmur_before_any_speech() {
        let mut g = SessionGate::new();
        assert!((0..20).all(|_| !g.admit(&window_at(-55.0))));
    }

    #[test]
    fn gate_admits_speech_and_then_drops_bleed() {
        let mut g = SessionGate::new();
        assert!((0..15).all(|_| g.admit(&window_at(-17.0))));
        assert!(!g.admit(&window_at(-50.0)));
        assert!(g.admit(&window_at(-20.0)));
    }

    #[test]
    fn murmur_never_becomes_the_reference() {
        let mut g = SessionGate::new();
        for _ in 0..50 {
            assert!(!g.admit(&window_at(-48.0)));
        }
        assert!(g.admit(&window_at(-17.0)));
        assert!(!g.admit(&window_at(-48.0)));
    }

    #[test]
    fn apply_zeroes_rejected_chunks_but_keeps_neighbours_of_speech() {
        let mut g = SessionGate::new();
        let mut audio: Vec<f32> = Vec::new();
        for db in [-60.0, -60.0, -17.0, -60.0, -60.0] {
            audio.extend(window_at(db));
        }
        assert!(g.apply(&mut audio));
        let chunk_silent = |i: usize| audio[i * GATE_CHUNK..(i + 1) * GATE_CHUNK].iter().all(|s| *s == 0.0);
        assert!(chunk_silent(0));
        assert!(!chunk_silent(1), "neighbour before speech kept");
        assert!(!chunk_silent(2));
        assert!(!chunk_silent(3), "neighbour after speech kept");
        assert!(chunk_silent(4));
    }

    #[test]
    fn apply_reports_nothing_left_for_pure_murmur() {
        let mut g = SessionGate::new();
        let mut audio = window_at(-55.0);
        audio.extend(window_at(-55.0));
        assert!(!g.apply(&mut audio));
    }

    #[test]
    fn rolling_filter_drops_a_loop_split_across_pushes() {
        let mut f = RollingFilter::new();
        let mut kept = 0;
        for p in 0..3 {
            let t = f64::from(p) * 10.0;
            kept += f.push(vec![seg(t, "Taka igrađa."), seg(t + 3.0, "Taka igrađa.")]).len();
        }
        assert!(kept <= 3, "kept {kept}");
    }

    #[test]
    fn rolling_filter_keeps_distinct_lines() {
        let mut f = RollingFilter::new();
        let mut kept = 0;
        for (i, text) in ["Dobar dan svima.", "Hajde da počnemo sa budžetom.", "Ko vodi demo?"].iter().enumerate() {
            kept += f.push(vec![seg(i as f64 * 10.0, text)]).len();
        }
        assert_eq!(kept, 3);
    }

    #[test]
    fn rolling_filter_drops_a_long_line_repeated_at_a_window_edge() {
        let mut f = RollingFilter::new();
        assert_eq!(f.push(vec![seg(0.0, "Poslaću ti prezentaciju do petka.")]).len(), 1);
        assert!(f.push(vec![seg(14.0, "Poslaću ti prezentaciju do petka.")]).is_empty());
    }

    #[test]
    fn rolling_filter_drops_known_hallucinations() {
        let mut f = RollingFilter::new();
        assert!(f.push(vec![seg(0.0, "Hvala što pratite kanal.")]).is_empty());
    }

    const PROMPT: &str = "Sastanak na srpskom, ekavicom i latinicom. Proveravam, vreme, primer, rešenje. Pominju se Next.js, Supabase, deploy, klijent, rok.";

    #[test]
    fn rolling_filter_drops_an_echo_of_the_whisper_prompt() {
        let mut f = RollingFilter::with_prompt(PROMPT);
        assert!(f.push(vec![seg(0.0, "Top 10. js, Supabase, deploy, klijent, rok.")]).is_empty());
        assert!(f.push(vec![seg(20.0, "Pominju se Next.js, Supabase.")]).is_empty());
    }

    #[test]
    fn rolling_filter_keeps_real_speech_with_a_few_prompt_words() {
        let mut f = RollingFilter::with_prompt(PROMPT);
        assert_eq!(f.push(vec![seg(0.0, "Deploy na Supabase radimo sutra.")]).len(), 1);
        assert_eq!(f.push(vec![seg(10.0, "deploy na Supabase")]).len(), 1);
    }

    #[test]
    fn next_window_cuts_at_pause_after_min() {
        let mut levels = vec![-20.0; 80];
        levels.extend([-60.0; 5]);
        levels.extend([-20.0; 50]);
        let end = next_window(&levels, 0, 50, 300).expect("a pause after min");
        assert!((80..=85).contains(&end), "end {end}");
    }

    #[test]
    fn next_window_caps_at_max() {
        assert_eq!(next_window(&[-20.0; 400], 0, 50, 300), Some(300));
        assert_eq!(next_window(&[-20.0; 30], 0, 50, 300), None);
    }

    #[test]
    fn next_window_waits_when_no_pause_yet_and_under_max() {
        assert_eq!(next_window(&[-20.0; 120], 0, 50, 300), None);
    }

    #[test]
    fn next_window_counts_from_start() {
        let mut levels = vec![-20.0; 100];
        levels.extend([-60.0; 5]);
        levels.extend([-20.0; 10]);
        let end = next_window(&levels, 40, 50, 300).expect("pause at 100");
        assert!((100..=105).contains(&end), "end {end}");
    }

    #[test]
    fn levels_are_one_per_tenth_of_a_second() {
        let audio = vec![0.0f32; LEVEL_STEP * 3 + 10];
        assert_eq!(levels_db(&audio).len(), 3);
    }
}
