//! Remembered voices (M26). Two files under the app data dir, both biometric data that never
//! leaves this Mac (not sent to Claude, not in the note, not in the index):
//!
//! - `voices/<note id>.json`: one fingerprint per separated voice of one call, with the label the
//!   note shows for it. Keyed by the frontmatter id, so it survives a rename and a reprocess.
//! - `voices.json`: the people the user named with "Remember this voice", each with up to
//!   `MAX_SAMPLES` fingerprints. M27 matches new calls against `centroid`.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, PoisonError};

use serde::{Deserialize, Serialize};
use specta::Type;

use crate::error::AppError;
use crate::notes;
use crate::voices;

pub const VERSION: u32 = 1;
/// Fingerprints kept per remembered person; the oldest goes first.
pub const MAX_SAMPLES: usize = 20;

fn store_err(message: impl Into<String>) -> AppError {
    AppError::Internal { message: message.into() }
}

/// `<app data>/voices` (the per-call sidecars).
pub fn sidecar_dir(app: &tauri::AppHandle) -> Result<PathBuf, AppError> {
    use tauri::Manager;
    Ok(app.path().app_data_dir().map_err(AppError::io)?.join("voices"))
}

/// `<app data>/voices.json` (the remembered people).
pub fn store_path(app: &tauri::AppHandle) -> Result<PathBuf, AppError> {
    use tauri::Manager;
    Ok(app.path().app_data_dir().map_err(AppError::io)?.join("voices.json"))
}

/// Writes `value` as JSON to `path` atomically (temp file + rename), creating the folder.
fn write_json<T: Serialize>(path: &Path, value: &T) -> Result<(), AppError> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).map_err(|e| AppError::io(format!("{}: {e}", dir.display())))?;
    }
    let text = serde_json::to_string(value).map_err(|e| store_err(e.to_string()))?;
    notes::write_atomic(path, &text)
}

