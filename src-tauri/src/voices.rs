//! Tells the other voices on the system-audio ("Oni") track apart: Osoba 1, Osoba 2, ... (M15).
//!
//! Muninn side, no LLM, nothing leaves the Mac: local speaker diarization with sherpa-onnx
//! (pyannote segmentation + a wespeaker embedding, then clustering). Any failure, a missing model
//! or fewer than two voices gives `None`, and the transcript keeps today's "Oni".

use std::path::Path;

use sherpa_onnx::{
    OfflineSpeakerDiarization, OfflineSpeakerDiarizationConfig, OfflineSpeakerSegmentationModelConfig,
    OfflineSpeakerSegmentationPyannoteModelConfig, SpeakerEmbeddingExtractorConfig,
};

use crate::models::{self, EMBEDDING, SEGMENTATION};
use crate::transcribe::{Segment, Speaker};

/// Clustering threshold passed to sherpa-onnx with `num_clusters = -1` (number of voices
/// unknown). Lower splits voices more eagerly (more people, a risk of one person split in two);
/// higher merges more (a risk of two people becoming one). 0.5 is sherpa-onnx's own default.
/// Tuned 2026-11-23 on the 41-min 19:57 call (5 other people): 0.5 gave 9 voices in the note,
/// 0.55 gave 5, 0.6 and 0.65 gave 4, 0.7 gave 3 (on its first 20 min). The real-WAV test below
/// takes `MUNINN_DIARIZE_THRESHOLDS=0.5,0.55` to retune.
pub const CLUSTER_THRESHOLD: f32 = 0.55;

/// Lowest cosine between a call's voice fingerprint and a remembered person's centroid for M27 to
/// SUGGEST that name (never to rename on its own). Measured 2026-11-27 with
/// `real_wav_fingerprints_print_the_cosine_matrix` (wespeaker en VoxCeleb, Meet audio, Serbian):
/// - different people (Game Jam 19:57 vs Adapty 26.11 09:27): highest 0.852, then 0.820, 0.758;
/// - the same team on two calls (Game Jam 18:10 vs 19:57): best per row 0.926, 0.868, 0.846.
///
/// The ranges overlap, so a match is a hint for one click, and `MATCH_MARGIN` must also hold.
#[allow(dead_code)] // read by M27 (suggest_names); remove the allow then
pub const MATCH_THRESHOLD: f32 = 0.85;

/// How far the best pair must beat the runner-up (the voice's second-best name AND the name's
/// second-best voice). Measured with the same runs: the different-people 0.852 led its runner-up
/// by only 0.032; the 0.926 same-team match led by 0.058 (column) and 0.109 (row).
#[allow(dead_code)] // read by M27 (suggest_names); remove the allow then
pub const MATCH_MARGIN: f32 = 0.05;

/// Threads for segmentation and embedding. The sherpa-onnx default (1) took 7.5 min on an 18-min
/// call on 2026-11-23; Whisper is done by then, so the cores are free.
const DIARIZE_THREADS: i32 = 6;

/// One stretch of one voice, in seconds of the Oni track. `voice` is numbered from 1 in order of
/// first appearance.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct VoiceSpan {
    pub start_s: f64,
    pub end_s: f64,
    pub voice: u8,
}

/// Diarizes a 16 kHz mono WAV. `None` on any error, a missing model, a wrong sample rate, or
/// fewer than two voices. Blocking and CPU-heavy: call it from the worker thread, like Whisper.
pub fn diarize(wav_16k_mono: &Path, models_dir: &Path) -> Option<Vec<VoiceSpan>> {
    diarize_with(wav_16k_mono, models_dir, CLUSTER_THRESHOLD)
}

