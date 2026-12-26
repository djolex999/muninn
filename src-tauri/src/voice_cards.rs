//! The "Who was that?" card (spec 2026-12-26): which voices of a note still need a name, a few
//! seconds of each to recognize them by, and names to pick from. Naming itself is
//! `commands::rename_voice`. Everything stays on this computer.
//!
//! Clips are cut by the note's own transcript times from the raw recording, so notes made before
//! this card work too.

use std::path::Path;

use rusqlite::Connection;
use serde::Serialize;
use specta::Type;
use tauri::{AppHandle, State};

use crate::error::AppError;
use crate::labels::{is_voice_label, stored_voice_label};
use crate::notes::{self, Note};
use crate::state::AppState;
use crate::voice_store::{self, NoteVoices, Store};

/// A voice that said fewer words than this is not asked about: hard to recognize, little to gain.
const MIN_WORDS: usize = 40;
/// A clip is a line of at least this many words and seconds...
const CLIP_MIN_WORDS: usize = 5;
const CLIP_MIN_S: f64 = 3.0;
/// ...played for at most this long.
const CLIP_MAX_S: f64 = 6.0;
const CLIPS: usize = 3;
const QUOTE_CHARS: usize = 90;
const SUGGESTIONS: usize = 3;
/// Usual speaking pace, for "about 12 min" (line times are too coarse to add up).
const WORDS_PER_S: f64 = 2.5;

#[derive(Debug, Clone, PartialEq, Serialize, Type)]
pub struct VoiceCard {
    /// As the note writes it: `Osoba 3` or `Person 3`.
    pub label: String,
    pub seconds: u32,
    /// The words of each clip, best clip first; its place is the `n` of `voice_clip`.
    pub clips: Vec<String>,
    /// Names to offer as buttons, the likeliest first. Hints: nothing is renamed without a click.
    pub suggestions: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Type)]
pub struct VoiceCards {
    /// The one who talked most first.
    pub cards: Vec<VoiceCard>,
    /// Everyone known, to complete the name while typing.
    pub known: Vec<String>,
    /// Why there is nothing to play; the card still names by the quote.
    pub no_audio: Option<String>,
}

struct Line {
    start_s: f64,
    /// Until the next line starts; `None` for the last one.
    len_s: Option<f64>,
    speaker: String,
    text: String,
}

impl Line {
    fn words(&self) -> usize {
        self.text.split_whitespace().count()
    }

    fn clip_s(&self) -> f64 {
        self.len_s.unwrap_or(CLIP_MAX_S).min(CLIP_MAX_S)
    }
}

fn seconds_of(ts: &str) -> Option<f64> {
    ts.split(':').try_fold(0u32, |all, part| Some(all * 60 + part.parse::<u32>().ok()?)).map(f64::from)
}

fn lines_of(transcript: &str) -> Vec<Line> {
    let mut lines: Vec<Line> = crate::meetings::parse_transcript(transcript)
        .into_iter()
        .filter_map(|l| Some(Line { start_s: seconds_of(&l.ts)?, len_s: None, speaker: l.speaker, text: l.text }))
        .collect();
    for i in 1..lines.len() {
        lines[i - 1].len_s = Some((lines[i].start_s - lines[i - 1].start_s).max(0.0));
    }
    lines
}

/// The lines worth playing for `label`, best first.
fn clips_of<'a>(lines: &'a [Line], label: &str) -> Vec<&'a Line> {
    let mut own: Vec<&Line> = lines
        .iter()
        .filter(|l| l.speaker == label && l.words() >= CLIP_MIN_WORDS && l.clip_s() >= CLIP_MIN_S)
        .collect();
    own.sort_by(|a, b| b.clip_s().total_cmp(&a.clip_s()).then(b.words().cmp(&a.words())));
    own.truncate(CLIPS);
    own
}

fn quote(text: &str) -> String {
    match text.char_indices().nth(QUOTE_CHARS) {
        Some((cut, _)) => format!("{}…", text[..cut].trim_end()),
        None => text.to_owned(),
    }
}

