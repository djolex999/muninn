//! Speechmatics real-time protocol, pure (spec 2026-11-25): the start and end messages, reading
//! replies, and joining the few-word finals Speechmatics sends into lines that grow.

use serde_json::{json, Value};

use super::worker::LiveLine;
use crate::transcribe::Language;

/// EU endpoint (spec: audio stays in the EU region).
pub const URL: &str = "wss://eu.rt.speechmatics.com/v2";
/// A final that starts within this many seconds of the line's end extends the line.
pub const JOIN_GAP_S: f64 = 1.5;
/// A line never runs longer than this: a monologue without pauses still gets timestamps every
/// ~20 s, and Huginn's "last 5 minutes" is never one huge line (review I1, 2026-11-26).
pub const MAX_LINE_S: f64 = 20.0;
/// Past this length, a sentence end closes the line.
const SENTENCE_LINE_S: f64 = 10.0;

/// The `StartRecognition` message, with the settings measured on 2026-11-25
/// (`research_notes/cloud_stt/README.md`). `None` for Auto: the cloud needs a language.
pub fn start_message(lang: Language) -> Option<String> {
    let language = match lang {
        Language::Sr => "hr", // Speechmatics has no Serbian; Croatian was measured
        Language::En => "en",
        Language::Auto => return None,
    };
    Some(
        json!({
            "message": "StartRecognition",
            "audio_format": {"type": "raw", "encoding": "pcm_s16le", "sample_rate": 16000},
            "transcription_config": {
                "language": language,
                "model": "enhanced",
                "enable_partials": true,
                "max_delay": 1.0,
            },
        })
        .to_string(),
    )
}

pub fn end_message(last_seq_no: u64) -> String {
    json!({"message": "EndOfStream", "last_seq_no": last_seq_no}).to_string()
}

/// One reply from Speechmatics, reduced to what live needs.
#[derive(Debug, Clone, PartialEq)]
pub enum Msg {
    Started,
    Partial { start_s: f64, end_s: f64, text: String },
    Final { start_s: f64, end_s: f64, text: String },
    AudioAdded(u64),
    EndOfTranscript,
    /// `type: reason`, never containing the key (Speechmatics does not echo it).
    Error(String),
    Other,
}

fn transcript(v: &Value) -> (f64, f64, String) {
    let md = &v["metadata"];
    (
        md["start_time"].as_f64().unwrap_or(0.0),
        md["end_time"].as_f64().unwrap_or(0.0),
        md["transcript"].as_str().unwrap_or_default().trim().to_owned(),
    )
}

pub fn parse(raw: &str) -> Msg {
    let Ok(v) = serde_json::from_str::<Value>(raw) else {
        return Msg::Other;
    };
    match v["message"].as_str().unwrap_or_default() {
        "RecognitionStarted" => Msg::Started,
        "AddPartialTranscript" => {
            let (start_s, end_s, text) = transcript(&v);
            Msg::Partial { start_s, end_s, text }
        }
        "AddTranscript" => {
            let (start_s, end_s, text) = transcript(&v);
            Msg::Final { start_s, end_s, text }
        }
        "AudioAdded" => Msg::AudioAdded(v["seq_no"].as_u64().unwrap_or(0)),
        "EndOfTranscript" => Msg::EndOfTranscript,
        "Error" => Msg::Error(format!(
            "{}: {}",
            v["type"].as_str().unwrap_or("error"),
            v["reason"].as_str().unwrap_or("no reason given")
        )),
        _ => Msg::Other,
    }
}

/// What a final did to the transcript.
#[derive(Debug, Clone, PartialEq)]
pub enum Joined {
    New(LiveLine),
    /// The line that starts at `start_ms` now reads `text` and ends at `end_ms`.
    Extended { start_ms: u32, end_ms: u32, text: String },
}

/// Joins one speaker's finals into lines.
#[derive(Debug)]
pub struct LineJoiner {
    speaker: String,
    current: Option<LiveLine>,
}

fn ms(seconds: f64) -> u32 {
    (seconds * 1000.0).round().clamp(0.0, f64::from(u32::MAX)) as u32
}

impl LineJoiner {
    pub fn new(speaker: &str) -> Self {
        Self { speaker: speaker.to_owned(), current: None }
    }

