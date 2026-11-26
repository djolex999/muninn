//! Transcription of one recorded track with whisper-rs, plus the merge of both tracks into a
//! speaker-labelled transcript. `merge`, `fmt_ts` and `render_transcript` are ports of meet.py.

use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicI32, Ordering};
use std::sync::Arc;
use std::time::Duration;

use serde::{Deserialize, Serialize};
use specta::Type;
use whisper_rs::{
    FullParams, SamplingStrategy, WhisperContext, WhisperContextParameters, WhisperState, WhisperVadParams,
};

use crate::error::AppError;

/// Segments whose no-speech probability is above this are dropped (meet.py: `> 0.6`).
const NO_SPEECH_MAX: f32 = 0.6;
/// Whisper's prompt budget is about 224 tokens; the vocabulary part is capped by characters.
const VOCABULARY_MAX_CHARS: usize = 400;
/// Same-speaker segments closer than this are joined into one line (meet.py `merge`).
const MERGE_GAP_S: f64 = 2.0;
/// A track whose loudest sample stays below this (about -50 dBFS) is treated as silent and not
/// transcribed: on digital silence Whisper invents text ("Thank you", "Hvala što pratite kanal").
const SILENCE_PEAK: f32 = 0.003;
/// How many earlier segments of the same track a repeat is checked against.
pub(crate) const REPEAT_WINDOW: usize = 3;
/// Shorter texts ("Da.", "Ok.") may honestly repeat, so they are never dropped as a loop.
pub(crate) const REPEAT_MIN_CHARS: usize = 12;
/// The same sentence this many times in a row inside one segment is a Whisper loop, however
/// short it is ("Taka igrađa." x374 on a muted mic, 2026-11-23); the whole run is dropped.
const LOOP_RUN: usize = 4;
/// Back-to-back segments of one short sentence: at most this gap between them (seconds) ...
pub(crate) const SPLIT_LOOP_GAP_S: f64 = 30.0;
/// ... and at least this many copies in total make a loop.
const SPLIT_LOOP_MIN: usize = 6;
/// Letters Serbian Latin and English never use: Whisper drifting into Romanian ("Să vă mulțumesc
/// pentru vizionare") on noise. A sentence with any of them is dropped (sentence level only, so
/// the rest of the segment stays).
const FOREIGN_LETTERS: &[char] = &['ă', 'â', 'î', 'ș', 'ş', 'ț', 'ţ'];
/// How often the calling thread forwards progress and checks the cancel flag.
const POLL_INTERVAL: Duration = Duration::from_millis(50);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Type)]
pub enum Speaker {
    Me,
    Others,
    /// Anyone in the room, recorded on one mic (in-person mode): speakers are not separated.
    Room,
}

impl Speaker {
    /// Label used in notes ("Ja" / "Oni" / "Govornik"); the UI shows Me / Others.
    pub fn label(self) -> &'static str {
        match self {
            Speaker::Me => "Ja",
            Speaker::Others => "Oni",
            Speaker::Room => "Govornik",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Type)]
pub enum Language {
    Auto,
    Sr,
    En,
}