fn cards_in(note: &Note, saved: &NoteVoices, store: &Store, me: &str) -> Vec<VoiceCard> {
    let lines = lines_of(&note.transcript);
    let people = &note.meta.people;
    let mut asked: Vec<(usize, u8, String)> = saved
        .voices
        .iter()
        .filter(|(_, v)| !v.skipped && is_voice_label(&v.label))
        .filter_map(|(n, v)| {
            let label = voice_store::label_in_note(people, &v.label);
            let words = lines.iter().filter(|l| l.speaker == label).map(Line::words).sum();
            Some((words, n.parse().ok()?, label))
        })
        .filter(|(words, _, _)| *words >= MIN_WORDS)
        .collect();
    asked.sort_by(|a, b| b.0.cmp(&a.0).then(a.1.cmp(&b.1)));

    let matches = voice_store::suggestions_for_note(store, &note.meta.id, saved);
    let taken = |name: &str| people.iter().any(|p| p.to_lowercase() == name.to_lowercase());
    // With one guest and one voice left there is nobody else it could be.
    let guests = crate::live::ask::without_self(note.meta.invited.clone(), me);
    let unnamed = people.iter().filter(|p| is_voice_label(p)).count();
    let lone_guest = (guests.len() == 1 && unnamed == 1).then(|| guests[0].clone());
    asked
        .iter()
        .map(|(words, n, label)| {
            let mut suggestions: Vec<String> = Vec::new();
            let offered = matches
                .iter()
                .find(|m| m.voice == *n)
                .map(|m| m.name.clone())
                .into_iter()
                .chain(notes::name_given_to(&note.summary_md, label))
                .chain(lone_guest.clone());
            for name in offered {
                if !taken(&name) && !suggestions.iter().any(|s| s.to_lowercase() == name.to_lowercase()) {
                    suggestions.push(name);
                }
            }
            suggestions.truncate(SUGGESTIONS);
            VoiceCard {
                label: label.clone(),
                seconds: (*words as f64 / WORDS_PER_S) as u32,
                clips: clips_of(&lines, label).iter().map(|l| quote(&l.text)).collect(),
                suggestions,
            }
        })
        .collect()
}

/// Everyone named in any note, for completing a name.
fn known_names(conn: &Connection) -> Result<Vec<String>, AppError> {
    let err = |e: rusqlite::Error| AppError::Internal { message: format!("index: {e}") };
    let mut st = conn.prepare("SELECT DISTINCT name FROM note_people ORDER BY name COLLATE NOCASE").map_err(err)?;
    let names = st.query_map([], |r| r.get::<_, String>(0)).map_err(err)?.collect::<Result<Vec<_>, _>>().map_err(err)?;
    Ok(names.into_iter().filter(|n| !is_voice_label(n)).collect())
}

/// The others' track of the note, or why there is none.
fn their_wav(note: &Note) -> Result<std::path::PathBuf, String> {
    let missing = if note.meta.audio_deleted { "the audio was deleted" } else { "the recording was not found" };
    crate::meetings::parse_date(&note.meta.date)
        .and_then(|d| crate::pipeline::find_raw_wavs(&crate::capture::session::raw_dir().ok()?, d))
        .map(|(_, them)| them)
        .filter(|p| p.is_file())
        .ok_or_else(|| missing.to_owned())
}

/// `len_s` seconds of a mono 16-bit WAV as a WAV file of its own, shorter when it ends before.
fn cut(wav: &Path, start_s: f64, len_s: f64) -> Result<Vec<u8>, AppError> {
    let err = |e: hound::Error| AppError::io(format!("{}: {e}", wav.display()));
    let mut reader = hound::WavReader::open(wav).map_err(err)?;
    let spec = reader.spec();
    if spec.channels != 1 || spec.bits_per_sample != 16 || spec.sample_format != hound::SampleFormat::Int {
        return Err(AppError::io(format!("{}: expected mono 16-bit PCM", wav.display())));
    }
    let rate = f64::from(spec.sample_rate);
    let from = (start_s * rate) as u32;
    if from >= reader.duration() {
        return Err(AppError::io("the recording ends before this line"));
    }
    reader.seek(from).map_err(|e| AppError::io(format!("{}: {e}", wav.display())))?;
    let mut out = std::io::Cursor::new(Vec::new());
    let mut writer = hound::WavWriter::new(&mut out, spec).map_err(err)?;
    for sample in reader.samples::<i16>().take((len_s * rate) as usize) {
        // A torn last block is the end of the recording.
        let Ok(sample) = sample else { break };
        writer.write_sample(sample).map_err(err)?;
    }
    writer.finalize().map_err(err)?;
    Ok(out.into_inner())
}

fn read_in_folder(dir: &Path, note_path: &str) -> Result<Note, AppError> {
    notes::read_note(&crate::huginn::note_inside(dir, Path::new(note_path))?)
}

