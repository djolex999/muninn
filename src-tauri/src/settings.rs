//! Minimal settings, defaults only for now. No settings UI or file yet (M4).

// Read by the settings UI (M4) and the summarizers (M3); the pipeline uses `notes_dir` and
// `language` today.
#![allow(dead_code)]

use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use crate::error::AppError;
use crate::transcribe::Language;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Summarizer {
    Claude,
    Ollama,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Settings {
    /// May start with `~/`; use `notes_dir()`.
    pub notes_folder: String,
    pub language: Language,
    pub summarizer: Summarizer,
    /// Stays false until M4 is verified: nothing deletes audio before then (the pipeline does
    /// not read this flag yet).
    pub delete_audio_after_note: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            notes_folder: "~/Obsidian/Meetings".to_owned(),
            language: Language::Sr,
            summarizer: Summarizer::Claude,
            delete_audio_after_note: false,
        }
    }
}

impl Settings {
    pub fn notes_dir(&self) -> Result<PathBuf, AppError> {
        match self.notes_folder.strip_prefix("~/") {
            Some(rest) => {
                let home = std::env::var_os("HOME").ok_or_else(|| AppError::io("HOME is not set"))?;
                Ok(PathBuf::from(home).join(rest))
            }
            None => Ok(PathBuf::from(&self.notes_folder)),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_match_the_spec() {
        let s = Settings::default();
        assert_eq!(s.notes_folder, "~/Obsidian/Meetings");
        assert_eq!(s.language, Language::Sr);
        assert_eq!(s.summarizer, Summarizer::Claude);
        assert!(!s.delete_audio_after_note);
    }

    #[test]
    fn absolute_folder_is_kept_and_tilde_is_expanded() {
        let abs = Settings {
            notes_folder: "/tmp/notes".to_owned(),
            ..Settings::default()
        };
        assert_eq!(abs.notes_dir().unwrap(), PathBuf::from("/tmp/notes"));
        if let Some(home) = std::env::var_os("HOME") {
            let p = Settings::default().notes_dir().unwrap();
            assert_eq!(p, PathBuf::from(home).join("Obsidian/Meetings"));
        }
    }
}
