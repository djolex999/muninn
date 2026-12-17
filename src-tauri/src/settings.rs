//! Persistent settings: `settings.json` in the app config dir, held in `AppState` behind a
//! Mutex. The pipeline, the recorder and the summarizer read from there.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use specta::Type;
use tauri::{AppHandle, Manager};

use crate::error::AppError;
use crate::shortcut;
use crate::transcribe::Language;

pub const MAX_VOCABULARY: usize = 200;
/// The values `call_types` may hold (the first-run question's answers).
pub const CALL_TYPES: [&str; 6] = ["deals", "clients", "team", "engineering", "interviews", "other"];
pub const MAX_CALL_TYPES: usize = 3;
pub const DEFAULT_SHORTCUT: &str = "CmdOrCtrl+Shift+M";
pub const DEFAULT_IDEA_SHORTCUT: &str = "CmdOrCtrl+Shift+I";
pub const DEFAULT_MOMENT_SHORTCUT: &str = "CmdOrCtrl+Shift+S";
pub const DEFAULT_MOMENT_SECONDS: u32 = 90;
/// The lengths watch mode accepts (a 180 s buffer is 5.8 MB of i16 samples).
pub const MOMENT_SECONDS_CHOICES: [u32; 3] = [60, 90, 180];

/// Which notes go to Vir (M12).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Type)]
pub enum VirSend {
    Everything,
    MeetingsOnly,
    IdeasOnly,
    Ask,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Type)]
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

/// Where the live transcript comes from (spec 2026-11-25). Cloud is opt-in.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize, Type)]
pub enum LiveSource {
    /// Whisper on this Mac, 7 to 12 s behind.
    #[default]
    Local,
    /// Speechmatics (EU), about 1 s behind; call audio leaves the Mac while recording.
    Cloud,
}

/// `#[serde(default)]` on the struct: a settings file written by an older build still loads.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Type)]
#[serde(default)]
pub struct Settings {
    /// May start with `~/`; use `notes_dir()`. Saved with `~` expanded (see `normalize`).
    pub notes_folder: String,
    pub language: Language,
    pub summarizer: Summarizer,
    pub claude_model: String,
    pub ollama_model: String,
    /// Base URL of the Ollama server, no trailing path.
    pub ollama_url: String,
    /// Name of the microphone to record; `None` is the system default.
    pub mic_device: Option<String>,
    /// Global start/stop shortcut in the global-shortcut plugin's syntax.
    pub shortcut: String,
    /// Stays false by default until transcription quality is verified. Stored only: nothing
    /// deletes audio yet.
    pub delete_audio_after_note: bool,
    pub open_at_login: bool,
    /// Show a Dock icon (macOS). Off by default: Muninn is a menu bar app.
    pub show_in_dock: bool,
    /// Names and terms the transcriber and summarizer must spell exactly.
    pub vocabulary: Vec<String>,
    /// Ask "Snimam?" when another app opens the mic or a calendar event starts (M8). It only asks.
    pub ask_on_meeting: bool,
    /// Global shortcut that starts and stops an idea recording (mic only, M9).
    pub idea_shortcut: String,
    /// Global shortcut that saves a moment; registered only while watch mode is on.
    pub moment_shortcut: String,
    /// How many seconds of system audio watch mode keeps: 60, 90 or 180.
    pub moment_seconds: u32,
    /// Hand each note to the `vir` command line tool (M12). `None`: not decided yet, so a later
    /// install is picked up; a user choice is always `Some` and never overridden.
    pub vir_enabled: Option<bool>,
    pub vir_send: VirSend,
    /// Program and arguments; `{file}` is replaced by the note path. Never run through a shell.
    pub vir_command: String,
    /// Tell the other voices on the system-audio track apart (Osoba 1, 2, ...). Off: every one
    /// of them stays "Oni" (M15).
    pub separate_voices: bool,
    /// Copy a short notice to the clipboard when an online meeting recording starts, to paste in
    /// the call chat (M17). Empty text counts as off.
    pub recording_notice: bool,
    pub recording_notice_text: String,
    /// Notify "Brief: <title>" about 10 minutes before a calendar event that looks like a call,
    /// when earlier notes or open commitments relate to it (M23).
    pub pre_meeting_brief: bool,
    /// Your name, so Huginn knows who "Ja" (the mic track) is. Empty: the prompts say "korisnik"
    /// (the user). Filled into the system prompts by `huginn::with_user`.
    pub user_name: String,
    /// Text pasted in the Huginn window (CV, job description, prepared answers). Huginn reads it
    /// with every chat message and interview answer during a call (M30). Capped at
    /// `HUGINN_REFERENCE_MAX_CHARS`.
    pub huginn_reference: String,
    /// Standing facts about me, my products and prices, how I work. Huginn reads them with every
    /// live message, in every call. Capped at `HUGINN_FACTS_MAX_CHARS`.
    pub huginn_facts: String,
    /// Live transcript in the notepad while a meeting records (spec 2026-11-24).
    pub live_transcript: bool,
    /// Asks Huginn during a meeting recording (registered only while one runs).
    pub live_shortcut: String,
    /// Local Whisper or Speechmatics for the live transcript; applies from the next recording.
    pub live_source: LiveSource,
    /// False only on a fresh install (no settings file yet): the first-run window shows until the
    /// user finishes or skips it. A file written before this field existed means an existing
    /// user, so it loads as true.
    #[serde(default = "default_true")]
    pub onboarding_done: bool,
    /// The kinds of call the user takes most (up to `MAX_CALL_TYPES` of `CALL_TYPES`; empty = not
    /// chosen). Stored only for now: it will pick the summary template and what Huginn looks for.
    pub call_types: Vec<String>,
}