/// The voices of a note that still need a name. Empty when there are none.
#[tauri::command]
#[specta::specta]
pub async fn voice_cards(app: AppHandle, state: State<'_, AppState>, note_path: String) -> Result<VoiceCards, AppError> {
    let settings = state.settings_snapshot();
    let dir = settings.notes_dir()?;
    crate::meetings::blocking(move || {
        let note = read_in_folder(&dir, &note_path)?;
        let none = VoiceCards { cards: Vec::new(), known: Vec::new(), no_audio: None };
        let Some(saved) = voice_store::read_note_voices(&voice_store::sidecar_dir(&app)?, &note.meta.id) else {
            return Ok(none);
        };
        // A broken voices.json only costs the suggestions here; remembering reports it.
        let store = Store::load(&voice_store::store_path(&app)?).unwrap_or_default();
        let cards = cards_in(&note, &saved, &store, &settings.user_name);
        if cards.is_empty() {
            return Ok(none);
        }
        let mut known = known_names(&crate::queries::open_index(&app)?)?;
        for name in note.meta.invited.iter().cloned().chain(store.names()) {
            if !known.iter().any(|k| k.to_lowercase() == name.to_lowercase()) {
                known.push(name);
            }
        }
        Ok(VoiceCards { cards, known, no_audio: their_wav(&note).err() })
    })
    .await
}

/// Clip `n` of a voice as a base64 WAV of at most `CLIP_MAX_S`. Never while something listens to the
/// system audio, a recording or Watch mode: the clip would end up in it. (The card also stops a
/// clip that is playing when one starts.)
#[tauri::command]
#[specta::specta]
pub async fn voice_clip(
    app: AppHandle,
    state: State<'_, AppState>,
    note_path: String,
    label: String,
    n: u32,
) -> Result<String, AppError> {
    if state.busy.is_set() || state.recording.lock().map_or(true, |r| r.is_some()) {
        return Err(AppError::Note { message: "not while recording: it would end up in the call".to_owned() });
    }
    if crate::watch::is_on(&app) {
        return Err(AppError::Note { message: "not while Watch mode is on: it would end up in a saved moment".to_owned() });
    }
    let dir = state.settings_snapshot().notes_dir()?;
    crate::meetings::blocking(move || {
        let note = read_in_folder(&dir, &note_path)?;
        let wav = their_wav(&note).map_err(|message| AppError::Note { message })?;
        let lines = lines_of(&note.transcript);
        let clip = clips_of(&lines, &label)
            .get(n as usize)
            .map(|l| (l.start_s, l.clip_s()))
            .ok_or_else(|| AppError::Note { message: format!("nothing to play for {label}") })?;
        Ok(crate::moment::base64_encode(&cut(&wav, clip.0, clip.1)?))
    })
    .await
}

