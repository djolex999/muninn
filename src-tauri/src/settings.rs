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

impl Summarizer {
    /// The value written to the `summary_engine` frontmatter key.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Claude => "claude",
            Self::Ollama => "ollama",
        }
    }
}

/// `#[serde(default)]` on the struct: a settings file written by an older build still loads.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    /// May start with `~/`; use `notes_dir()`.
    pub notes_folder: String,
    pub language: Language,
    pub summarizer: Summarizer,
    /// Stays false until M4 is verified: nothing deletes audio before then (the pipeline does
    /// not read this flag yet).
    pub delete_audio_after_note: bool,
    pub claude_model: String,
    pub ollama_model: String,
    /// Base URL of the Ollama server, no trailing path.
    pub ollama_url: String,
    /// Names and terms the summarizer must spell exactly (persistence and UI come in M4).
    pub vocabulary: Vec<String>,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            notes_folder: "~/Obsidian/Meetings".to_owned(),
            language: Language::Sr,
            summarizer: Summarizer::Claude,
            delete_audio_after_note: false,
            claude_model: "claude-sonnet-5-5".to_owned(),
            ollama_model: "qwen3:14b".to_owned(),
            ollama_url: "http://localhost:11434".to_owned(),
            vocabulary: Vec::new(),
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
        assert_eq!(s.claude_model, "claude-sonnet-5-5");
        assert_eq!(s.ollama_model, "qwen3:14b");
        assert_eq!(s.ollama_url, "http://localhost:11434");
        assert!(s.vocabulary.is_empty());
    }

    #[test]
    fn older_settings_json_still_loads() {
        let old = r#"{"notes_folder":"/tmp/n","language":"Sr","summarizer":"Ollama","delete_audio_after_note":false}"#;
        let s: Settings = serde_json::from_str(old).unwrap();
        assert_eq!(s.notes_folder, "/tmp/n");
        assert_eq!(s.summarizer, Summarizer::Ollama);
        assert_eq!(s.claude_model, "claude-sonnet-5-5");
        let empty: Settings = serde_json::from_str("{}").unwrap();
        assert_eq!(empty, Settings::default());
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