// ---------- one call's fingerprints ----------

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct NoteVoice {
    pub embedding: Vec<f32>,
    /// What the note calls this voice now: `Osoba 3`, or the name it was renamed to.
    pub label: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct NoteVoices {
    pub version: u32,
    /// Keyed by the voice number as text (`"3"` for Osoba 3).
    pub voices: BTreeMap<String, NoteVoice>,
}

impl NoteVoices {
    /// Fresh fingerprints of a call, labelled as the note first shows them (`Osoba N`).
    pub fn from_fingerprints(fps: &BTreeMap<u8, Vec<f32>>) -> Self {
        let voices = fps
            .iter()
            .map(|(n, e)| (n.to_string(), NoteVoice { embedding: e.clone(), label: format!("Osoba {n}") }))
            .collect();
        Self { version: VERSION, voices }
    }

    /// The voice number and fingerprint of the voice the note calls `label`.
    pub fn by_label(&self, label: &str) -> Option<(u8, &NoteVoice)> {
        self.voices
            .iter()
            .find(|(_, v)| v.label == label)
            .and_then(|(n, v)| Some((n.parse().ok()?, v)))
    }
}

/// `<dir>/<id>.json` for an id of the contract's shape; anything else (the id is hand-editable)
/// gets `None`, as for Huginn's sidecar.
fn sidecar_file(dir: &Path, id: &str) -> Option<PathBuf> {
    let ok = !id.is_empty() && id.chars().all(|c| c.is_ascii_alphanumeric() || c == '-');
    ok.then(|| dir.join(format!("{id}.json")))
}

/// The fingerprints saved for the note with this id; `None` when there are none or the file is
/// unreadable.
pub fn read_note_voices(dir: &Path, id: &str) -> Option<NoteVoices> {
    let text = std::fs::read_to_string(sidecar_file(dir, id)?).ok()?;
    serde_json::from_str(&text).ok()
}

pub fn write_note_voices(dir: &Path, id: &str, voices: &NoteVoices) -> Result<(), AppError> {
    let path = sidecar_file(dir, id).ok_or_else(|| store_err(format!("`{id}` is not a usable note id")))?;
    write_json(&path, voices)
}

/// After a note is written (or reprocessed): its fingerprints, under its id. `None` (diarization
/// or extraction gave nothing) removes an old sidecar, which would no longer match the note's
/// voices. Failures are logged and never cost the note.
pub fn save_for_note(dir: &Path, note_path: &Path, fps: Option<&BTreeMap<u8, Vec<f32>>>) {
    let id = match notes::read_note(note_path) {
        Ok(note) => note.meta.id,
        Err(e) => {
            eprintln!("voice fingerprints not saved: {e}");
            return;
        }
    };
    match fps {
        Some(fps) => {
            if let Err(e) = write_note_voices(dir, &id, &NoteVoices::from_fingerprints(fps)) {
                eprintln!("voice fingerprints not saved: {e}");
            }
        }
        None => {
            if let Some(path) = sidecar_file(dir, &id).filter(|p| p.exists()) {
                if let Err(e) = std::fs::remove_file(&path) {
                    eprintln!("old voice fingerprints not removed ({}): {e}", path.display());
                }
            }
        }
    }
}

/// The voice the note called `from` is now called `to`. Returns its number and fingerprint;
/// `None` when the note has no fingerprint for it (nothing changes then).
pub fn relabel(dir: &Path, id: &str, from: &str, to: &str) -> Result<Option<(u8, Vec<f32>)>, AppError> {
    let Some(mut saved) = read_note_voices(dir, id) else { return Ok(None) };
    let Some((n, voice)) = saved.by_label(from).map(|(n, v)| (n, v.embedding.clone())) else {
        return Ok(None);
    };
    if let Some(v) = saved.voices.get_mut(&n.to_string()) {
        v.label = to.to_owned();
    }
    write_note_voices(dir, id, &saved)?;
    Ok(Some((n, voice)))
}

// ---------- the remembered people ----------

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Sample {
    pub note_id: String,
    /// The voice number in that note: one call can hold several remembered people.
    pub voice: u8,
    pub embedding: Vec<f32>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Person {
    pub name: String,
    /// Oldest first.
    pub samples: Vec<Sample>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Store {
    pub version: u32,
    pub people: Vec<Person>,
}

impl Default for Store {
    fn default() -> Self {
        Self { version: VERSION, people: Vec::new() }
    }
}

/// One row of Settings > Remembered voices.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Type)]
pub struct RememberedVoice {
    pub name: String,
    /// Distinct calls the fingerprints come from.
    pub calls: u32,
}

impl Store {
    /// A missing file is an empty store. An unreadable or malformed one is an error, so a later
    /// save never overwrites what the user named.
    pub fn load(path: &Path) -> Result<Self, AppError> {
        match std::fs::read_to_string(path) {
            Ok(text) => serde_json::from_str(&text)
                .map_err(|e| store_err(format!("{} is not a voices file: {e}", path.display()))),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Self::default()),
            Err(e) => Err(AppError::io(format!("{}: {e}", path.display()))),
        }
    }

    pub fn save(&self, path: &Path) -> Result<(), AppError> {
        write_json(path, self)
    }

    fn position(&self, name: &str) -> Option<usize> {
        self.people.iter().position(|p| p.name.to_lowercase() == name.to_lowercase())
    }

    /// Drops the sample of voice `voice` of note `note_id` wherever it is, and any person left
    /// with no sample. True when something was removed.
    pub fn forget_sample(&mut self, note_id: &str, voice: u8) -> bool {
        let removed = self.drop_sample(note_id, voice);
        self.people.retain(|p| !p.samples.is_empty());
        removed
    }

    /// `forget_sample` without removing the people left empty.
    fn drop_sample(&mut self, note_id: &str, voice: u8) -> bool {
        let mut removed = false;
        for p in &mut self.people {
            let before = p.samples.len();
            p.samples.retain(|s| !(s.note_id == note_id && s.voice == voice));
            removed |= p.samples.len() != before;
        }
        removed
    }

    /// Adds this call's fingerprint of `voice` under `name` (names match case-insensitively). If
    /// the same note's voice sat under another name (a wrong earlier name) it moves; under the same
    /// name it is replaced. At most `MAX_SAMPLES` per name, the oldest dropped.
    pub fn remember(&mut self, name: &str, note_id: &str, voice: u8, embedding: Vec<f32>) {
        self.drop_sample(note_id, voice);
        let sample = Sample { note_id: note_id.to_owned(), voice, embedding };
        let at = match self.position(name) {
            Some(at) => at,
            None => {
                self.people.push(Person { name: name.to_owned(), samples: Vec::new() });
                self.people.len() - 1
            }
        };
        let samples = &mut self.people[at].samples;
        samples.push(sample);
        if samples.len() > MAX_SAMPLES {
            let extra = samples.len() - MAX_SAMPLES;
            samples.drain(..extra);
        }
        self.people.retain(|p| !p.samples.is_empty());
    }

    /// Removes the person and all their samples. True when they were there.
    pub fn forget(&mut self, name: &str) -> bool {
        match self.position(name) {
            Some(at) => {
                self.people.remove(at);
                true
            }
            None => false,
        }
    }

    pub fn summary(&self) -> Vec<RememberedVoice> {
        self.people
            .iter()
            .map(|p| {
                let mut ids: Vec<&str> = p.samples.iter().map(|s| s.note_id.as_str()).collect();
                ids.sort_unstable();
                ids.dedup();
                RememberedVoice { name: p.name.clone(), calls: u32::try_from(ids.len()).unwrap_or(u32::MAX) }
            })
            .collect()
    }

    pub fn names(&self) -> Vec<String> {
        self.people.iter().map(|p| p.name.clone()).collect()
    }
}

/// The mean of a person's fingerprints, normalized: what M27 compares a new voice against.
#[allow(dead_code)] // used by M27
pub fn centroid(person: &Person) -> Option<Vec<f32>> {
    let all: Vec<Vec<f32>> = person.samples.iter().map(|s| s.embedding.clone()).collect();
    voices::mean_normalized(&all)
}

/// Every read-modify-write of `voices.json` runs under this lock.
static STORE_WRITE: Mutex<()> = Mutex::new(());

/// Loads the store at `path`, applies `change`, saves it atomically, all under one lock.
pub fn update<T>(path: &Path, change: impl FnOnce(&mut Store) -> T) -> Result<T, AppError> {
    let _guard = STORE_WRITE.lock().unwrap_or_else(PoisonError::into_inner);
    let mut store = Store::load(path)?;
    let out = change(&mut store);
    store.save(path)?;
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir(tag: &str) -> PathBuf {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        std::env::temp_dir().join(format!("muninn-voicestore-{tag}-{}-{nanos}", std::process::id()))
    }

    #[test]
    fn remember_adds_and_a_note_voice_moves_from_a_wrong_name() {
        let mut s = Store::default();
        s.remember("Nevena", "n1", 3, vec![1.0, 0.0]);
        s.remember("Marko", "n1", 2, vec![0.0, 1.0]);
        assert_eq!(s.summary(), [
            RememberedVoice { name: "Nevena".into(), calls: 1 },
            RememberedVoice { name: "Marko".into(), calls: 1 },
        ]);
        // n1's voice 3 was not Nevena after all: it moves, Nevena is left with nothing and goes.
        s.remember("Jelena", "n1", 3, vec![1.0, 0.0]);
        assert_eq!(s.names(), ["Marko", "Jelena"]);
        // Same name (any case), same voice again: replaced, not doubled.
        s.remember("jelena", "n1", 3, vec![0.5, 0.5]);
        assert_eq!(s.people[1].samples.len(), 1);
        assert_eq!(s.people[1].samples[0].embedding, [0.5, 0.5]);
        assert_eq!(s.people[1].name, "Jelena");
    }

    #[test]
    fn at_most_twenty_samples_per_name_the_oldest_dropped() {
        let mut s = Store::default();
        for i in 0..25u8 {
            s.remember("Nevena", &format!("n{i}"), 1, vec![f32::from(i), 1.0]);
        }
        let p = &s.people[0];
        assert_eq!(p.samples.len(), MAX_SAMPLES);
        assert_eq!(p.samples[0].note_id, "n5");
        assert_eq!(p.samples[19].note_id, "n24");
        assert_eq!(s.summary()[0].calls, 20);
    }

    #[test]
    fn forget_removes_the_person_and_all_samples() {
        let mut s = Store::default();
        s.remember("Nevena", "n1", 1, vec![1.0]);
        s.remember("Nevena", "n2", 1, vec![1.0]);
        s.remember("Marko", "n2", 2, vec![1.0]);
        assert!(s.forget("NEVENA"));
        assert_eq!(s.names(), ["Marko"]);
        assert!(!s.forget("Nevena"));
    }

    #[test]
    fn the_store_round_trips_and_writes_atomically() {
        let dir = temp_dir("rt");
        let path = dir.join("voices.json");
        assert_eq!(Store::load(&path).unwrap(), Store::default(), "missing file is empty");
        update(&path, |s| s.remember("Nevena", "2026-11-27-1000-x", 3, vec![0.25, -0.5])).unwrap();
        let text = std::fs::read_to_string(&path).unwrap();
        assert_eq!(
            text,
            r#"{"version":1,"people":[{"name":"Nevena","samples":[{"note_id":"2026-11-27-1000-x","voice":3,"embedding":[0.25,-0.5]}]}]}"#
        );
        assert_eq!(Store::load(&path).unwrap().people[0].samples[0].embedding, [0.25, -0.5]);
        // Atomic: no temp file left beside it.
        let names: Vec<String> = std::fs::read_dir(&dir).unwrap().map(|e| e.unwrap().file_name().to_string_lossy().into_owned()).collect();
        assert_eq!(names, ["voices.json"]);
        // A broken file is an error, and is not overwritten.
        std::fs::write(&path, "{nope").unwrap();
        assert!(update(&path, |s| s.forget("Nevena")).is_err());
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "{nope");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn centroid_is_the_normalized_mean_of_the_samples() {
        let mut s = Store::default();
        s.remember("N", "a", 1, vec![2.0, 0.0]);
        s.remember("N", "b", 1, vec![0.0, 2.0]);
        let c = centroid(&s.people[0]).unwrap();
        let h = std::f32::consts::FRAC_1_SQRT_2;
        assert!((c[0] - h).abs() < 1e-6 && (c[1] - h).abs() < 1e-6, "{c:?}");
        assert_eq!(centroid(&Person { name: "x".into(), samples: vec![] }), None);
    }

    #[test]
    fn note_voices_are_keyed_by_id_and_relabelled() {
        let dir = temp_dir("side");
        let mut fps = BTreeMap::new();
        fps.insert(3u8, vec![1.0, 0.0]);
        fps.insert(1u8, vec![0.0, 1.0]);
        write_note_voices(&dir, "2026-11-27-1000-x", &NoteVoices::from_fingerprints(&fps)).unwrap();
        let text = std::fs::read_to_string(dir.join("2026-11-27-1000-x.json")).unwrap();
        assert_eq!(
            text,
            r#"{"version":1,"voices":{"1":{"embedding":[0.0,1.0],"label":"Osoba 1"},"3":{"embedding":[1.0,0.0],"label":"Osoba 3"}}}"#
        );
        assert_eq!(relabel(&dir, "2026-11-27-1000-x", "Osoba 3", "Nevena").unwrap(), Some((3, vec![1.0, 0.0])));
        assert_eq!(relabel(&dir, "2026-11-27-1000-x", "Nevena", "Neva").unwrap(), Some((3, vec![1.0, 0.0])));
        let saved = read_note_voices(&dir, "2026-11-27-1000-x").unwrap();
        assert_eq!(saved.voices["3"].label, "Neva");
        assert_eq!(saved.voices["1"].label, "Osoba 1");
        assert_eq!(relabel(&dir, "2026-11-27-1000-x", "Osoba 7", "X").unwrap(), None);
        assert_eq!(relabel(&dir, "no-such-note", "Osoba 1", "X").unwrap(), None);
        assert!(write_note_voices(&dir, "../escape", &NoteVoices::from_fingerprints(&fps)).is_err());
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
