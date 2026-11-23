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
