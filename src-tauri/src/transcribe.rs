//! Transcription of one recorded track with whisper-rs, plus the merge of both tracks into a
//! speaker-labelled transcript. `merge`, `fmt_ts` and `render_transcript` are ports of meet.py.

use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicI32, Ordering};
use std::sync::Arc;
use std::time::Duration;

use serde::{Deserialize, Serialize};
use specta::Type;
use whisper_rs::{
    FullParams, SamplingStrategy, WhisperContext, WhisperContextParameters, WhisperState,
    WhisperVadContext, WhisperVadContextParams, WhisperVadParams,
};

use crate::error::AppError;
use crate::labels::Labels;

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
    /// The transcript label in a note's label set: `Osoba N` / `Person N` for a separated voice,
    /// else `Ja`, `Oni`, `Govornik` or `Me`, `Them`, `Speaker`.
    pub fn label_in(&self, labels: Labels) -> String {
        match (self.speaker, self.voice) {
            (Speaker::Others, Some(n)) => labels.person(usize::from(n)),
            (Speaker::Me, _) => labels.me().to_owned(),
            (Speaker::Others, _) => labels.them().to_owned(),
            (Speaker::Room, _) => labels.room().to_owned(),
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
/// Only the speech Silero VAD finds is decoded (`speech_only`); segment times are mapped back to
/// the original audio (`to_original`).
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
        boost_quiet(&mut audio);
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
    let raw = outcome.map_err(|_| AppError::Transcribe {
        message: "transcription worker panicked".into(),
    })??;
    // The pieces by the whole segment they came from, kept for after the filters.
    let cuts: Cuts = raw
        .iter()
        .filter(|r| !r.pieces.is_empty())
        .map(|r| ((r.seg.start_s.to_bits(), r.seg.end_s.to_bits()), (r.seg.text.clone(), r.pieces.clone())))
        .collect();
    let segments = drop_split_loops(drop_repeats(drop_hallucinations(keep_speech(raw))));
    Ok(ekavianize_segments(cut_at_pauses(segments, &cuts), lang))
}

/// Seconds of speech Whisper listens to when it detects the language (its own window is 30 s).
pub(crate) const DETECT_SPEECH_S: f64 = 30.0;

/// Share of Serbian (with Croatian and Bosnian) from which a call is not English. Measured
/// 2026-12-26 with `real_folder_language` on 19 calls, 30 s windows: at most 0.01 on the 6 English
/// ones, at least 0.15 on the 13 Serbian ones (that one had English at 0.66).
/// Live asks earlier. Right with 0.1 on 1, 3, 5 and 10 s of speech from the same calls: Serbian 71%,
/// 88%, 99%, 100%, English 90%, 95%, 93%, 95%; no other limit from 0.05 to 0.3 did better overall.
const SERBIAN_MIN_SHARE: f32 = 0.1;

/// Serbian, Croatian and Bosnian are one language to Whisper's detector and to Muninn: all three
/// get the Serbian note words. A top guess outside those and English also gets Serbian: a short or
/// noisy opening often scores as Polish or Russian, and a Serbian call decoded as English is lost.
/// So does any real trace of Serbian: a Serbian call can open with more English than Serbian.
fn language_from_probs(probs: &[(&str, f32)]) -> Language {
    let share = |codes: &[&str]| -> f32 { probs.iter().filter(|(c, _)| codes.contains(c)).map(|(_, p)| p).sum() };
    let top = probs.iter().max_by(|a, b| a.1.total_cmp(&b.1)).map(|(c, _)| *c);
    let third = top.is_some_and(|c| !["sr", "hr", "bs", "en"].contains(&c));
    if third || share(&["sr", "hr", "bs"]) >= SERBIAN_MIN_SHARE {
        Language::Sr
    } else {
        Language::En
    }
}

/// What `Language::Auto` means for this call: Whisper's language detection on the first 30 s of
/// speech on the first of `tracks` that has any, `None` when none does. Run once per job, the
/// others' track first, so the note's words, ekavian rewriting and summary follow the real language.
pub fn detect_language(model: &Path, vad: &Path, tracks: &[(&Path, Speaker)]) -> Result<Option<Language>, AppError> {
    for (wav, speaker) in tracks {
        if let Some(lang) = track_language(model, vad, wav, *speaker)? {
            return Ok(Some(lang));
        }
    }
    Ok(None)
}

fn track_language(model: &Path, vad: &Path, wav: &Path, speaker: Speaker) -> Result<Option<Language>, AppError> {
    let mut audio = read_track(wav)?;
    if is_silent(&audio) {
        return Ok(None);
    }
    // As `transcribe_track` hears it: a very quiet mic has no speech for the VAD otherwise.
    if speaker == Speaker::Me {
        boost_quiet(&mut audio);
        gate_quiet(&mut audio);
    }
    let vad_path = vad.to_str().ok_or_else(|| AppError::Transcribe {
        message: format!("VAD path is not valid UTF-8: {}", vad.display()),
    })?;
    let mut vad = load_vad(vad_path)?;
    let (mut speech, _) = speech_only(&mut vad, &audio)?;
    drop(audio);
    speech.truncate((DETECT_SPEECH_S * SAMPLE_RATE) as usize);
    if speech.is_empty() {
        return Ok(None);
    }
    let ctx = load_context(model)?;
    language_of(&mut new_state(&ctx)?, &speech).map(Some)
}

/// The speech in `audio`, spliced together.
pub(crate) fn speech_in(vad: &mut WhisperVadContext, audio: &[f32]) -> Result<Vec<f32>, AppError> {
    speech_only(vad, audio).map(|(speech, _)| speech)
}

/// Serbian or English for up to `DETECT_SPEECH_S` of speech. The live decoder uses it too.
pub(crate) fn language_of(state: &mut WhisperState, speech: &[f32]) -> Result<Language, AppError> {
    let failed = |e: whisper_rs::WhisperError| AppError::Transcribe {
        message: format!("language detection failed: {e}"),
    };
    state.pcm_to_mel(speech, 4).map_err(failed)?;
    let (_, probs) = state.lang_detect(0, 4).map_err(failed)?;
    let named: Vec<(&str, f32)> = probs
        .iter()
        .enumerate()
        .filter_map(|(id, p)| whisper_rs::get_lang_str(id as i32).map(|code| (code, *p)))
        .collect();
    Ok(language_from_probs(&named))
}

/// A whole segment's (start, end) bits → its text and its pieces (start, end, text).
type Cuts = std::collections::HashMap<(u64, u64), (String, Vec<(f64, f64, String)>)>;

/// Swaps in the pieces of every segment the filters left exactly as Whisper wrote it; a segment
/// a filter changed stays whole. The repeat filter then runs once more over the pieces.
fn cut_at_pauses(
    segments: Vec<Segment>,
    cuts: &Cuts,
) -> Vec<Segment> {
    let mut cut_any = false;
    let out: Vec<Segment> = segments
        .into_iter()
        .flat_map(|seg| match cuts.get(&(seg.start_s.to_bits(), seg.end_s.to_bits())) {
            Some((text, pieces)) if *text == seg.text => {
                cut_any = true;
                pieces
                    .iter()
                    .map(|(start_s, end_s, text)| Segment { start_s: *start_s, end_s: *end_s, text: text.clone(), ..seg.clone() })
                    .collect()
            }
            _ => vec![seg],
        })
        .collect();
    if cut_any { drop_repeats(out) } else { out }
}

/// Normalises ijekavian words to ekavian in every segment unless the call is English.
fn ekavianize_segments(mut segments: Vec<Segment>, lang: Language) -> Vec<Segment> {
    if lang != Language::En {
        for segment in &mut segments {
            segment.text = crate::ekavian::ekavianize(&segment.text);
        }
    }
    segments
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

/// dBFS of each `GATE_WINDOW` window (RMS).
fn window_dbs(audio: &[f32]) -> Vec<f32> {
    audio
        .chunks(GATE_WINDOW)
        .map(|w| {
            let rms = (w.iter().map(|s| s * s).sum::<f32>() / w.len() as f32).sqrt();
            20.0 * rms.max(1e-9).log10()
        })
        .collect()
}

/// The track's loud level: the 95th percentile of its window levels. `None` for no audio.
fn loud_level_db(dbs: &[f32]) -> Option<f32> {
    if dbs.is_empty() {
        return None;
    }
    let mut sorted = dbs.to_vec();
    sorted.sort_by(f32::total_cmp);
    Some(sorted[(sorted.len() - 1) * 95 / 100])
}

/// A mic track whose loud level is under this was recorded with the input turned far down.
const BOOST_BELOW_DB: f32 = -30.0;
/// Under this there is no speech to raise, only the noise floor: left alone.
const BOOST_FLOOR_DB: f32 = -70.0;
/// Where a quiet track's loud level is brought to (normal speech on this Mac sits near -17).
const BOOST_TARGET_DB: f32 = -20.0;
/// Never more gain than this.
const BOOST_MAX_DB: f32 = 40.0;

/// Raises a mic track that was recorded far too quietly, before the gate and VAD see it.
///
/// 2026-11-26 09:27 interview on the built-in mic (no AirPods): the whole input sat ~35 dB low
/// (loud level -53 dBFS, the user's answers no louder than the speaker bleed), so Silero VAD
/// dropped every answer. Measured on the WAV, see tasks/lessons.md. The gain is one constant for
/// the whole track, so the gate after it still judges the track against itself.
fn boost_quiet(audio: &mut [f32]) {
    let Some(reference) = loud_level_db(&window_dbs(audio)) else {
        return;
    };
    if !(BOOST_FLOOR_DB..BOOST_BELOW_DB).contains(&reference) {
        return;
    }
    let gain = 10f32.powf((BOOST_TARGET_DB - reference).min(BOOST_MAX_DB) / 20.0);
    for s in audio.iter_mut() {
        *s = (*s * gain).clamp(-1.0, 1.0);
    }
}

/// Mutes the quiet stretches of the mic track before Whisper sees them.
///
/// 2026-11-23 19:57 call: while the others talked for 8 minutes, the mic held only -48 to -74 dBFS
/// of room noise and speaker bleed (the user's speech sits near -17). Silero VAD let that
/// speech-like murmur through and Whisper looped "Taka igrađa." 374 times. The threshold is
/// relative to the track's own speech, so a quiet mic is judged against itself; one window either
/// side of a loud one is kept so word endings survive.
fn gate_quiet(audio: &mut [f32]) {
    let dbs = window_dbs(audio);
    let Some(reference) = loud_level_db(&dbs) else {
        return;
    };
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
) -> Result<Vec<RawSegment>, AppError> {
    let ctx = load_context(model)?;
    let mut state = new_state(&ctx)?;
    let mut vad = load_vad(vad_path)?;
    decode_raw(&mut state, &mut vad, audio, speaker, lang, prompt, pct, abort, true)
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

/// Loads the Silero VAD model; the live decoder keeps one for the whole call.
pub(crate) fn load_vad(vad_path: &str) -> Result<WhisperVadContext, AppError> {
    WhisperVadContext::new(vad_path, WhisperVadContextParams::default()).map_err(|e| AppError::Transcribe {
        message: format!("could not load VAD model {vad_path}: {e}"),
    })
}

/// Runs Whisper on the speech in `audio` with an existing state and reads the segments (times
/// relative to `audio`), without the ones Whisper rates as not speech. The post-Stop pass and
/// the live decoder share this.
#[allow(clippy::too_many_arguments)]
pub(crate) fn decode_into(
    state: &mut WhisperState,
    vad: &mut WhisperVadContext,
    audio: &[f32],
    speaker: Speaker,
    lang: Language,
    prompt: &str,
    pct: &Arc<AtomicI32>,
    abort: &Arc<AtomicBool>,
) -> Result<Vec<Segment>, AppError> {
    decode_raw(state, vad, audio, speaker, lang, prompt, pct, abort, false).map(keep_speech)
}

/// Languages Auto may settle on (Whisper reports Serbian as hr or bs now and then).
fn detected_is_sr_or_en(state: &WhisperState) -> bool {
    matches!(whisper_rs::get_lang_str(state.full_lang_id_from_state()), Some("sr" | "hr" | "bs" | "en"))
}

fn run_full(
    state: &mut WhisperState,
    speech: &[f32],
    code: Option<&str>,
    prompt: &str,
    pct: &Arc<AtomicI32>,
    abort: &Arc<AtomicBool>,
    split_gaps: bool,
) -> Result<(), AppError> {
    let mut params = FullParams::new(SamplingStrategy::Greedy { best_of: 1 });
    params.set_no_context(true); // meet.py condition_on_previous_text=False
    params.set_language(code);
    if !prompt.is_empty() {
        params.set_initial_prompt(prompt);
    }
    params.set_print_progress(false);
    params.set_print_realtime(false);
    params.set_print_special(false);
    params.set_print_timestamps(false);
    params.set_token_timestamps(split_gaps);

    let pct = Arc::clone(pct);
    params.set_progress_callback_safe(move |p: i32| pct.store(p, Ordering::Relaxed));
    // whisper-rs 0.16 `set_abort_callback_safe` stores the closure as a `Box<dyn FnMut>` but its
    // trampoline reads that pointer as `F`. That is only sound when `F` is itself
    // `Box<dyn FnMut() -> bool>`, so name that type explicitly (a bare closure would be UB).
    let abort = Arc::clone(abort);
    let abort_cb: Box<dyn FnMut() -> bool> = Box::new(move || abort.load(Ordering::Relaxed));
    params.set_abort_callback_safe::<_, Box<dyn FnMut() -> bool>>(abort_cb);

    state.full(params, speech).map_err(|e| AppError::Transcribe {
        message: format!("transcription failed: {e}"),
    })
}

/// `decode_into` before the no-speech filter.
#[allow(clippy::too_many_arguments)]
fn decode_raw(
    state: &mut WhisperState,
    vad: &mut WhisperVadContext,
    audio: &[f32],
    speaker: Speaker,
    lang: Language,
    prompt: &str,
    pct: &Arc<AtomicI32>,
    abort: &Arc<AtomicBool>,
    split_gaps: bool,
) -> Result<Vec<RawSegment>, AppError> {
    let (speech, spans) = speech_only(vad, audio)?;
    if speech.is_empty() {
        return Ok(Vec::new());
    }

    let mut code = lang.code();
    run_full(state, &speech, code, prompt, pct, abort, split_gaps)?;
    // Auto means Serbian or English only. On a short or noisy window Whisper guesses Polish,
    // Russian and so on: decode that window again as Serbian instead of keeping the guess.
    if code.is_none() && !detected_is_sr_or_en(state) {
        code = Some("sr");
        run_full(state, &speech, code, prompt, pct, abort, split_gaps)?;
    }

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
        let no_speech = seg.no_speech_probability();
        let pieces = if split_gaps {
            let tokens: Vec<Tok> = (0..seg.n_tokens())
                .filter_map(|t| seg.get_token(t))
                .filter_map(|tok| {
                    let data = tok.token_data();
                    let text = tok.to_bytes().ok()?.to_vec();
                    Some(Tok { text, t0: data.t0 as f64 / 100.0, t1: data.t1 as f64 / 100.0 })
                })
                .collect();
            split_at_gaps(&tokens, &spans)
        } else {
            Vec::new()
        };
        let pieces = if pieces.len() >= 2 { pieces } else { Vec::new() };
        segments.push(RawSegment {
            seg: Segment {
                start_s: to_original(seg.start_timestamp() as f64 / 100.0, &spans),
                end_s: to_original(seg.end_timestamp() as f64 / 100.0, &spans),
                speaker,
                text,
                voice: None,
            },
            no_speech,
            pieces,
        });
    }
    Ok(segments)
}

/// A pause between two speech stretches at least this long (original audio) ends a line: the
/// splice hides it from Whisper, so one segment would otherwise run across another person's turn.
const SPLIT_GAP_S: f64 = 1.0;

/// One Whisper token with its times in the spliced audio, in seconds. Bytes, not text: Whisper
/// splits a letter like "š" over two tokens, and decoding each half alone breaks it.
struct Tok {
    text: Vec<u8>,
    t0: f64,
    t1: f64,
}

/// Whisper's own markers (`[_BEG_]`, `[_TT_150]`, `<|en|>`), never words.
fn is_special_token(text: &[u8]) -> bool {
    text.starts_with(b"[_") || text.starts_with(b"<|")
}

/// Cuts one segment's tokens into (start, end, text) lines, in original-audio seconds, wherever
/// two neighbouring tokens sit in stretches at least `SPLIT_GAP_S` apart in the original audio.
/// One line back means nothing was cut and the caller keeps the segment as Whisper wrote it.
fn split_at_gaps(tokens: &[Tok], spans: &[Span]) -> Vec<(f64, f64, String)> {
    let stretch_of = |t: f64| spans.iter().rposition(|s| s.at_s <= t).unwrap_or(0);
    let mut lines: Vec<(f64, f64, Vec<u8>)> = Vec::new();
    let mut current: Option<(usize, f64, f64, Vec<u8>)> = None; // (stretch, start, end, text)
    for tok in tokens.iter().filter(|t| !is_special_token(&t.text)) {
        let at = stretch_of(tok.t0);
        let (start, end) = (to_original(tok.t0, spans), to_original(tok.t1, spans));
        current = match current.take() {
            Some((prev, from, to, mut text)) if !tok.text.starts_with(b" ") => {
                // Whisper starts every new word with a space: this is the rest of a word (or of a
                // letter), so it stays, and the cut comes at the next word.
                text.extend_from_slice(&tok.text);
                Some((prev, from, if at == prev { end } else { to }, text))
            }
            Some((prev, from, to, mut text)) => {
                let gap = spans.get(at).zip(spans.get(prev)).map_or(0.0, |(n, p)| n.orig_s - (p.orig_s + p.len_s));
                if at != prev && gap >= SPLIT_GAP_S {
                    lines.push((from, to, text));
                    Some((at, start, end, tok.text.clone()))
                } else {
                    text.extend_from_slice(&tok.text);
                    Some((at, from, end, text))
                }
            }
            None => Some((at, start, end, tok.text.clone())),
        };
    }
    lines.extend(current.map(|(_, from, to, text)| (from, to, text)));
    lines
        .into_iter()
        .map(|(from, to, text)| (from, to, String::from_utf8_lossy(&text).trim().to_owned()))
        .filter(|(_, _, text)| !text.is_empty())
        .collect()
}

/// Silence put between two speech stretches in the audio Whisper sees (whisper.cpp uses the same).
const SPEECH_GAP_S: f64 = 0.1;
/// Each stretch but the last runs on this far past its end (whisper.cpp `samples_overlap`).
const SPEECH_OVERLAP_S: f64 = 0.1;
pub(crate) const SAMPLE_RATE: f64 = 16_000.0;

/// One speech stretch: where it starts in the audio Whisper sees, where it came from, how long.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Span {
    at_s: f64,
    orig_s: f64,
    len_s: f64,
}

/// The speech in `audio` (Silero VAD), back to back with `SPEECH_GAP_S` of silence between, plus
/// where each stretch came from. Empty when there is no speech.
///
/// whisper.cpp does this only inside `whisper_full()`; whisper-rs runs `whisper_full_with_state()`,
/// which skips VAD even with `enable_vad(true)`. Without it, minutes of digital silence on the
/// others' track (nobody talking yet) went to the decoder, it wrote "Thank you." on every window
/// and carried that into the first 90 s of real speech (2026-11-26 09:27 call, 04:30-05:58).
fn speech_only(vad: &mut WhisperVadContext, audio: &[f32]) -> Result<(Vec<f32>, Vec<Span>), AppError> {
    let found = vad
        .segments_from_samples(WhisperVadParams::default(), audio)
        .map_err(|e| AppError::Transcribe {
            message: format!("voice detection failed: {e}"),
        })?;
    // VAD times are centiseconds.
    let stretches: Vec<(f64, f64)> = found.map(|s| (f64::from(s.start) / 100.0, f64::from(s.end) / 100.0)).collect();
    Ok(splice(audio, &stretches))
}

/// Cuts `stretches` (start, end in seconds) out of `audio` and joins them, `SPEECH_GAP_S` apart.
fn splice(audio: &[f32], stretches: &[(f64, f64)]) -> (Vec<f32>, Vec<Span>) {
    let to_sample = |t: f64| ((t.max(0.0) * SAMPLE_RATE) as usize).min(audio.len());
    let gap = vec![0.0; (SPEECH_GAP_S * SAMPLE_RATE) as usize];
    let mut out = Vec::new();
    let mut spans = Vec::new();
    for (i, &(start, end)) in stretches.iter().enumerate() {
        let last = i + 1 == stretches.len();
        let (a, b) = (to_sample(start), to_sample(if last { end } else { end + SPEECH_OVERLAP_S }));
        if b <= a {
            continue;
        }
        if !out.is_empty() {
            out.extend_from_slice(&gap);
        }
        spans.push(Span {
            at_s: out.len() as f64 / SAMPLE_RATE,
            orig_s: a as f64 / SAMPLE_RATE,
            len_s: (b - a) as f64 / SAMPLE_RATE,
        });
        out.extend_from_slice(&audio[a..b]);
    }
    (out, spans)
}

/// A time in the spliced audio, in the original audio. A time inside a gap maps to the end of
/// the stretch before it.
fn to_original(t: f64, spans: &[Span]) -> f64 {
    match spans.iter().rev().find(|s| s.at_s <= t) {
        Some(s) => s.orig_s + (t - s.at_s).min(s.len_s),
        None => spans.first().map_or(t, |s| s.orig_s),
    }
}

/// One segment as Whisper returned it, before any filter.
#[derive(Debug, Clone)]
struct RawSegment {
    seg: Segment,
    no_speech: f32,
    /// The segment cut at real pauses (`split_at_gaps`), or empty when it was not cut. The filters
    /// run on `seg` whole; `transcribe_track` swaps the pieces in afterwards.
    pieces: Vec<(f64, f64, String)>,
}

/// Drops empty segments and those Whisper itself rates as probably not speech.
fn keep_speech(raw: Vec<RawSegment>) -> Vec<Segment> {
    raw.into_iter()
        .filter(|r| !r.seg.text.is_empty() && r.no_speech <= NO_SPEECH_MAX)
        .map(|r| r.seg)
        .collect()
}

/// How far around a mic line the others' lines are searched for its source (s).
const BLEED_PAD_S: f64 = 3.0;
/// Mic lines with fewer words are never judged: "Makes sense." is a real reply as often as bleed.
const BLEED_MIN_WORDS: usize = 3;
/// Share of a mic line's word pairs found in the others' nearby lines that marks it as bleed.
const BLEED_PAIR_SHARE: f64 = 0.5;

/// Consecutive word pairs of a line, in `normalize` form.
fn word_pairs(text: &str) -> Vec<String> {
    let norm = normalize(text);
    let words: Vec<&str> = norm.split(' ').filter(|w| !w.is_empty()).collect();
    words.windows(2).map(|p| format!("{} {}", p[0], p[1])).collect()
}

/// Drops "Ja" lines that are the others leaking from the speakers into the mic (no headphones).
///
/// A mic line is bleed when most of its word pairs appear in an "Oni" line within `BLEED_PAD_S`
/// of it. Word pairs, not words: a real answer right after a long question shares many single
/// words with it ("I", "it's", "like") but few pairs. Seen on every call without headphones
/// (2026-11-23 18:10; 2026-11-26 09:27, where the quiet-mic boost made it every Oni sentence).
pub fn drop_bleed(tracks: Vec<Vec<Segment>>) -> Vec<Vec<Segment>> {
    let others: Vec<(f64, f64, Vec<String>)> = tracks
        .iter()
        .flatten()
        .filter(|s| s.speaker == Speaker::Others)
        .map(|s| (s.start_s, s.end_s, word_pairs(&s.text)))
        .collect();
    if others.is_empty() {
        return tracks;
    }
    let is_bleed = |seg: &Segment| {
        let pairs = word_pairs(&seg.text);
        if pairs.len() + 1 < BLEED_MIN_WORDS {
            return false;
        }
        let near: std::collections::HashSet<&str> = others
            .iter()
            .filter(|(start, end, _)| *start <= seg.end_s + BLEED_PAD_S && *end >= seg.start_s - BLEED_PAD_S)
            .flat_map(|(_, _, p)| p.iter().map(String::as_str))
            .collect();
        let found = pairs.iter().filter(|p| near.contains(p.as_str())).count();
        found as f64 / pairs.len() as f64 >= BLEED_PAIR_SHARE
    };
    tracks
        .into_iter()
        .map(|track| track.into_iter().filter(|s| s.speaker != Speaker::Me || !is_bleed(s)).collect())
        .collect()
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
    render_transcript_in(segments, Labels::Sr)
}

/// `render_transcript` in a note's label set.
pub fn render_transcript_in(segments: &[Segment], labels: Labels) -> String {
    segments
        .iter()
        .map(|s| format!("[{}] {}: {}", fmt_ts(s.start_s), s.label_in(labels), s.text))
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

    /// Loud level (p95 of half-second windows) of a track, as `gate_quiet` and `boost_quiet` see it.
    fn loud_db(audio: &[f32]) -> f32 {
        loud_level_db(&window_dbs(audio)).expect("non-empty")
    }

    #[test]
    fn a_quiet_mic_track_is_raised_to_speech_level() {
        // The 2026-11-26 09:27 interview: speech and bleed both near -53 dBFS on the built-in mic.
        let mut audio = [tone(30, 0.003), tone(10, 0.00003)].concat();
        boost_quiet(&mut audio);
        let db = loud_db(&audio);
        assert!((db - BOOST_TARGET_DB).abs() < 1.0, "loud level {db}");
    }

    fn texts(segs: &[Segment]) -> Vec<&str> {
        segs.iter().map(|s| s.text.as_str()).collect()
    }

    #[test]
    fn a_mic_line_that_repeats_the_others_nearby_is_dropped_as_bleed() {
        // 2026-11-26 09:27: the laptop speakers played the interviewer into the built-in mic.
        let others = vec![seg(
            1561.0,
            1567.0,
            Speaker::Others,
            "And then, you know, as it grows, we are going to bring those tools to the market as well.",
        )];
        let me = vec![
            seg(1561.5, 1566.0, Speaker::Me, "And then, you know, as it's growth, uh, we are going to bring those tools to the market as well."),
            seg(1597.0, 1598.0, Speaker::Me, "I would like the details in the email also."),
        ];
        let out = drop_bleed(vec![me, others]);
        assert_eq!(texts(&out[0]), vec!["I would like the details in the email also."]);
        assert_eq!(out[1].len(), 1, "the others' line itself stays");
    }

    #[test]
    fn a_real_answer_after_a_long_question_stays() {
        // Shares many single words with the question ("I", "it's", "like", "that"), few word pairs.
        let others = vec![seg(
            680.0,
            692.0,
            Speaker::Others,
            "So you like Adapty in particular, it's not that you are actively looking for new jobs? I mean, it's fine, like, I'm just asking.",
        )];
        let me = vec![seg(
            693.0,
            699.0,
            Speaker::Me,
            "Yeah, I mean, it's like we are doing similar things, I like that you explore that direction.",
        )];
        let out = drop_bleed(vec![me, others]);
        assert_eq!(out[0].len(), 1);
    }

    #[test]
    fn short_replies_and_far_away_repeats_stay() {
        let others = vec![
            seg(10.0, 11.0, Speaker::Others, "Okay, makes sense."),
            seg(100.0, 104.0, Speaker::Others, "We are going to bring those tools to the market."),
        ];
        let me = vec![
            // Two words are too few to judge: the user may well say "makes sense" too.
            seg(10.2, 11.0, Speaker::Me, "Makes sense."),
            // The same sentence a minute later is the user quoting it, not bleed.
            seg(160.0, 164.0, Speaker::Me, "We are going to bring those tools to the market."),
        ];
        let out = drop_bleed(vec![me, others]);
        assert_eq!(out[0].len(), 2);
    }

    #[test]
    fn without_an_others_track_nothing_is_dropped() {
        let me = vec![seg(0.0, 3.0, Speaker::Me, "We are going to bring those tools to the market.")];
        assert_eq!(drop_bleed(vec![me.clone()]), vec![me]);
    }

    #[test]
    fn a_normal_or_dead_mic_track_is_not_boosted() {
        let normal = tone(20, 0.2);
        let mut audio = normal.clone();
        boost_quiet(&mut audio);
        assert_eq!(audio, normal, "speech at -17 dBFS stays as it is");

        let dead = tone(20, 0.00002);
        let mut audio = dead.clone();
        boost_quiet(&mut audio);
        assert_eq!(audio, dead, "a noise floor near -97 dBFS is not turned into speech");
    }

    #[test]
    fn the_boost_is_capped_and_never_clips_past_full_scale() {
        // Loud level -63 dBFS would need 43 dB; it gets BOOST_MAX_DB. A click must not wrap.
        let mut audio = tone(20, 0.001);
        audio[100] = 0.5;
        boost_quiet(&mut audio);
        let db = loud_db(&audio);
        assert!((db - (-63.0 + BOOST_MAX_DB)).abs() < 1.0, "loud level {db}");
        assert!(audio.iter().all(|s| s.abs() <= 1.0));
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
    fn ekavianize_segments_skips_english_and_rewrites_serbian_and_auto() {
        let segs = || vec![seg(0.0, 1.0, Speaker::Me, "uvijek vidjeli")];
        assert_eq!(ekavianize_segments(segs(), Language::En)[0].text, "uvijek vidjeli");
        assert_eq!(ekavianize_segments(segs(), Language::Sr)[0].text, "uvek videli");
        assert_eq!(ekavianize_segments(segs(), Language::Auto)[0].text, "uvek videli");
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
    fn only_speech_reaches_whisper_and_times_map_back_to_the_call() {
        // 10 s of audio: speech at 4-5 s and 7-8 s, digital silence elsewhere (the others' track
        // before anyone talks, 2026-11-26).
        let mut audio = vec![0.0_f32; 160_000];
        for s in &mut audio[64_000..80_000] {
            *s = 0.5;
        }
        for s in &mut audio[112_000..128_000] {
            *s = -0.5;
        }
        let (speech, spans) = splice(&audio, &[(4.0, 5.0), (7.0, 8.0)]);
        // 1 s + 0.1 s overlap, 0.1 s gap, 1 s: the leading 4 s of silence is gone.
        assert_eq!(speech.len(), 16_000 + 1_600 + 1_600 + 16_000);
        assert!(speech[..16_000].iter().all(|&s| s == 0.5));
        assert!(speech[17_600..19_200].iter().all(|&s| s == 0.0), "gap");
        assert!(speech[19_200..].iter().all(|&s| s == -0.5));
        let near = |a: f64, b: f64| (a - b).abs() < 1e-9;
        assert!(near(to_original(0.0, &spans), 4.0));
        assert!(near(to_original(0.5, &spans), 4.5));
        assert!(near(to_original(1.15, &spans), 5.1), "inside the gap: end of the stretch before");
        assert!(near(to_original(1.2, &spans), 7.0));
        assert!(near(to_original(1.7, &spans), 7.5));
        assert!(near(to_original(99.0, &spans), 8.0), "past the end stays at the end");
    }

    #[test]
    fn no_speech_means_nothing_to_decode() {
        let (speech, spans) = splice(&vec![0.0; 16_000], &[]);
        assert!(speech.is_empty() && spans.is_empty());
        let (speech, spans) = splice(&vec![0.0; 16_000], &[(3.0, 4.0)]);
        assert!(speech.is_empty() && spans.is_empty(), "a stretch past the audio is skipped");
    }

    #[test]
    fn detected_language_picks_serbian_for_the_whole_family_and_english_otherwise() {
        assert_eq!(language_from_probs(&[("en", 0.2), ("sr", 0.4), ("hr", 0.3)]), Language::Sr);
        assert_eq!(language_from_probs(&[("en", 0.98), ("sr", 0.01), ("hr", 0.0)]), Language::En);
        // The opening of a Serbian call full of English words (2026-12-09).
        assert_eq!(language_from_probs(&[("en", 0.66), ("sr", 0.1), ("hr", 0.05)]), Language::Sr);
        assert_eq!(language_from_probs(&[("pl", 0.8), ("en", 0.1), ("sr", 0.08)]), Language::Sr);
        assert_eq!(language_from_probs(&[]), Language::En);
    }

    #[test]
    fn a_segment_across_a_real_pause_is_cut_at_the_pause() {
        // Two stretches: 0-3 s of the original, then 10-13 s (a 7 s pause), spliced 0.1 s apart.
        let spans = [Span { at_s: 0.0, orig_s: 0.0, len_s: 3.0 }, Span { at_s: 3.1, orig_s: 10.0, len_s: 3.0 }];
        let tok = |text: &str, t0: f64, t1: f64| Tok { text: text.as_bytes().to_vec(), t0, t1 };
        let tokens = [
            tok("[_BEG_]", 0.0, 0.0),
            tok(" Hello", 0.2, 0.6),
            tok(" there.", 0.6, 1.0),
            tok(" Yes", 3.2, 3.5),
            tok(" sure.", 3.5, 4.0),
        ];
        let lines = split_at_gaps(&tokens, &spans);
        let texts: Vec<&str> = lines.iter().map(|l| l.2.as_str()).collect();
        assert_eq!(texts, vec!["Hello there.", "Yes sure."]);
        assert!(lines[0].1 <= 3.0 && lines[1].0 >= 10.0, "{lines:?}");
        // A pause under SPLIT_GAP_S keeps one line.
        let close = [Span { at_s: 0.0, orig_s: 0.0, len_s: 3.0 }, Span { at_s: 3.1, orig_s: 3.5, len_s: 3.0 }];
        assert_eq!(split_at_gaps(&tokens, &close).len(), 1);
    }

    // 2026-12-22: "tako\u{fffd}\u{fffd}e" in real notes, each half of a letter decoded alone.
    #[test]
    fn a_letter_split_over_two_tokens_stays_whole_even_at_a_pause() {
        let spans = [Span { at_s: 0.0, orig_s: 0.0, len_s: 3.0 }, Span { at_s: 3.1, orig_s: 10.0, len_s: 3.0 }];
        let tok = |text: &[u8], t0: f64, t1: f64| Tok { text: text.to_vec(), t0, t1 };
        let (d1, d2) = "đ".as_bytes().split_at(1);
        let texts = |tokens: &[Tok]| split_at_gaps(tokens, &spans).into_iter().map(|l| l.2).collect::<Vec<_>>();
        let inside = [tok(b" tako", 0.2, 0.5), tok(d1, 0.5, 0.6), tok(d2, 0.6, 0.7), tok(b"e", 0.7, 0.8), tok(b" da", 3.2, 3.5)];
        assert_eq!(texts(&inside), ["takođe", "da"]);
        // The pause falls inside a word: the word is finished first, then the line ends.
        let across = [tok(b" ve", 0.2, 0.5), tok(d1, 2.9, 3.0), tok(d2, 3.2, 3.3), tok(b" da", 3.4, 3.6)];
        assert_eq!(texts(&across), ["veđ", "da"]);
        let word = [tok(" Ć".as_bytes(), 2.9, 3.0), tok(b"ao.", 3.2, 3.4), tok(b" Da", 3.5, 3.7)];
        assert_eq!(texts(&word), ["Ćao.", "Da"]);
    }

    /// `MUNINN_THEM_WAV=<wav> cargo test --release real_wav_language -- --ignored --nocapture`
    #[test]
    #[ignore = "needs the real models and a recorded WAV"]
    fn real_wav_language_is_detected() {
        let home = std::path::PathBuf::from(std::env::var("HOME").unwrap());
        let models = home.join("Library/Application Support/com.growthqlab.muninn/models");
        let wav = std::path::PathBuf::from(std::env::var("MUNINN_THEM_WAV").expect("set MUNINN_THEM_WAV"));
        let (model, vad) = crate::pipeline::locate_models(&models).expect("models");
        println!("detected: {:?}", detect_language(&model, &vad, &[(&wav, Speaker::Others)]).expect("detect"));
    }

    /// How reliable `Auto` is, on every recording of a folder: the opening as `detect_language`
    /// hears it, then 30 s of speech from a quarter, half and three quarters into the call.
    /// On calls of 8 min and more also the first 1, 3, 5 and 10 s of each, as live has at first.
    /// Prints languages and shares only:
    /// `MUNINN_WAV_DIR=~/Meetings/raw cargo test --release real_folder_language -- --ignored --nocapture`
    #[test]
    #[ignore = "needs the real models and a folder of recorded calls"]
    fn real_folder_language_by_window() {
        let home = std::path::PathBuf::from(std::env::var("HOME").unwrap());
        let models = home.join("Library/Application Support/com.growthqlab.muninn/models");
        let dir = std::env::var("MUNINN_WAV_DIR").expect("set MUNINN_WAV_DIR");
        let (model, vad) = crate::pipeline::locate_models(&models).expect("models");
        let mut vad = load_vad(vad.to_str().unwrap()).expect("vad");
        let ctx = load_context(&model).expect("model");
        let mut state = new_state(&ctx).expect("state");
        let minute = 60 * SAMPLE_RATE as usize;
        let mut wavs: Vec<_> = std::fs::read_dir(dir).unwrap().map(|e| e.unwrap().path()).filter(|p| p.extension().is_some_and(|e| e == "wav")).collect();
        wavs.sort();
        for wav in wavs {
            let Ok(audio) = read_track(&wav) else { continue };
            let name = wav.file_stem().unwrap().to_string_lossy().into_owned();
            if audio.len() < minute || is_silent(&audio) {
                continue;
            }
            for (at, from, len) in [("start", 0, 10), ("25%", audio.len() / 4, 3), ("50%", audio.len() / 2, 3), ("75%", audio.len() / 4 * 3, 3)] {
                if at != "start" && audio.len() < 8 * minute {
                    continue;
                }
                let part = &audio[from..(from + len * minute).min(audio.len())];
                let (mut speech, _) = speech_only(&mut vad, part).expect("vad");
                speech.truncate((DETECT_SPEECH_S * SAMPLE_RATE) as usize);
                if speech.is_empty() {
                    println!("RES|{name}|{at}|0|-|0|0|-");
                    continue;
                }
                let short: &[f64] = if audio.len() < 8 * minute { &[] } else { &[1.0, 3.0, 5.0, 10.0] };
                let mut lens: Vec<usize> = short.iter().map(|s| (s * SAMPLE_RATE) as usize).filter(|n| *n < speech.len()).collect();
                lens.push(speech.len());
                for n in lens {
                    state.pcm_to_mel(&speech[..n], 4).expect("mel");
                    let (_, probs) = state.lang_detect(0, 4).expect("detect");
                    let named: Vec<(&str, f32)> = probs.iter().enumerate().filter_map(|(id, p)| whisper_rs::get_lang_str(id as i32).map(|c| (c, *p))).collect();
                    let top = named.iter().max_by(|a, b| a.1.total_cmp(&b.1)).unwrap();
                    let share = |codes: &[&str]| named.iter().filter(|(c, _)| codes.contains(c)).map(|(_, p)| p).sum::<f32>();
                    println!(
                        "RES|{name}|{at}|{:.0}|{}:{:.2}|{:.2}|{:.2}|{:?}",
                        n as f64 / SAMPLE_RATE, top.0, top.1, share(&["sr", "hr", "bs"]), share(&["en"]), language_from_probs(&named)
                    );
                }
            }
        }
    }

    /// The post-Stop pass on one track, written to `MUNINN_OUT` (nothing else is touched):
    /// `MUNINN_THEM_WAV=<wav> MUNINN_OUT=<file> cargo test --release real_track_full_pass -- --ignored --nocapture`
    #[test]
    #[ignore = "needs the real models and a recorded WAV"]
    fn real_track_full_pass_writes_transcript() {
        let home = std::path::PathBuf::from(std::env::var("HOME").unwrap());
        let models = home.join("Library/Application Support/com.growthqlab.muninn/models");
        let wav = std::path::PathBuf::from(std::env::var("MUNINN_THEM_WAV").expect("set MUNINN_THEM_WAV"));
        let out = std::env::var("MUNINN_OUT").expect("set MUNINN_OUT");
        let (model, vad) = crate::pipeline::locate_models(&models).expect("models");
        let lang = match std::env::var("MUNINN_LANG").as_deref() {
            Ok("en") => Language::En,
            Ok("sr") => Language::Sr,
            _ => detect_language(&model, &vad, &[(&wav, Speaker::Others)]).expect("detect").unwrap_or(Language::Auto),
        };
        println!("language: {lang:?}");
        let cancel = AtomicBool::new(false);
        let segs = transcribe_track(&model, &vad, &wav, Speaker::Others, lang, &[], |_| {}, &cancel).expect("transcribe");
        let merged = merge(vec![segs]);
        println!("{} lines", merged.len());
        std::fs::write(out, render_transcript_in(&merged, Labels::En)).expect("write");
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
        let models = crate::paths::app_support_dir().unwrap().join("com.growthqlab.muninn/models");
        let wav = std::path::PathBuf::from(std::env::var("MUNINN_ME_WAV").expect("set MUNINN_ME_WAV"));
        let segs = transcribe_track(
            &models.join(crate::models::TURBO.name),
            &models.join(crate::models::VAD.name),
            &wav,
            Speaker::Me,
            // MUNINN_LANG=en|auto (default sr): the 2026-11-26 interview was English, app on Auto.
            match std::env::var("MUNINN_LANG").as_deref() {
                Ok("en") => Language::En,
                Ok("auto") => Language::Auto,
                _ => Language::Sr,
            },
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

    /// Both tracks of a real call through bleed removal; prints every dropped and kept mic line.
    /// `MUNINN_ME_WAV=<me> MUNINN_THEM_WAV=<them> MUNINN_LANG=auto cargo test --release --lib
    /// real_bleed -- --ignored --nocapture` (2026-11-26: the 09:27 interview, built-in mic).
    #[test]
    #[ignore = "needs the real models and a recorded call"]
    fn real_bleed_prints_dropped_and_kept_mic_lines() {
        let home = std::path::PathBuf::from(std::env::var("HOME").unwrap());
        let models = home.join("Library/Application Support/com.growthqlab.muninn/models");
        let lang = match std::env::var("MUNINN_LANG").as_deref() {
            Ok("en") => Language::En,
            Ok("auto") => Language::Auto,
            _ => Language::Sr,
        };
        let run = |var: &str, speaker| {
            let wav = std::path::PathBuf::from(std::env::var(var).expect(var));
            let (model, vad) = (models.join(crate::models::TURBO.name), models.join(crate::models::VAD.name));
            transcribe_track(&model, &vad, &wav, speaker, lang, &[], |_| {}, &AtomicBool::new(false)).expect("transcribe")
        };
        let me = run("MUNINN_ME_WAV", Speaker::Me);
        let them = run("MUNINN_THEM_WAV", Speaker::Others);
        let kept = drop_bleed(vec![me.clone(), them]).remove(0);
        for s in &me {
            let tag = if kept.contains(s) { "KEEP" } else { "DROP" };
            println!("{tag} [{}] {}", fmt_ts(s.start_s), s.text);
        }
        println!("{} mic lines, {} kept", me.len(), kept.len());
    }

    /// The others' track of a real call, filter by filter: every raw Whisper segment with its
    /// no-speech probability, then which stage drops it. `MUNINN_THEM_WAV=<them> MUNINN_LANG=auto
    /// [MUNINN_FROM=240 MUNINN_TO=420] cargo test --release --lib real_them_wav -- --ignored
    /// --nocapture` (2026-11-26: the 09:27 interview, no Oni lines 04:30-05:58 in the note).
    #[test]
    #[ignore = "needs the real models and a recorded WAV"]
    fn real_them_wav_prints_segments_per_filter() {
        let home = std::path::PathBuf::from(std::env::var("HOME").unwrap());
        let models = home.join("Library/Application Support/com.growthqlab.muninn/models");
        let wav = std::path::PathBuf::from(std::env::var("MUNINN_THEM_WAV").expect("set MUNINN_THEM_WAV"));
        let lang = match std::env::var("MUNINN_LANG").as_deref() {
            Ok("en") => Language::En,
            Ok("sr") => Language::Sr,
            _ => Language::Auto,
        };
        let env_s = |k: &str, d: f64| std::env::var(k).ok().and_then(|v| v.parse().ok()).unwrap_or(d);
        let (from, to) = (env_s("MUNINN_FROM", 0.0), env_s("MUNINN_TO", f64::MAX));
        let audio = read_track(&wav).expect("read");
        let vad = models.join(crate::models::VAD.name);
        let raw = run_whisper(
            &models.join(crate::models::TURBO.name),
            vad.to_str().unwrap(),
            &audio,
            Speaker::Others,
            lang,
            &build_prompt(lang, &[]),
            &Arc::new(AtomicI32::new(0)),
            &Arc::new(AtomicBool::new(false)),
        )
        .expect("whisper");
        let speech = keep_speech(raw.clone());
        let halluc = drop_hallucinations(speech.clone());
        let rep = drop_repeats(halluc.clone());
        let fin = drop_split_loops(rep.clone());
        let has = |v: &[Segment], s: &Segment| v.iter().any(|k| k.start_s == s.start_s);
        for r in raw.iter().filter(|r| r.seg.start_s >= from && r.seg.start_s <= to) {
            let s = &r.seg;
            let stage = if !has(&speech, s) {
                "NO_SPEECH"
            } else if !has(&halluc, s) {
                "HALLUC"
            } else if !has(&rep, s) {
                "REPEAT"
            } else if !has(&fin, s) {
                "SPLITLOOP"
            } else {
                "KEEP"
            };
            println!("{stage:9} ns={:.2} [{}-{}] {}", r.no_speech, fmt_ts(s.start_s), fmt_ts(s.end_s), s.text);
        }
        println!("{} raw, {} kept", raw.len(), fin.len());
    }

    #[test]
    #[ignore]
    fn bench_transcribe() {
        let Some(home) = crate::paths::home_dir() else {
            println!("skip: HOME not set");
            return;
        };
        let models = crate::paths::app_support_dir().unwrap().join("com.growthqlab.muninn/models");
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
