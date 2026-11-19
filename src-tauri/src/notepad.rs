//! The notepad of a recording: lines the user types, marked moments and tags, each stamped with
//! the session clock when Rust first saw its `id`. It lives in the recording's state (the UI is a
//! view) and is mirrored to a sidecar `<stamp>_notes.json` next to the WAVs after every change,
//! so a crash loses nothing. The sidecar is kept after the note is written: it is tiny and it
//! holds the exact milliseconds the note's `mm:ss` stamps are cut from.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use specta::Type;
use tauri_specta::Event;

use crate::error::AppError;

pub const MAX_LINES: usize = 2000;
pub const MAX_LINE_CHARS: usize = 2000;
const SIDECAR_SUFFIX: &str = "_notes.json";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Type)]
pub enum Tag {
    Action,
    Decision,
    Question,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Type)]
pub enum LineKind {
    Text,
    Moment,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct NoteLine {
    pub id: String,
    /// Session-clock milliseconds when this `id` was first seen. Never changed by later edits.
    pub t_ms: u32,
    pub text: String,
    pub tag: Option<Tag>,
    pub kind: LineKind,
}

/// Emitted when lines change outside the notepad window's own edits (the global moment
/// shortcut), so an open window can reload with `notepad_lines`.
#[derive(Debug, Clone, Serialize, Deserialize, Type, Event)]
pub struct NotepadChanged {
    pub lines: u32,
}

/// `<stamp>_notes.json` next to `<stamp>_me.wav`.
pub fn sidecar_path(me_wav: &Path) -> PathBuf {
    let name = me_wav.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let stem = name.strip_suffix("_me.wav").or_else(|| name.strip_suffix(".wav")).unwrap_or(&name);
    me_wav.with_file_name(format!("{stem}{SIDECAR_SUFFIX}"))
}

/// The lines saved for a recording. A missing sidecar is an empty notepad (the user typed
/// nothing); an unreadable one is an error the caller decides how to handle.
pub fn load(path: &Path) -> Result<Vec<NoteLine>, AppError> {
    match std::fs::read_to_string(path) {
        Ok(text) => serde_json::from_str(&text)
            .map_err(|e| AppError::io(format!("{}: {e}", path.display()))),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Vec::new()),
        Err(e) => Err(AppError::io(format!("{}: {e}", path.display()))),
    }
}

/// Newlines become spaces (one note line is one list item) and the text is capped.
fn clean(text: &str) -> String {
    text.chars()
        .map(|c| if c == '\n' || c == '\r' { ' ' } else { c })
        .take(MAX_LINE_CHARS)
        .collect()
}

pub struct Notepad {
    lines: Vec<NoteLine>,
    sidecar: PathBuf,
    next_moment: u32,
}

impl Notepad {
    pub fn new(sidecar: PathBuf) -> Self {
        Self {
            lines: Vec::new(),
            sidecar,
            next_moment: 1,
        }
    }

    pub fn lines(&self) -> &[NoteLine] {
        &self.lines
    }

    /// Adds or edits a text line. `now_ms` stamps a line only the first time its `id` is seen.
    /// Empty text on an unseen id is ignored; empty text on a known line removes it.
    pub fn upsert(&mut self, id: &str, text: &str, tag: Option<Tag>, now_ms: u32) -> Result<(), AppError> {
        let text = clean(text);
        let empty = text.trim().is_empty();
        match self.lines.iter().position(|l| l.id == id) {
            Some(i) if self.lines[i].kind == LineKind::Moment => {
                return Err(AppError::Note {
                    message: "a marked moment cannot be edited, only removed".to_owned(),
                });
            }
            Some(i) if empty => {
                self.lines.remove(i);
            }
            Some(i) => {
                let line = &mut self.lines[i];
                if line.text == text && line.tag == tag {
                    return Ok(());
                }
                line.text = text;
                line.tag = tag;
            }
            None if empty => return Ok(()),
            None => {
                self.check_room()?;
                self.lines.push(NoteLine {
                    id: id.to_owned(),
                    t_ms: now_ms,
                    text,
                    tag,
                    kind: LineKind::Text,
                });
            }
        }
        self.save()
    }

    /// Removes a line; an unknown id is not an error (the window may be a step ahead).
    pub fn remove(&mut self, id: &str) -> Result<(), AppError> {
        let before = self.lines.len();
        self.lines.retain(|l| l.id != id);
        if self.lines.len() == before {
            return Ok(());
        }
        self.save()
    }

    pub fn add_moment(&mut self, now_ms: u32) -> Result<NoteLine, AppError> {
        self.check_room()?;
        let line = NoteLine {
            id: format!("moment-{}", self.next_moment),
            t_ms: now_ms,
            text: String::new(),
            tag: None,
            kind: LineKind::Moment,
        };
        self.next_moment += 1;
        self.lines.push(line.clone());
        self.save()?;
        Ok(line)
    }

    fn check_room(&self) -> Result<(), AppError> {
        if self.lines.len() >= MAX_LINES {
            return Err(AppError::Note {
                message: format!("the notepad is full ({MAX_LINES} lines)"),
            });
        }
        Ok(())
    }

    /// Writes the sidecar: a temp file in the same folder, then a rename over the old one, so a
    /// crash leaves either the previous or the new complete file.
    fn save(&self) -> Result<(), AppError> {
        let json = serde_json::to_string(&self.lines).map_err(AppError::io)?;
        let name = self.sidecar.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        let tmp = self.sidecar.with_file_name(format!(".{name}.tmp"));
        std::fs::write(&tmp, json)
            .and_then(|()| std::fs::rename(&tmp, &self.sidecar))
            .map_err(|e| {
                let _ = std::fs::remove_file(&tmp);
                AppError::io(format!("{}: {e}", self.sidecar.display()))
            })
    }