/// Longest reference text kept (about 5,000 tokens).
pub const HUGINN_REFERENCE_MAX_CHARS: usize = 20_000;

/// Longest facts text kept.
pub const HUGINN_FACTS_MAX_CHARS: usize = 8_000;

pub const DEFAULT_RECORDING_NOTICE: &str = "🔴 Heads-up: I'm recording this call with Muninn to take notes (audio stays on my Mac). Let me know if you'd rather I didn't.";

fn default_true() -> bool {
    true
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            notes_folder: "~/Documents/Muninn".to_owned(),
            language: Language::Sr,
            summarizer: Summarizer::Claude,
            claude_model: "claude-sonnet-5-5".to_owned(),
            ollama_model: "qwen3:14b".to_owned(),
            ollama_url: "http://localhost:11434".to_owned(),
            mic_device: None,
            shortcut: DEFAULT_SHORTCUT.to_owned(),
            delete_audio_after_note: false,
            open_at_login: false,
            show_in_dock: false,
            vocabulary: Vec::new(),
            ask_on_meeting: true,
            idea_shortcut: DEFAULT_IDEA_SHORTCUT.to_owned(),
            moment_shortcut: DEFAULT_MOMENT_SHORTCUT.to_owned(),
            moment_seconds: DEFAULT_MOMENT_SECONDS,
            vir_enabled: None,
            vir_send: VirSend::Everything,
            vir_command: crate::vir_hook::DEFAULT_COMMAND.to_owned(),
            separate_voices: true,
            recording_notice: true,
            recording_notice_text: DEFAULT_RECORDING_NOTICE.to_owned(),
            pre_meeting_brief: true,
            user_name: String::new(),
            huginn_reference: String::new(),
            huginn_facts: String::new(),
            live_transcript: true,
            live_shortcut: "CmdOrCtrl+Shift+J".to_owned(),
            live_source: LiveSource::Local,
            onboarding_done: false,
            call_types: Vec::new(),
        }
    }
}

fn expand_home(folder: &str) -> Result<PathBuf, AppError> {
    let home = || crate::paths::home_dir().ok_or_else(|| AppError::io("HOME is not set"));
    if folder == "~" {
        return home();
    }
    match folder.strip_prefix("~/") {
        Some(rest) => Ok(home()?.join(rest)),
        None => Ok(PathBuf::from(folder)),
    }
}

/// `expand_home`, and the result must be absolute: a bundled app runs with `/` as its working
/// directory, so a relative folder would put the notes somewhere nobody looks.
pub(crate) fn absolute_folder(folder: &str) -> Result<PathBuf, AppError> {
    let path = expand_home(folder)?;
    if path.is_absolute() {
        Ok(path)
    } else {
        Err(settings_err(
            "the notes folder must be an absolute path (start with / or ~/)",
        ))
    }
}

/// The Ollama base URL must be `http(s)://host[:port]`. A host that is not this Mac is allowed
/// (the user may run Ollama on another machine of their own); Settings warns about it.
fn check_ollama_url(url: &str) -> Result<(), AppError> {
    let parsed = reqwest::Url::parse(url)
        .map_err(|e| settings_err(&format!("the Ollama URL is not a valid URL ({e})")))?;
    if !matches!(parsed.scheme(), "http" | "https") || parsed.host_str().is_none() {
        return Err(settings_err("the Ollama URL must look like http://localhost:11434"));
    }
    Ok(())
}

impl Settings {
    pub fn notes_dir(&self) -> Result<PathBuf, AppError> {
        absolute_folder(&self.notes_folder)
    }