/// "Skip": these voices of the note are not asked about again. They can still be named.
#[tauri::command]
#[specta::specta]
pub async fn skip_voices(
    app: AppHandle,
    state: State<'_, AppState>,
    note_path: String,
    labels: Vec<String>,
) -> Result<(), AppError> {
    let dir = state.settings_snapshot().notes_dir()?;
    crate::meetings::blocking(move || {
        let note = read_in_folder(&dir, &note_path)?;
        let labels: Vec<String> = labels.iter().map(|l| stored_voice_label(l)).collect();
        voice_store::skip(&voice_store::sidecar_dir(&app)?, &note.meta.id, &labels)
    })
    .await
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::notes::NoteMeta;
    use std::collections::BTreeMap;

    const LONG: &str = "jedan dva tri četiri pet šest sedam osam devet deset jedan dva tri četiri pet šest sedam osam devet deset";

    fn note(people: &[&str], summary: &str, transcript: &str) -> Note {
        let started = chrono::DateTime::parse_from_rfc3339("2026-12-20T10:00:00+01:00").unwrap();
        let mut meta = NoteMeta::meeting("T", started, 12, "sr", Some("claude"), false);
        meta.people = people.iter().map(|p| (*p).to_owned()).collect();
        notes::parse_note(&notes::render_note(&meta, summary, transcript)).unwrap()
    }

    fn voices(numbers: &[u8]) -> NoteVoices {
        NoteVoices::from_fingerprints(&numbers.iter().map(|n| (*n, vec![f32::from(*n), 1.0])).collect::<BTreeMap<_, _>>())
    }

    #[test]
    fn unnamed_voices_with_enough_words_are_asked_about_most_talkative_first() {
        let t = format!(
            "[00:00] Osoba 1: {LONG} {LONG}\n[00:20] Osoba 2: {LONG} {LONG} {LONG}\n[00:50] Osoba 3: kratko\n[00:52] Nevena: {LONG} {LONG}\n[01:10] Osoba 5: {LONG} {LONG}"
        );
        let n = note(&["Ja", "Osoba 1", "Osoba 2", "Osoba 3", "Nevena", "Osoba 5"], "X", &t);
        let mut saved = voices(&[1, 2, 3, 4, 5]);
        saved.voices.get_mut("4").unwrap().label = "Nevena".to_owned();
        saved.voices.get_mut("5").unwrap().skipped = true;
        let cards = cards_in(&n, &saved, &Store::default(), "");
        assert_eq!(cards.iter().map(|c| c.label.as_str()).collect::<Vec<_>>(), ["Osoba 2", "Osoba 1"]);
        assert_eq!(cards[0].seconds, 24, "60 words");
        assert!(cards[0].clips[0].ends_with('…') && cards[0].suggestions.is_empty());
    }

    #[test]
    fn clips_are_the_longest_lines_capped_at_six_seconds() {
        let t = "[00:00] Osoba 1: jedan dva tri četiri pet\n[00:04] Osoba 2: a\n[00:05] Osoba 1: samo četiri reči ovde\n[00:15] Ja: b\n\
                 [00:16] Osoba 1: jedan dva tri četiri pet šest\n[00:40] Osoba 1: jedan dva tri četiri pet\n[00:42] Ja: c\n[1:00:00] Osoba 1: poslednja linija ima pet reči";
        let lines = lines_of(t);
        let got: Vec<(f64, f64)> = clips_of(&lines, "Osoba 1").iter().map(|l| (l.start_s, l.clip_s())).collect();
        // 24 s and the last line are cut to 6 s; 4 words and 2 s are out.
        assert_eq!(got, [(16.0, 6.0), (3600.0, 6.0), (0.0, 4.0)]);
    }

    #[test]
    fn person_and_osoba_labels_give_the_same_cards() {
        let t = format!("[00:00] Person 3: {LONG} {LONG}\n[00:20] Me: a");
        let cards = cards_in(&note(&["Me", "Person 3"], "X", &t), &voices(&[3]), &Store::default(), "");
        assert_eq!(cards.len(), 1);
        assert_eq!((cards[0].label.as_str(), cards[0].clips.len()), ("Person 3", 1));
    }

    #[test]
    fn suggestions_come_from_the_voice_then_the_summary_then_a_lone_guest() {
        let t = format!("[00:00] Osoba 1: {LONG} {LONG}\n[00:20] Osoba 2: {LONG} {LONG}");
        let summary = "## Akcije\n- [ ] Petar Ilić (Osoba 1): poslati\n";
        let mut store = Store::default();
        store.remember("Marko", "other", 9, vec![1.0, 1.0]);
        let two = cards_in(&note(&["Ja", "Osoba 1", "Osoba 2"], summary, &t), &voices(&[1, 2]), &store, "");
        let of = |cards: &[VoiceCard], l: &str| cards.iter().find(|c| c.label == l).unwrap().suggestions.clone();
        assert_eq!(of(&two, "Osoba 1"), ["Marko", "Petar Ilić"]);

        let mut n = note(&["Ja", "Osoba 1"], "X", &t);
        n.meta.invited = vec!["Djole Marković".to_owned(), "Ana Ilić".to_owned()];
        assert_eq!(of(&cards_in(&n, &voices(&[1]), &Store::default(), "Djole"), "Osoba 1"), ["Ana Ilić"]);
        n.meta.people.push("Osoba 2".to_owned());
        assert!(of(&cards_in(&n, &voices(&[1]), &Store::default(), "Djole"), "Osoba 1").is_empty(), "two voices, one guest: no guess");
    }

    #[test]
    fn a_clip_past_the_end_of_the_recording_is_shorter_not_an_error() {
        let dir = crate::index::tests::temp_dir("voice-clip");
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("a_them.wav");
        let spec = hound::WavSpec { channels: 1, sample_rate: 16_000, bits_per_sample: 16, sample_format: hound::SampleFormat::Int };
        let mut w = hound::WavWriter::create(&path, spec).unwrap();
        for i in 0..32_000 {
            w.write_sample((i % 100) as i16).unwrap();
        }
        w.finalize().unwrap();
        let len = |start: f64, s: f64| cut(&path, start, s).map(|b| hound::WavReader::new(std::io::Cursor::new(b)).unwrap().duration());
        assert_eq!(len(0.5, 1.0).unwrap(), 16_000);
        assert_eq!(len(1.0, 6.0).unwrap(), 16_000);
        assert!(len(2.0, 1.0).is_err());
        let cut_at = cut(&path, 0.5, 1.0).unwrap();
        assert_eq!(hound::WavReader::new(std::io::Cursor::new(cut_at)).unwrap().samples::<i16>().next().unwrap().unwrap(), 0);
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
