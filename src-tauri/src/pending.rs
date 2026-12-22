//! The unfinished note jobs on disk: one JSON file per queued or running job, removed when the
//! job ends. Whatever stops the app in between (Quit, a crash, power loss), the next launch finds
//! the file and runs the job again. A macOS Apple-event Quit never reaches
//! `RunEvent::ExitRequested` (tao has no `applicationShouldTerminate`), so nothing can hold it.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::huginn::NudgeNote;
use crate::pipeline::Job;

/// A job that was started this many times without ever ending is not started again: it is taking
/// the app down with it. A clean quit does not count (`Pipeline::quitting`).
pub const MAX_STARTS: u32 = 3;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Record {
    pub job: Job,
    /// The old note this job replaces (a Reprocess).
    pub replaces: Option<PathBuf>,
    /// Huginn's live nudges, saved under the note's id once it exists.
    pub nudges: Vec<NudgeNote>,
    pub starts: u32,
}

/// Keyed by the recording: `<dir>/<me file stem>.json`.
fn file(dir: &Path, me_path: &Path) -> Option<PathBuf> {
    let stem = me_path.file_stem()?.to_str()?;
    Some(dir.join(format!("{stem}.json")))
}

/// A failure is logged and never costs the job: it only loses the resume after a quit.
pub fn save(dir: &Path, record: &Record) {
    let Some(path) = file(dir, &record.job.me_path) else {
        return;
    };
    let tmp = path.with_extension("tmp");
    let written = std::fs::create_dir_all(dir)
        .and_then(|()| serde_json::to_vec(record).map_err(std::io::Error::other))
        .and_then(|bytes| std::fs::write(&tmp, bytes))
        .and_then(|()| std::fs::rename(&tmp, &path));
    if let Err(e) = written {
        eprintln!("pending job not saved ({}): {e}", path.display());
    }
}

pub fn load(dir: &Path, me_path: &Path) -> Option<Record> {
    read(&file(dir, me_path)?)
}

fn read(path: &Path) -> Option<Record> {
    let bytes = std::fs::read(path).ok()?;
    serde_json::from_slice(&bytes)
        .inspect_err(|e| eprintln!("pending job unreadable ({}): {e}", path.display()))
        .ok()
}

pub fn remove(dir: &Path, me_path: &Path) {
    if let Some(path) = file(dir, me_path) {
        if let Err(e) = std::fs::remove_file(&path) {
            if e.kind() != std::io::ErrorKind::NotFound {
                eprintln!("pending job not removed ({}): {e}", path.display());
            }
        }
    }
}

/// Every readable record, oldest recording first. An unreadable file is left where it is.
pub fn load_all(dir: &Path) -> Vec<Record> {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut records: Vec<Record> = entries
        .filter_map(Result::ok)
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|x| x == "json"))
        .filter_map(|p| read(&p))
        .collect();
    records.sort_by_key(|r| r.job.started);
    records
}