    /// Validates and cleans a settings value coming from the UI. Language and summarizer are
    /// enums, so serde already rejected unknown values. The folder is stored with `~` expanded.
    pub fn normalize(mut self) -> Result<Self, AppError> {
        let folder = self.notes_folder.trim();
        if folder.is_empty() {
            return Err(settings_err("the notes folder must not be empty"));
        }
        self.notes_folder = absolute_folder(folder)?.to_string_lossy().into_owned();
        self.ollama_url = self.ollama_url.trim().to_owned();
        check_ollama_url(&self.ollama_url)?;
        self.shortcut = self.shortcut.trim().to_owned();
        if self.shortcut.is_empty() {
            return Err(settings_err("the shortcut must not be empty"));
        }
        self.idea_shortcut = self.idea_shortcut.trim().to_owned();
        if self.idea_shortcut.is_empty() {
            return Err(settings_err("the idea shortcut must not be empty"));
        }
        self.moment_shortcut = self.moment_shortcut.trim().to_owned();
        if self.moment_shortcut.is_empty() {
            return Err(settings_err("the save-moment shortcut must not be empty"));
        }
        self.live_shortcut = self.live_shortcut.trim().to_owned();
        if self.live_shortcut.is_empty() {
            return Err(settings_err("the Ask Huginn shortcut must not be empty"));
        }
        shortcut::parse(&self.live_shortcut)?;
        if !MOMENT_SECONDS_CHOICES.contains(&self.moment_seconds) {
            return Err(settings_err("the moment length must be 60, 90 or 180 seconds"));
        }
        self.check_shortcuts_differ()?;
        self.vir_command = self.vir_command.trim().to_owned();
        crate::vir_hook::check_template(&self.vir_command)
            .map_err(|message| AppError::Settings { message })?;
        self.mic_device = self
            .mic_device
            .map(|d| d.trim().to_owned())
            .filter(|d| !d.is_empty());
        // Split first, then check each piece: a pasted list is many short terms. Checked before
        // the 200 cap so a long term past the cap is not silently dropped.
        check_term_lengths(&split_terms(&self.vocabulary))?;
        self.vocabulary = clean_vocabulary(&self.vocabulary);
        self.call_types = clean_call_types(&self.call_types)?;
        Ok(self)
    }

    /// No two of the toggle, idea, moment and marked-moment shortcuts may be the same key. Compared
    /// as parsed keys when they parse (so `Cmd+Shift+I` and `CmdOrCtrl+Shift+I` clash), else as text.
    fn check_shortcuts_differ(&self) -> Result<(), AppError> {
        let all = [
            ("start/stop", self.shortcut.as_str()),
            ("idea", self.idea_shortcut.as_str()),
            ("save moment", self.moment_shortcut.as_str()),
            ("marked moment", shortcut::MOMENT_SHORTCUT),
            ("Ask Huginn", self.live_shortcut.as_str()),
            ("Answer that", shortcut::ANSWER_SHORTCUT),
        ];
        for (i, (name_a, a)) in all.iter().enumerate() {
            for (name_b, b) in &all[i + 1..] {
                let same = match (shortcut::parse(a), shortcut::parse(b)) {
                    (Ok(x), Ok(y)) => x == y,
                    _ => a.eq_ignore_ascii_case(b),
                };
                if same {
                    return Err(AppError::Settings {
                        message: format!("the {name_a} and {name_b} shortcuts are the same key"),
                    });
                }
            }
        }
        Ok(())
    }

    /// Reads `path`. A missing file gives defaults. An unparsable file is renamed to
    /// `settings.json.bad` (never silently overwritten) and defaults are returned.
    pub fn load_from(path: &Path) -> Self {
        let text = match std::fs::read_to_string(path) {
            Ok(t) => t,
            Err(e) => {
                if e.kind() != std::io::ErrorKind::NotFound {
                    eprintln!("could not read {}: {e}; using defaults", path.display());
                }
                return Self::default();
            }
        };
        match serde_json::from_str::<Self>(&text) {
            Ok(mut s) => {
                // Cleaned, not normalized: normalize can fail, and that would reset the file.
                s.vocabulary = clean_vocabulary(&s.vocabulary);
                s
            }
            Err(e) => {
                let bad = path.with_extension("json.bad");
                match std::fs::rename(path, &bad) {
                    Ok(()) => eprintln!(
                        "{} is not valid settings ({e}); moved to {}, using defaults",
                        path.display(),
                        bad.display()
                    ),
                    Err(re) => eprintln!(
                        "{} is not valid settings ({e}) and could not be moved aside ({re}); using defaults",
                        path.display()
                    ),
                }
                Self::default()
            }
        }
    }

