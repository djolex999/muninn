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
    /// "Skip" on the "Who was that?" card: not asked about again.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub skipped: bool,
    /// Joined to another voice of the note as one person. A reprocess asks about it again, which
    /// is the way back from a wrong merge.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub merged: bool,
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
            .map(|(n, e)| (n.to_string(), NoteVoice { embedding: e.clone(), label: format!("Osoba {n}"), skipped: false, merged: false }))
            .collect();
        Self { version: VERSION, voices }
    }

    /// The voice number and fingerprint of the voice the note calls `label` (`Person 3` in an
    /// English note is stored as `Osoba 3`).
    pub fn by_label(&self, label: &str) -> Option<(u8, &NoteVoice)> {
        let label = crate::labels::stored_voice_label(label);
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
/// `carried`: names and skips a reprocess put back (`carry`).
pub fn save_for_note(dir: &Path, note_path: &Path, fps: Option<&BTreeMap<u8, Vec<f32>>>, carried: &[Carried]) {
    let id = match notes::read_note(note_path) {
        Ok(note) => note.meta.id,
        Err(e) => {
            eprintln!("voice fingerprints not saved: {e}");
            return;
        }
    };
    match fps {
        Some(fps) => {
            let mut voices = NoteVoices::from_fingerprints(fps);
            for c in carried {
                if let Some(v) = voices.voices.get_mut(&c.to.to_string()) {
                    v.skipped = c.skipped;
                    if let Some(name) = &c.name {
                        v.label = name.clone();
                    }
                }
            }
            if let Err(e) = write_note_voices(dir, &id, &voices) {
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

/// The voices the note called `from` are now called `to` (more than one after a merge). Returns
/// their numbers and fingerprints; empty when the note has no fingerprint for it (nothing changes
/// then). `merge`: `to` is another voice of the note.
pub fn relabel(dir: &Path, id: &str, from: &str, to: &str, merge: bool) -> Result<Vec<(u8, Vec<f32>)>, AppError> {
    let Some(mut saved) = read_note_voices(dir, id) else { return Ok(Vec::new()) };
    let from = crate::labels::stored_voice_label(from);
    let mut found = Vec::new();
    for (n, v) in saved.voices.iter_mut().filter(|(_, v)| v.label == from) {
        let Ok(n) = n.parse() else { continue };
        v.label = to.to_owned();
        v.merged |= merge;
        found.push((n, v.embedding.clone()));
    }
    if !found.is_empty() {
        write_note_voices(dir, id, &saved)?;
    }
    Ok(found)
}

/// "Skip": the card does not ask about these voices of the note again.
pub fn skip(dir: &Path, id: &str, labels: &[String]) -> Result<(), AppError> {
    let Some(mut saved) = read_note_voices(dir, id) else { return Ok(()) };
    let labels: Vec<String> = labels.iter().map(|l| crate::labels::stored_voice_label(l)).collect();
    for v in saved.voices.values_mut().filter(|v| labels.contains(&v.label)) {
        v.skipped = true;
    }
    write_note_voices(dir, id, &saved)
}

/// How the note writes the voice stored as `stored`: `Person 3` for `Osoba 3` in an English note.
pub fn label_in_note(people: &[String], stored: &str) -> String {
    people.iter().find(|p| crate::labels::stored_voice_label(p) == stored).cloned().unwrap_or_else(|| stored.to_owned())
}

/// Lowest cosine at which a voice of a reprocessed call is taken to be the same voice as before.
/// Measured 2026-12-26 with `real_call_against_its_sidecar` at `CLUSTER_THRESHOLD` 0.55, saved
/// fingerprints against a new split of the same recording: a voice split the same way 1.000 (2 of
/// 2 voices on the 12-07 call, 4 of 7 on 12-06); the best other voice of the call up to 0.837 and
/// 0.954. The 3 voices of 12-06 that were split differently reached 0.864 to 0.895: too close to
/// strangers, so they are asked about again.
pub const SAME_CALL_MIN_COSINE: f32 = 0.97;

/// One voice of a reprocessed note that was named or skipped before.
#[derive(Debug, Clone, PartialEq)]
pub struct Carried {
    pub from: u8,
    pub to: u8,
    pub embedding: Vec<f32>,
    /// The name it had; `None` when it was only skipped, still `Osoba N`, or merged into another.
    pub name: Option<String>,
    pub skipped: bool,
}

/// Which new voice each old voice of the same call is: the closest pairs first, one to one, at
/// least `SAME_CALL_MIN_COSINE`. A reprocess can number the voices differently, so the number
/// says nothing. A voice with no clear match is left out and is asked about again.
pub fn carry(old: &NoteVoices, new: &BTreeMap<u8, Vec<f32>>) -> Vec<Carried> {
    let mut pairs: Vec<(f32, u8, u8, &NoteVoice)> = Vec::new();
    for (n, v) in &old.voices {
        let Ok(from) = n.parse::<u8>() else { continue };
        for (to, e) in new {
            let score = voices::cosine(&v.embedding, e);
            if score >= SAME_CALL_MIN_COSINE {
                pairs.push((score, from, *to, v));
            }
        }
    }
    pairs.sort_by(|a, b| b.0.total_cmp(&a.0));
    let mut out: Vec<Carried> = Vec::new();
    for (_, from, to, v) in pairs {
        if out.iter().any(|c| c.from == from || c.to == to) {
            continue;
        }
        let name = (!is_unnamed(&v.label) && !v.merged).then(|| v.label.clone());
        out.push(Carried { from, to, embedding: new[&to].clone(), name, skipped: v.skipped });
    }
    out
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
    /// Suggestions the user dismissed (M27): that voice of that note is not suggested again.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub dismissed: Vec<Dismissed>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Dismissed {
    pub note_id: String,
    pub voice: u8,
}

impl Default for Store {
    fn default() -> Self {
        Self { version: VERSION, people: Vec::new(), dismissed: Vec::new() }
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

    /// After a reprocess: this note's samples follow their voices to the new numbers and take the
    /// new fingerprints. A sample whose voice was not found again keeps its fingerprint, under a
    /// number no voice has, so nobody is forgotten; one whose voice lost its name (a merge, asked
    /// about again) goes. Dismissed suggestions follow too, or go.
    pub fn renumber(&mut self, note_id: &str, carried: &[Carried]) {
        for p in &mut self.people {
            p.samples.retain(|s| {
                s.note_id != note_id || !carried.iter().any(|c| c.from == s.voice && c.name.is_none())
            });
        }
        self.people.retain(|p| !p.samples.is_empty());
        let mut free = u8::MAX;
        for s in self.people.iter_mut().flat_map(|p| &mut p.samples).filter(|s| s.note_id == note_id) {
            match carried.iter().find(|c| c.from == s.voice) {
                Some(c) => {
                    s.voice = c.to;
                    s.embedding = c.embedding.clone();
                }
                None => {
                    s.voice = free;
                    free = free.saturating_sub(1);
                }
            }
        }
        self.dismissed.retain_mut(|d| {
            if d.note_id != note_id {
                return true;
            }
            match carried.iter().find(|c| c.from == d.voice) {
                Some(c) => {
                    d.voice = c.to;
                    true
                }
                None => false,
            }
        });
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

    /// Hides the suggestion for this voice of this note for good.
    pub fn dismiss(&mut self, note_id: &str, voice: u8) {
        if !self.is_dismissed(note_id, voice) {
            self.dismissed.push(Dismissed { note_id: note_id.to_owned(), voice });
        }
    }

    pub fn is_dismissed(&self, note_id: &str, voice: u8) -> bool {
        self.dismissed.iter().any(|d| d.note_id == note_id && d.voice == voice)
    }

    /// Each remembered person's centroid, leaving out the samples that came from `note_id` (a note
    /// must not match its own fingerprints). A person with nothing left is skipped.
    pub fn known_centroids(&self, note_id: &str) -> Vec<(String, Vec<f32>)> {
        self.people
            .iter()
            .filter_map(|p| {
                let others = Person {
                    name: p.name.clone(),
                    samples: p.samples.iter().filter(|s| s.note_id != note_id).cloned().collect(),
                };
                centroid(&others).map(|c| (p.name.clone(), c))
            })
            .collect()
    }
}

/// A name offered for one voice of a call (M27). The score stays inside: the user sees a hint,
/// not a number.
#[derive(Debug, Clone, PartialEq)]
pub struct Suggestion {
    pub voice: u8,
    pub name: String,
    pub score: f32,
}

/// Second-highest of `scores`, skipping the entry at `skip`; `None` when there is no other.
fn runner_up(scores: impl Iterator<Item = f32>, skip: usize) -> Option<f32> {
    scores.enumerate().filter(|(i, _)| *i != skip).map(|(_, s)| s).reduce(f32::max)
}

/// Which remembered name each voice of a call may carry. Cosine of every voice against every
/// centroid; a pair qualifies at `MATCH_THRESHOLD` when it also beats the voice's runner-up name
/// and the name's runner-up voice by `MATCH_MARGIN`; then the best pairs are taken one-to-one.
/// A hint, never a fact: different people measured up to 0.852 (see `voices::MATCH_THRESHOLD`).
pub fn suggest_names(call: &[(u8, Vec<f32>)], known: &[(String, Vec<f32>)]) -> Vec<Suggestion> {
    let scores: Vec<Vec<f32>> = call
        .iter()
        .map(|(_, v)| known.iter().map(|(_, k)| voices::cosine(v, k)).collect())
        .collect();
    let mut pairs = Vec::new();
    for (vi, row) in scores.iter().enumerate() {
        for (ni, &score) in row.iter().enumerate() {
            if score < voices::MATCH_THRESHOLD {
                continue;
            }
            let beats = |other: Option<f32>| other.is_none_or(|o| score - o >= voices::MATCH_MARGIN);
            let over_names = runner_up(row.iter().copied(), ni);
            let over_voices = runner_up(scores.iter().map(|r| r[ni]), vi);
            if beats(over_names) && beats(over_voices) {
                pairs.push((vi, ni, score));
            }
        }
    }
    pairs.sort_by(|a, b| b.2.total_cmp(&a.2));
    let mut taken_voice = vec![false; call.len()];
    let mut taken_name = vec![false; known.len()];
    let mut out = Vec::new();
    for (vi, ni, score) in pairs {
        if taken_voice[vi] || taken_name[ni] {
            continue;
        }
        taken_voice[vi] = true;
        taken_name[ni] = true;
        out.push(Suggestion { voice: call[vi].0, name: known[ni].0.clone(), score });
    }
    out
}

/// True for a label the note still shows as `Osoba N`.
pub fn is_unnamed(label: &str) -> bool {
    crate::labels::is_voice_label(label)
}

/// The suggestions for one note: only voices still called `Osoba N`, not matched against this
/// note's own samples or against a name the note already uses, and not dismissed. Dismissing a
/// voice hides it after matching, so it never changes what the other voices get.
pub fn suggestions_for_note(store: &Store, note_id: &str, saved: &NoteVoices) -> Vec<Suggestion> {
    let used: Vec<String> = saved.voices.values().map(|v| v.label.to_lowercase()).collect();
    let call: Vec<(u8, Vec<f32>)> = saved
        .voices
        .iter()
        .filter(|(_, v)| is_unnamed(&v.label))
        .filter_map(|(n, v)| Some((n.parse().ok()?, v.embedding.clone())))
        .collect();
    let known: Vec<(String, Vec<f32>)> = store
        .known_centroids(note_id)
        .into_iter()
        .filter(|(name, _)| !used.contains(&name.to_lowercase()))
        .collect();
    suggest_names(&call, &known)
        .into_iter()
        .filter(|s| !store.is_dismissed(note_id, s.voice))
        .collect()
}

/// The mean of a person's fingerprints, normalized: what M27 compares a new voice against.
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
        assert_eq!(relabel(&dir, "2026-11-27-1000-x", "Osoba 3", "Nevena", false).unwrap(), vec![(3, vec![1.0, 0.0])]);
        assert_eq!(relabel(&dir, "2026-11-27-1000-x", "Nevena", "Neva", false).unwrap(), vec![(3, vec![1.0, 0.0])]);
        let saved = read_note_voices(&dir, "2026-11-27-1000-x").unwrap();
        assert_eq!(saved.voices["3"].label, "Neva");
        assert_eq!(saved.voices["1"].label, "Osoba 1");
        assert_eq!(relabel(&dir, "2026-11-27-1000-x", "Osoba 7", "X", false).unwrap(), vec![]);
        assert_eq!(relabel(&dir, "no-such-note", "Osoba 1", "X", false).unwrap(), vec![]);
        assert!(write_note_voices(&dir, "../escape", &NoteVoices::from_fingerprints(&fps)).is_err());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// A unit vector with cosine `c` to the x axis, leaning into axis `axis` (1 or 2).
    fn at(c: f32, axis: usize) -> Vec<f32> {
        let mut v = vec![c, 0.0, 0.0];
        v[axis] = (1.0 - c * c).sqrt();
        v
    }
    fn x() -> Vec<f32> {
        vec![1.0, 0.0, 0.0]
    }
    fn names(s: &[Suggestion]) -> Vec<(u8, &str)> {
        s.iter().map(|s| (s.voice, s.name.as_str())).collect()
    }

    #[test]
    fn a_match_needs_the_threshold() {
        let known = vec![("Nevena".to_owned(), x())];
        let just_over = voices::MATCH_THRESHOLD + 0.01;
        let just_under = voices::MATCH_THRESHOLD - 0.01;
        assert_eq!(names(&suggest_names(&[(3, at(just_over, 1))], &known)), [(3, "Nevena")]);
        assert!(suggest_names(&[(3, at(just_under, 1))], &known).is_empty());
        assert!(suggest_names(&[(3, x())], &[]).is_empty(), "nobody remembered yet");
        assert!(suggest_names(&[], &known).is_empty());
    }

    #[test]
    fn two_close_names_for_one_voice_give_no_suggestion() {
        // The voice is 0.92 from Nevena and 0.88 from Marko: only 0.04 apart, under the margin.
        let known = vec![("Nevena".to_owned(), at(0.92, 1)), ("Marko".to_owned(), at(0.88, 2))];
        assert!(suggest_names(&[(1, x())], &known).is_empty());
        // 0.06 apart is enough: Nevena only.
        let known = vec![("Nevena".to_owned(), at(0.92, 1)), ("Marko".to_owned(), at(0.86, 2))];
        assert_eq!(names(&suggest_names(&[(1, x())], &known)), [(1, "Nevena")]);
    }

    #[test]
    fn two_close_voices_for_one_name_give_no_suggestion() {
        let known = vec![("Nevena".to_owned(), x())];
        let close = [(1, at(0.92, 1)), (2, at(0.88, 2))];
        assert!(suggest_names(&close, &known).is_empty());
        // Voice 1 clears voice 2 by 0.06: voice 1 only (voice 2 is under the threshold anyway).
        let apart = [(1, at(0.92, 1)), (2, at(0.86, 2))];
        assert_eq!(names(&suggest_names(&apart, &known)), [(1, "Nevena")]);
    }

    #[test]
    fn suggestions_are_one_to_one_best_first() {
        // Two voices, two names, each pair clear of the cross pairs.
        let y = vec![0.0, 1.0, 0.0];
        let known = vec![("Nevena".to_owned(), x()), ("Marko".to_owned(), y.clone())];
        let call = [(2, y), (1, x())];
        let got = suggest_names(&call, &known);
        assert_eq!(got.len(), 2);
        assert!(got.iter().any(|s| s.voice == 1 && s.name == "Nevena"));
        assert!(got.iter().any(|s| s.voice == 2 && s.name == "Marko"));
        assert!(got[0].score >= got[1].score);
    }

    #[test]
    fn a_note_never_matches_its_own_samples() {
        let mut s = Store::default();
        s.remember("Nevena", "note-a", 1, x());
        let saved = NoteVoices::from_fingerprints(&BTreeMap::from([(1u8, x())]));
        assert!(suggestions_for_note(&s, "note-a", &saved).is_empty(), "only its own sample");
        assert_eq!(names(&suggestions_for_note(&s, "note-b", &saved)), [(1, "Nevena")]);
        // With a sample from another call as well, only that one counts for note-a.
        s.remember("Nevena", "note-c", 2, x());
        assert_eq!(names(&suggestions_for_note(&s, "note-a", &saved)), [(1, "Nevena")]);
    }

    #[test]
    fn dismissed_and_renamed_voices_get_no_suggestion() {
        let mut s = Store::default();
        s.remember("Nevena", "old", 1, x());
        let fps = BTreeMap::from([(2u8, x()), (4u8, at(0.1, 1))]);
        let mut saved = NoteVoices::from_fingerprints(&fps);
        assert_eq!(names(&suggestions_for_note(&s, "new", &saved)), [(2, "Nevena")]);
        // The user dismissed it for this note: gone, also for the same voice of another note? No.
        s.dismiss("new", 2);
        s.dismiss("new", 2);
        assert_eq!(s.dismissed.len(), 1);
        assert!(suggestions_for_note(&s, "new", &saved).is_empty());
        assert_eq!(names(&suggestions_for_note(&s, "other", &saved)), [(2, "Nevena")]);
        // A voice already renamed (not `Osoba N`) is not matched, and its name is not offered twice.
        let mut s = Store::default();
        s.remember("Nevena", "old", 1, x());
        saved.voices.get_mut("2").unwrap().label = "Jelena".into();
        assert!(suggestions_for_note(&s, "new", &saved).is_empty());
        saved.voices.get_mut("2").unwrap().label = "Osoba 2".into();
        saved.voices.get_mut("4").unwrap().label = "nevena".into();
        assert!(suggestions_for_note(&s, "new", &saved).is_empty(), "the note already has a Nevena");
        assert!(is_unnamed("Osoba 12") && !is_unnamed("Osoba") && !is_unnamed("Osoba x") && !is_unnamed("Nevena"));
    }

    #[test]
    fn dismissals_persist_and_an_old_file_still_loads() {
        let dir = temp_dir("dismiss");
        let path = dir.join("voices.json");
        update(&path, |s| s.dismiss("n1", 3)).unwrap();
        assert!(Store::load(&path).unwrap().is_dismissed("n1", 3));
        assert!(!Store::load(&path).unwrap().is_dismissed("n1", 2));
        std::fs::write(&path, r#"{"version":1,"people":[]}"#).unwrap();
        assert_eq!(Store::load(&path).unwrap(), Store::default());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    fn call(rows: &[(u8, &str, [f32; 3])]) -> NoteVoices {
        let voices = rows
            .iter()
            .map(|(n, label, e)| (n.to_string(), NoteVoice { embedding: e.to_vec(), label: (*label).to_owned(), skipped: false, merged: false }))
            .collect();
        NoteVoices { version: VERSION, voices }
    }

    #[test]
    fn relabel_moves_every_voice_with_that_name_and_person_n_is_osoba_n() {
        let dir = temp_dir("relabel-all");
        write_note_voices(&dir, "n", &call(&[(1, "Osoba 1", [1.0, 0.0, 0.0]), (2, "Ana", [0.0, 1.0, 0.0]), (4, "Ana", [0.0, 0.0, 1.0])])).unwrap();
        assert_eq!(relabel(&dir, "n", "Ana", "Ana Ilić", false).unwrap().iter().map(|f| f.0).collect::<Vec<_>>(), [2, 4]);
        assert_eq!(relabel(&dir, "n", "Person 1", "Marko", false).unwrap().len(), 1);
        let saved = read_note_voices(&dir, "n").unwrap();
        assert_eq!(saved.by_label("Marko").unwrap().0, 1);
        write_note_voices(&dir, "n", &call(&[(3, "Osoba 3", [1.0, 0.0, 0.0])])).unwrap();
        assert_eq!(read_note_voices(&dir, "n").unwrap().by_label("Person 3").unwrap().0, 3);
        skip(&dir, "n", &["Person 3".to_owned()]).unwrap();
        assert!(read_note_voices(&dir, "n").unwrap().voices["3"].skipped);
        assert_eq!(label_in_note(&["Me".to_owned(), "Person 3".to_owned()], "Osoba 3"), "Person 3");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_sidecar_from_before_skip_still_loads() {
        let old = r#"{"version":1,"voices":{"3":{"embedding":[1.0],"label":"Osoba 3"}}}"#;
        let v: NoteVoices = serde_json::from_str(old).unwrap();
        assert!(!v.voices["3"].skipped);
        assert_eq!(serde_json::to_string(&v).unwrap(), old, "and is written back the same");
    }

    #[test]
    fn names_follow_the_voice_when_numbers_swap_and_an_uncertain_voice_gets_none() {
        let mut old = call(&[(1, "Ana", [1.0, 0.0, 0.0]), (2, "Osoba 2", [0.0, 1.0, 0.0]), (3, "Marko", [0.0, 0.0, 1.0])]);
        old.voices.get_mut("2").unwrap().skipped = true;
        // The numbers of 1 and 2 swapped; voice 3 now sounds half like someone else.
        let new = BTreeMap::from([(1, vec![0.0, 1.0, 0.05]), (2, vec![1.0, 0.05, 0.0]), (3, vec![0.6, 0.0, 0.8])]);
        let mut got: Vec<(u8, u8, Option<String>, bool)> = carry(&old, &new).into_iter().map(|c| (c.from, c.to, c.name, c.skipped)).collect();
        got.sort();
        assert_eq!(got, [(1, 2, Some("Ana".to_owned()), false), (2, 1, None, true)]);
    }

    #[test]
    fn remembered_samples_move_with_the_new_number_and_nobody_is_forgotten() {
        let mut store = Store::default();
        store.remember("Ana", "n", 1, vec![1.0, 0.0]);
        store.remember("Marko", "n", 2, vec![0.0, 1.0]);
        store.remember("Ana", "other", 2, vec![1.0, 0.0]);
        store.dismiss("n", 1);
        store.dismiss("n", 5);
        // Ana is voice 2 now; Marko was not found again.
        store.renumber("n", &[Carried { from: 1, to: 2, embedding: vec![0.9, 0.1], name: Some("Ana".to_owned()), skipped: false }]);
        assert_eq!(store.names(), ["Ana", "Marko"]);
        assert_eq!((store.people[0].samples[0].voice, &store.people[0].samples[0].embedding), (2, &vec![0.9, 0.1]));
        assert_eq!(store.people[0].samples[1].voice, 2, "another note's sample stays");
        assert_eq!(store.people[1].samples[0].embedding, [0.0, 1.0]);
        // Naming the new voice 1 or 2 does not touch Marko's old sample.
        store.remember("Petar", "n", 1, vec![0.5, 0.5]);
        assert!(store.names().contains(&"Marko".to_owned()));
        assert!(store.is_dismissed("n", 2) && !store.is_dismissed("n", 5));
    }

    /// For `SAME_CALL_MIN_COSINE` (L16): the voices of a recording found again now, against the
    /// fingerprints saved when its note was made:
    /// `MUNINN_THEM_WAV=<them.wav> MUNINN_NOTE_ID=<id> cargo test --release real_call_against_its_sidecar -- --ignored --nocapture`
    #[test]
    #[ignore = "needs the real models and a recorded call"]
    fn real_call_against_its_sidecar() {
        let app = crate::paths::app_support_dir().unwrap().join("com.growthqlab.muninn");
        let env = |k: &str| std::env::var(k).unwrap_or_else(|_| panic!("set {k}"));
        let (wav, models) = (PathBuf::from(env("MUNINN_THEM_WAV")), app.join("models"));
        let saved = read_note_voices(&app.join("voices"), &env("MUNINN_NOTE_ID")).expect("sidecar");
        let (_, fps) = voices::merge_phantom_voices(&wav, &models, voices::diarize(&wav, &models));
        let fps = fps.expect("fingerprints");
        for (n, v) in &saved.voices {
            let row: Vec<String> = fps.iter().map(|(to, e)| format!("{to}:{:.3}", voices::cosine(&v.embedding, e))).collect();
            println!("was {n}  now {}", row.join(" "));
        }
        println!("carried: {:?}", carry(&saved, &fps).iter().map(|c| (c.from, c.to)).collect::<Vec<_>>());
    }

    #[test]
    fn a_merged_voice_is_asked_about_again_after_a_reprocess() {
        let dir = temp_dir("merge-again");
        write_note_voices(&dir, "n", &call(&[(1, "Marko", [1.0, 0.0, 0.0]), (5, "Osoba 5", [0.0, 1.0, 0.0])])).unwrap();
        relabel(&dir, "n", "Osoba 5", "Marko", true).unwrap();
        let saved = read_note_voices(&dir, "n").unwrap();
        let new = BTreeMap::from([(1, vec![0.0, 1.0, 0.0]), (2, vec![1.0, 0.0, 0.0])]);
        let carried = carry(&saved, &new);
        let name = |from: u8| carried.iter().find(|c| c.from == from).unwrap().name.clone();
        assert_eq!((name(1).as_deref(), name(5)), (Some("Marko"), None));

        // The other person's voiceprint leaves Marko; his own stays, under his new number.
        let mut store = Store::default();
        store.remember("Marko", "n", 1, vec![1.0, 0.0, 0.0]);
        store.remember("Marko", "n", 5, vec![0.0, 1.0, 0.0]);
        store.renumber("n", &carried);
        assert_eq!(store.people[0].samples.iter().map(|s| s.voice).collect::<Vec<_>>(), [2]);
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