impl Language {
    /// Value of the note's `language` frontmatter key.
    pub fn label(self) -> &'static str {
        match self {
            Language::Auto => "auto",
            Language::Sr => "sr",
            Language::En => "en",
        }
    }

    pub(crate) fn code(self) -> Option<&'static str> {
        match self {
            Language::Auto => None,
            Language::Sr => Some("sr"),
            Language::En => Some("en"),
        }
    }

    /// meet.py `WHISPER_PROMPTS`; auto-detect has no base prompt.
    fn base_prompt(self) -> &'static str {
        match self {
            Language::Auto => "",
            Language::Sr => {
                "Sastanak na srpskom, ekavicom i latinicom. Proveravam, vreme, primer, rešenje. Pominju se Next.js, Supabase, deploy, klijent, rok."
            }
            Language::En => "A work meeting about software, clients and deadlines.",
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Segment {
    pub start_s: f64,
    pub end_s: f64,
    pub speaker: Speaker,
    pub text: String,
    /// Which of the other voices said it (1, 2, ...), set only on `Speaker::Others` lines and
    /// only when voice separation found at least two voices (`voices::assign_voices`).
    pub voice: Option<u8>,
}

impl Segment {
    /// The transcript label: `Osoba N` for a separated voice, else the speaker's label.
    pub fn label(&self) -> String {
        match (self.speaker, self.voice) {
            (Speaker::Others, Some(n)) => format!("Osoba {n}"),
            (speaker, _) => speaker.label().to_owned(),
        }
    }
}

/// The terms that fit the Whisper budget joined by ", ", and how many that is. The one loop
/// behind both `build_prompt` and `transcription_term_count`.
fn fit_vocabulary(vocabulary: &[String]) -> (String, usize) {
    let mut vocab = String::new();
    let mut kept = 0;
    for word in vocabulary.iter().map(|w| w.trim()).filter(|w| !w.is_empty()) {
        let sep = if vocab.is_empty() { 0 } else { 2 };
        if vocab.chars().count() + sep + word.chars().count() > VOCABULARY_MAX_CHARS {
            break;
        }
        if sep > 0 {
            vocab.push_str(", ");
        }
        vocab.push_str(word);
        kept += 1;
    }
    (vocab, kept)
}

/// How many of the first terms reach the transcriber; the rest only help summaries.
pub fn transcription_term_count(vocabulary: &[String]) -> usize {
    fit_vocabulary(vocabulary).1
}

/// Base prompt plus vocabulary words, the vocabulary capped at `VOCABULARY_MAX_CHARS` on word
/// boundaries (a word that does not fit ends the list).
pub(crate) fn build_prompt(lang: Language, vocabulary: &[String]) -> String {
    let (vocab, _) = fit_vocabulary(vocabulary);
    let base = lang.base_prompt();
    let prompt = match (base.is_empty(), vocab.is_empty()) {
        (_, true) => base.to_string(),
        (true, false) => vocab,
        (false, false) => format!("{base} {vocab}"),
    };
    // set_initial_prompt panics on a NUL byte.
    prompt.replace('\0', "")
}

fn read_track(wav: &Path) -> Result<Vec<f32>, AppError> {
    let mut reader = hound::WavReader::open(wav)
        .map_err(|e| AppError::io(format!("{}: {e}", wav.display())))?;
    let spec = reader.spec();
    if spec.channels != 1
        || spec.sample_rate != 16_000
        || spec.bits_per_sample != 16
        || spec.sample_format != hound::SampleFormat::Int
    {
        return Err(AppError::Transcribe {
            message: format!(
                "{}: expected 16 kHz mono 16-bit PCM, got {} Hz, {} ch, {} bit",
                wav.display(),
                spec.sample_rate,
                spec.channels,
                spec.bits_per_sample
            ),
        });
    }
    let mut samples = Vec::with_capacity(reader.len() as usize);
    for s in reader.samples::<i16>() {
        let s = s.map_err(|e| AppError::io(format!("{}: {e}", wav.display())))?;
        samples.push(f32::from(s) / 32768.0);
    }
    Ok(samples)
}

/// Transcribes one 16 kHz mono i16 WAV. Loads the model for this call and drops it on return, so
/// two tracks never hold the model (or their audio) at the same time.
///
/// Segment times are in ORIGINAL audio time even with VAD on: whisper.cpp remaps them inside
/// `whisper_full_get_segment_t0/t1_from_state` (vad_mapping_table), so no remap here.
#[allow(clippy::too_many_arguments)] // signature fixed by the job spec
pub fn transcribe_track(
    model: &Path,
    vad: &Path,
    wav: &Path,
    speaker: Speaker,
    lang: Language,
    vocabulary: &[String],
    mut progress: impl FnMut(u8),
    cancel: &AtomicBool,
) -> Result<Vec<Segment>, AppError> {
    if cancel.load(Ordering::Relaxed) {
        return Err(AppError::TranscribeCancelled);
    }
    let mut audio = read_track(wav)?;
    if is_silent(&audio) {
        return Ok(Vec::new());
    }
    if speaker == Speaker::Me {
        gate_quiet(&mut audio);
    }
    let vad_path = vad.to_str().ok_or_else(|| AppError::Transcribe {
        message: format!("VAD path is not valid UTF-8: {}", vad.display()),
    })?;
    let prompt = build_prompt(lang, vocabulary);

    // whisper's callbacks must be 'static, but `progress` and `cancel` are borrowed. So whisper
    // runs on a scoped worker thread and talks to this thread through two atomics; this thread
    // polls them, forwards progress and turns `cancel` into whisper's abort flag.
    let pct = Arc::new(AtomicI32::new(-1));
    let abort = Arc::new(AtomicBool::new(false));
    let outcome = std::thread::scope(|scope| {
        let worker = scope.spawn(|| {
            run_whisper(model, vad_path, &audio, speaker, lang, &prompt, &pct, &abort)
        });
        let mut last = -1;
        while !worker.is_finished() {
            if cancel.load(Ordering::Relaxed) {
                abort.store(true, Ordering::Relaxed);
            }
            let p = pct.load(Ordering::Relaxed);
            if p != last {
                last = p;
                progress(p.clamp(0, 100) as u8);
            }
            std::thread::sleep(POLL_INTERVAL);
        }
        let p = pct.load(Ordering::Relaxed);
        if p != last {
            progress(p.clamp(0, 100) as u8);
        }
        worker.join()
    });
    drop(audio);

    if cancel.load(Ordering::Relaxed) {
        return Err(AppError::TranscribeCancelled);
    }
    let segments = outcome.map_err(|_| AppError::Transcribe {
        message: "transcription worker panicked".into(),
    })??;
    Ok(drop_split_loops(drop_repeats(drop_hallucinations(segments))))
}

/// Phrases Whisper is known to invent on silence or noise (YouTube subtitle residue), already in
/// `normalize` form. A sentence made ONLY of these (one or several, repeated) is dropped. Seen in
/// a real note on 2026-11-23: "Hvala što pratite kanal." and "Reklame. Reklame." that nobody said.
const HALLUCINATIONS: &[&str] = &[
    "hvala što pratite kanal",
    "hvala što ste pratili kanal",
    // Seen alone on the 2026-11-23 19:57 call. After the longer phrases, so they match first.
    "hvala što pratite",
    "hvala na gledanju",
    "hvala što ste gledali",
    "pretplatite se na kanal",
    "pretplatite se",
    "reklame",
    "reklami",
    "thank you for watching",
    "thanks for watching",
    "please subscribe",
    "subscribe to the channel",
];

/// Laughter or a stretched sound: "hehe", "hahaha", "hihi" (a h-syllable repeated) or one letter
/// held 3+ times ("uuuu", "mmm"). Seen on 2026-11-23: "Hehehe." 7 times and "uuuu" 13 times on a
/// quiet "Ja" track.
fn is_filler_word(word: &str) -> bool {
    let chars: Vec<char> = word.chars().collect();
    if chars.len() >= 3 && chars.iter().all(|c| *c == chars[0]) && chars[0].is_alphabetic() {
        return true;
    }
    chars.len() >= 4
        && chars.len().is_multiple_of(2)
        && chars.chunks(2).all(|p| p[0] == 'h' && matches!(p[1], 'a' | 'e' | 'i' | 'o'))
}

/// True when the whole sentence is one or more known hallucination phrases and nothing else,
/// only numbers in 2+ groups (Whisper writes "19. 11. 25" on silence, every 30 s window), or
/// only laughter and stretched sounds. A single number ("25.") stays: it can be a real answer.
fn is_hallucination(sentence: &str) -> bool {
    let mut rest = normalize(sentence);
    if rest.is_empty() {
        return false;
    }
    let words: Vec<&str> = rest.split(' ').collect();
    if words.len() >= 2 && words.iter().all(|w| w.chars().all(|c| c.is_ascii_digit())) {
        return true;
    }
    if words.iter().all(|w| is_filler_word(w)) {
        return true;
    }
    loop {
        let before = rest.len();
        for phrase in HALLUCINATIONS {
            if let Some(after) = rest.strip_prefix(phrase) {
                if after.is_empty() || after.starts_with(' ') {
                    rest = after.trim_start().to_owned();
                }
            }
        }
        if rest.is_empty() {
            return true;
        }
        if rest.len() == before {
            return false;
        }
    }
}

/// Removes hallucinated sentences from every segment; a segment left with no text is dropped.
pub(crate) fn drop_hallucinations(segments: Vec<Segment>) -> Vec<Segment> {
    segments
        .into_iter()
        .filter_map(|mut seg| {
            // Whole segment first: "19. 11. 25" splits into three one-number "sentences".
            if is_hallucination(&seg.text) {
                return None;
            }
            let kept: Vec<&str> = sentences(&seg.text)
                .into_iter()
                .filter(|s| !is_hallucination(s) && !s.to_lowercase().contains(FOREIGN_LETTERS))
                .collect();
            let text = kept.join(" ").trim().to_owned();
            if text.is_empty() {
                return None;
            }
            seg.text = text;
            Some(seg)
        })
        .collect()
}

/// Half-second windows for `gate_quiet`.
const GATE_WINDOW: usize = 8_000;
/// A window this many dB below the track's own loud level (its 95th percentile) is not the
/// user speaking: it is room noise or the others leaking from the speakers.
pub(crate) const GATE_BELOW_DB: f32 = 25.0;
/// With a loud level under this, there is too little speech to judge by: no gating.
pub(crate) const GATE_MIN_REF_DB: f32 = -40.0;

/// Mutes the quiet stretches of the mic track before Whisper sees them.
///
/// 2026-11-23 19:57 call: while the others talked for 8 minutes, the mic held only -48 to -74 dBFS
/// of room noise and speaker bleed (the user's speech sits near -17). Silero VAD let that
/// speech-like murmur through and Whisper looped "Taka igrađa." 374 times. The threshold is
/// relative to the track's own speech, so a quiet mic is judged against itself; one window either
/// side of a loud one is kept so word endings survive.
fn gate_quiet(audio: &mut [f32]) {
    let dbs: Vec<f32> = audio
        .chunks(GATE_WINDOW)
        .map(|w| {
            let rms = (w.iter().map(|s| s * s).sum::<f32>() / w.len() as f32).sqrt();
            20.0 * rms.max(1e-9).log10()
        })
        .collect();
    if dbs.is_empty() {
        return;
    }
    let mut sorted = dbs.clone();
    sorted.sort_by(f32::total_cmp);
    let reference = sorted[(sorted.len() - 1) * 95 / 100];
    if reference < GATE_MIN_REF_DB {
        return;
    }
    let threshold = reference - GATE_BELOW_DB;
    let loud: Vec<bool> = dbs.iter().map(|&db| db >= threshold).collect();
    for (i, chunk) in audio.chunks_mut(GATE_WINDOW).enumerate() {
        let near_loud = loud[i.saturating_sub(1)..=(i + 1).min(loud.len() - 1)].iter().any(|&l| l);
        if !near_loud {
            chunk.fill(0.0);
        }
    }
}

/// True for an empty track or one whose loudest sample is below `SILENCE_PEAK`.
pub(crate) fn is_silent(audio: &[f32]) -> bool {
    audio.iter().all(|s| s.abs() < SILENCE_PEAK)
}

/// Lowercase letters and digits only, words joined by one space: the form repeats are compared in.
pub(crate) fn normalize(text: &str) -> String {
    text.split(|c: char| !c.is_alphanumeric())
        .filter(|w| !w.is_empty())
        .map(str::to_lowercase)
        .collect::<Vec<_>>()
        .join(" ")
}

/// Splits after `.`, `?`, `!` and `…`, keeping the punctuation with its sentence.
fn sentences(text: &str) -> Vec<&str> {
    let mut out = Vec::new();
    let mut start = 0;
    for (i, c) in text.char_indices() {
        if matches!(c, '.' | '?' | '!' | '…') {
            let end = i + c.len_utf8();
            let s = text[start..end].trim();
            if !s.is_empty() {
                out.push(s);
            }
            start = end;
        }
    }
    let rest = text[start..].trim();
    if !rest.is_empty() {
        out.push(rest);
    }
    out
}

/// Whisper's repetition loop: the same sentence over and over inside a segment, and the same
/// segment again and again. Keeps the first of each run; texts under `REPEAT_MIN_CHARS` stay.
pub(crate) fn drop_repeats(segments: Vec<Segment>) -> Vec<Segment> {
    let mut kept: Vec<Segment> = Vec::new();
    let mut recent: Vec<String> = Vec::new();
    for mut seg in segments {
        let mut text_parts: Vec<&str> = Vec::new();
        let all = sentences(&seg.text);
        let mut i = 0;
        while i < all.len() {
            let norm = normalize(all[i]);
            let mut run = 1;
            while i + run < all.len() && normalize(all[i + run]) == norm {
                run += 1;
            }
            if norm.chars().count() >= REPEAT_MIN_CHARS {
                // A long sentence repeated: the first may be real, the copies are the loop.
                text_parts.push(all[i]);
            } else if run >= LOOP_RUN {
                // A short loop ("Taka igrađa." x20 in one 30 s window): none of it was said.
            } else {
                text_parts.extend(&all[i..i + run]);
            }
            i += run;
        }
        seg.text = text_parts.join(" ");
        let norm = normalize(&seg.text);
        if norm.is_empty() {
            continue;
        }
        if norm.chars().count() >= REPEAT_MIN_CHARS && recent.contains(&norm) {
            continue;
        }
        recent.push(norm);
        if recent.len() > REPEAT_WINDOW {
            recent.remove(0);
        }
        kept.push(seg);
    }
    kept
}

/// A short loop split over many small segments ("Taka igrađa." in 12 segments within 3 minutes,
/// 2026-11-23): back-to-back segments that are nothing but one short sentence, each within
/// `SPLIT_LOOP_GAP_S` of the last, are dropped together once the sentence appears
/// `SPLIT_LOOP_MIN` times in total. A few honest "Da." replies stay.
pub(crate) fn drop_split_loops(segments: Vec<Segment>) -> Vec<Segment> {
    // The single short sentence a segment consists of (repeated or not), if that is all it is.
    fn only_short(seg: &Segment) -> Option<(String, usize)> {
        let all = sentences(&seg.text);
        let first = normalize(all.first()?);
        if first.is_empty() || first.chars().count() >= REPEAT_MIN_CHARS {
            return None;
        }
        all.iter().all(|s| normalize(s) == first).then_some((first, all.len()))
    }
    let mut drop = vec![false; segments.len()];
    let mut i = 0;
    while i < segments.len() {
        let Some((norm, count)) = only_short(&segments[i]) else {
            i += 1;
            continue;
        };
        let (mut j, mut total) = (i + 1, count);
        while j < segments.len()
            && segments[j].start_s - segments[j - 1].end_s <= SPLIT_LOOP_GAP_S
            && only_short(&segments[j]).is_some_and(|(n, _)| n == norm)
        {
            total += only_short(&segments[j]).map_or(0, |(_, c)| c);
            j += 1;
        }
        if total >= SPLIT_LOOP_MIN {
            drop[i..j].iter_mut().for_each(|d| *d = true);
        }
        i = j;
    }
    segments
        .into_iter()
        .zip(drop)
        .filter_map(|(seg, d)| (!d).then_some(seg))
        .collect()
}

/// Load the model, run, read the segments. The context and state are dropped when this returns.
#[allow(clippy::too_many_arguments)]
fn run_whisper(
    model: &Path,
    vad_path: &str,
    audio: &[f32],
    speaker: Speaker,
    lang: Language,
    prompt: &str,
    pct: &Arc<AtomicI32>,
    abort: &Arc<AtomicBool>,
) -> Result<Vec<Segment>, AppError> {
    let ctx = load_context(model)?;
    let mut state = new_state(&ctx)?;
    decode_into(&mut state, audio, speaker, lang, prompt, vad_path, pct, abort)
}

/// Loads a Whisper model (Metal).
pub(crate) fn load_context(model: &Path) -> Result<WhisperContext, AppError> {
    WhisperContext::new_with_params(model, WhisperContextParameters::default()).map_err(|e| {
        AppError::Transcribe {
            message: format!("could not load model {}: {e}", model.display()),
        }
    })
}

pub(crate) fn new_state(ctx: &WhisperContext) -> Result<WhisperState, AppError> {
    ctx.create_state().map_err(|e| AppError::Transcribe {
        message: format!("could not create whisper state: {e}"),
    })
}

/// Runs Whisper on `audio` with an existing state and reads the segments (times relative to
/// `audio`). The post-Stop pass and the live decoder share this.
#[allow(clippy::too_many_arguments)]
pub(crate) fn decode_into(
    state: &mut WhisperState,
    audio: &[f32],
    speaker: Speaker,
    lang: Language,
    prompt: &str,
    vad_path: &str,
    pct: &Arc<AtomicI32>,
    abort: &Arc<AtomicBool>,
) -> Result<Vec<Segment>, AppError> {
    let mut params = FullParams::new(SamplingStrategy::Greedy { best_of: 1 });
    params.set_no_context(true); // meet.py condition_on_previous_text=False
    params.set_language(lang.code());
    if !prompt.is_empty() {
        params.set_initial_prompt(prompt);
    }
    params.set_vad_model_path(Some(vad_path));
    params.enable_vad(true);
    params.set_vad_params(WhisperVadParams::default());
    params.set_print_progress(false);
    params.set_print_realtime(false);
    params.set_print_special(false);
    params.set_print_timestamps(false);

    let pct = Arc::clone(pct);
    params.set_progress_callback_safe(move |p: i32| pct.store(p, Ordering::Relaxed));
    // whisper-rs 0.16 `set_abort_callback_safe` stores the closure as a `Box<dyn FnMut>` but its
    // trampoline reads that pointer as `F`. That is only sound when `F` is itself
    // `Box<dyn FnMut() -> bool>`, so name that type explicitly (a bare closure would be UB).
    let abort = Arc::clone(abort);
    let abort_cb: Box<dyn FnMut() -> bool> = Box::new(move || abort.load(Ordering::Relaxed));
    params.set_abort_callback_safe::<_, Box<dyn FnMut() -> bool>>(abort_cb);

    state.full(params, audio).map_err(|e| AppError::Transcribe {
        message: format!("transcription failed: {e}"),
    })?;

    let mut segments = Vec::new();
    for i in 0..state.full_n_segments() {
        let Some(seg) = state.get_segment(i) else {
            continue;
        };
        let text = seg
            .to_str_lossy()
            .map_err(|e| AppError::Transcribe {
                message: format!("segment {i} has no text: {e}"),
            })?
            .trim()
            .to_string();
        if text.is_empty() || seg.no_speech_probability() > NO_SPEECH_MAX {
            continue;
        }
        segments.push(Segment {
            start_s: seg.start_timestamp() as f64 / 100.0,
            end_s: seg.end_timestamp() as f64 / 100.0,
            speaker,
            text,
            voice: None,
        });
    }
    Ok(segments)
}

/// meet.py `merge`: sort by start; same speaker and gap < 2 s becomes one line.
pub fn merge(tracks: Vec<Vec<Segment>>) -> Vec<Segment> {
    let mut ordered: Vec<Segment> = tracks.into_iter().flatten().collect();
    ordered.sort_by(|a, b| a.start_s.total_cmp(&b.start_s));
    let mut merged: Vec<Segment> = Vec::new();
    for seg in ordered {
        match merged.last_mut() {
            Some(last)
                if last.speaker == seg.speaker
                    && last.voice == seg.voice
                    && seg.start_s - last.end_s < MERGE_GAP_S =>
            {
                last.end_s = seg.end_s;
                last.text = format!("{} {}", last.text, seg.text);
            }
            _ => merged.push(seg),
        }
    }
    merged
}

/// meet.py `fmt_ts`: `mm:ss`, or `h:mm:ss` from one hour. Fractions are truncated.
pub fn fmt_ts(seconds: f64) -> String {
    let total = seconds as u64;
    let (m, s) = (total / 60, total % 60);
    let (h, m) = (m / 60, m % 60);
    if h > 0 {
        format!("{h}:{m:02}:{s:02}")
    } else {
        format!("{m:02}:{s:02}")
    }
}

/// meet.py `render_transcript`: `[ts] Speaker: text` per line.
pub fn render_transcript(segments: &[Segment]) -> String {
    segments
        .iter()
        .map(|s| format!("[{}] {}: {}", fmt_ts(s.start_s), s.label(), s.text))
        .collect::<Vec<_>>()
        .join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_short_sentence_looping_inside_one_segment_is_dropped() {
        let loop_text = "Taka igrađa. ".repeat(20);
        let out = drop_repeats(vec![
            seg(0.0, 30.0, Speaker::Me, loop_text.trim()),
            seg(30.0, 32.0, Speaker::Me, "Da. Da. Da."),
            seg(32.0, 34.0, Speaker::Me, "Imamo dva dizajnera. Taka igrađa. Taka igrađa. Taka igrađa. Taka igrađa. I tri developera."),
        ]);
        let texts: Vec<&str> = out.iter().map(|s| s.text.as_str()).collect();
        assert_eq!(texts, vec!["Da. Da. Da.", "Imamo dva dizajnera. I tri developera."]);
    }

    #[test]
    fn a_short_loop_split_over_many_segments_is_dropped_but_a_few_replies_stay() {
        let mut segs = vec![seg(0.0, 2.0, Speaker::Me, "Imamo plan.")];
        for k in 0..5 {
            let t = 10.0 + k as f64 * 5.0;
            segs.push(seg(t, t + 2.0, Speaker::Me, "Taka igrađa. Taka igrađa."));
        }
        segs.push(seg(100.0, 101.0, Speaker::Me, "Da."));
        segs.push(seg(103.0, 104.0, Speaker::Me, "Da."));
        segs.push(seg(106.0, 107.0, Speaker::Me, "Da."));
        let out = drop_split_loops(segs);
        let texts: Vec<&str> = out.iter().map(|s| s.text.as_str()).collect();
        assert_eq!(texts, vec!["Imamo plan.", "Da.", "Da.", "Da."]);
    }

    /// `n` half-second windows of a sine at `amp` (0..1).
    fn tone(n: usize, amp: f32) -> Vec<f32> {
        (0..n * GATE_WINDOW).map(|i| amp * (i as f32 * 0.05).sin()).collect()
    }

    #[test]
    fn the_mic_gate_mutes_bleed_far_below_the_users_speech_and_keeps_word_edges() {
        // speech (~-17 dBFS) x4, bleed (~-50) x8, a soft word end (~-35) x1, bleed x8, speech x4
        let mut audio = [tone(4, 0.2), tone(8, 0.004), tone(1, 0.025), tone(8, 0.004), tone(4, 0.2)].concat();
        gate_quiet(&mut audio);
        let win = |k: usize| &audio[k * GATE_WINDOW..(k + 1) * GATE_WINDOW];
        assert!(win(0).iter().any(|s| *s != 0.0), "speech stays");
        assert!(win(4).iter().any(|s| *s != 0.0), "the window right after speech stays");
        assert!(win(6).iter().all(|s| *s == 0.0), "bleed is muted");
        assert!(win(12).iter().any(|s| *s != 0.0), "a soft word within 25 dB stays");
        assert!(win(24).iter().any(|s| *s != 0.0), "speech at the end stays");
    }

    #[test]
    fn the_mic_gate_leaves_a_track_with_too_little_loud_speech_alone() {
        let quiet = [tone(20, 0.004), tone(2, 0.006)].concat();
        let mut audio = quiet.clone();
        gate_quiet(&mut audio);
        assert_eq!(audio, quiet);
    }

    #[test]
    fn romanian_drift_is_dropped_but_serbian_letters_stay() {
        let out = drop_hallucinations(vec![
            seg(0.0, 2.0, Speaker::Me, "Să vă mulțumesc pentru vizionare."),
            seg(2.0, 4.0, Speaker::Me, "Tu je proceduralni svet. Da te dărbim, ti se creștiți. Čak sam ga implementirao."),
            seg(4.0, 6.0, Speaker::Others, "Šta ćeš, đak je žurio."),
        ]);
        let texts: Vec<&str> = out.iter().map(|s| s.text.as_str()).collect();
        assert_eq!(texts, vec!["Tu je proceduralni svet. Čak sam ga implementirao.", "Šta ćeš, đak je žurio."]);
    }

    #[test]
    fn known_hallucinations_are_dropped_and_real_speech_stays() {
        let out = drop_hallucinations(vec![
            seg(0.0, 2.0, Speaker::Others, "Ne znam kad se priča s njom. Hvala što pratite kanal."),
            seg(2.0, 4.0, Speaker::Me, "Reklame. Reklame."),
            seg(4.0, 6.0, Speaker::Me, "Reklame, reklami."),
            seg(6.0, 8.0, Speaker::Others, "Thank you for watching!"),
            seg(8.0, 10.0, Speaker::Me, "Treba da napravimo reklame za kampanju."),
            seg(10.0, 12.0, Speaker::Me, "Hvala na gledanju, a sad idemo na posao."),
            seg(12.0, 14.0, Speaker::Others, "Hvala što pratite."),
        ]);
        let texts: Vec<&str> = out.iter().map(|s| s.text.as_str()).collect();
        assert_eq!(
            texts,
            vec![
                "Ne znam kad se priča s njom.",
                "Treba da napravimo reklame za kampanju.",
                "Hvala na gledanju, a sad idemo na posao.",
            ],
            "only whole hallucinated sentences go; a real sentence that merely contains a phrase stays"
        );
    }

    #[test]
    fn dates_laughter_and_stretched_sounds_alone_are_dropped() {
        let out = drop_hallucinations(vec![
            seg(0.0, 1.0, Speaker::Me, "19. 11. 25"),
            seg(1.0, 2.0, Speaker::Me, "Hehehe. Hehehe."),
            seg(2.0, 3.0, Speaker::Me, "uuuu uuuu"),
            seg(3.0, 4.0, Speaker::Me, "Posebno. Hehehe. Videli smo Roblox."),
            seg(4.0, 5.0, Speaker::Me, "25."),
            seg(5.0, 6.0, Speaker::Me, "Rok je 26. 11. za pixel art."),
            seg(6.0, 7.0, Speaker::Me, "Hm, dobro."),
        ]);
        let texts: Vec<&str> = out.iter().map(|s| s.text.as_str()).collect();
        assert_eq!(
            texts,
            vec!["Posebno. Videli smo Roblox.", "25.", "Rok je 26. 11. za pixel art.", "Hm, dobro."],
            "a lone number and dates inside real sentences stay; date-only, laughter-only and sound-only go"
        );
    }

    #[test]
    fn filler_words_are_recognised_narrowly() {
        assert!(is_filler_word("hehehe"));
        assert!(is_filler_word("haha"));
        assert!(is_filler_word("uuuu"));
        assert!(is_filler_word("mmm"));
        assert!(!is_filler_word("he"));
        assert!(!is_filler_word("hehe1"));
        assert!(!is_filler_word("hajde"));
        assert!(!is_filler_word("ooo1"));
    }

    #[test]
    fn a_phrase_prefix_inside_a_longer_word_is_not_a_hallucination() {
        assert!(!is_hallucination("Reklamacija je stigla."));
        assert!(is_hallucination("Hvala što pratite kanal!"));
        assert!(!is_hallucination(""));
    }

    fn seg(start_s: f64, end_s: f64, speaker: Speaker, text: &str) -> Segment {
        Segment {
            start_s,
            end_s,
            speaker,
            text: text.to_string(),
            voice: None,
        }
    }

    #[test]
    fn a_separated_voice_is_labelled_osoba_n_and_others_stay_oni() {
        let mut two = seg(5.0, 6.0, Speaker::Others, "Zdravo");
        two.voice = Some(2);
        let mut me = seg(7.0, 8.0, Speaker::Me, "Cao");
        me.voice = Some(3); // never happens, but Ja must stay Ja
        let lines = render_transcript(&[two, seg(0.0, 1.0, Speaker::Others, "Hej"), me]);
        assert_eq!(lines, "[00:05] Osoba 2: Zdravo\n[00:00] Oni: Hej\n[00:07] Ja: Cao");
    }

    #[test]
    fn merge_does_not_join_lines_of_different_voices() {
        let mut a = seg(0.0, 1.0, Speaker::Others, "a");
        a.voice = Some(1);
        let mut b = seg(1.2, 2.0, Speaker::Others, "b");
        b.voice = Some(2);
        let mut c = seg(2.2, 3.0, Speaker::Others, "c");
        c.voice = Some(2);
        let out = merge(vec![vec![a, b, c]]);
        assert_eq!(out.len(), 2);
        assert_eq!((out[1].voice, out[1].text.as_str()), (Some(2), "b c"));
    }

    #[test]
    fn silence_is_detected_by_peak() {
        assert!(is_silent(&[]));
        assert!(is_silent(&[0.0; 16_000]));
        assert!(is_silent(&[0.001, -0.002, 0.0029]));
        assert!(!is_silent(&[0.0, 0.0, 0.01]));
    }

    #[test]
    fn repetition_loop_inside_a_segment_is_collapsed() {
        let loop_text = "Zvog iskustva rada i kolega koju čude? ".repeat(8);
        let out = drop_repeats(vec![seg(0.0, 9.0, Speaker::Me, loop_text.trim())]);
        assert_eq!(out.len(), 1);
        assert_eq!(out[0].text, "Zvog iskustva rada i kolega koju čude?");
    }

    #[test]
    fn repeated_segments_are_dropped_but_short_replies_stay() {
        let line = "Marko šalje ponudu do petka.";
        let out = drop_repeats(vec![
            seg(0.0, 1.0, Speaker::Me, line),
            seg(1.0, 2.0, Speaker::Me, "Da."),
            seg(2.0, 3.0, Speaker::Me, "Da."),
            seg(3.0, 4.0, Speaker::Me, line),
            seg(4.0, 5.0, Speaker::Me, "Nešto sasvim novo ovde."),
        ]);
        let texts: Vec<_> = out.iter().map(|s| s.text.as_str()).collect();
        assert_eq!(texts, [line, "Da.", "Da.", "Nešto sasvim novo ovde."]);
    }

    #[test]
    fn a_sentence_that_returns_after_three_other_segments_is_kept() {
        let line = "Marko šalje ponudu do petka.";
        let out = drop_repeats(vec![
            seg(0.0, 1.0, Speaker::Me, line),
            seg(1.0, 2.0, Speaker::Me, "Prva druga stvar ovde."),
            seg(2.0, 3.0, Speaker::Me, "Treća stvar sasvim drugačija."),
            seg(3.0, 4.0, Speaker::Me, "Četvrta stvar opet drugačija."),
            seg(4.0, 5.0, Speaker::Me, line),
        ]);
        assert_eq!(out.len(), 5);
    }

    #[test]
    fn fmt_ts_minutes_and_hours() {
        assert_eq!(fmt_ts(0.0), "00:00");
        assert_eq!(fmt_ts(59.9), "00:59");
        assert_eq!(fmt_ts(61.0), "01:01");
        assert_eq!(fmt_ts(3599.0), "59:59");
        assert_eq!(fmt_ts(3600.0), "1:00:00");
        assert_eq!(fmt_ts(3725.5), "1:02:05");
        assert_eq!(fmt_ts(36000.0), "10:00:00");
    }

    #[test]
    fn merge_sorts_across_tracks() {
        let me = vec![seg(5.0, 6.0, Speaker::Me, "dva")];
        let them = vec![seg(0.0, 1.0, Speaker::Others, "jedan")];
        let out = merge(vec![me, them]);
        assert_eq!(out.len(), 2);
        assert_eq!(out[0].text, "jedan");
        assert_eq!(out[1].text, "dva");
    }

    #[test]
    fn merge_joins_same_speaker_under_two_seconds() {
        let me = vec![
            seg(0.0, 1.0, Speaker::Me, "a"),
            seg(2.9, 4.0, Speaker::Me, "b"),
            seg(6.0, 7.0, Speaker::Me, "c"), // gap 2.0 exactly: not joined
        ];
        let out = merge(vec![me]);
        assert_eq!(out.len(), 2);
        assert_eq!(out[0], seg(0.0, 4.0, Speaker::Me, "a b"));
        assert_eq!(out[1].text, "c");
    }

    #[test]
    fn merge_does_not_join_across_speakers_and_chains_back_to_last_line() {
        let me = vec![seg(0.0, 1.0, Speaker::Me, "a"), seg(3.0, 4.0, Speaker::Me, "c")];
        let them = vec![seg(1.5, 2.5, Speaker::Others, "b")];
        let out = merge(vec![me, them]);
        // Me, Others, Me: the interleaved speaker breaks the join, as in meet.py.
        let texts: Vec<_> = out.iter().map(|s| s.text.as_str()).collect();
        assert_eq!(texts, ["a", "b", "c"]);
    }

    #[test]
    fn merge_of_nothing_is_empty() {
        assert!(merge(vec![vec![], vec![]]).is_empty());
    }

    #[test]
    fn render_transcript_lines() {
        let segs = vec![
            seg(0.0, 1.0, Speaker::Others, "Zdravo"),
            seg(65.0, 70.0, Speaker::Me, "Cao"),
        ];
        assert_eq!(render_transcript(&segs), "[00:00] Oni: Zdravo\n[01:05] Ja: Cao");
        assert_eq!(render_transcript(&[]), "");
    }

    #[test]
    fn prompt_uses_base_and_vocabulary() {
        let v = vec!["Muninn".to_string(), " GrowthQ ".to_string(), String::new()];
        assert_eq!(
            build_prompt(Language::En, &v),
            "A work meeting about software, clients and deadlines. Muninn, GrowthQ"
        );
        assert_eq!(build_prompt(Language::Auto, &v), "Muninn, GrowthQ");
        assert_eq!(build_prompt(Language::Auto, &[]), "");
        assert!(build_prompt(Language::Sr, &[]).starts_with("Sastanak na srpskom"));
    }

    #[test]
    fn prompt_vocabulary_is_capped_at_word_boundaries() {
        let v: Vec<String> = (0..200).map(|i| format!("rec{i:03}")).collect();
        let p = build_prompt(Language::Auto, &v);
        assert!(p.chars().count() <= VOCABULARY_MAX_CHARS);
        assert!(p.ends_with(|c: char| c.is_ascii_digit()), "cut mid-separator: {p:?}");
        // Whole words only: every piece is a full "recNNN".
        assert!(p.split(", ").all(|w| w.len() == 6));
    }

    #[test]
    fn term_count_matches_what_build_prompt_keeps() {
        let long_first = vec!["x".repeat(VOCABULARY_MAX_CHARS + 1), "kratko".to_owned()];
        let lists: Vec<Vec<String>> = vec![
            vec![],
            vec!["Muninn".into()],
            vec!["Đorđe".into(), "šljivovica".into(), "Čačak".into(), "ćevapi".into()],
            (0..200).map(|i| format!("rec{i:03}")).collect(),
            (0..120).map(|i| format!("šđčćž{i:03}")).collect(),
            vec![" a ".into(), String::new(), "b".into()],
            long_first.clone(),
        ];
        for list in &lists {
            let n = transcription_term_count(list);
            let kept: Vec<&str> = list.iter().map(|w| w.trim()).filter(|w| !w.is_empty()).take(n).collect();
            // build_prompt (no base) is exactly the kept terms joined, so n is what it keeps.
            assert_eq!(build_prompt(Language::Auto, list), kept.join(", "));
        }
        assert_eq!(transcription_term_count(&long_first), 0, "a first term over the budget ends the list");
        assert_eq!(transcription_term_count(&[]), 0);
        let rec: Vec<String> = (0..200).map(|i| format!("rec{i:03}")).collect();
        assert!(transcription_term_count(&rec) < 200 && transcription_term_count(&rec) > 0);
    }

    #[test]
    fn prompt_has_no_nul_and_never_ends_with_a_separator() {
        for lang in [Language::Auto, Language::Sr, Language::En] {
            for list in [
                vec![],
                vec!["Mu\0ninn".to_owned(), "GrowthQ".to_owned()],
                (0..200).map(|i| format!("rec{i:03}")).collect(),
                vec!["x".repeat(VOCABULARY_MAX_CHARS + 1)],
            ] {
                let p = build_prompt(lang, &list);
                assert!(!p.contains('\0'), "{p:?}");
                assert!(!p.ends_with(',') && !p.ends_with(' '), "{p:?}");
            }
        }
        // An empty list never makes a bare separator.
        assert_eq!(build_prompt(Language::Auto, &[String::new(), "  ".to_owned()]), "");
    }

    /// Benchmark, needs the models in the app data folder and a recording; skipped otherwise.
    /// Run: `cargo test --manifest-path src-tauri/Cargo.toml bench_transcribe -- --ignored --nocapture`
    /// Real mic WAV through the gate + filters: `MUNINN_ME_WAV=<path> cargo test --release --lib
    /// real_me_wav -- --ignored --nocapture` (2026-11-23: the 16:00-27:00 excerpt of the 19:57 call).
    #[test]
    #[ignore = "needs the real models and a recorded WAV"]
    fn real_me_wav_prints_segments() {
        let home = std::path::PathBuf::from(std::env::var("HOME").unwrap());
        let models = home.join("Library/Application Support/com.growthqlab.muninn/models");
        let wav = std::path::PathBuf::from(std::env::var("MUNINN_ME_WAV").expect("set MUNINN_ME_WAV"));
        let segs = transcribe_track(
            &models.join(crate::models::TURBO.name),
            &models.join(crate::models::VAD.name),
            &wav,
            Speaker::Me,
            Language::Sr,
            &[],
            |_| {},
            &AtomicBool::new(false),
        )
        .expect("transcribe");
        for s in &segs {
            println!("[{:05.1}] {}", s.start_s, s.text);
        }
        println!("{} segments", segs.len());
    }

    #[test]
    #[ignore]
    fn bench_transcribe() {
        let Some(home) = std::env::var_os("HOME").map(std::path::PathBuf::from) else {
            println!("skip: HOME not set");
            return;
        };
        let models = home.join("Library/Application Support/com.growthqlab.muninn/models");
        let model = models.join(crate::models::TURBO.name);
        let vad = models.join(crate::models::VAD.name);
        if !model.exists() || !vad.exists() {
            println!("skip: model files missing in {}", models.display());
            return;
        }
        let raw = home.join("Meetings/raw");
        let newest = std::fs::read_dir(&raw)
            .into_iter()
            .flatten()
            .flatten()
            .map(|e| e.path())
            .filter(|p| {
                p.file_name()
                    .and_then(|n| n.to_str())
                    .is_some_and(|n| n.ends_with("_them.wav"))
            })
            .max_by_key(|p| std::fs::metadata(p).and_then(|m| m.modified()).ok());
        let Some(wav) = newest else {
            println!("skip: no *_them.wav in {}", raw.display());
            return;
        };
        let audio_s = hound::WavReader::open(&wav)
            .map(|r| f64::from(r.duration()) / f64::from(r.spec().sample_rate))
            .expect("read wav header");
        let cancel = AtomicBool::new(false);
        let t0 = std::time::Instant::now();
        let segs = transcribe_track(
            &model,
            &vad,
            &wav,
            Speaker::Others,
            Language::Sr,
            &[],
            |p| println!("progress {p}%"),
            &cancel,
        )
        .expect("transcribe");
        let wall = t0.elapsed().as_secs_f64();
        println!(
            "{}: audio {audio_s:.1} s, wall {wall:.1} s, real-time factor {:.2}x, {} segments",
            wav.display(),
            audio_s / wall,
            segs.len()
        );
    }
}