fn diarize_with(wav_16k_mono: &Path, models_dir: &Path, threshold: f32) -> Option<Vec<VoiceSpan>> {
    if !models::is_present(models_dir, &SEGMENTATION) || !models::is_present(models_dir, &EMBEDDING) {
        return None;
    }
    let samples = read_samples(wav_16k_mono)?;
    let config = OfflineSpeakerDiarizationConfig {
        segmentation: OfflineSpeakerSegmentationModelConfig {
            pyannote: OfflineSpeakerSegmentationPyannoteModelConfig {
                model: Some(models_dir.join(SEGMENTATION.name).to_string_lossy().into_owned()),
                ..Default::default()
            },
            num_threads: DIARIZE_THREADS,
            ..Default::default()
        },
        embedding: SpeakerEmbeddingExtractorConfig {
            model: Some(models_dir.join(EMBEDDING.name).to_string_lossy().into_owned()),
            num_threads: DIARIZE_THREADS,
            ..Default::default()
        },
        clustering: sherpa_onnx::FastClusteringConfig {
            num_clusters: -1,
            threshold,
            ..Default::default()
        },
        ..Default::default()
    };
    let sd = OfflineSpeakerDiarization::create(&config)?;
    if sd.sample_rate() != 16_000 {
        return None;
    }
    let result = sd.process(&samples)?;
    let raw: Vec<(f32, f32, i32)> = result
        .sort_by_start_time()
        .into_iter()
        .map(|s| (s.start, s.end, s.speaker))
        .collect();
    number_voices(&raw)
}

/// The whole WAV as f32, only when it is 16 kHz mono 16-bit PCM (what the recorder writes).
fn read_samples(wav: &Path) -> Option<Vec<f32>> {
    let mut reader = hound::WavReader::open(wav).ok()?;
    let spec = reader.spec();
    if spec.channels != 1
        || spec.sample_rate != 16_000
        || spec.bits_per_sample != 16
        || spec.sample_format != hound::SampleFormat::Int
    {
        return None;
    }
    reader
        .samples::<i16>()
        .map(|s| s.ok().map(|v| f32::from(v) / 32768.0))
        .collect()
}

/// Raw `(start, end, speaker id)` triples to spans with voices numbered from 1 in order of first
/// appearance. `None` for fewer than two distinct voices (nothing to tell apart), or more than
/// 255 (cannot happen on a real call).
fn number_voices(raw: &[(f32, f32, i32)]) -> Option<Vec<VoiceSpan>> {
    let mut sorted = raw.to_vec();
    sorted.sort_by(|a, b| a.0.total_cmp(&b.0));
    let mut ids: Vec<i32> = Vec::new();
    let mut spans = Vec::with_capacity(sorted.len());
    for (start, end, id) in sorted {
        let at = match ids.iter().position(|&known| known == id) {
            Some(at) => at,
            None => {
                ids.push(id);
                ids.len() - 1
            }
        };
        spans.push(VoiceSpan {
            start_s: f64::from(start),
            end_s: f64::from(end),
            voice: u8::try_from(at + 1).ok()?,
        });
    }
    (ids.len() >= 2).then_some(spans)
}

/// Each `Speaker::Others` segment gets the voice with the largest total time overlap with it;
/// ties go to the voice whose overlapping span comes first. No overlap leaves it `None`. Other
/// speakers are never touched.
pub fn assign_voices(segments: &mut [Segment], spans: &[VoiceSpan]) {
    for seg in segments.iter_mut().filter(|s| s.speaker == Speaker::Others) {
        // (voice, total overlap), in the order the voices first overlap this segment.
        let mut totals: Vec<(u8, f64)> = Vec::new();
        for span in spans {
            let overlap = seg.end_s.min(span.end_s) - seg.start_s.max(span.start_s);
            if overlap <= 0.0 {
                continue;
            }
            match totals.iter_mut().find(|(voice, _)| *voice == span.voice) {
                Some((_, sum)) => *sum += overlap,
                None => totals.push((span.voice, overlap)),
            }
        }
        let mut best: Option<(u8, f64)> = None;
        for (voice, sum) in totals {
            if best.is_none_or(|(_, top)| sum > top) {
                best = Some((voice, sum));
            }
        }
        seg.voice = best.map(|(voice, _)| voice);
    }
}