    /// Deletes the sidecar (a discarded recording leaves nothing behind).
    pub fn remove_sidecar(&self) {
        let _ = std::fs::remove_file(&self.sidecar);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dir(tag: &str) -> PathBuf {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let d = std::env::temp_dir().join(format!("muninn-pad-{tag}-{}-{nanos}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    fn pad(d: &Path) -> Notepad {
        Notepad::new(sidecar_path(&d.join("2026-11-19_0905_me.wav")))
    }

    #[test]
    fn the_sidecar_sits_next_to_the_wavs() {
        assert_eq!(
            sidecar_path(Path::new("/r/2026-11-19_0905_me.wav")),
            Path::new("/r/2026-11-19_0905_notes.json")
        );
        assert_eq!(
            sidecar_path(Path::new("/r/2026-11-19_090542_2_me.wav")),
            Path::new("/r/2026-11-19_090542_2_notes.json")
        );
    }

    #[test]
    fn the_first_seen_time_sticks_across_edits() {
        let d = dir("stamp");
        let mut p = pad(&d);
        p.upsert("a", "probni", None, 192_000).unwrap();
        p.upsert("a", "probni zadatak", Some(Tag::Action), 400_000).unwrap();
        p.upsert("b", "drugo", None, 410_000).unwrap();
        assert_eq!(p.lines()[0].t_ms, 192_000);
        assert_eq!(p.lines()[0].text, "probni zadatak");
        assert_eq!(p.lines()[0].tag, Some(Tag::Action));
        assert_eq!(p.lines()[1].t_ms, 410_000);
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn empty_text_is_ignored_when_unseen_and_removes_a_known_line() {
        let d = dir("empty");
        let mut p = pad(&d);
        p.upsert("a", "   ", None, 1).unwrap();
        assert!(p.lines().is_empty());
        assert!(!sidecar_path(&d.join("2026-11-19_0905_me.wav")).exists(), "nothing changed, nothing written");
        p.upsert("a", "x", None, 2).unwrap();
        p.upsert("a", "", Some(Tag::Question), 3).unwrap();
        assert!(p.lines().is_empty());
        // Typing again on the removed id is a new line with a new stamp.
        p.upsert("a", "y", None, 9).unwrap();
        assert_eq!(p.lines()[0].t_ms, 9);
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn newlines_become_spaces_and_text_is_capped() {
        let d = dir("caps");
        let mut p = pad(&d);
        p.upsert("a", "jedan\ndva\r\ntri", None, 1).unwrap();
        assert_eq!(p.lines()[0].text, "jedan dva  tri");
        p.upsert("b", &"š".repeat(MAX_LINE_CHARS + 50), None, 2).unwrap();
        assert_eq!(p.lines()[1].text.chars().count(), MAX_LINE_CHARS);
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn the_line_cap_refuses_new_lines_but_not_edits() {
        let d = dir("cap");
        let mut p = pad(&d);
        for i in 0..MAX_LINES {
            p.lines.push(NoteLine {
                id: format!("l{i}"),
                t_ms: 0,
                text: "x".to_owned(),
                tag: None,
                kind: LineKind::Text,
            });
        }
        assert!(matches!(p.upsert("new", "x", None, 1), Err(AppError::Note { .. })));
        assert!(matches!(p.add_moment(1), Err(AppError::Note { .. })));
        p.upsert("l0", "edited", None, 1).unwrap();
        assert_eq!(p.lines()[0].text, "edited");
        assert_eq!(p.lines().len(), MAX_LINES);
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn moments_get_unique_ids_and_cannot_be_edited() {
        let d = dir("moment");
        let mut p = pad(&d);
        let a = p.add_moment(1_000).unwrap();
        let b = p.add_moment(2_000).unwrap();
        assert_ne!(a.id, b.id);
        assert_eq!((a.kind, a.t_ms, a.text.as_str()), (LineKind::Moment, 1_000, ""));
        assert!(p.upsert(&a.id, "text", None, 3_000).is_err());
        p.remove(&a.id).unwrap();
        assert_eq!(p.lines().len(), 1);
        // The next moment does not reuse a removed id.
        let c = p.add_moment(4_000).unwrap();
        assert!(c.id != a.id && c.id != b.id);
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn removing_an_unknown_id_is_fine() {
        let d = dir("rm");
        let mut p = pad(&d);
        p.upsert("a", "x", None, 1).unwrap();
        p.remove("zzz").unwrap();
        p.remove("a").unwrap();
        assert!(p.lines().is_empty());
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn the_sidecar_is_written_atomically_and_reloads() {
        let d = dir("sidecar");
        let mut p = pad(&d);
        p.upsert("a", "probni zadatak", Some(Tag::Decision), 192_000).unwrap();
        p.add_moment(1_008_000).unwrap();
        let path = sidecar_path(&d.join("2026-11-19_0905_me.wav"));
        assert_eq!(load(&path).unwrap(), p.lines());
        // Only the sidecar is left: no temp file.
        let names: Vec<_> = std::fs::read_dir(&d).unwrap().map(|e| e.unwrap().file_name()).collect();
        assert_eq!(names.len(), 1, "{names:?}");
        p.remove_sidecar();
        assert!(load(&path).unwrap().is_empty(), "a missing sidecar is an empty notepad");
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn a_corrupt_sidecar_is_an_error_not_an_empty_notepad() {
        let d = dir("corrupt");
        let path = d.join("x_notes.json");
        std::fs::write(&path, "{not json").unwrap();
        assert!(load(&path).is_err());
        std::fs::remove_dir_all(&d).unwrap();
    }
}