    pub fn push(&mut self, start_s: f64, end_s: f64, text: &str) -> Option<Joined> {
        let text = text.trim();
        if text.is_empty() {
            return None;
        }
        if let Some(line) = self.current.as_mut() {
            let length_s = f64::from(line.end_ms.saturating_sub(line.start_ms)) / 1000.0;
            let sentence_done = length_s >= SENTENCE_LINE_S && line.text.ends_with(['.', '?', '!', '…']);
            let room = length_s < MAX_LINE_S && !sentence_done;
            if room && start_s * 1000.0 - f64::from(line.end_ms) <= JOIN_GAP_S * 1000.0 {
                let attach = text.starts_with(|c: char| ".,?!:;…".contains(c));
                if !attach {
                    line.text.push(' ');
                }
                line.text.push_str(text);
                line.end_ms = line.end_ms.max(ms(end_s));
                return Some(Joined::Extended { start_ms: line.start_ms, end_ms: line.end_ms, text: line.text.clone() });
            }
        }
        let line = LiveLine { speaker: self.speaker.clone(), start_ms: ms(start_s), end_ms: ms(end_s), text: text.to_owned() };
        self.current = Some(line.clone());
        Some(Joined::New(line))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn start_message_maps_language() {
        let sr = start_message(Language::Sr).expect("Serbian goes to the cloud as Croatian");
        for part in [
            r#""message":"StartRecognition""#,
            r#""language":"hr""#,
            r#""model":"enhanced""#,
            r#""enable_partials":true"#,
            r#""max_delay":1.0"#,
            r#""encoding":"pcm_s16le""#,
            r#""sample_rate":16000"#,
            r#""type":"raw""#,
        ] {
            assert!(sr.contains(part), "{part} missing in {sr}");
        }
        assert!(start_message(Language::En).unwrap().contains(r#""language":"en""#));
        assert!(start_message(Language::Auto).is_none());
    }

    #[test]
    fn parse_reads_partial_final_error_and_end() {
        let partial = r#"{"message":"AddPartialTranscript","metadata":{"transcript":"Dobar","start_time":1.0,"end_time":1.4},"results":[]}"#;
        assert_eq!(parse(partial), Msg::Partial { start_s: 1.0, end_s: 1.4, text: "Dobar".into() });
        let fin = r#"{"message":"AddTranscript","metadata":{"transcript":"Dobar dan ","start_time":1.0,"end_time":1.9},"results":[]}"#;
        assert_eq!(parse(fin), Msg::Final { start_s: 1.0, end_s: 1.9, text: "Dobar dan".into() });
        assert_eq!(parse(r#"{"message":"RecognitionStarted","id":"x"}"#), Msg::Started);
        assert_eq!(parse(r#"{"message":"AudioAdded","seq_no":7}"#), Msg::AudioAdded(7));
        assert_eq!(parse(r#"{"message":"EndOfTranscript"}"#), Msg::EndOfTranscript);
        assert_eq!(
            parse(r#"{"message":"Error","type":"not_authorised","reason":"bad key"}"#),
            Msg::Error("not_authorised: bad key".into())
        );
        assert_eq!(parse(r#"{"message":"Info","type":"recognition_quality"}"#), Msg::Other);
        assert_eq!(parse("not json"), Msg::Other);
    }

    #[test]
    fn end_message_carries_last_seq_no() {
        let v: serde_json::Value = serde_json::from_str(&end_message(42)).unwrap();
        assert_eq!(v, serde_json::json!({"message": "EndOfStream", "last_seq_no": 42}));
    }

    #[test]
    fn joiner_extends_within_gap_and_starts_new_after() {
        let mut j = LineJoiner::new("Oni");
        let first = j.push(0.0, 0.8, "Dobar").unwrap();
        assert_eq!(first, Joined::New(LiveLine { speaker: "Oni".into(), start_ms: 0, end_ms: 800, text: "Dobar".into() }));
        assert_eq!(j.push(0.9, 1.4, "dan").unwrap(), Joined::Extended { start_ms: 0, end_ms: 1400, text: "Dobar dan".into() });
        match j.push(4.0, 4.5, "Ko").unwrap() {
            Joined::New(l) => assert_eq!((l.start_ms, l.text.as_str()), (4000, "Ko")),
            other => panic!("expected a new line, got {other:?}"),
        }
        assert!(j.push(4.6, 4.7, "   ").is_none(), "empty text is nothing");
    }

    #[test]
    fn a_long_monologue_is_cut_into_lines() {
        let mut j = LineJoiner::new("Oni");
        let mut news = 0;
        // 60 s of speech, a final every second, never a 1.5 s pause, no punctuation.
        for i in 0..60 {
            if let Some(Joined::New(_)) = j.push(f64::from(i), f64::from(i) + 0.9, "reč") {
                news += 1;
            }
        }
        assert!(news >= 3, "a line never runs past {MAX_LINE_S} s: got {news} lines");
    }

    #[test]
    fn a_line_ends_at_a_sentence_once_it_is_long_enough() {
        let mut j = LineJoiner::new("Ja");
        for i in 0..11 {
            j.push(f64::from(i), f64::from(i) + 0.9, "reč");
        }
        j.push(11.0, 11.5, "kraj.");
        assert!(matches!(j.push(12.0, 12.5, "Novo"), Some(Joined::New(_))), "after 10 s, a sentence end closes the line");
    }

    #[test]
    fn joiner_attaches_punctuation_without_space() {
        let mut j = LineJoiner::new("Ja");
        j.push(0.0, 0.5, "Dobar dan");
        assert_eq!(j.push(0.5, 0.5, ".").unwrap(), Joined::Extended { start_ms: 0, end_ms: 500, text: "Dobar dan.".into() });
        assert_eq!(j.push(0.6, 0.9, ", kao").unwrap(), Joined::Extended { start_ms: 0, end_ms: 900, text: "Dobar dan., kao".into() });
    }
}