/// The pipeline's entry: runs `assign_voices` with the spans of one diarization, `None` meaning
/// it did not run or failed. Leaves every line as it was when there were no spans, or when fewer
/// than two voices ended up on a line (one lone "Osoba 1" next to "Oni" would only confuse).
pub fn apply(segments: &mut [Segment], spans: Option<&[VoiceSpan]>) {
    let Some(spans) = spans else { return };
    assign_voices(segments, spans);
    if voices_in(segments).len() < 2 {
        for seg in segments.iter_mut() {
            seg.voice = None;
        }
    }
}

/// The distinct voices on the segments, ascending.
pub fn voices_in(segments: &[Segment]) -> Vec<u8> {
    let mut found: Vec<u8> = segments.iter().filter_map(|s| s.voice).collect();
    found.sort_unstable();
    found.dedup();
    found
}

/// The note's `people` list: `Ja`, then `Osoba N` for every voice on a line. `None` when there
/// are none (the note keeps today's list).
pub fn people(segments: &[Segment]) -> Option<Vec<String>> {
    let voices = voices_in(segments);
    if voices.is_empty() {
        return None;
    }
    let mut people = vec![Speaker::Me.label().to_owned()];
    people.extend(voices.iter().map(|n| format!("Osoba {n}")));
    Some(people)
}

// ---------- fingerprints (M26) ----------

/// Spans shorter than this are left out of a fingerprint: too little voice for wespeaker.
pub const FINGERPRINT_MIN_SPAN_S: f64 = 1.5;
/// At most this much audio per voice goes into its fingerprint (longest spans first).
pub const FINGERPRINT_MAX_S: f64 = 60.0;

/// The spans of `voice` a fingerprint is made from: those of at least `FINGERPRINT_MIN_SPAN_S`,
/// longest first, until `FINGERPRINT_MAX_S` in total. The span that would cross the cap is cut to
/// what is left (kept only if that is still long enough). Empty: the voice gets no fingerprint.
pub fn fingerprint_spans(spans: &[VoiceSpan], voice: u8) -> Vec<VoiceSpan> {
    let mut own: Vec<VoiceSpan> = spans
        .iter()
        .filter(|s| s.voice == voice && s.end_s - s.start_s >= FINGERPRINT_MIN_SPAN_S)
        .copied()
        .collect();
    own.sort_by(|a, b| (b.end_s - b.start_s).total_cmp(&(a.end_s - a.start_s)));
    let mut picked = Vec::new();
    let mut total = 0.0;
    for s in own {
        let left = FINGERPRINT_MAX_S - total;
        if left < FINGERPRINT_MIN_SPAN_S {
            break;
        }
        let len = (s.end_s - s.start_s).min(left);
        picked.push(VoiceSpan { end_s: s.start_s + len, ..s });
        total += len;
    }
    picked
}

/// The mean of `vectors`, scaled to unit length. `None` for no vectors, vectors of different
/// lengths, or a zero mean.
pub fn mean_normalized(vectors: &[Vec<f32>]) -> Option<Vec<f32>> {
    let dim = vectors.first()?.len();
    if dim == 0 || vectors.iter().any(|v| v.len() != dim) {
        return None;
    }
    let mut mean = vec![0.0f32; dim];
    for v in vectors {
        for (m, x) in mean.iter_mut().zip(v) {
            *m += x;
        }
    }
    let norm = mean.iter().map(|x| x * x).sum::<f32>().sqrt();
    if !norm.is_finite() || norm <= f32::EPSILON {
        return None;
    }
    Some(mean.into_iter().map(|x| x / norm).collect())
}

/// Cosine similarity of two vectors; 0 for different lengths or a zero vector.
#[allow(dead_code)] // M27 matches new voices with it; the real-WAV test prints it today.
pub fn cosine(a: &[f32], b: &[f32]) -> f32 {
    if a.len() != b.len() || a.is_empty() {
        return 0.0;
    }
    let dot: f32 = a.iter().zip(b).map(|(x, y)| x * y).sum();
    let na = a.iter().map(|x| x * x).sum::<f32>().sqrt();
    let nb = b.iter().map(|x| x * x).sum::<f32>().sqrt();
    if na <= f32::EPSILON || nb <= f32::EPSILON {
        return 0.0;
    }
    dot / (na * nb)
}