    /// Atomic: write a temp file next to the target, then rename it over.
    pub fn save_to(&self, path: &Path) -> Result<(), AppError> {
        let dir = path
            .parent()
            .ok_or_else(|| AppError::io("settings path has no parent"))?;
        std::fs::create_dir_all(dir).map_err(|e| AppError::io(format!("{}: {e}", dir.display())))?;
        let json = serde_json::to_string_pretty(self).map_err(AppError::io)?;
        let tmp = path.with_extension("json.tmp");
        std::fs::write(&tmp, json).map_err(|e| AppError::io(format!("{}: {e}", tmp.display())))?;
        std::fs::rename(&tmp, path).map_err(|e| {
            let _ = std::fs::remove_file(&tmp);
            AppError::io(format!("{}: {e}", path.display()))
        })
    }

    pub fn load(app: &AppHandle) -> Self {
        match settings_path(app) {
            Ok(p) => Self::load_from(&p),
            Err(e) => {
                eprintln!("settings: {e}; using defaults");
                Self::default()
            }
        }
    }

    pub fn save(&self, app: &AppHandle) -> Result<(), AppError> {
        self.save_to(&settings_path(app)?)
    }
}

fn settings_path(app: &AppHandle) -> Result<PathBuf, AppError> {
    let dir = app.path().app_config_dir().map_err(AppError::io)?;
    Ok(dir.join("settings.json"))
}

fn settings_err(message: &str) -> AppError {
    AppError::Settings {
        message: message.to_owned(),
    }
}

/// Every entry is split on `,`, `;` and newlines (a separator is never part of a name), control
/// characters are dropped, then terms are trimmed, de-duplicated (case-insensitive, first
/// spelling wins, order kept) and capped at 200. Does not reject anything: see `normalize`.
/// Drops repeats, keeps the order. An unknown value or more than `MAX_CALL_TYPES` is refused: the
/// UI only sends known values, so either one means a bug and should not be stored quietly.
fn clean_call_types(values: &[String]) -> Result<Vec<String>, AppError> {
    let mut out: Vec<String> = Vec::new();
    for v in values {
        if !CALL_TYPES.contains(&v.as_str()) {
            return Err(settings_err(&format!("unknown call type \"{v}\"")));
        }
        if !out.contains(v) {
            out.push(v.clone());
        }
    }
    if out.len() > MAX_CALL_TYPES {
        return Err(settings_err(&format!("pick at most {MAX_CALL_TYPES} call types")));
    }
    Ok(out)
}

pub fn clean_vocabulary(words: &[String]) -> Vec<String> {
    let mut seen = std::collections::HashSet::new();
    split_terms(words)
        .into_iter()
        .filter(|w| seen.insert(w.to_lowercase()))
        .take(MAX_VOCABULARY)
        .collect()
}

/// Splits on `,`, `;` and newlines, drops control characters, trims, drops empties.
fn split_terms(words: &[String]) -> Vec<String> {
    words
        .iter()
        .flat_map(|entry| entry.split([',', ';', '\n', '\r']))
        .map(|w| w.chars().filter(|c| !c.is_control()).collect::<String>().trim().to_owned())
        .filter(|w| !w.is_empty())
        .collect()
}

/// A term longer than this (in characters, after splitting) is rejected by `normalize`.
pub const MAX_TERM_CHARS: usize = 60;

/// The first term over `MAX_TERM_CHARS`, as an error that names it.
fn check_term_lengths(terms: &[String]) -> Result<(), AppError> {
    match terms.iter().find(|t| t.chars().count() > MAX_TERM_CHARS) {
        Some(term) => {
            let shown: String = term.chars().take(30).collect();
            Err(AppError::Settings {
                message: format!(
                    "the vocabulary term \"{shown}...\" is longer than {MAX_TERM_CHARS} characters"
                ),
            })
        }
        None => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir(tag: &str) -> PathBuf {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!("muninn-set-{tag}-{}-{nanos}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn defaults_match_the_spec() {
        let s = Settings::default();
        assert_eq!(s.notes_folder, "~/Documents/Muninn");
        assert_eq!(s.language, Language::Sr);
        assert_eq!(s.summarizer, Summarizer::Claude);
        assert!(!s.delete_audio_after_note);
        assert!(!s.open_at_login);
        assert_eq!(s.claude_model, "claude-sonnet-5-5");
        assert_eq!(s.ollama_model, "qwen3:14b");
        assert_eq!(s.ollama_url, "http://localhost:11434");
        assert_eq!(s.mic_device, None);
        assert_eq!(s.shortcut, "CmdOrCtrl+Shift+M");
        assert!(s.vocabulary.is_empty());
        assert!(s.huginn_facts.is_empty());
    }

    #[test]
    fn huginn_facts_load_empty_from_older_files_and_round_trip() {
        let old: Settings = serde_json::from_str(r#"{"notes_folder":"/tmp/n","language":"En"}"#).unwrap();
        assert!(old.huginn_facts.is_empty());
        let s = Settings { huginn_facts: "Pricing: 99 EUR for a yearly plan".to_owned(), ..Settings::default() };
        let back: Settings = serde_json::from_str(&serde_json::to_string(&s).unwrap()).unwrap();
        assert_eq!(back, s);
    }

    #[test]
    fn vir_defaults_and_older_json_without_the_vir_keys() {
        let s = Settings::default();
        assert_eq!(s.vir_enabled, None, "not decided yet: a later install is picked up");
        assert_eq!(s.vir_send, VirSend::Everything);
        assert_eq!(s.vir_command, "vir ingest --source muninn {file}");
        let old: Settings = serde_json::from_str(r#"{"notes_folder":"/tmp/n","language":"En"}"#).unwrap();
        assert_eq!(old.vir_enabled, None);
        assert_eq!(old.vir_send, VirSend::Everything);
        assert_eq!(old.vir_command, s.vir_command);
        assert_eq!(old.notes_folder, "/tmp/n");
        // `None` survives a save and a load: only a user choice ever becomes `Some`.
        let back: Settings = serde_json::from_str(&serde_json::to_string(&old).unwrap()).unwrap();
        assert_eq!(back.vir_enabled, None);
        let chosen = Settings { vir_enabled: Some(false), ..Settings::default() };
        let back: Settings = serde_json::from_str(&serde_json::to_string(&chosen).unwrap()).unwrap();
        assert_eq!(back.vir_enabled, Some(false));
    }

    #[test]
    fn separate_voices_is_on_by_default_and_for_older_settings_files() {
        assert!(Settings::default().separate_voices);
        let old: Settings = serde_json::from_str(r#"{"notes_folder":"/tmp/n","language":"En"}"#).unwrap();
        assert!(old.separate_voices, "a file without the key loads with the toggle ON");
        let off: Settings = serde_json::from_str(r#"{"separate_voices":false}"#).unwrap();
        assert!(!off.separate_voices);
    }

    #[test]
    fn pre_meeting_brief_is_on_by_default_and_for_older_settings_files() {
        assert!(Settings::default().pre_meeting_brief);
        let old: Settings = serde_json::from_str(r#"{"notes_folder":"/tmp/n","language":"En"}"#).unwrap();
        assert!(old.pre_meeting_brief, "a file without the key loads with the toggle ON");
        let off: Settings = serde_json::from_str(r#"{"pre_meeting_brief":false}"#).unwrap();
        assert!(!off.pre_meeting_brief);
    }

    #[test]
    fn normalize_checks_the_vir_command() {
        let with = |cmd: &str| Settings { vir_command: cmd.to_owned(), ..Settings::default() }.normalize();
        for bad in ["", "   ", "vir ingest", "\"\" {file}", "vir \"{file}"] {
            assert!(matches!(with(bad), Err(AppError::Settings { .. })), "{bad:?} must be rejected");
        }
        assert_eq!(with("  vir add {file}  ").unwrap().vir_command, "vir add {file}", "trimmed");
        assert!(with("/opt/bin/vir ingest --source muninn {file}").is_ok());
    }

    #[test]
    fn json_round_trip() {
        let s = Settings {
            notes_folder: "/tmp/n".to_owned(),
            language: Language::En,
            summarizer: Summarizer::Ollama,
            mic_device: Some("USB Mic".to_owned()),
            shortcut: "Alt+Shift+R".to_owned(),
            delete_audio_after_note: true,
            open_at_login: true,
            show_in_dock: true,
            vocabulary: vec!["GrowthQ".to_owned()],
            ..Settings::default()
        };
        let back: Settings = serde_json::from_str(&serde_json::to_string(&s).unwrap()).unwrap();
        assert_eq!(back, s);
    }

    #[test]
    fn missing_fields_fall_back_to_defaults() {
        let old = r#"{"notes_folder":"/tmp/n","language":"Sr","summarizer":"Ollama","delete_audio_after_note":false}"#;
        let s: Settings = serde_json::from_str(old).unwrap();
        assert_eq!(s.notes_folder, "/tmp/n");
        assert_eq!(s.summarizer, Summarizer::Ollama);
        assert_eq!(s.claude_model, "claude-sonnet-5-5");
        assert_eq!(s.shortcut, DEFAULT_SHORTCUT);
        assert!(s.huginn_facts.is_empty());
        let empty: Settings = serde_json::from_str("{}").unwrap();
        // A file without the first-run flag belongs to an existing user: no onboarding for them.
        assert!(empty.onboarding_done);
        assert_eq!(Settings { onboarding_done: false, ..empty }, Settings::default());
    }

    #[test]
    fn call_types_are_validated_deduplicated_and_capped() {
        let with = |v: &[&str]| {
            Settings { call_types: v.iter().map(|s| (*s).to_owned()).collect(), ..Settings::default() }.normalize()
        };
        assert_eq!(with(&["deals", "team", "deals"]).unwrap().call_types, vec!["deals", "team"]);
        assert!(with(&[]).unwrap().call_types.is_empty());
        assert!(with(&["investor"]).is_err());
        assert!(with(&["deals", "clients", "team", "engineering"]).is_err());
    }

    #[test]
    fn a_fresh_install_needs_onboarding_and_an_old_file_does_not() {
        assert!(!Settings::default().onboarding_done);
        let old: Settings = serde_json::from_str(r#"{"language":"Sr"}"#).unwrap();
        assert!(old.onboarding_done);
        assert!(old.call_types.is_empty());
    }

    #[test]
    fn absolute_folder_is_kept_and_tilde_is_expanded() {
        let abs_path = std::env::temp_dir().join("notes");
        let abs = Settings {
            notes_folder: abs_path.to_string_lossy().into_owned(),
            ..Settings::default()
        };
        assert_eq!(abs.notes_dir().unwrap(), abs_path);
        if let Some(home) = crate::paths::home_dir() {
            let p = Settings::default().notes_dir().unwrap();
            assert_eq!(p, home.join("Documents/Muninn"));
            // normalize stores the expanded path.
            let n = Settings::default().normalize().unwrap();
            assert_eq!(PathBuf::from(&n.notes_folder), home.join("Documents/Muninn"));
        }
    }

    // A10: before the fix a relative folder passed through untouched.
    #[test]
    fn a_relative_notes_folder_is_rejected() {
        for bad in ["notes", "./notes", "Meetings/2026"] {
            let s = Settings { notes_folder: bad.to_owned(), ..Settings::default() };
            assert!(s.notes_dir().is_err(), "{bad}");
            assert!(matches!(s.normalize(), Err(AppError::Settings { .. })), "{bad}");
        }
    }

    // A11+B6: before the fix `normalize` never looked at the URL.
    #[test]
    fn the_ollama_url_must_be_an_http_url_with_a_host() {
        let with = |url: &str| Settings { ollama_url: url.to_owned(), ..Settings::default() }.normalize();
        for ok in ["http://localhost:11434", "https://ollama.example.com", "http://192.168.1.20:11434", "  http://localhost:11434  "] {
            assert!(with(ok).is_ok(), "{ok}");
        }
        assert_eq!(with("  http://localhost:11434  ").unwrap().ollama_url, "http://localhost:11434");
        for bad in ["", "localhost:11434", "ftp://localhost", "file:///etc/passwd", "not a url", "http://"] {
            assert!(matches!(with(bad), Err(AppError::Settings { .. })), "{bad:?}");
        }
    }

    #[test]
    fn missing_file_gives_defaults() {
        let dir = temp_dir("missing");
        assert_eq!(Settings::load_from(&dir.join("settings.json")), Settings::default());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn unparsable_file_is_moved_aside_not_overwritten() {
        let dir = temp_dir("bad");
        let path = dir.join("settings.json");
        std::fs::write(&path, "{ not json").unwrap();
        assert_eq!(Settings::load_from(&path), Settings::default());
        assert!(!path.exists());
        assert_eq!(std::fs::read_to_string(dir.join("settings.json.bad")).unwrap(), "{ not json");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn unknown_enum_value_counts_as_unparsable() {
        let dir = temp_dir("badenum");
        let path = dir.join("settings.json");
        std::fs::write(&path, r#"{"language":"Klingon"}"#).unwrap();
        assert_eq!(Settings::load_from(&path), Settings::default());
        assert!(dir.join("settings.json.bad").exists());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn atomic_save_round_trips_and_leaves_no_temp_file() {
        let dir = temp_dir("save");
        let path = dir.join("nested").join("settings.json");
        let s = Settings {
            notes_folder: "/tmp/x".to_owned(),
            ..Settings::default()
        };
        s.save_to(&path).unwrap();
        s.save_to(&path).unwrap();
        assert_eq!(Settings::load_from(&path), s);
        let names: Vec<_> = std::fs::read_dir(path.parent().unwrap())
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        assert_eq!(names, ["settings.json"]);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn validation_rejects_an_empty_folder_and_shortcut() {
        let blank_folder = Settings {
            notes_folder: "   ".to_owned(),
            ..Settings::default()
        };
        assert!(matches!(blank_folder.normalize(), Err(AppError::Settings { .. })));
        let blank_shortcut = Settings {
            shortcut: " ".to_owned(),
            ..Settings::default()
        };
        assert!(matches!(blank_shortcut.normalize(), Err(AppError::Settings { .. })));
    }

    #[test]
    fn a_blank_mic_name_means_the_default_device() {
        let s = Settings {
            mic_device: Some("  ".to_owned()),
            ..Settings::default()
        };
        assert_eq!(s.normalize().unwrap().mic_device, None);
    }

    #[test]
    fn vocabulary_is_trimmed_deduplicated_and_capped() {
        let words: Vec<String> = [" GrowthQ ", "", "growthq", "Muninn", "  "]
            .iter()
            .map(|s| (*s).to_owned())
            .collect();
        assert_eq!(clean_vocabulary(&words), ["GrowthQ", "Muninn"]);
        let many: Vec<String> = (0..300).map(|i| format!("term{i}")).collect();
        assert_eq!(clean_vocabulary(&many).len(), MAX_VOCABULARY);
    }

    fn strings(items: &[&str]) -> Vec<String> {
        items.iter().map(|s| (*s).to_owned()).collect()
    }

    #[test]
    fn clean_vocabulary_splits_on_comma_semicolon_and_newline() {
        let out = clean_vocabulary(&strings(&["Pripremi, Supabase;Muninn\nGrowthQ\r\nNext.js"]));
        assert_eq!(out, ["Pripremi", "Supabase", "Muninn", "GrowthQ", "Next.js"]);
    }

    #[test]
    fn clean_vocabulary_drops_control_characters() {
        assert_eq!(clean_vocabulary(&strings(&["Mu\0ninn", "Grow\u{7}thQ", "\t"])), ["Muninn", "GrowthQ"]);
    }

    #[test]
    fn clean_vocabulary_deduplicates_after_splitting_and_keeps_order() {
        assert_eq!(clean_vocabulary(&strings(&["a, A", "b", "B; c", "a"])), ["a", "b", "c"]);
        assert_eq!(clean_vocabulary(&strings(&["Zeta", "Alfa", "Beta"])), ["Zeta", "Alfa", "Beta"]);
    }

    #[test]
    fn clean_vocabulary_caps_at_200_counted_after_splitting() {
        let one_entry = (0..300).map(|i| format!("t{i}")).collect::<Vec<_>>().join(", ");
        let out = clean_vocabulary(&[one_entry]);
        assert_eq!(out.len(), MAX_VOCABULARY);
        assert_eq!(out[0], "t0");
        assert_eq!(out[199], "t199");
    }

    #[test]
    fn clean_vocabulary_of_nothing_is_empty() {
        assert!(clean_vocabulary(&[]).is_empty());
        assert!(clean_vocabulary(&strings(&["", "   ", ",;\n", " , "])).is_empty());
    }

    fn with_vocabulary(words: &[&str]) -> Settings {
        Settings { vocabulary: strings(words), ..Settings::default() }
    }

    #[test]
    fn normalize_rejects_a_61_character_term_and_names_it() {
        let long = "x".repeat(61);
        let err = with_vocabulary(&["ok", &long]).normalize().unwrap_err();
        let AppError::Settings { message } = err else { panic!("wrong error") };
        assert!(message.contains(&"x".repeat(30)), "{message}");
        assert!(message.contains("60"), "{message}");
        assert!(with_vocabulary(&[&"x".repeat(60)]).normalize().is_ok());
        // Counted in characters, not bytes.
        assert!(with_vocabulary(&[&"š".repeat(60)]).normalize().is_ok());
        assert!(with_vocabulary(&[&"š".repeat(61)]).normalize().is_err());
    }

    #[test]
    fn normalize_accepts_a_list_that_is_only_valid_after_splitting() {
        let (a, b, c) = ("a".repeat(40), "b".repeat(40), "c".repeat(40));
        let pasted = format!("{a}, {b}; {c}"); // 124 characters as one entry
        let out = with_vocabulary(&[&pasted]).normalize().unwrap().vocabulary;
        assert_eq!(out, [a, b, c]);
    }

    #[test]
    fn load_from_cleans_the_vocabulary() {
        let dir = temp_dir("vocab");
        let path = dir.join("settings.json");
        let many: Vec<String> = (0..300).map(|i| format!("\"term{i}\"")).collect();
        let text = format!(
            r#"{{"vocabulary":["GrowthQ","growthq"," Muninn ","A, B",{}]}}"#,
            many.join(",")
        );
        std::fs::write(&path, text).unwrap();
        let s = Settings::load_from(&path);
        assert_eq!(s.vocabulary.len(), MAX_VOCABULARY);
        assert_eq!(&s.vocabulary[..4], ["GrowthQ", "Muninn", "A", "B"]);
        // No `vocabulary` key: empty, and the file is not moved aside.
        std::fs::write(&path, r#"{"shortcut":"Alt+Shift+R"}"#).unwrap();
        assert!(Settings::load_from(&path).vocabulary.is_empty());
        assert!(path.exists());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn m9_defaults_and_old_files() {
        let s = Settings::default();
        assert_eq!(s.idea_shortcut, "CmdOrCtrl+Shift+I");
        assert_eq!(s.moment_shortcut, "CmdOrCtrl+Shift+S");
        assert_eq!(s.moment_seconds, 90);
        assert!(s.normalize().is_ok());
        let old: Settings = serde_json::from_str(r#"{"shortcut":"Alt+Shift+R"}"#).unwrap();
        assert_eq!(old.moment_seconds, 90);
    }

    #[test]
    fn moment_seconds_accepts_only_60_90_180() {
        for ok in [60, 90, 180] {
            let s = Settings { moment_seconds: ok, ..Settings::default() };
            assert_eq!(s.normalize().unwrap().moment_seconds, ok);
        }
        for bad in [0, 30, 61, 120, 181, 600] {
            let s = Settings { moment_seconds: bad, ..Settings::default() };
            assert!(matches!(s.normalize(), Err(AppError::Settings { .. })), "{bad}");
        }
    }

    #[test]
    fn two_equal_shortcuts_are_rejected() {
        let clash = |toggle: &str, idea: &str, moment: &str| {
            Settings {
                shortcut: toggle.to_owned(),
                idea_shortcut: idea.to_owned(),
                moment_shortcut: moment.to_owned(),
                ..Settings::default()
            }
            .normalize()
        };
        assert!(clash("Alt+Shift+R", "CmdOrCtrl+Shift+I", "CmdOrCtrl+Shift+S").is_ok());
        // toggle = idea, toggle = moment, idea = moment
        assert!(matches!(clash("CmdOrCtrl+Shift+I", "CmdOrCtrl+Shift+I", "CmdOrCtrl+Shift+S"), Err(AppError::Settings { .. })));
        assert!(matches!(clash("CmdOrCtrl+Shift+S", "CmdOrCtrl+Shift+I", "CmdOrCtrl+Shift+S"), Err(AppError::Settings { .. })));
        assert!(matches!(clash("CmdOrCtrl+Shift+M", "Alt+I", "Alt+I"), Err(AppError::Settings { .. })));
        // the marked-moment key (Cmd+M) is taken too, and spelling does not matter
        assert!(matches!(clash("CmdOrCtrl+Shift+M", "CmdOrCtrl+M", "Alt+S"), Err(AppError::Settings { .. })));
        assert!(matches!(clash("CmdOrCtrl+Shift+M", "Alt+I", "cmdorctrl+m"), Err(AppError::Settings { .. })));
    }

    #[test]
    fn the_live_huginn_shortcut_is_checked_like_the_others() {
        let with = |live: &str| Settings { live_shortcut: live.to_owned(), ..Settings::default() }.normalize();
        assert_eq!(with("  CmdOrCtrl+Shift+J ").unwrap().live_shortcut, "CmdOrCtrl+Shift+J");
        assert!(matches!(with(""), Err(AppError::Settings { .. })));
        assert!(matches!(with("Cmd+Banana+"), Err(AppError::Settings { .. })), "malformed");
        assert!(matches!(with("CmdOrCtrl+M"), Err(AppError::Settings { .. })), "clashes with marked moment");
        let idea = Settings::default().idea_shortcut;
        assert!(matches!(with(&idea), Err(AppError::Settings { .. })), "clashes with idea");
    }

    #[test]
    fn no_shortcut_may_take_the_answer_that_key() {
        let taken = Settings { idea_shortcut: crate::shortcut::ANSWER_SHORTCUT.to_owned(), ..Settings::default() };
        assert!(taken.normalize().is_err(), "the fixed Answer that key is not for another action");
        assert!(Settings::default().normalize().is_ok());
    }

    #[test]
    fn live_source_defaults_to_local_and_old_settings_load() {
        assert_eq!(Settings::default().live_source, LiveSource::Local);
        let old: Settings = serde_json::from_str(r#"{"notes_folder":"~/Obsidian/Meetings"}"#).unwrap();
        assert_eq!(old.live_source, LiveSource::Local);
    }
}