/// One fingerprint per voice in `voices` (the ones `apply` kept): a wespeaker embedding per
/// selected span (`fingerprint_spans`), averaged and normalized. A voice without a usable span is
/// left out. `None` when the model is missing, the WAV is unreadable or no voice got one. Blocking
/// and CPU-heavy, like `diarize`.
pub fn fingerprints(
    wav_16k_mono: &Path,
    models_dir: &Path,
    spans: &[VoiceSpan],
    voices: &[u8],
) -> Option<std::collections::BTreeMap<u8, Vec<f32>>> {
    if voices.is_empty() || !models::is_present(models_dir, &EMBEDDING) {
        return None;
    }
    let samples = read_samples(wav_16k_mono)?;
    let extractor = sherpa_onnx::SpeakerEmbeddingExtractor::create(&SpeakerEmbeddingExtractorConfig {
        model: Some(models_dir.join(EMBEDDING.name).to_string_lossy().into_owned()),
        num_threads: DIARIZE_THREADS,
        ..Default::default()
    })?;
    let mut out = std::collections::BTreeMap::new();
    for &voice in voices {
        let embeddings: Vec<Vec<f32>> = fingerprint_spans(spans, voice)
            .iter()
            .filter_map(|s| {
                let from = ((s.start_s * 16_000.0) as usize).min(samples.len());
                let to = ((s.end_s * 16_000.0) as usize).min(samples.len());
                let chunk = samples.get(from..to).filter(|c| !c.is_empty())?;
                let stream = extractor.create_stream()?;
                stream.accept_waveform(16_000, chunk);
                stream.input_finished();
                if !extractor.is_ready(&stream) {
                    return None;
                }
                extractor.compute(&stream)
            })
            .collect();
        if let Some(fp) = mean_normalized(&embeddings) {
            out.insert(voice, fp);
        }
    }
    (!out.is_empty()).then_some(out)
}

#[cfg(test)]
mod tests {
    /// Real run on a recorded Oni WAV: `MUNINN_DIARIZE_WAV=<path> cargo test --release real_wav -- --ignored --nocapture`.
    #[test]
    #[ignore = "needs the real models and a recorded WAV"]
    fn real_wav_diarization_prints_voices() {
        let wav = std::env::var("MUNINN_DIARIZE_WAV").expect("set MUNINN_DIARIZE_WAV");
        let models = dirs_models();
        let thresholds = std::env::var("MUNINN_DIARIZE_THRESHOLDS").unwrap_or_else(|_| CLUSTER_THRESHOLD.to_string());
        for th in thresholds.split(',').map(|t| t.trim().parse::<f32>().expect("threshold")) {
        let t = std::time::Instant::now();
        let spans = super::diarize_with(std::path::Path::new(&wav), &models, th);
        print!("threshold {th}: ");
        let secs = t.elapsed().as_secs_f32();
        match spans {
            None => println!("no result (None) in {secs:.1}s"),
            Some(s) => {
                let mut per: std::collections::BTreeMap<u8, f64> = Default::default();
                for v in &s { *per.entry(v.voice).or_default() += v.end_s - v.start_s; }
                println!("{} spans, {} voices in {secs:.1}s; seconds per voice: {per:?}", s.len(), per.len());
            }
        }
        }
    }

    fn dirs_models() -> std::path::PathBuf {
        let home = std::env::var("HOME").unwrap();
        std::path::PathBuf::from(home).join("Library/Application Support/com.growthqlab.muninn/models")
    }

    use super::*;

    fn span(start_s: f64, end_s: f64, voice: u8) -> VoiceSpan {
        VoiceSpan { start_s, end_s, voice }
    }

    fn line(start_s: f64, end_s: f64, speaker: Speaker) -> Segment {
        Segment { start_s, end_s, speaker, text: "x".to_owned(), voice: None }
    }

    #[test]
    fn the_voice_with_the_largest_overlap_wins() {
        let mut segs = vec![line(0.0, 10.0, Speaker::Others)];
        // Voice 1 covers 3 s, voice 2 covers 6 s of the line.
        assign_voices(&mut segs, &[span(0.0, 3.0, 1), span(3.0, 9.0, 2)]);
        assert_eq!(segs[0].voice, Some(2));
    }

    #[test]
    fn overlap_is_summed_per_voice_across_spans() {
        let mut segs = vec![line(0.0, 10.0, Speaker::Others)];
        // Voice 1 speaks twice (2 + 2 = 4 s), voice 2 once (3 s).
        assign_voices(&mut segs, &[span(0.0, 2.0, 1), span(2.0, 5.0, 2), span(6.0, 8.0, 1)]);
        assert_eq!(segs[0].voice, Some(1));
    }

    #[test]
    fn a_tie_goes_to_the_earlier_span() {
        let mut segs = vec![line(0.0, 4.0, Speaker::Others)];
        assign_voices(&mut segs, &[span(0.0, 2.0, 2), span(2.0, 4.0, 1)]);
        assert_eq!(segs[0].voice, Some(2), "voice 2 comes first in time, so it wins the tie");
    }

    #[test]
    fn no_overlap_stays_unassigned_and_touching_edges_do_not_count() {
        let mut segs = vec![line(10.0, 12.0, Speaker::Others), line(5.0, 6.0, Speaker::Others)];
        assign_voices(&mut segs, &[span(0.0, 5.0, 1), span(6.0, 8.0, 2)]);
        assert_eq!(segs[0].voice, None);
        assert_eq!(segs[1].voice, None, "5.0 to 6.0 only touches both spans");
    }

    #[test]
    fn only_the_others_track_is_touched() {
        let mut segs = vec![line(0.0, 5.0, Speaker::Me), line(0.0, 5.0, Speaker::Room)];
        assign_voices(&mut segs, &[span(0.0, 5.0, 1)]);
        assert!(segs.iter().all(|s| s.voice.is_none()));
    }

    #[test]
    fn voices_are_numbered_by_first_appearance() {
        // The library's speaker ids are arbitrary: 7 speaks first, then 3, then 7 again, then 0.
        let raw = [(5.0, 6.0, 3), (0.0, 2.0, 7), (9.0, 10.0, 7), (11.0, 12.0, 0)];
        let spans = number_voices(&raw).expect("three voices");
        let numbered: Vec<(f64, u8)> = spans.iter().map(|s| (s.start_s, s.voice)).collect();
        assert_eq!(numbered, vec![(0.0, 1), (5.0, 2), (9.0, 1), (11.0, 3)]);
    }

    #[test]
    fn fewer_than_two_voices_is_none() {
        assert_eq!(number_voices(&[]), None);
        assert_eq!(number_voices(&[(0.0, 1.0, 4), (2.0, 3.0, 4)]), None);
    }

    #[test]
    fn apply_without_spans_changes_nothing() {
        let mut segs = vec![line(0.0, 1.0, Speaker::Others)];
        let before = segs.clone();
        apply(&mut segs, None);
        assert_eq!(segs, before);
    }

    #[test]
    fn apply_drops_a_lone_voice_so_oni_is_not_mixed_with_one_osoba() {
        // Two voices found, but only voice 1 landed on a line: keep "Oni".
        let mut segs = vec![line(0.0, 2.0, Speaker::Others), line(20.0, 22.0, Speaker::Others)];
        apply(&mut segs, Some(&[span(0.0, 2.0, 1), span(5.0, 8.0, 2)]));
        assert!(segs.iter().all(|s| s.voice.is_none()));
    }

    #[test]
    fn the_people_list_is_ja_then_each_voice_on_a_line() {
        let mut segs = vec![
            line(0.0, 2.0, Speaker::Others),
            line(3.0, 5.0, Speaker::Others),
            line(6.0, 7.0, Speaker::Me),
        ];
        apply(&mut segs, Some(&[span(0.0, 2.0, 1), span(3.0, 5.0, 2)]));
        assert_eq!(people(&segs), Some(vec!["Ja".to_owned(), "Osoba 1".to_owned(), "Osoba 2".to_owned()]));
        assert_eq!(people(&[line(0.0, 1.0, Speaker::Others)]), None);
    }

    #[test]
    fn a_missing_model_or_wav_is_none_not_an_error() {
        let dir = std::env::temp_dir().join(format!("muninn-voices-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        assert_eq!(diarize(&dir.join("nope.wav"), &dir), None);
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn mean_normalized_averages_then_scales_to_unit_length() {
        let fp = mean_normalized(&[vec![3.0, 0.0], vec![1.0, 0.0], vec![2.0, 4.0]]).unwrap();
        // Mean (2, 4/3), length sqrt(4 + 16/9) = sqrt(52)/3.
        let n = (52.0f32).sqrt() / 3.0;
        assert!((fp[0] - 2.0 / n).abs() < 1e-6 && (fp[1] - (4.0 / 3.0) / n).abs() < 1e-6, "{fp:?}");
        assert!((fp.iter().map(|x| x * x).sum::<f32>() - 1.0).abs() < 1e-6);
        assert_eq!(mean_normalized(&[]), None);
        assert_eq!(mean_normalized(&[vec![1.0], vec![1.0, 2.0]]), None, "different lengths");
        assert_eq!(mean_normalized(&[vec![1.0, 0.0], vec![-1.0, 0.0]]), None, "zero mean");
    }

    #[test]
    fn cosine_on_fixed_vectors() {
        assert!((cosine(&[1.0, 0.0], &[2.0, 0.0]) - 1.0).abs() < 1e-6);
        assert!(cosine(&[1.0, 0.0], &[0.0, 3.0]).abs() < 1e-6);
        assert!((cosine(&[1.0, 0.0], &[-1.0, 0.0]) + 1.0).abs() < 1e-6);
        assert!((cosine(&[1.0, 1.0], &[1.0, 0.0]) - std::f32::consts::FRAC_1_SQRT_2).abs() < 1e-6);
        assert_eq!(cosine(&[1.0], &[1.0, 2.0]), 0.0);
        assert_eq!(cosine(&[0.0, 0.0], &[1.0, 2.0]), 0.0);
    }

    #[test]
    fn fingerprint_spans_skip_short_ones_take_longest_first_and_stop_at_60_s() {
        let spans = [
            span(0.0, 1.4, 1),    // too short
            span(2.0, 12.0, 1),   // 10 s
            span(20.0, 60.0, 1),  // 40 s
            span(80.0, 95.0, 1),  // 15 s
            span(0.0, 30.0, 2),   // another voice
        ];
        let picked = fingerprint_spans(&spans, 1);
        let got: Vec<(f64, f64)> = picked.iter().map(|s| (s.start_s, s.end_s)).collect();
        // 40 + 15 = 55 s, then the 10 s span is cut to the 5 s left.
        assert_eq!(got, vec![(20.0, 60.0), (80.0, 95.0), (2.0, 7.0)]);
        let short = fingerprint_spans(&[span(0.0, 1.5, 4), span(5.0, 6.0, 4)], 4);
        assert_eq!(short.len(), 1, "exactly 1.5 s counts");
        let total: f64 = picked.iter().map(|s| s.end_s - s.start_s).sum();
        assert!((total - FINGERPRINT_MAX_S).abs() < 1e-9);
        assert!(fingerprint_spans(&[span(0.0, 1.0, 3)], 3).is_empty(), "no span of 1.5 s, no fingerprint");
        // Room left below 1.5 s is not filled with a sliver.
        let near = [span(0.0, 59.0, 1), span(100.0, 110.0, 1)];
        assert_eq!(fingerprint_spans(&near, 1).len(), 1);
    }

    #[test]
    fn fingerprints_without_a_model_are_none() {
        let dir = std::env::temp_dir().join(format!("muninn-fp-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        assert_eq!(fingerprints(&dir.join("nope.wav"), &dir, &[span(0.0, 5.0, 1)], &[1]), None);
        std::fs::remove_dir_all(&dir).ok();
    }

    /// Fingerprints of two calls, for tuning M27's match threshold (lesson L16):
    /// `MUNINN_VOICES_A=<them.wav> MUNINN_VOICES_B=<them.wav> cargo test --release --manifest-path src-tauri/Cargo.toml real_wav_fingerprints -- --ignored --nocapture`.
    /// Models come from the app's models folder (or `MUNINN_VOICES_MODELS`).
    #[test]
    #[ignore = "needs the real models and two recorded WAVs"]
    fn real_wav_fingerprints_print_the_cosine_matrix() {
        let models = std::env::var("MUNINN_VOICES_MODELS").map_or_else(|_| dirs_models(), std::path::PathBuf::from);
        let run = |var: &str| {
            let wav = std::env::var(var).unwrap_or_else(|_| panic!("set {var}"));
            let wav = std::path::PathBuf::from(wav);
            let t = std::time::Instant::now();
            let spans = diarize(&wav, &models).unwrap_or_else(|| panic!("{var}: diarization gave no voices"));
            let diarize_s = t.elapsed().as_secs_f32();
            let mut voices: Vec<u8> = spans.iter().map(|s| s.voice).collect();
            voices.sort_unstable();
            voices.dedup();
            let t = std::time::Instant::now();
            let fps = fingerprints(&wav, &models, &spans, &voices).unwrap_or_default();
            println!("{var}: {} (diarize {diarize_s:.1}s, fingerprints {:.1}s)", wav.display(), t.elapsed().as_secs_f32());
            for v in &voices {
                let secs: f64 = spans.iter().filter(|s| s.voice == *v).map(|s| s.end_s - s.start_s).sum();
                let used: f64 = fingerprint_spans(&spans, *v).iter().map(|s| s.end_s - s.start_s).sum();
                let has = if fps.contains_key(v) { "fingerprint" } else { "NO fingerprint" };
                println!("  {var} Osoba {v}: {secs:7.1}s spoken, {used:5.1}s used, {has}");
            }
            fps
        };
        let a = run("MUNINN_VOICES_A");
        let b = run("MUNINN_VOICES_B");
        println!("\ncosine A (rows) x B (columns):");
        print!("{:>10}", "");
        for vb in b.keys() {
            print!("{:>10}", format!("B{vb}"));
        }
        println!();
        for (va, fa) in &a {
            print!("{:>10}", format!("A{va}"));
            for fb in b.values() {
                print!("{:>10.3}", cosine(fa, fb));
            }
            println!();
        }
    }

    /// Needs the two diarization models in `MUNINN_VOICES_MODELS` and a real call recording in
    /// `MUNINN_VOICES_WAV` (16 kHz mono). Run with:
    /// `MUNINN_VOICES_MODELS=<dir> MUNINN_VOICES_WAV=<file> cargo test --manifest-path src-tauri/Cargo.toml -- --ignored --nocapture real_diarization`
    #[test]
    #[ignore = "needs the real diarization models and a real recording"]
    fn real_diarization_finds_voices() {
        let models = std::env::var("MUNINN_VOICES_MODELS").expect("MUNINN_VOICES_MODELS");
        let wav = std::env::var("MUNINN_VOICES_WAV").expect("MUNINN_VOICES_WAV");
        let spans = diarize(Path::new(&wav), Path::new(&models)).expect("two or more voices");
        let count = spans.iter().map(|s| s.voice).max().unwrap_or(0);
        eprintln!("{} spans, {count} voices (threshold {CLUSTER_THRESHOLD})", spans.len());
        assert!(count >= 2);
    }
}
