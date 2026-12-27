//! The note file: a port of meet.py `write_note` with the v1 note format contract (BRIEF2.md
//! section 0) as frontmatter, plus `read_note` for the meetings list and rerun later.
//!
//! The format is a public API (Vir reads it): change the key order or names only with a version
//! bump. The reader ignores unknown keys.

// `read_note` and the `Note` fields are consumed by the meetings list (M4) and rerun (M3).
#![allow(dead_code)]

use std::collections::{HashMap, HashSet};
use std::fs::OpenOptions;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, MutexGuard, PoisonError};

use chrono::{DateTime, FixedOffset};
use chrono_tz::Europe::Belgrade;
use serde::Serialize;
use specta::Type;

use crate::actions::{parse_actions, Owner};
use crate::error::AppError;
use crate::labels::{self, Labels, Section};
use crate::notepad::{LineKind, NoteLine, Tag};
use crate::transcribe::fmt_ts;

/// Contract version written as `muninn: 1`.
pub const CONTRACT_VERSION: u32 = 1;
const DEFAULT_TITLE: &str = "Sastanak";
const FILE_TITLE_MAX_CHARS: usize = 80;
const SLUG_MAX_CHARS: usize = 40;
/// Same limit as `MAX_CHARS` in ProjectPicker.tsx.
const PROJECT_MAX_CHARS: usize = 80;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NoteMeta {
    pub muninn: u32,
    pub source: String,
    pub kind: String,
    pub id: String,
    /// ISO 8601 with the Europe/Belgrade offset, e.g. `2026-11-17T14:05:00+01:00`.
    pub date: String,
    pub title: String,
    pub duration_min: u32,
    pub mode: Option<String>,
    pub people: Vec<String>,
    pub project: Option<String>,
    pub language: String,
    /// `claude`, `ollama`, or `None` when no summary engine produced the summary.
    pub summary_engine: Option<String>,
    pub consent: String,
    pub consent_at: Option<String>,
    pub audio_deleted: bool,
    pub url: Option<String>,
    /// Names from the calendar invite (M24), for Huginn. Optional key: absent when empty.
    pub invited: Vec<String>,
    /// Meeting template (M25): `interview`, `one_on_one`, `deals` or `sales`. Optional key after `invited`:
    /// absent means the general template.
    pub template: Option<String>,
    /// `user` when the user picked `template` by hand in the note view (then `template` is written
    /// even for `general`). Absent when Huginn or the title picked it: a Reprocess may pick again.
    /// Optional key right after `template`.
    pub template_by: Option<String>,
    /// Which words the note's headings and speakers use. Optional key `labels: en` right after
    /// `template_by`; absent means Serbian, so a Serbian note is byte for byte what it was.
    pub labels: Labels,
    /// `huginn` when the title is Huginn's, not the user's or the calendar's: such a title never
    /// brings the note into a live call (`brief::build_live_brief`). Optional key, the last one.
    pub title_by: Option<String>,
}

/// The `title_by` value of a title Huginn made up.
pub const TITLE_BY_HUGINN: &str = "huginn";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Note {
    pub meta: NoteMeta,
    /// The summary sections only: `## Moje beleške` is split out into `my_notes`.
    pub summary_md: String,
    /// Parsed from `## Moje beleške` (hand-edited junk lines are skipped).
    pub my_notes: Vec<ParsedNoteLine>,
    /// Transcript lines without the `> ` quote prefix, joined by `\n`.
    pub transcript: String,
}

/// One line of `## Moje beleške` read back from a note.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Type)]
pub struct ParsedNoteLine {
    /// Whole seconds from the start of the recording.
    pub ts_s: u32,
    pub tag: Option<Tag>,
    pub kind: LineKind,
    pub text: String,
}

impl ParsedNoteLine {
    /// What the note shows for a line: the same cut (whole seconds, trimmed text) the reader
    /// gets back, so a summary built from fresh lines and one built from the note agree.
    /// Lines with nothing to show (no text, not a moment) are dropped.
    pub fn from_lines(lines: &[NoteLine]) -> Vec<Self> {
        lines
            .iter()
            .filter_map(|l| {
                let text = l.text.trim().to_owned();
                (l.kind == LineKind::Moment || !text.is_empty()).then_some(Self {
                    ts_s: l.t_ms / 1000,
                    tag: if l.kind == LineKind::Moment { None } else { l.tag },
                    kind: l.kind,
                    text,
                })
            })
            .collect()
    }
}

impl ParsedNoteLine {
    /// `[03:12] {decision} text`: braces rather than `#tag` (it would pollute Obsidian's tag
    /// index) or `[ ]` (it collides with checkboxes). The note file prefixes it with `- `; the
    /// summary prompt lists it as is.
    pub fn display(&self) -> String {
        let mut out = format!("[{}]", fmt_ts(f64::from(self.ts_s)));
        if self.kind == LineKind::Moment {
            out.push_str(" {moment}");
        } else if let Some(tag) = self.tag {
            out.push_str(match tag {
                Tag::Action => " {action}",
                Tag::Decision => " {decision}",
                Tag::Question => " {question}",
            });
        }
        if !self.text.is_empty() {
            out.push(' ');
            out.push_str(&self.text);
        }
        out
    }
}

fn render_my_note(line: &ParsedNoteLine) -> String {
    format!("- {}", line.display())
}

/// The `## Moje beleške` section, or `None` when there is nothing to write.
fn render_my_notes_section(lines: &[NoteLine], labels: Labels) -> Option<String> {
    render_parsed_notes_section(&ParsedNoteLine::from_lines(lines), labels)
}

fn render_parsed_notes_section(parsed: &[ParsedNoteLine], labels: Labels) -> Option<String> {
    if parsed.is_empty() {
        return None;
    }
    let body = parsed.iter().map(render_my_note).collect::<Vec<_>>().join("\n");
    Some(format!("{}\n\n{body}", labels.heading_line(Section::MyNotes)))
}

/// `mm:ss` or `h:mm:ss` to seconds.
fn parse_ts(s: &str) -> Option<u32> {
    let mut total = 0u32;
    let parts: Vec<&str> = s.split(':').collect();
    if !(2..=3).contains(&parts.len()) {
        return None;
    }
    for (i, p) in parts.iter().enumerate() {
        if p.is_empty() || p.len() > 2 && i > 0 || !p.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        let n: u32 = p.parse().ok()?;
        if i > 0 && n >= 60 {
            return None;
        }
        total = total.checked_mul(60)?.checked_add(n)?;
    }
    Some(total)
}

/// One list item of the section. `None` for anything that is not a note line.
fn parse_my_note(line: &str) -> Option<ParsedNoteLine> {
    let rest = line.trim().strip_prefix("- ").or_else(|| line.trim().strip_prefix("* "))?;
    let rest = rest.trim_start().strip_prefix('[')?;
    let (ts, rest) = rest.split_once(']')?;
    let ts_s = parse_ts(ts.trim())?;
    let rest = rest.trim();
    let mut tag = None;
    let mut kind = LineKind::Text;
    let mut text = rest;
    if let Some(after_brace) = rest.strip_prefix('{') {
        if let Some((word, after)) = after_brace.split_once('}') {
            let known = match word.trim().to_ascii_lowercase().as_str() {
                "action" => Some((Some(Tag::Action), LineKind::Text)),
                "decision" => Some((Some(Tag::Decision), LineKind::Text)),
                "question" => Some((Some(Tag::Question), LineKind::Text)),
                "moment" => Some((None, LineKind::Moment)),
                _ => None,
            };
            if let Some((t, k)) = known {
                tag = t;
                kind = k;
                text = after.trim();
            }
        }
    }
    if kind == LineKind::Text && text.is_empty() {
        return None;
    }
    Some(ParsedNoteLine {
        ts_s,
        tag,
        kind,
        text: text.to_owned(),
    })
}

/// Splits the summary region into the summary and the notepad section. The section starts at
/// the `## Moje beleške` line and runs to the next `## ` heading; anything after it stays in
/// the summary.
fn split_my_notes(region: &str) -> (String, Vec<ParsedNoteLine>) {
    let mut before = Vec::new();
    let mut section = Vec::new();
    let mut after = Vec::new();
    let mut state = 0; // 0 before, 1 inside, 2 after
    for line in region.lines() {
        match state {
            0 if labels::section_of_line(line) == Some(Section::MyNotes) => state = 1,
            0 => before.push(line),
            1 if line.starts_with("## ") => {
                state = 2;
                after.push(line);
            }
            1 => section.push(line),
            _ => after.push(line),
        }
    }
    let my_notes = section.iter().filter_map(|l| parse_my_note(l)).collect();
    let mut summary = before.join("\n").trim().to_owned();
    let rest = after.join("\n");
    if !rest.trim().is_empty() {
        summary.push_str("\n\n");
        summary.push_str(rest.trim());
    }
    (summary, my_notes)
}

/// Display title: control characters and runs of whitespace become one space; empty becomes
/// "Sastanak". (meet.py used the raw title; a newline there would break the frontmatter.)
pub fn clean_title(title: &str) -> String {
    let t = title.split_whitespace().collect::<Vec<_>>().join(" ");
    if t.is_empty() {
        DEFAULT_TITLE.to_owned()
    } else {
        t
    }
}

/// The titles a recording gets when nobody named it (popover, shortcut, "Snimam?" prompt), and the
/// ones calendars use for nothing in particular.
const UNNAMED_WORDS: [&str; 5] = ["sastanak", "meeting", "razgovor", "call", "poziv"];

/// True for a title that says nothing: only `UNNAMED_WORDS`, with or without a number. Such a
/// title is the only kind Huginn may replace. "HR", "1:1" and "Sastanak Acme" are names.
pub fn is_unnamed(title: &str) -> bool {
    let title = clean_title(title).to_lowercase();
    let mut words = title
        .split(|c: char| !c.is_alphanumeric())
        .filter(|w| !w.is_empty() && !w.chars().all(|c| c.is_ascii_digit()))
        .peekable();
    words.peek().is_some() && words.all(|w| UNNAMED_WORDS.contains(&w))
}

/// meet.py: `re.sub(r"[^\w\- ]", "", title).strip() or "Sastanak"` (length-capped for the
/// file system).
pub fn safe_file_title(title: &str) -> String {
    let kept: String = title
        .chars()
        .filter(|c| c.is_alphanumeric() || matches!(c, '_' | '-' | ' '))
        .take(FILE_TITLE_MAX_CHARS)
        .collect();
    let kept = kept.trim();
    if kept.is_empty() {
        DEFAULT_TITLE.to_owned()
    } else {
        kept.to_owned()
    }
}

/// Lowercase ASCII with hyphens; Serbian letters are transliterated (đ becomes dj).
pub fn slug(title: &str) -> String {
    let mut out = String::new();
    for c in title.chars().flat_map(char::to_lowercase) {
        match c {
            'š' => out.push('s'),
            'č' | 'ć' => out.push('c'),
            'ž' => out.push('z'),
            'đ' => out.push_str("dj"),
            c if c.is_ascii_alphanumeric() => out.push(c),
            _ => {
                if !out.is_empty() && !out.ends_with('-') {
                    out.push('-');
                }
            }
        }
    }
    let mut out: String = out.trim_end_matches('-').chars().take(SLUG_MAX_CHARS).collect();
    while out.ends_with('-') {
        out.pop();
    }
    if out.is_empty() {
        "sastanak".to_owned()
    } else {
        out
    }
}

/// `YYYY-MM-DD HHMM Title.md`, in Europe/Belgrade.
pub fn note_file_name(title: &str, started: DateTime<FixedOffset>) -> String {
    let local = started.with_timezone(&Belgrade);
    format!("{} {}.md", local.format("%Y-%m-%d %H%M"), safe_file_title(title))
}

impl NoteMeta {
    /// The same note in another label set: the `Ja` / `Oni` people list follows it.
    pub fn with_labels(mut self, labels: Labels) -> Self {
        if self.people == [self.labels.me(), self.labels.them()] {
            self.people = vec![labels.me().to_owned(), labels.them().to_owned()];
        }
        self.labels = labels;
        self
    }

    /// Frontmatter of an online meeting note (`kind: meeting`, `mode: online`).
    pub fn meeting(
        title: &str,
        started: DateTime<FixedOffset>,
        duration_min: u32,
        language: &str,
        summary_engine: Option<&str>,
        audio_deleted: bool,
    ) -> Self {
        let title = clean_title(title);
        let local = started.with_timezone(&Belgrade);
        Self {
            muninn: CONTRACT_VERSION,
            source: "muninn".to_owned(),
            kind: "meeting".to_owned(),
            id: format!("{}-{}", local.format("%Y-%m-%d-%H%M"), slug(&title)),
            date: local.format("%Y-%m-%dT%H:%M:%S%:z").to_string(),
            title,
            duration_min,
            mode: Some("online".to_owned()),
            // Transcript labels and action lines use Ja / Oni, so the people list does too.
            people: vec!["Ja".to_owned(), "Oni".to_owned()],
            project: None,
            language: language.to_owned(),
            summary_engine: summary_engine.map(str::to_owned),
            consent: "n/a".to_owned(),
            consent_at: None,
            audio_deleted,
            url: None,
            invited: Vec::new(),
            template: None,
            template_by: None,
            labels: Labels::Sr,
            title_by: None,
        }
    }
}

/// The folders under the notes folder that hold ideas and moments (M9).
pub const IDEAS_DIR: &str = "Ideas";
pub const MOMENTS_DIR: &str = "Moments";

/// Fallback titles when nothing better is known.
pub const IDEA_TITLE: &str = "Ideja";
pub const MOMENT_TITLE: &str = "Moment";

impl NoteMeta {
    fn base(kind: &str, title: &str, started: DateTime<FixedOffset>, language: &str) -> Self {
        let title = clean_title(title);
        let local = started.with_timezone(&Belgrade);
        Self {
            muninn: CONTRACT_VERSION,
            source: "muninn".to_owned(),
            kind: kind.to_owned(),
            id: format!("{}-{}", local.format("%Y-%m-%d-%H%M"), slug(&title)),
            date: local.format("%Y-%m-%dT%H:%M:%S%:z").to_string(),
            title,
            duration_min: 0,
            mode: None,
            people: Vec::new(),
            project: None,
            language: language.to_owned(),
            summary_engine: None,
            consent: "n/a".to_owned(),
            consent_at: None,
            audio_deleted: false,
            url: None,
            invited: Vec::new(),
            template: None,
            template_by: None,
            labels: Labels::Sr,
            title_by: None,
        }
    }

    /// Frontmatter of an idea note: spoken by me alone, no mode.
    pub fn idea(
        title: &str,
        started: DateTime<FixedOffset>,
        duration_min: u32,
        language: &str,
        summary_engine: Option<&str>,
    ) -> Self {
        Self {
            duration_min,
            people: vec!["Ja".to_owned()],
            summary_engine: summary_engine.map(str::to_owned),
            ..Self::base("idea", title, started, language)
        }
    }

    /// Frontmatter of an in-person note (M10): a meeting (the contract has no in-person kind),
    /// `mode: in_person`, one neutral speaker, verbal consent heard at `consent_at` (`mm:ss`).
    pub fn in_person(
        title: &str,
        started: DateTime<FixedOffset>,
        duration_min: u32,
        language: &str,
        summary_engine: Option<&str>,
        consent_at: &str,
    ) -> Self {
        Self {
            duration_min,
            mode: Some("in_person".to_owned()),
            people: vec![crate::transcribe::Speaker::Room.label().to_owned()],
            summary_engine: summary_engine.map(str::to_owned),
            consent: "verbal".to_owned(),
            consent_at: Some(consent_at.to_owned()),
            ..Self::base("meeting", title, started, language)
        }
    }

    /// Frontmatter of a saved moment: `seconds` of audio, rounded up to whole minutes (at least 1).
    pub fn moment(
        title: &str,
        started: DateTime<FixedOffset>,
        seconds: u32,
        url: Option<&str>,
        language: &str,
        summary_engine: Option<&str>,
    ) -> Self {
        Self {
            duration_min: seconds.div_ceil(60).max(1),
            summary_engine: summary_engine.map(str::to_owned),
            url: url.map(str::to_owned),
            ..Self::base("moment", title, started, language)
        }
    }
}

fn yaml_str(s: &str) -> String {
    // Control characters (a newline in an untrusted value would start a new frontmatter key)
    // become spaces; the parser has no escapes for them.
    let s: String = s.chars().map(|c| if c.is_control() { ' ' } else { c }).collect();
    format!("\"{}\"", s.replace('\\', "\\\\").replace('"', "\\\""))
}

fn yaml_opt(s: Option<&str>) -> String {
    s.map_or_else(|| "null".to_owned(), yaml_str)
}

/// The note, exactly: frontmatter in contract order, `# Title`, the summary, the collapsed
/// transcript callout with every transcript line prefixed `> `.
pub fn render_note(meta: &NoteMeta, summary_md: &str, transcript: &str) -> String {
    render_note_with_notes(meta, summary_md, &[], transcript)
}

/// `render_note` with the `## Moje beleške` section between the summary and the transcript
/// callout. The section is left out when `my_lines` has nothing to show.
pub fn render_note_with_notes(
    meta: &NoteMeta,
    summary_md: &str,
    my_lines: &[NoteLine],
    transcript: &str,
) -> String {
    render_note_with_section(meta, summary_md, render_my_notes_section(my_lines, meta.labels), transcript)
}

/// `render_note_with_notes` with the notepad section already rendered (or `None`).
fn render_note_with_section(
    meta: &NoteMeta,
    summary_md: &str,
    notes_section: Option<String>,
    transcript: &str,
) -> String {
    let summary_block = match notes_section {
        Some(section) => format!("{}\n\n{section}", summary_md.trim_end()),
        None => summary_md.trim_end().to_owned(),
    };
    let people = meta.people.iter().map(|p| yaml_str(p)).collect::<Vec<_>>().join(", ");
    let transcript_block = transcript
        .lines()
        .map(|l| format!("> {l}"))
        .collect::<Vec<_>>()
        .join("\n");
    let mode = meta.mode.as_deref().map_or_else(|| "null".to_owned(), str::to_owned);
    // Optional key, last in the frontmatter: absent when nobody was invited, so a note without
    // an invite is byte for byte what it was before M24.
    let invited = if meta.invited.is_empty() {
        String::new()
    } else {
        let list = meta.invited.iter().map(|p| yaml_str(p)).collect::<Vec<_>>().join(", ");
        format!("invited: [{list}]\n")
    };
    // Same for the template (M25), after `invited`: absent for the general template.
    let invited = match meta.template.as_deref() {
        Some(t) => format!("{invited}template: {t}\n"),
        None => invited,
    };
    // Who picked it, right after `template`: only there for a template the user chose.
    let invited = match meta.template_by.as_deref() {
        Some(by) => format!("{invited}template_by: {by}\n"),
        None => invited,
    };
    // The English label set (labels.rs), after `template_by`: absent for Serbian.
    let invited = match meta.labels.key() {
        Some(k) => format!("{invited}labels: {k}\n"),
        None => invited,
    };
    let invited = match meta.title_by.as_deref() {
        Some(by) => format!("{invited}title_by: {by}\n"),
        None => invited,
    };
    format!(
        "---\n\
         muninn: {}\n\
         source: {}\n\
         kind: {}\n\
         id: {}\n\
         date: {}\n\
         title: {}\n\
         duration_min: {}\n\
         mode: {}\n\
         people: [{}]\n\
         project: {}\n\
         language: {}\n\
         summary_engine: {}\n\
         consent: {}\n\
         consent_at: {}\n\
         audio_deleted: {}\n\
         url: {}\n\
         {}\
         ---\n\n\
         # {}\n\n\
         {}\n\n\
         {}\n\
         {}\n",
        meta.muninn,
        meta.source,
        meta.kind,
        meta.id,
        meta.date,
        yaml_str(&meta.title),
        meta.duration_min,
        mode,
        people,
        yaml_opt(meta.project.as_deref()),
        meta.language,
        meta.summary_engine.as_deref().map_or_else(|| "null".to_owned(), str::to_owned),
        meta.consent,
        yaml_opt(meta.consent_at.as_deref()),
        meta.audio_deleted,
        yaml_opt(meta.url.as_deref()),
        invited,
        meta.title,
        summary_block,
        meta.labels.callout(),
        transcript_block,
    )
}

/// Writes the note into `dir` (created if missing). An existing file is never overwritten:
/// `... Title 2.md`, `... Title 3.md`. Returns the path written.
pub fn write_note(
    dir: &Path,
    started: DateTime<FixedOffset>,
    meta: &NoteMeta,
    summary_md: &str,
    transcript: &str,
) -> Result<PathBuf, AppError> {
    write_note_with_notes(dir, started, meta, summary_md, &[], transcript)
}

/// `write_note` with the user's notepad lines (see `render_note_with_notes`).
pub fn write_note_with_notes(
    dir: &Path,
    started: DateTime<FixedOffset>,
    meta: &NoteMeta,
    summary_md: &str,
    my_lines: &[NoteLine],
    transcript: &str,
) -> Result<PathBuf, AppError> {
    std::fs::create_dir_all(dir)
        .map_err(|e| AppError::io(format!("{}: {e}", dir.display())))?;
    let name = note_file_name(&meta.title, started);
    let stem = name.strip_suffix(".md").unwrap_or(&name);
    let _guard = lock_note_writes();
    for n in 1u32.. {
        // The id is rendered per candidate: `X 2.md` is a different note from `X.md` and must not
        // share its `id` (the contract calls the id unique). Ids use hyphens, so the suffix is `-2`.
        let (file, text) = if n == 1 {
            (format!("{stem}.md"), render_note_with_notes(meta, summary_md, my_lines, transcript))
        } else {
            let numbered = NoteMeta { id: format!("{}-{n}", meta.id), ..meta.clone() };
            (
                format!("{stem} {n}.md"),
                render_note_with_notes(&numbered, summary_md, my_lines, transcript),
            )
        };
        let path = dir.join(file);
        if write_new(&path, &text)? {
            return Ok(path);
        }
    }
    unreachable!("the loop only ends by returning")
}

// ---------- writing files safely ----------

/// Every read-modify-write of a note, and every creation of one, runs under this lock, so a tick
/// racing a rerun cannot publish the older text. Held for the whole read-to-rename span.
static NOTE_WRITE: Mutex<()> = Mutex::new(());

pub fn lock_note_writes() -> MutexGuard<'static, ()> {
    NOTE_WRITE.lock().unwrap_or_else(PoisonError::into_inner)
}

/// A temp name no other write can share: `.<name>.<pid>-<n>.muninn-tmp` next to `path`.
fn temp_path(path: &Path) -> Result<PathBuf, AppError> {
    static SEQ: AtomicU64 = AtomicU64::new(0);
    let name = path
        .file_name()
        .ok_or_else(|| note_err(format!("{} has no file name", path.display())))?
        .to_string_lossy();
    let n = SEQ.fetch_add(1, Ordering::Relaxed);
    Ok(path.with_file_name(format!(".{name}.{}-{n}.muninn-tmp", std::process::id())))
}

/// Creates `tmp` (never an existing file), writes `text` and syncs it to disk.
fn write_temp(tmp: &Path, text: &str) -> std::io::Result<()> {
    let mut f = OpenOptions::new().write(true).create_new(true).open(tmp)?;
    f.write_all(text.as_bytes())?;
    f.sync_all()
}

/// Temp file in the same folder (synced), then rename over `path`; the permissions of an existing
/// `path` carry over. On any error `path` is untouched and the temp file is removed.
pub fn write_atomic(path: &Path, text: &str) -> Result<(), AppError> {
    let tmp = temp_path(path)?;
    let result = write_temp(&tmp, text)
        .and_then(|()| match std::fs::metadata(path) {
            Ok(meta) => std::fs::set_permissions(&tmp, meta.permissions()),
            Err(_) => Ok(()),
        })
        .and_then(|()| std::fs::rename(&tmp, path));
    result.map_err(|e| {
        let _ = std::fs::remove_file(&tmp);
        AppError::io(format!("{}: {e}", path.display()))
    })
}

/// Publishes a new file without ever overwriting one: the text is written and synced to a temp
/// file, then hard-linked to `path` (fails when `path` exists), then the temp is removed. A failed
/// write therefore never leaves a partial note under the final name. `Ok(false)`: `path` exists.
pub fn write_new(path: &Path, text: &str) -> Result<bool, AppError> {
    let tmp = temp_path(path)?;
    let linked = write_temp(&tmp, text).and_then(|()| std::fs::hard_link(&tmp, path));
    let _ = std::fs::remove_file(&tmp);
    match linked {
        Ok(()) => Ok(true),
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => Ok(false),
        Err(e) => Err(AppError::io(format!("{}: {e}", path.display()))),
    }
}

// ---------- reading ----------

#[derive(Debug, Clone, PartialEq)]
enum Value {
    Null,
    Bool(bool),
    Int(u32),
    Str(String),
    List(Vec<String>),
}

/// Parses a double-quoted YAML string at the start of `s`; returns the value and the rest.
fn parse_quoted(s: &str) -> Option<(String, &str)> {
    let mut chars = s.strip_prefix('"')?.char_indices();
    let mut out = String::new();
    while let Some((i, c)) = chars.next() {
        match c {
            '"' => return Some((out, &s[i + 2..])),
            '\\' => match chars.next()?.1 {
                'n' => out.push('\n'),
                't' => out.push('\t'),
                other => out.push(other),
            },
            c => out.push(c),
        }
    }
    None
}

fn parse_list(inner: &str) -> Vec<String> {
    let mut items = Vec::new();
    let mut rest = inner.trim();
    while !rest.is_empty() {
        if let Some((s, after)) = parse_quoted(rest) {
            items.push(s);
            rest = after.trim_start().trim_start_matches(',').trim_start();
        } else {
            let (item, after) = rest.split_once(',').unwrap_or((rest, ""));
            items.push(item.trim().to_owned());
            rest = after.trim_start();
        }
    }
    items
}

fn parse_value(raw: &str) -> Value {
    let raw = raw.trim();
    if let Some((s, _)) = parse_quoted(raw) {
        return Value::Str(s);
    }
    if let Some(inner) = raw.strip_prefix('[') {
        let inner = inner.rsplit_once(']').map_or(inner, |(i, _)| i);
        return Value::List(parse_list(inner));
    }
    // Plain scalar; drop a trailing ` # comment`.
    let plain = raw.split(" #").next().unwrap_or(raw).trim();
    match plain {
        "" | "null" | "~" => Value::Null,
        "true" => Value::Bool(true),
        "false" => Value::Bool(false),
        p => p.parse::<u32>().map_or_else(|_| Value::Str(p.to_owned()), Value::Int),
    }
}

fn note_err(message: impl std::fmt::Display) -> AppError {
    AppError::Note {
        message: message.to_string(),
    }
}

/// `loose` accepts a note without the `muninn` key (the old meet.py format).
fn meta_from(map: &HashMap<String, Value>, loose: bool) -> Result<NoteMeta, AppError> {
    let text = |k: &str| match map.get(k) {
        Some(Value::Str(s)) => s.clone(),
        Some(Value::Int(n)) => n.to_string(),
        Some(Value::Bool(b)) => b.to_string(),
        _ => String::new(),
    };
    let opt = |k: &str| match map.get(k) {
        Some(Value::Str(s)) => Some(s.clone()),
        Some(Value::Int(n)) => Some(n.to_string()),
        _ => None,
    };
    let int = |k: &str| match map.get(k) {
        Some(Value::Int(n)) => *n,
        _ => 0,
    };
    let version = match map.get("muninn") {
        Some(Value::Int(version)) => *version,
        // Notes from before the contract (meet.py) have no version key: version 0, a meeting.
        _ if loose => 0,
        _ => return Err(note_err("frontmatter has no `muninn` version key")),
    };
    let mut kind = text("kind");
    if loose && kind.is_empty() {
        "meeting".clone_into(&mut kind);
    }
    Ok(NoteMeta {
        muninn: version,
        source: text("source"),
        kind,
        id: text("id"),
        date: text("date"),
        title: text("title"),
        duration_min: int("duration_min"),
        mode: opt("mode"),
        people: match map.get("people") {
            Some(Value::List(l)) => l.clone(),
            _ => Vec::new(),
        },
        project: opt("project"),
        language: text("language"),
        summary_engine: opt("summary_engine"),
        consent: text("consent"),
        consent_at: opt("consent_at"),
        audio_deleted: matches!(map.get("audio_deleted"), Some(Value::Bool(true))),
        url: opt("url"),
        invited: match map.get("invited") {
            Some(Value::List(l)) => l.clone(),
            _ => Vec::new(),
        },
        template: opt("template"),
        template_by: opt("template_by"),
        labels: Labels::from_key(opt("labels").as_deref()),
        title_by: opt("title_by"),
    })
}

pub fn parse_note(text: &str) -> Result<Note, AppError> {
    parse_with(text, false)
}

/// Like `parse_note`, but also reads notes written by the old meet.py (no `muninn` key,
/// `tags: [meeting]`): they get version 0 and kind `meeting`. For the meetings list and viewer.
pub fn parse_note_loose(text: &str) -> Result<Note, AppError> {
    parse_with(text, true)
}

fn parse_with(text: &str, loose: bool) -> Result<Note, AppError> {
    let text = text.replace("\r\n", "\n");
    let rest = text
        .strip_prefix("---\n")
        .ok_or_else(|| note_err("note does not start with frontmatter"))?;
    let (front, body) = rest
        .split_once("\n---\n")
        .ok_or_else(|| note_err("frontmatter is not closed"))?;

    let mut map = HashMap::new();
    for line in front.lines() {
        // Unknown keys are kept in the map and simply never read; indented or comment lines
        // are skipped.
        if line.starts_with([' ', '\t', '#']) {
            continue;
        }
        if let Some((k, v)) = line.split_once(':') {
            map.insert(k.trim().to_owned(), parse_value(v));
        }
    }
    let meta = meta_from(&map, loose)?;

    let (head, transcript_part) = match labels::rfind_callout(body) {
        Some(i) => (&body[..i], &body[i + 1 + labels::callout_len(&body[i + 1..])..]),
        None => (body, ""),
    };
    let head = head.trim_start_matches('\n');
    let region = match head.strip_prefix("# ") {
        Some(after) => after.split_once('\n').map_or("", |(_, r)| r),
        None => head,
    }
    .trim();
    let (summary_md, my_notes) = split_my_notes(region);
    let transcript = transcript_part
        .lines()
        .skip(1) // rest of the callout line
        .map_while(|l| l.strip_prefix('>'))
        .map(|l| l.strip_prefix(' ').unwrap_or(l))
        .collect::<Vec<_>>()
        .join("\n");

    Ok(Note {
        meta,
        summary_md,
        my_notes,
        transcript: transcript.trim_end().to_owned(),
    })
}

pub fn read_note(path: &Path) -> Result<Note, AppError> {
    let text = std::fs::read_to_string(path)
        .map_err(|e| AppError::io(format!("{}: {e}", path.display())))?;
    parse_note(&text)
}

// ---------- replacing the summary ----------


/// `text` with only the summary region and the `summary_engine` frontmatter line replaced. The
/// region runs from the line after `# Title` and its blank line up to, not including, the first
/// `## Moje beleške` heading, or the transcript callout when there is none. Every other byte
/// stays as it was. `sidecar` is what Huginn wrote last time (see `user_lines`): the lines the
/// user added since are carried into the new summary.
pub fn replace_summary_text(
    text: &str,
    new_summary_md: &str,
    engine: &str,
    sidecar: Option<&str>,
) -> Result<String, AppError> {
    let new_summary = new_summary_md.trim_end();
    if new_summary.trim().is_empty() {
        return Err(note_err("the new summary is empty"));
    }
    let close = text
        .strip_prefix("---\n")
        .and_then(|rest| rest.find("\n---\n"))
        .ok_or_else(|| note_err("note has no closed frontmatter"))?;
    // End of the frontmatter's last line, newline included.
    let front_end = 4 + close + 1;
    let body_start = front_end + "---\n".len();

    // Offset of the line after `# Title`.
    let mut offset = body_start;
    let mut heading_end = None;
    for line in text[body_start..].split_inclusive('\n') {
        offset += line.len();
        if line.starts_with("# ") {
            heading_end = Some(offset);
            break;
        }
    }
    let heading_end = heading_end.ok_or_else(|| note_err("note has no `# Title` line"))?;
    let region_start = if text[heading_end..].starts_with('\n') {
        heading_end + 1
    } else {
        heading_end
    };

    // The first of the two markers ends the region, so a notepad that someone moved below the
    // callout can never make the region swallow the transcript.
    let mut offset = region_start;
    let mut region_end = None;
    for line in text[region_start..].split_inclusive('\n') {
        let trimmed = line.trim_end();
        if labels::section_of_line(trimmed) == Some(Section::MyNotes) || labels::is_callout_line(trimmed) {
            region_end = Some(offset);
            break;
        }
        offset += line.len();
    }
    let region_end = region_end
        .ok_or_else(|| note_err("note has no `## Moje beleške` heading or transcript callout"))?;
    let old_region = &text[region_start..region_end];
    let new_summary = carry_ticks(old_region, new_summary);
    let new_summary = merge_user_lines(&new_summary, &user_lines(old_region, sidecar));

    let mut front = text[..front_end].to_owned();
    let mut line_start = 0;
    let mut engine_line = None;
    for line in front.split_inclusive('\n') {
        if line.starts_with("summary_engine:") {
            engine_line = Some(line_start..line_start + line.trim_end_matches('\n').len());
            break;
        }
        line_start += line.len();
    }
    if let Some(range) = engine_line {
        front.replace_range(range, &format!("summary_engine: {engine}"));
    }

    Ok(format!(
        "{front}{}{new_summary}\n\n{}",
        &text[front_end..region_start],
        &text[region_end..]
    ))
}

/// `new_summary` with the box of each open action line ticked when an action with the same owner
/// and text (due date and `<!--L:n-->` ignored) was ticked in `old_summary`. Each old tick is
/// used once, so of two identical new lines only as many are ticked as were ticked before.
fn carry_ticks(old_summary: &str, new_summary: &str) -> String {
    let mut ticked: Vec<(Owner, String)> = parse_actions(old_summary)
        .into_iter()
        .filter(|a| a.done)
        .map(|a| (a.owner, a.text))
        .collect();
    if ticked.is_empty() {
        return new_summary.to_owned();
    }
    let mut lines: Vec<String> = new_summary.split('\n').map(str::to_owned).collect();
    for action in parse_actions(new_summary) {
        let Some(i) = ticked
            .iter()
            .position(|(owner, text)| *owner == action.owner && *text == action.text)
        else {
            continue;
        };
        ticked.swap_remove(i);
        if action.done {
            continue;
        }
        let Some(line) = usize::try_from(action.line_no)
            .ok()
            .and_then(|n| lines.get_mut(n.wrapping_sub(1)))
        else {
            continue;
        };
        // `parse_actions` accepted this line, so after the leading spaces it is `- [ ] `.
        let indent = line.len() - line.trim_start_matches(' ').len();
        line.replace_range(indent + 3..indent + 4, "x");
    }
    lines.join("\n")
}

// ---------- the user's own lines survive a rerun (M19) ----------

/// Sections a user adds list lines to, in note order, then the ones after them (never merged).
const MERGE_SECTIONS: [Section; 4] = [Section::Summary, Section::Decisions, Section::Actions, Section::OpenQuestions];

/// A list line the user put in a summary section, and the index (into `MERGE_SECTIONS`) of it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UserLine {
    section: usize,
    line: String,
}

/// Index into `SECTION_ORDER` of a `## Heading` line; `None` for any other line.
fn heading_index(line: &str) -> Option<usize> {
    match labels::section_of_line(line)? {
        Section::Summary => Some(0),
        Section::Decisions => Some(1),
        Section::Actions => Some(2),
        Section::OpenQuestions => Some(3),
        Section::FollowUp => Some(4),
        Section::MyNotes => None,
    }
}

fn is_heading(line: &str) -> bool {
    line.starts_with("## ")
}

fn is_list_item(line: &str) -> bool {
    line.trim_start().starts_with("- ")
}

/// `line` without `<!--...-->` comments (the `<!--L:n-->` notepad links), trimmed.
fn strip_comments(line: &str) -> String {
    let mut out = String::new();
    let mut rest = line;
    while let Some(start) = rest.find("<!--") {
        out.push_str(&rest[..start]);
        match rest[start..].find("-->") {
            Some(end) => rest = &rest[start + end + 3..],
            None => {
                rest = "";
                break;
            }
        }
    }
    out.push_str(rest);
    out.trim().to_owned()
}

/// What makes two list lines "the same line": lowercase letters and digits only, ignoring the
/// bullet, the checkbox state, a trailing `(predlog)` and `<!--L:n-->`.
fn normalize_line(line: &str) -> String {
    let mut s = strip_comments(line);
    let mut t = s.trim_start();
    t = t.strip_prefix("- ").unwrap_or(t);
    for boxed in ["[ ] ", "[x] ", "[X] "] {
        if let Some(rest) = t.strip_prefix(boxed) {
            t = rest;
            break;
        }
    }
    s = t.trim_end().to_owned();
    if let Some(rest) = labels::strip_suggested(&s) {
        s = rest.to_owned();
    }
    s.chars().filter(|c| c.is_alphanumeric()).flat_map(char::to_lowercase).collect()
}

fn ends_with_predlog(line: &str) -> bool {
    labels::ends_suggested(&strip_comments(line))
}

fn is_ticked(line: &str) -> bool {
    let t = line.trim_start();
    t.starts_with("- [x] ") || t.starts_with("- [X] ")
}

/// The list lines of the four mergeable sections, with the section each belongs to. Lines under
/// any other heading (Follow-up mejl, Moje beleške, unknown ones) are never returned.
fn section_list_lines(summary: &str) -> Vec<(usize, &str)> {
    let mut current = None;
    let mut out = Vec::new();
    for line in summary.split('\n') {
        if is_heading(line) {
            current = heading_index(line).filter(|i| *i < MERGE_SECTIONS.len());
        } else if let Some(section) = current.filter(|_| is_list_item(line)) {
            out.push((section, line.trim_end()));
        }
    }
    out
}

/// The list lines of `current_summary` (the note as it is now) that the user added.
///
/// With `sidecar` (the markdown Huginn wrote last time) a line is the user's when its normalized
/// text is not in the same section of the sidecar. Without one (a note made before the sidecar
/// existed) we cannot tell hand-written lines from Huginn's, so only lines that end with
/// `(predlog)` count: those are certainly the user's (accepted from Huginn suggests).
pub fn user_lines(current_summary: &str, sidecar: Option<&str>) -> Vec<UserLine> {
    let known: Option<Vec<HashSet<String>>> = sidecar.map(|raw| {
        let mut sets = vec![HashSet::new(); MERGE_SECTIONS.len()];
        for (section, line) in section_list_lines(raw) {
            sets[section].insert(normalize_line(line));
        }
        sets
    });
    section_list_lines(current_summary)
        .into_iter()
        .filter(|(section, line)| match &known {
            Some(sets) => !sets[*section].contains(&normalize_line(line)),
            None => ends_with_predlog(line),
        })
        .map(|(section, line)| UserLine { section, line: line.to_owned() })
        .collect()
}

/// `new_summary` with each user line at the end of its section, as it was written. A line the new
/// section already has (same normalized text) is not repeated; if the user had ticked it, the new
/// line is ticked. A section that is only `Nema.` gets the lines instead; a missing section is
/// recreated in its place. With no user lines the summary is returned unchanged.
pub fn merge_user_lines(new_summary: &str, user: &[UserLine]) -> String {
    if user.is_empty() {
        return new_summary.to_owned();
    }
    let mut lines: Vec<String> = new_summary.split('\n').map(str::to_owned).collect();
    for u in user {
        let heading = lines.iter().position(|l| heading_index(l) == Some(u.section));
        let Some(h) = heading else {
            // Before the first later known section, else at the end.
            let block = [labels::detect(new_summary).heading_line(MERGE_SECTIONS[u.section]), String::new(), u.line.clone(), String::new()];
            match lines.iter().position(|l| heading_index(l).is_some_and(|i| i > u.section)) {
                Some(at) => {
                    lines.splice(at..at, block);
                }
                None => {
                    while lines.last().is_some_and(|l| l.trim().is_empty()) {
                        lines.pop();
                    }
                    lines.push(String::new());
                    lines.extend(block.into_iter().take(3));
                }
            }
            continue;
        };
        let end = lines[h + 1..].iter().position(|l| is_heading(l)).map_or(lines.len(), |p| h + 1 + p);
        let wanted = normalize_line(&u.line);
        if let Some(i) = (h + 1..end).find(|i| is_list_item(&lines[*i]) && normalize_line(&lines[*i]) == wanted) {
            if is_ticked(&u.line) {
                let indent = lines[i].len() - lines[i].trim_start().len();
                if lines[i][indent..].starts_with("- [ ] ") {
                    lines[i].replace_range(indent + 3..indent + 4, "x");
                }
            }
            continue;
        }
        let filled: Vec<usize> = (h + 1..end).filter(|i| !lines[*i].trim().is_empty()).collect();
        match filled.as_slice() {
            [only] if labels::is_none(&lines[*only]) => lines[*only] = u.line.clone(),
            [] => {
                // Empty body: a blank line under the heading, the line, and a blank line before
                // whatever heading follows.
                let blank_after = lines.get(h + 1).is_some_and(|l| l.trim().is_empty());
                let at = if blank_after { h + 2 } else { h + 1 };
                let mut add = Vec::new();
                if !blank_after {
                    add.push(String::new());
                }
                add.push(u.line.clone());
                if lines.get(at).is_some() {
                    add.push(String::new());
                }
                lines.splice(at..at, add);
            }
            [.., last] => lines.insert(last + 1, u.line.clone()),
        }
    }
    lines.join("\n")
}

// ---------- Huginn's own summary, kept aside ----------

/// `<dir>/<id>.md`, for an id of the contract's shape (ASCII letters, digits, hyphens). The id is
/// hand-editable frontmatter, so anything else could name a file outside `dir` and gets `None`.
fn sidecar_file(dir: &Path, id: &str) -> Option<PathBuf> {
    let ok = !id.is_empty() && id.chars().all(|c| c.is_ascii_alphanumeric() || c == '-');
    ok.then(|| dir.join(format!("{id}.md")))
}

/// Huginn's last summary for the note with this `id`, if one was saved.
pub fn read_sidecar(dir: &Path, id: &str) -> Option<String> {
    std::fs::read_to_string(sidecar_file(dir, id)?).ok()
}

/// Saves Huginn's exact markdown for the note with this `id`, atomically. The id does not change
/// on a rename or a reprocess, so the file keeps matching its note.
pub fn write_sidecar(dir: &Path, id: &str, raw_summary: &str) -> Result<(), AppError> {
    let path = sidecar_file(dir, id).ok_or_else(|| note_err(format!("`{id}` is not a usable note id")))?;
    std::fs::create_dir_all(dir).map_err(|e| AppError::io(format!("{}: {e}", dir.display())))?;
    write_atomic(&path, raw_summary)
}

/// `write_sidecar` for the note at `note_path`, keyed by the `id` in its frontmatter.
pub fn write_sidecar_for_note(dir: &Path, note_path: &Path, raw_summary: &str) -> Result<(), AppError> {
    let text = std::fs::read_to_string(note_path)
        .map_err(|e| AppError::io(format!("{}: {e}", note_path.display())))?;
    write_sidecar(dir, &parse_note_loose(&text)?.meta.id, raw_summary)
}

/// The hidden copy of a note taken right before its summary is replaced: `.<name>.bak` next to
/// it. Only the latest copy is kept.
pub fn backup_path(path: &Path) -> Result<PathBuf, AppError> {
    let name = path
        .file_name()
        .ok_or_else(|| note_err(format!("{} has no file name", path.display())))?
        .to_string_lossy();
    Ok(path.with_file_name(format!(".{name}.bak")))
}

/// Rewrites the summary of the note at `path` (see `replace_summary_text`). The note as it was,
/// hand edits included, is first copied to `backup_path`; if that copy fails nothing is replaced.
/// Atomic: the new text goes to a temp file in the same folder, then is renamed over the note. On
/// any error the note is untouched.
///
/// `huginn_dir` is where Huginn's sidecars live: the one for this note's `id` tells which lines
/// are the user's (see `user_lines`). `None` or no sidecar: only `(predlog)` lines are kept.
pub fn replace_summary(
    path: &Path,
    new_summary_md: &str,
    engine: &str,
    huginn_dir: Option<&Path>,
) -> Result<(), AppError> {
    let _guard = lock_note_writes();
    let text = std::fs::read_to_string(path)
        .map_err(|e| AppError::io(format!("{}: {e}", path.display())))?;
    let sidecar = huginn_dir.zip(parse_note_loose(&text).ok()).and_then(|(dir, note)| read_sidecar(dir, &note.meta.id));
    let updated = replace_summary_text(&text, new_summary_md, engine, sidecar.as_deref())?;
    let backup = backup_path(path)?;
    write_atomic(&backup, &text)?;
    write_atomic(path, &updated)
}

/// `text` with the `template` frontmatter line set to `template` (the last key, as `render` writes
/// it) or removed when `None`, followed by `template_by: user` when `by_user`. Any old
/// `template_by` line goes too. Every other byte stays as it was.
pub fn set_template_text(text: &str, template: Option<&str>, by_user: bool) -> Result<String, AppError> {
    let close = text
        .strip_prefix("---\n")
        .and_then(|rest| rest.find("\n---\n"))
        .ok_or_else(|| note_err("note has no closed frontmatter"))?;
    // End of the frontmatter's last line, newline included.
    let front_end = 4 + close + 1;
    let mut front: String = text[..front_end]
        .split_inclusive('\n')
        .filter(|line| !line.starts_with("template:") && !line.starts_with("template_by:"))
        .collect();
    if let Some(t) = template {
        front.push_str(&format!("template: {t}\n"));
        if by_user {
            front.push_str("template_by: user\n");
        }
    }
    Ok(format!("{front}{}", &text[front_end..]))
}

/// Sets or removes the `template` key of the note at `path` (see `set_template_text`). Atomic and
/// under the note-write lock. No backup: it runs right after `replace_summary`, whose backup of the
/// note as the user left it must stay, and it changes one frontmatter line only.
pub fn set_template(path: &Path, template: Option<&str>, by_user: bool) -> Result<(), AppError> {
    let _guard = lock_note_writes();
    let text = std::fs::read_to_string(path)
        .map_err(|e| AppError::io(format!("{}: {e}", path.display())))?;
    let updated = set_template_text(&text, template, by_user)?;
    if updated == text {
        return Ok(());
    }
    write_atomic(path, &updated)
}

/// A project name as typed, made safe for one frontmatter line: control characters and runs of
/// whitespace become one space, at most `PROJECT_MAX_CHARS`. `None` when nothing is left.
pub fn clean_project(name: &str) -> Option<String> {
    let words: Vec<&str> =
        name.split(|c: char| c.is_whitespace() || c.is_control()).filter(|w| !w.is_empty()).collect();
    let cut: String = words.join(" ").chars().take(PROJECT_MAX_CHARS).collect();
    let name = cut.trim_end();
    (!name.is_empty()).then(|| name.to_owned())
}

/// `text` with the frontmatter `project:` line set to `project` (already cleaned by the caller),
/// or to `null`. Every other byte stays as it was. A note without the line gets one at the end of
/// the frontmatter. Errors when the frontmatter is not closed, or when the value continues on the
/// next lines (a hand-written list): replacing its first line only would break the YAML.
pub fn set_project_text(text: &str, project: Option<&str>) -> Result<String, AppError> {
    let close = text
        .strip_prefix("---\n")
        .and_then(|rest| rest.find("\n---\n"))
        .ok_or_else(|| note_err("note has no closed frontmatter"))?;
    let front_end = 4 + close + 1;
    let line = format!("project: {}", yaml_opt(project));
    let Some(start) = text[..front_end].find("\nproject:").map(|i| i + 1) else {
        return Ok(format!("{}{line}\n{}", &text[..front_end], &text[front_end..]));
    };
    let end = start + text[start..front_end].find('\n').unwrap_or(front_end - start);
    let next = &text[end + 1..front_end];
    if next.starts_with([' ', '\t']) || next.starts_with("- ") {
        return Err(note_err("the note's project is written as a list; edit it in Obsidian"));
    }
    Ok(format!("{}{line}{}", &text[..start], &text[end..]))
}

/// Puts the note a reprocess just wrote (`new_path`) in the place of the finished one
/// (`old_path`): the new text, with the old note's `id` and `project`, its ticked actions (where
/// owner and text still match) and its `## Moje beleške` lines. The old file goes through
/// `remove_old` (the Trash in the app), then the merged note takes the old file name, except when
/// Huginn just named a note that had no name: then it keeps its new one.
///
/// `huginn_dir` as for `replace_summary`. Under the note-write lock. Nothing is lost on an error: before the old note is removed a
/// failure leaves both files as they were (`new_path` is put back as written); after it, the merged
/// note is still complete at `new_path` and the error says so.
pub fn replace_note(
    old_path: &Path,
    new_path: &Path,
    remove_old: &dyn Fn(&Path) -> Result<(), AppError>,
    huginn_dir: Option<&Path>,
) -> Result<PathBuf, AppError> {
    if old_path == new_path {
        return Ok(new_path.to_owned());
    }
    let _guard = lock_note_writes();
    let read = |p: &Path| {
        std::fs::read_to_string(p).map_err(|e| AppError::io(format!("{}: {e}", p.display())))
    };
    let (old_text, new_text) = (read(old_path)?, read(new_path)?);
    let old = parse_note_loose(&old_text)?;
    let new = parse_note(&new_text)?;

    let mut meta = new.meta.clone();
    if !old.meta.id.is_empty() {
        meta.id = old.meta.id.clone();
    }
    meta.project = old.meta.project.clone();
    // Huginn names only a note without a name. Any other keeps the title it has now, which the
    // user may have changed since the job was queued, and whose it is.
    let just_named = meta.title_by.is_some() && is_unnamed(&old.meta.title);
    if !just_named && !old.meta.title.is_empty() {
        meta.title.clone_from(&old.meta.title);
        meta.title_by.clone_from(&old.meta.title_by);
    }
    let summary = carry_ticks(&old.summary_md, &new.summary_md);
    // The same merge as a rerun: the old note's own lines, told apart by its sidecar.
    let sidecar = huginn_dir.and_then(|dir| read_sidecar(dir, &old.meta.id));
    let summary = merge_user_lines(&summary, &user_lines(&old.summary_md, sidecar.as_deref()));
    let merged = render_note_with_section(
        &meta,
        &summary,
        render_parsed_notes_section(&old.my_notes, meta.labels),
        &new.transcript,
    );

    write_atomic(new_path, &merged)?;
    if let Err(e) = remove_old(old_path) {
        let _ = write_atomic(new_path, &new_text);
        return Err(e);
    }
    if just_named {
        return Ok(new_path.to_owned());
    }
    std::fs::rename(new_path, old_path).map_err(|e| {
        note_err(format!(
            "the old note is in the Trash, but the new one could not take its name ({e}); it is at {}",
            new_path.display()
        ))
    })?;
    Ok(old_path.to_owned())
}

/// `text` with `## <heading>\n\n<body>\n\n` inserted right before the transcript callout; every
/// other byte stays as it was.
pub fn append_section_text(text: &str, heading: &str, body: &str) -> Result<String, AppError> {
    let body = body.trim();
    if body.is_empty() {
        return Err(note_err("the section is empty"));
    }
    let at = labels::rfind_callout(text)
        .map(|i| i + 1)
        .ok_or_else(|| note_err("note has no transcript callout"))?;
    Ok(format!("{}## {heading}\n\n{body}\n\n{}", &text[..at], &text[at..]))
}

/// Adds a section to the note at `path` before its transcript (see `append_section_text`).
pub fn append_section(path: &Path, heading: &str, body: &str) -> Result<(), AppError> {
    let _guard = lock_note_writes();
    let text = std::fs::read_to_string(path)
        .map_err(|e| AppError::io(format!("{}: {e}", path.display())))?;
    write_atomic(path, &append_section_text(&text, heading, body)?)
}

/// Longest name a speaker can be renamed to.
pub const SPEAKER_NAME_MAX_CHARS: usize = 40;

/// `to` trimmed, if it is a name a transcript line can carry: 1 to 40 characters, no `>`,
/// no line break, and no `:` (the reader splits `[mm:ss] Name: text` at the first `: `).
pub fn valid_speaker_name(to: &str) -> Result<String, AppError> {
    let to = to.trim();
    let chars = to.chars().count();
    if chars == 0 || chars > SPEAKER_NAME_MAX_CHARS {
        return Err(note_err(format!("a name must be 1 to {SPEAKER_NAME_MAX_CHARS} characters")));
    }
    if to.contains(['>', '\n', '\r', ':']) {
        return Err(note_err("a name must not contain `>`, `:` or a line break"));
    }
    Ok(to.to_owned())
}

/// `text` with the speaker `from` renamed to `to` in the transcript callout lines
/// (`> [mm:ss] from: ...`) and in the `people` frontmatter entry. Nothing else changes, byte for
/// byte: a line in the summary that looks like a transcript line is not touched. Errors when no
/// transcript line carries `from`.
pub fn rename_speaker_text(text: &str, from: &str, to: &str) -> Result<String, AppError> {
    let to = valid_speaker_name(to)?;
    let from = from.trim();
    if from.is_empty() {
        return Err(note_err("there is no speaker to rename"));
    }
    let close = text
        .strip_prefix("---\n")
        .and_then(|rest| rest.find("\n---\n"))
        .ok_or_else(|| note_err("note has no closed frontmatter"))?;
    let front_end = 4 + close + 1;
    let callout_at = labels::rfind_callout(&text[front_end..])
        .map(|i| front_end + i + 1)
        .ok_or_else(|| note_err("note has no transcript callout"))?;

    let mut out = String::with_capacity(text.len() + to.len());
    out.push_str(&text[..callout_at]);
    let mut renamed = 0u32;
    // The first line is the callout heading itself; every later `> [ts] from: ` line is renamed.
    for (i, line) in text[callout_at..].split_inclusive('\n').enumerate() {
        if i == 0 {
            out.push_str(line);
            continue;
        }
        let hit = line.strip_prefix("> [").and_then(|rest| {
            let (ts, after) = rest.split_once("] ")?;
            Some((ts, after.strip_prefix(from)?.strip_prefix(": ")?))
        });
        match hit {
            Some((ts, after)) => {
                out.push_str(&format!("> [{ts}] {to}: {after}"));
                renamed += 1;
            }
            None => out.push_str(line),
        }
    }
    if renamed == 0 {
        return Err(note_err(format!("no transcript line is spoken by `{from}`")));
    }

    // The `people` line, rewritten only when it lists `from`.
    let front = &out[..front_end];
    let mut result = String::with_capacity(out.len());
    let mut done = false;
    for line in front.split_inclusive('\n') {
        match line.strip_prefix("people:") {
            Some(rest) if !done => {
                done = true;
                let eol = &rest[rest.trim_end_matches(['\n', '\r']).len()..];
                let mut people = match parse_value(rest) {
                    Value::List(l) => l,
                    _ => Vec::new(),
                };
                if people.iter().any(|p| p == from) {
                    for p in &mut people {
                        if p == from {
                            p.clone_from(&to);
                        }
                    }
                    // A rename onto a name that is already listed must not list it twice.
                    let mut seen = Vec::new();
                    people.retain(|p| {
                        let fresh = !seen.contains(p);
                        seen.push(p.clone());
                        fresh
                    });
                    let list = people.iter().map(|p| yaml_str(p)).collect::<Vec<_>>().join(", ");
                    result.push_str(&format!("people: [{list}]{eol}"));
                } else {
                    result.push_str(line);
                }
            }
            _ => result.push_str(line),
        }
    }
    result.push_str(&out[front_end..]);
    Ok(result)
}

/// Renames a speaker in the note at `path` (see `rename_speaker_text`). Atomic: a temp file
/// renamed over the note; on any error the note is untouched.
pub fn rename_speaker(path: &Path, from: &str, to: &str) -> Result<(), AppError> {
    let _guard = lock_note_writes();
    let text = std::fs::read_to_string(path)
        .map_err(|e| AppError::io(format!("{}: {e}", path.display())))?;
    write_atomic(path, &rename_speaker_text(&text, from, to)?)
}

// ---------- renaming a separated voice (M26) ----------

/// The name a voice can be renamed to: `to` cleaned like an invite name, 1 to 40 characters, not
/// a word for you or for everyone, and not `from` itself. Another person of this note is refused,
/// unless `merge` says the two voices are one person: then the name comes back as it is spelled
/// there.
pub fn valid_voice_name(to: &str, from: &str, people: &[String], merge: bool) -> Result<String, AppError> {
    let cleaned = crate::detect::clean_invited_name(to);
    if cleaned.is_empty() {
        return Err(note_err("type a name (letters, digits, spaces, . - ')"));
    }
    let cleaned = valid_speaker_name(&cleaned)?;
    if ["Ja", "Oni", "Me", "Them"].iter().any(|r| r.eq_ignore_ascii_case(&cleaned)) {
        return Err(note_err(format!("`{cleaned}` is reserved: it means you, or everyone on the call")));
    }
    if cleaned == from {
        return Err(note_err(format!("this voice is already called `{from}`")));
    }
    match people.iter().find(|p| *p != from && p.to_lowercase() == cleaned.to_lowercase()) {
        Some(other) if merge && !labels::is_voice_label(other) => Ok(other.clone()),
        Some(_) => Err(note_err(format!("`{cleaned}` is already another person in this note"))),
        None => Ok(cleaned),
    }
}

fn is_name_char(c: char) -> bool {
    c.is_alphanumeric() || matches!(c, '.' | '-' | '\'')
}

/// Byte index where a line's text starts: after the indent, a list marker (`- `, `* `, `- [ ] `,
/// `- [x] `) and an opening `**`.
fn content_start(line: &str) -> usize {
    let mut rest = line.trim_start();
    for marker in ["- [ ] ", "- [x] ", "- [X] ", "- ", "* "] {
        if let Some(r) = rest.strip_prefix(marker) {
            rest = r;
            break;
        }
    }
    let rest = rest.strip_prefix("**").unwrap_or(rest);
    line.len() - rest.len()
}

/// Where the name in `Ime (from)` starts, `prefix` being the line up to ` (from)`. Up to three
/// capitalized words when they are the whole start of the line's text (an owner like
/// `- [ ] Nevena Petrović (Osoba 3): ...`), else one capitalized word (`... sa Nevenom (Osoba 3)`
/// must not swallow the verb before it). `None`: no capitalized word right before.
fn name_start(prefix: &str, line_start: usize) -> Option<usize> {
    let word_start = |end: usize| -> Option<usize> {
        let head = &prefix[..end];
        let len: usize = head.chars().rev().take_while(|c| is_name_char(*c)).map(char::len_utf8).sum();
        let start = head.len() - len;
        head[start..].chars().next().is_some_and(char::is_uppercase).then_some(start)
    };
    let last = word_start(prefix.len())?;
    let mut start = last;
    for _ in 0..2 {
        match prefix[..start].strip_suffix(' ').and_then(|rest| word_start(rest.len())) {
            Some(s) => start = s,
            None => break,
        }
    }
    Some(if start == line_start { start } else { last })
}

/// `text` with every whole-word `from` replaced by `to`: no letter or digit right before or after
/// (so `Osoba 3` never matches inside `Osoba 30`).
fn replace_whole_word(text: &str, from: &str, to: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(at) = rest.find(from) {
        let before_ok = !rest[..at].chars().next_back().is_some_and(char::is_alphanumeric);
        let after = &rest[at + from.len()..];
        let after_ok = !after.chars().next().is_some_and(char::is_alphanumeric);
        out.push_str(&rest[..at]);
        out.push_str(if before_ok && after_ok { to } else { from });
        rest = after;
    }
    out.push_str(rest);
    out
}

/// `word` (one name word) is a case form of `name`'s first word: both lowercase, the word starts
/// with the name minus its last letter, and that stem is at least 3 letters ("Neveni", "Nevenom"
/// for "Nevena"; "Marku" for "Marko").
fn same_stem(word: &str, name: &str) -> bool {
    let first = name.split_whitespace().next().unwrap_or("").to_lowercase();
    let mut stem: Vec<char> = first.chars().collect();
    stem.pop();
    if stem.len() < 3 {
        return word.to_lowercase() == first;
    }
    let stem: String = stem.into_iter().collect();
    word.trim().to_lowercase().starts_with(&stem)
}

/// One summary line with the voice renamed: `Ime (from)` becomes `to`, then every whole-word
/// `from` becomes `to`.
fn rename_voice_in_line(line: &str, from: &str, to: &str) -> String {
    let pattern = format!(" ({from})");
    let line_start = content_start(line);
    let mut out = String::with_capacity(line.len());
    let mut done = 0;
    let mut search = 0;
    while let Some(found) = line[search..].find(&pattern) {
        let at = search + found;
        search = at + pattern.len();
        if let Some(start) = name_start(&line[..at], line_start).filter(|s| *s >= done) {
            // Mid-line the name is often inflected ("ugovor Neveni (Osoba 3)"): keep the word when
            // it is a form of `to`, so the Serbian case survives; otherwise it was a wrong guess.
            if start != line_start && same_stem(&line[start..at], to) {
                out.push_str(&line[done..at]);
            } else {
                out.push_str(&line[done..start]);
                out.push_str(to);
            }
            done = search;
        }
    }
    out.push_str(&line[done..]);
    replace_whole_word(&out, from, to)
}

/// The summary markdown with the voice renamed in every line except the `# ` title and the lines
/// of `## Moje beleške` (the user's own words).
pub fn rename_voice_in_summary(summary: &str, from: &str, to: &str) -> String {
    let mut in_my_notes = false;
    let mut out = String::with_capacity(summary.len());
    for line in summary.split_inclusive('\n') {
        if is_heading(line) {
            in_my_notes = labels::section_of_line(line) == Some(Section::MyNotes);
        }
        if in_my_notes || line.starts_with("# ") {
            out.push_str(line);
        } else {
            out.push_str(&rename_voice_in_line(line, from, to));
        }
    }
    out
}

/// The frontmatter (`front`, up to its closing line) with `from` renamed to `to` in `people`;
/// a name already listed is not listed twice.
fn rename_in_people(front: &str, from: &str, to: &str) -> String {
    let mut result = String::with_capacity(front.len() + to.len());
    let mut done = false;
    for line in front.split_inclusive('\n') {
        match line.strip_prefix("people:") {
            Some(rest) if !done => {
                done = true;
                let eol = &rest[rest.trim_end_matches(['\n', '\r']).len()..];
                let mut people = match parse_value(rest) {
                    Value::List(l) => l,
                    _ => Vec::new(),
                };
                if people.iter().any(|p| p == from) {
                    for p in &mut people {
                        if p == from {
                            *p = to.to_owned();
                        }
                    }
                    let mut seen = Vec::new();
                    people.retain(|p| {
                        let fresh = !seen.contains(p);
                        seen.push(p.clone());
                        fresh
                    });
                    let list = people.iter().map(|p| yaml_str(p)).collect::<Vec<_>>().join(", ");
                    result.push_str(&format!("people: [{list}]{eol}"));
                } else {
                    result.push_str(line);
                }
            }
            _ => result.push_str(line),
        }
    }
    result
}

/// `text` with the voice `from` (an entry of `people`) renamed to `to` (already valid, see
/// `valid_voice_name`): the `people` entry, the transcript labels `> [mm:ss] from: `, and in the
/// summary sections and action lines `Ime (from)` and whole-word `from`. `## Moje beleške`, the
/// title and the words inside the transcript are not touched.
pub fn rename_voice_text(text: &str, from: &str, to: &str) -> Result<String, AppError> {
    let close = text
        .strip_prefix("---\n")
        .and_then(|rest| rest.find("\n---\n"))
        .ok_or_else(|| note_err("note has no closed frontmatter"))?;
    let front_end = 4 + close + 1;
    let callout_at = labels::rfind_callout(&text[front_end..]).map_or(text.len(), |i| front_end + i + 1);

    let mut out = rename_in_people(&text[..front_end], from, to);
    out.push_str(&rename_voice_in_summary(&text[front_end..callout_at], from, to));
    let label = format!("{from}: ");
    for line in text[callout_at..].split_inclusive('\n') {
        let hit = line.strip_prefix("> [").and_then(|rest| {
            let (ts, after) = rest.split_once("] ")?;
            Some((ts, after.strip_prefix(label.as_str())?))
        });
        match hit {
            Some((ts, after)) => out.push_str(&format!("> [{ts}] {to}: {after}")),
            None => out.push_str(line),
        }
    }
    Ok(out)
}

/// What `rename_voice` did: the note's `id` (for the voice sidecar) and the cleaned new name.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VoiceRenamed {
    pub id: String,
    pub to: String,
}

/// Renames the voice `from` to `to` in the note at `path` (see `rename_voice_text`), and in
/// Huginn's sidecar for the note when `huginn_dir` has one, so a later rerun does not take the
/// renamed lines for hand-added ones. Under the note-write lock; the note as it was is first
/// copied to `backup_path`. On an error the note is untouched. `merge`: see `valid_voice_name`.
pub fn rename_voice(path: &Path, from: &str, to: &str, merge: bool, huginn_dir: Option<&Path>) -> Result<VoiceRenamed, AppError> {
    let _guard = lock_note_writes();
    let text = std::fs::read_to_string(path)
        .map_err(|e| AppError::io(format!("{}: {e}", path.display())))?;
    let note = parse_note_loose(&text)?;
    let from = from.trim();
    // `Oni` is everyone on an unseparated call and an action owner, not one voice.
    if ["Ja", "Oni", "Me", "Them"].contains(&from) || !note.meta.people.iter().any(|p| p == from) {
        return Err(note_err(format!("`{from}` is not one of the other voices in this note")));
    }
    let to = valid_voice_name(to, from, &note.meta.people, merge)?;
    let updated = rename_voice_text(&text, from, &to)?;
    write_atomic(&backup_path(path)?, &text)?;
    write_atomic(path, &updated)?;
    if let Some(dir) = huginn_dir {
        if let Some(raw) = read_sidecar(dir, &note.meta.id) {
            write_sidecar(dir, &note.meta.id, &rename_voice_in_summary(&raw, from, &to))?;
        }
    }
    Ok(VoiceRenamed { id: note.meta.id, to })
}

/// The names a reprocess puts back (label to name), in the note it just wrote, before it takes the
/// old note's place: ticks are carried by owner, so the owners must have their names by then.
pub fn rename_voices_in_file(path: &Path, names: &[(String, String)]) -> Result<(), AppError> {
    let _guard = lock_note_writes();
    let mut text = std::fs::read_to_string(path).map_err(|e| AppError::io(format!("{}: {e}", path.display())))?;
    for (from, to) in names {
        text = rename_voice_text(&text, from, to)?;
    }
    write_atomic(path, &text)
}

/// Who was renamed between two readings of one transcript, as (before, after): a voice named while
/// a summary was being written. Empty when the lines are not the same ones.
pub fn renamed_speakers(before: &str, after: &str) -> Vec<(String, String)> {
    let speakers = |t: &str| crate::meetings::parse_transcript(t).into_iter().map(|l| (l.ts, l.speaker)).collect::<Vec<_>>();
    let (before, after) = (speakers(before), speakers(after));
    let mut renamed: Vec<(String, String)> = Vec::new();
    if before.len() != after.len() {
        return renamed;
    }
    for ((ts, from), (ts_now, to)) in before.into_iter().zip(after) {
        if ts != ts_now {
            return Vec::new();
        }
        if from != to && !renamed.iter().any(|(f, _)| *f == from) {
            renamed.push((from, to));
        }
    }
    renamed
}

/// The name Huginn gave a voice in the summary, `Ime (label)` at the start of a line (an action's
/// owner). Only there: inside a sentence Serbian bends the name ("sa Nevenom (Osoba 3)").
pub fn name_given_to(summary: &str, label: &str) -> Option<String> {
    let pattern = format!(" ({label})");
    summary.lines().find_map(|line| {
        let at = line.find(&pattern)?;
        let from = content_start(line);
        name_start(&line[..at], from).filter(|s| *s == from).map(|s| line[s..at].to_owned())
    })
}

/// `text` with the frontmatter `title:` value and the first `# ` heading after the frontmatter set
/// to `title` (already cleaned by the caller). `by_huginn` writes `title_by: huginn` as the last
/// key; otherwise that key goes. Every other byte stays as it was, the `id` included.
/// Errors when the note has no closed frontmatter or no `title:` line there.
pub fn retitle_text(text: &str, title: &str, by_huginn: bool) -> Result<String, AppError> {
    let close = text
        .strip_prefix("---\n")
        .and_then(|rest| rest.find("\n---\n"))
        .ok_or_else(|| note_err("note has no closed frontmatter"))?;
    let front_end = 4 + close + 1;
    let body_start = front_end + "---\n".len();

    let mut front = String::with_capacity(front_end + title.len());
    let mut titled = false;
    for line in text[..front_end].split_inclusive('\n') {
        if line.starts_with("title:") && !titled {
            titled = true;
            front.push_str(&format!("title: {}{}", yaml_str(title), &line[line.trim_end_matches(['\n', '\r']).len()..]));
        } else if !line.starts_with("title_by:") {
            front.push_str(line);
        }
    }
    if !titled {
        return Err(note_err("note has no `title:` line"));
    }
    if by_huginn {
        front.push_str(&format!("title_by: {TITLE_BY_HUGINN}\n"));
    }

    // Byte range of the first `# ` heading in the body (a note without one keeps none).
    let mut heading = None;
    let mut at = body_start;
    for line in text[body_start..].split_inclusive('\n') {
        if line.starts_with("# ") {
            heading = Some((at, at + line.len()));
            break;
        }
        at += line.len();
    }

    let eol = |range: (usize, usize)| {
        let line = &text[range.0..range.1];
        &line[line.trim_end_matches(['\n', '\r']).len()..]
    };
    let mut out = front;
    match heading {
        Some((h_start, h_end)) => {
            out.push_str(&text[front_end..h_start]);
            out.push_str(&format!("# {title}{}", eol((h_start, h_end))));
            out.push_str(&text[h_end..]);
        }
        None => out.push_str(&text[front_end..]),
    }
    Ok(out)
}

/// Every note file under `folder`: `*.md` directly in it, plus `*.md` one level down in `Ideas/`
/// and `Moments/` only (the user's vault may have other subfolders that are not ours). Hidden
/// files (temp files start with `.`) are skipped. Sorted, so callers see a stable order.
///
/// A folder that cannot be read counts as "nothing found" here: fine for a listing that checks the
/// folder first. The index must use `try_note_files`, or an unmounted folder looks like a vault
/// with no notes in it.
pub fn note_files(folder: &Path) -> Vec<PathBuf> {
    try_note_files(folder).unwrap_or_default()
}

/// Like `note_files`, but a notes folder that cannot be read (missing, an unmounted volume, no
/// permission) is an error. `Ideas/` and `Moments/` may simply not exist yet; any other error
/// reading them is reported too.
pub fn try_note_files(folder: &Path) -> Result<Vec<PathBuf>, AppError> {
    fn md_files_in(dir: &Path, optional: bool, out: &mut Vec<PathBuf>) -> Result<(), AppError> {
        let entries = match std::fs::read_dir(dir) {
            Ok(entries) => entries,
            Err(e) if optional && e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
            Err(e) => return Err(AppError::io(format!("{}: {e}", dir.display()))),
        };
        for entry in entries.flatten() {
            let path = entry.path();
            let is_md = path.extension().is_some_and(|e| e.eq_ignore_ascii_case("md"));
            let hidden = path.file_name().is_some_and(|n| n.to_string_lossy().starts_with('.'));
            if is_md && !hidden && path.is_file() {
                out.push(path);
            }
        }
        Ok(())
    }
    let mut out = Vec::new();
    md_files_in(folder, false, &mut out)?;
    for sub in [IDEAS_DIR, MOMENTS_DIR] {
        md_files_in(&folder.join(sub), true, &mut out)?;
    }
    out.sort();
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::TimeZone;

    fn started() -> DateTime<FixedOffset> {
        Belgrade
            .with_ymd_and_hms(2026, 11, 17, 14, 5, 0)
            .unwrap()
            .fixed_offset()
    }

    fn temp_dir(tag: &str) -> PathBuf {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        std::env::temp_dir().join(format!("muninn-notes-{tag}-{}-{nanos}", std::process::id()))
    }

    #[test]
    fn file_name_is_date_time_title() {
        assert_eq!(
            note_file_name("Rivian prep", started()),
            "2026-11-17 1405 Rivian prep.md"
        );
    }

    #[test]
    fn file_name_uses_belgrade_time_from_any_offset() {
        // 13:05 UTC in November is 14:05 in Belgrade.
        let utc = DateTime::parse_from_rfc3339("2026-11-17T13:05:00+00:00").unwrap();
        assert_eq!(note_file_name("X", utc), "2026-11-17 1405 X.md");
    }

    #[test]
    fn file_title_is_sanitised() {
        assert_eq!(safe_file_title("Q4: plan/budget? *final*"), "Q4 planbudget final");
        assert_eq!(safe_file_title("Sastanak sa Đokom_2-b"), "Sastanak sa Đokom_2-b");
        assert_eq!(safe_file_title("  ??? /// "), "Sastanak");
        assert_eq!(safe_file_title(""), "Sastanak");
        assert_eq!(safe_file_title(&"a".repeat(300)).chars().count(), 80);
    }

    #[test]
    fn title_is_cleaned_for_display() {
        assert_eq!(clean_title("  a\n  b\t c "), "a b c");
        assert_eq!(clean_title("  \n"), "Sastanak");
    }

    #[test]
    fn slug_is_ascii_with_hyphens() {
        assert_eq!(slug("Rivian prep"), "rivian-prep");
        assert_eq!(slug("Đorđe: šta, čaj, žuto, ćao!"), "djordje-sta-caj-zuto-cao");
        assert_eq!(slug("  --  "), "sastanak");
        assert_eq!(slug("日本語"), "sastanak");
        let long = slug(&"abc ".repeat(40));
        assert!(long.chars().count() <= 40 && !long.ends_with('-'));
    }

    const GOLDEN: &str = "---\n\
muninn: 1\n\
source: muninn\n\
kind: meeting\n\
id: 2026-11-17-1405-rivian-prep\n\
date: 2026-11-17T14:05:00+01:00\n\
title: \"Rivian prep\"\n\
duration_min: 38\n\
mode: online\n\
people: [\"Ja\", \"Oni\"]\n\
project: null\n\
language: sr\n\
summary_engine: null\n\
consent: n/a\n\
consent_at: null\n\
audio_deleted: false\n\
url: null\n\
---\n\
\n\
# Rivian prep\n\
\n\
## Sažetak\n\
\n\
Tekst.\n\
\n\
> [!note]- Transkript\n\
> [00:00] Oni: Zdravo\n\
> [00:05] Ja: Cao\n";

    #[test]
    fn render_matches_the_contract_exactly() {
        let meta = NoteMeta::meeting("Rivian prep", started(), 38, "sr", None, false);
        let out = render_note(
            &meta,
            "## Sažetak\n\nTekst.\n",
            "[00:00] Oni: Zdravo\n[00:05] Ja: Cao",
        );
        assert_eq!(out, GOLDEN);
    }

    #[test]
    fn engine_and_audio_deleted_are_written() {
        let meta = NoteMeta::meeting("T", started(), 1, "en", Some("claude"), true);
        let out = render_note(&meta, "S", "");
        assert!(out.contains("language: en\nsummary_engine: claude\n"));
        assert!(out.contains("audio_deleted: true\n"));
        // meet.py wrote one blank line for an empty transcript; so do we.
        assert!(out.ends_with("> [!note]- Transkript\n\n"));
    }

    #[test]
    fn summer_time_offset_is_written() {
        let july = Belgrade.with_ymd_and_hms(2026, 7, 1, 9, 30, 0).unwrap().fixed_offset();
        let meta = NoteMeta::meeting("T", july, 1, "sr", None, false);
        assert_eq!(meta.date, "2026-07-01T09:30:00+02:00");
        assert_eq!(meta.id, "2026-07-01-0930-t");
    }

    #[test]
    fn write_then_read_round_trips() {
        let dir = temp_dir("rt");
        let meta = NoteMeta::meeting("Rivian \"prep\" \\ 1", started(), 38, "sr", Some("ollama"), false);
        let summary = "## Sažetak\n\nTekst.\n\n## Akcije\n- [ ] Ja: poslati ponudu (rok: 2026-11-20)";
        let transcript = "[00:00] Oni: Zdravo\n[00:05] Ja: Cao\n[01:00] Oni: > citat";
        let path = write_note(&dir, started(), &meta, summary, transcript).unwrap();
        assert_eq!(
            path.file_name().unwrap().to_str().unwrap(),
            "2026-11-17 1405 Rivian prep  1.md"
        );
        let note = read_note(&path).unwrap();
        assert_eq!(note.meta, meta);
        assert_eq!(note.summary_md, summary);
        assert_eq!(note.transcript, transcript);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn existing_note_is_not_overwritten() {
        let dir = temp_dir("dup");
        let meta = NoteMeta::meeting("Dup", started(), 1, "sr", None, false);
        let a = write_note(&dir, started(), &meta, "A", "").unwrap();
        let b = write_note(&dir, started(), &meta, "B", "").unwrap();
        assert_ne!(a, b);
        assert!(b.to_str().unwrap().ends_with("Dup 2.md"));
        assert_eq!(read_note(&a).unwrap().summary_md, "A");
        assert_eq!(read_note(&b).unwrap().summary_md, "B");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    fn leftovers(dir: &Path) -> Vec<String> {
        std::fs::read_dir(dir)
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .filter(|n| n.ends_with(".muninn-tmp"))
            .collect()
    }

    // A6: `X 2.md` used to carry the id of `X.md`.
    #[test]
    fn a_second_note_gets_its_own_id() {
        let dir = temp_dir("ids");
        let meta = NoteMeta::meeting("Dup", started(), 1, "sr", None, false);
        let a = write_note(&dir, started(), &meta, "A", "").unwrap();
        let b = write_note(&dir, started(), &meta, "B", "").unwrap();
        let c = write_note(&dir, started(), &meta, "C", "").unwrap();
        let ids: Vec<String> = [&a, &b, &c].iter().map(|p| read_note(p).unwrap().meta.id).collect();
        assert_eq!(ids, ["2026-11-17-1405-dup", "2026-11-17-1405-dup-2", "2026-11-17-1405-dup-3"]);
        assert!(leftovers(&dir).is_empty());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    // A5: eight notes created at once never clobber each other and each is complete.
    #[test]
    fn concurrent_creation_gives_distinct_complete_notes() {
        let dir = temp_dir("race");
        let handles: Vec<_> = (0..8)
            .map(|i| {
                let dir = dir.clone();
                std::thread::spawn(move || {
                    let meta = NoteMeta::meeting("Race", started(), 1, "sr", None, false);
                    write_note(&dir, started(), &meta, &format!("S{i}"), "").unwrap()
                })
            })
            .collect();
        let paths: Vec<PathBuf> = handles.into_iter().map(|h| h.join().unwrap()).collect();
        let mut ids: Vec<String> = paths.iter().map(|p| read_note(p).unwrap().meta.id).collect();
        ids.sort();
        ids.dedup();
        assert_eq!(ids.len(), 8);
        assert!(leftovers(&dir).is_empty());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    // A5: a note that cannot be written leaves nothing under its final name.
    #[test]
    fn a_failed_create_leaves_no_partial_note() {
        let dir = temp_dir("fail");
        std::fs::create_dir_all(&dir).unwrap();
        let blocker = dir.join("not-a-dir");
        std::fs::write(&blocker, "x").unwrap();
        let meta = NoteMeta::meeting("X", started(), 1, "sr", None, false);
        assert!(write_note(&blocker, started(), &meta, "S", "").is_err());
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 1);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn write_new_never_overwrites() {
        let dir = temp_dir("new");
        std::fs::create_dir_all(&dir).unwrap();
        let p = dir.join("a.md");
        assert!(write_new(&p, "first").unwrap());
        assert!(!write_new(&p, "second").unwrap());
        assert_eq!(std::fs::read_to_string(&p).unwrap(), "first");
        assert!(leftovers(&dir).is_empty());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    // B8: two writers of the same file used to share one temp name.
    #[test]
    fn temp_names_are_unique_and_concurrent_atomic_writes_succeed() {
        let p = Path::new("/x/a.md");
        assert_ne!(temp_path(p).unwrap(), temp_path(p).unwrap());

        let dir = temp_dir("atomic");
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("a.md");
        std::fs::write(&path, "old").unwrap();
        let handles: Vec<_> = (0..8)
            .map(|i| {
                let path = path.clone();
                std::thread::spawn(move || {
                    for j in 0..20 {
                        write_atomic(&path, &format!("writer {i} round {j}")).unwrap();
                    }
                })
            })
            .collect();
        for h in handles {
            h.join().unwrap();
        }
        assert!(std::fs::read_to_string(&path).unwrap().starts_with("writer "));
        assert!(leftovers(&dir).is_empty());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn empty_transcript_round_trips() {
        let meta = NoteMeta::meeting("E", started(), 0, "sr", None, false);
        let note = parse_note(&render_note(&meta, "S", "")).unwrap();
        assert_eq!(note.transcript, "");
        assert_eq!(note.summary_md, "S");
    }

    #[test]
    fn reader_ignores_unknown_keys_and_comments() {
        let text = "---\nmuninn: 1\nfuture_key: [1, 2]\nkind: meeting # comment\ntitle: \"T\"\n---\n\n# T\n\nS\n\n> [!note]- Transkript\n> a\n";
        let note = parse_note(text).unwrap();
        assert_eq!(note.meta.kind, "meeting");
        assert_eq!(note.meta.title, "T");
        assert_eq!(note.transcript, "a");
    }

    #[test]
    fn reader_rejects_non_muninn_files() {
        assert!(parse_note("# just markdown\n").is_err());
        assert!(parse_note("---\ntitle: x\n---\n\nbody\n").is_err());
    }

    const OLD_SUMMARY: &str = "## Sažetak\n\nSažetak nije uspeo: no key\nPokreni ponovo: Rerun summary u aplikaciji.";
    const NEW_SUMMARY: &str = "## Sažetak\n\nNovo.\n\n## Akcije\n- [ ] Ja: poslati (rok: 2026-11-20)\n";
    const TRANSCRIPT: &str = "[00:00] Oni: Zdravo\n[00:05] Ja: Cao\n[01:00] Oni: ## Moje beleške";

    fn meta_with(engine: Option<&str>) -> NoteMeta {
        NoteMeta::meeting("Rivian prep", started(), 38, "sr", engine, false)
    }

    #[test]
    fn replace_summary_changes_only_the_summary_and_the_engine_line() {
        let old = render_note(&meta_with(Some("claude")), OLD_SUMMARY, TRANSCRIPT);
        let new = replace_summary_text(&old, NEW_SUMMARY, "ollama", None).unwrap();
        // Golden: exactly the note the writer would have produced with the new summary.
        assert_eq!(new, render_note(&meta_with(Some("ollama")), NEW_SUMMARY, TRANSCRIPT));
        assert!(new.contains("summary_engine: ollama\n"));
        assert!(!new.contains("Sažetak nije uspeo"));
        // A transcript line that looks like the notepad heading is quoted, so it is not a marker.
        assert!(new.ends_with("> [01:00] Oni: ## Moje beleške\n"));
    }

    #[test]
    fn replace_summary_sets_a_null_engine() {
        let old = render_note(&meta_with(None), OLD_SUMMARY, TRANSCRIPT);
        assert!(old.contains("summary_engine: null\n"));
        let new = replace_summary_text(&old, NEW_SUMMARY, "claude", None).unwrap();
        assert_eq!(new, render_note(&meta_with(Some("claude")), NEW_SUMMARY, TRANSCRIPT));
    }

    #[test]
    fn replace_summary_keeps_a_notepad_section_byte_for_byte() {
        let notes = "## Moje beleške\n\nmoje *beleške*\n- tačka\n\n## Još jedan naslov\nnešto";
        let old = render_note(&meta_with(Some("claude")), &format!("{OLD_SUMMARY}\n\n{notes}"), TRANSCRIPT);
        let new = replace_summary_text(&old, NEW_SUMMARY, "claude", None).unwrap();
        let expected = render_note(&meta_with(Some("claude")), &format!("{}\n\n{notes}", NEW_SUMMARY.trim_end()), TRANSCRIPT);
        assert_eq!(new, expected);
        assert!(new.contains(notes));
    }

    #[test]
    fn replace_summary_never_swallows_a_transcript_below_a_moved_notepad() {
        // Notepad heading after the callout: the callout still ends the region.
        let old = format!("{}\n## Moje beleške\nx\n", render_note(&meta_with(None), OLD_SUMMARY, TRANSCRIPT));
        let new = replace_summary_text(&old, NEW_SUMMARY, "claude", None).unwrap();
        assert!(new.contains("> [!note]- Transkript\n> [00:00] Oni: Zdravo"));
        assert!(new.ends_with("\n## Moje beleške\nx\n"));
    }

    #[test]
    fn replace_summary_carries_ticks_to_matching_action_lines() {
        let old_summary = "## Sažetak\n\nStaro.\n\n## Akcije\n- [x] Ja: poslati (rok: 2026-11-19) <!--L:2-->\n- [X] Oni: platiti\n- [x] Ja: dupla\n- [ ] Ja: otvoreno\n";
        let old = render_note(&meta_with(Some("claude")), old_summary, TRANSCRIPT);
        let new_summary = "## Sažetak\n\nNovo.\n\n## Akcije\n- [ ] Ja: poslati (rok: 2026-11-20)\n- [ ] Ja: platiti\n- [ ] Ja: dupla\n- [ ] Ja: dupla\n- [ ] Ja: otvoreno\n  - [ ] Oni: platiti\n";
        let new = replace_summary_text(&old, new_summary, "claude", None).unwrap();
        // Golden: same text ticked (due date and line link ignored), owner must match, each old
        // tick used once, open stays open, indented lines count.
        let expected = "## Sažetak\n\nNovo.\n\n## Akcije\n- [x] Ja: poslati (rok: 2026-11-20)\n- [ ] Ja: platiti\n- [x] Ja: dupla\n- [ ] Ja: dupla\n- [ ] Ja: otvoreno\n  - [x] Oni: platiti\n";
        assert_eq!(new, render_note(&meta_with(Some("claude")), expected, TRANSCRIPT));
    }

    /// An old finished note (id `old-id`, a project, two notepad lines, one ticked action) and the
    /// note a reprocess wrote next to it (`... 2.md`, its own id, a fresh summary).
    fn replace_fixture(tag: &str) -> (PathBuf, PathBuf, PathBuf) {
        let dir = temp_dir(tag);
        std::fs::create_dir_all(&dir).unwrap();
        let mut old_meta = meta_with(Some("claude"));
        old_meta.id = "old-id".to_owned();
        old_meta.project = Some("Rivian".to_owned());
        let my = [
            ParsedNoteLine { ts_s: 12, tag: None, kind: LineKind::Text, text: "moja beleška".to_owned() },
            ParsedNoteLine { ts_s: 70, tag: Some(Tag::Decision), kind: LineKind::Text, text: "odluka".to_owned() },
        ];
        let old_summary = "## Sažetak\n\nStaro.\n\n## Akcije\n- [x] Ja: poslati\n- [ ] Oni: platiti\n";
        let old_text = render_note_with_section(&old_meta, old_summary, render_parsed_notes_section(&my, old_meta.labels), "[00:00] Oni: staro");
        let new_summary = "## Sažetak\n\nNovo.\n\n## Akcije\n- [ ] Ja: poslati\n- [ ] Oni: platiti\n- [ ] Ja: novo\n";
        let mut new_meta = meta_with(Some("claude"));
        new_meta.id = "new-id".to_owned();
        let new_text = render_note(&new_meta, new_summary, "[00:00] Oni: novo\n[00:09] Oni: drugi glas");
        let (old, new) = (dir.join("2026-11-17 1405 Rivian prep.md"), dir.join("2026-11-17 1405 Rivian prep 2.md"));
        std::fs::write(&old, old_text).unwrap();
        std::fs::write(&new, new_text).unwrap();
        (dir, old, new)
    }

    #[test]
    fn replace_note_keeps_ticks_notes_id_and_the_old_file_name() {
        let (dir, old, new) = replace_fixture("replace-ok");
        let removed = std::cell::RefCell::new(Vec::new());
        let trash = |p: &Path| -> Result<(), AppError> {
            removed.borrow_mut().push(p.to_owned());
            std::fs::remove_file(p).map_err(AppError::io)
        };
        let path = replace_note(&old, &new, &trash, None).unwrap();
        assert_eq!(path, old, "the new note takes the old file name");
        assert_eq!(*removed.borrow(), vec![old.clone()], "the old note was handed to the remover");
        assert!(!new.exists(), "no ` 2` file is left");

        let note = read_note(&path).unwrap();
        assert_eq!(note.meta.id, "old-id");
        assert_eq!(note.meta.project.as_deref(), Some("Rivian"));
        assert!(note.summary_md.contains("Novo."));
        assert!(note.summary_md.contains("- [x] Ja: poslati"), "ticked action carried over");
        assert!(note.summary_md.contains("- [ ] Oni: platiti"), "open action stays open");
        assert!(note.summary_md.contains("- [ ] Ja: novo"));
        assert_eq!(note.my_notes.len(), 2);
        assert_eq!(note.my_notes[0].text, "moja beleška");
        assert_eq!(note.my_notes[1].tag, Some(Tag::Decision));
        assert!(note.transcript.contains("drugi glas"), "the new transcript is used");
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn replace_note_keeps_both_notes_when_the_old_one_cannot_be_removed() {
        let (dir, old, new) = replace_fixture("replace-fail");
        let (old_before, new_before) = (std::fs::read(&old).unwrap(), std::fs::read(&new).unwrap());
        let refuse = |_: &Path| -> Result<(), AppError> { Err(AppError::io("Trash is full")) };
        let err = replace_note(&old, &new, &refuse, None).unwrap_err();
        assert!(err.to_string().contains("Trash is full"));
        assert_eq!(std::fs::read(&old).unwrap(), old_before, "old note untouched");
        assert_eq!(std::fs::read(&new).unwrap(), new_before, "new note put back as written");
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn replace_note_changes_nothing_when_the_new_note_is_unreadable() {
        let (dir, old, new) = replace_fixture("replace-bad");
        std::fs::write(&new, "not a note").unwrap();
        let old_before = std::fs::read(&old).unwrap();
        let never = |_: &Path| -> Result<(), AppError> { panic!("must not remove the old note") };
        assert!(replace_note(&old, &new, &never, None).is_err());
        assert_eq!(std::fs::read(&old).unwrap(), old_before);
        assert!(new.exists());
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn replace_summary_on_disk_writes_a_hidden_backup_with_the_hand_edits() {
        let dir = temp_dir("bak");
        let started = started();
        let meta = meta_with(Some("claude"));
        let path = write_note(&dir, started, &meta, OLD_SUMMARY, TRANSCRIPT).unwrap();
        let hand_edited = std::fs::read_to_string(&path).unwrap().replace("Sažetak nije uspeo", "Ručno napisano");
        std::fs::write(&path, &hand_edited).unwrap();

        replace_summary(&path, NEW_SUMMARY, "claude", None).unwrap();
        let name = path.file_name().unwrap().to_string_lossy().into_owned();
        let backup = dir.join(format!(".{name}.bak"));
        assert_eq!(backup_path(&path).unwrap(), backup);
        assert_eq!(std::fs::read_to_string(&backup).unwrap(), hand_edited);
        assert!(!std::fs::read_to_string(&path).unwrap().contains("Ručno napisano"));
        assert!(note_files(&dir).iter().all(|p| p != &backup), "the backup is not a note");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn replace_summary_refuses_notes_it_cannot_place() {
        let old = render_note(&meta_with(None), OLD_SUMMARY, TRANSCRIPT);
        assert!(replace_summary_text(&old, "  \n", "claude", None).is_err());
        assert!(replace_summary_text("# no frontmatter\n", "S", "claude", None).is_err());
        let no_marker = old.replace("> [!note]- Transkript", "> [!note]- Drugo");
        assert!(replace_summary_text(&no_marker, "S", "claude", None).is_err());
    }

    // ---------- notepad section ----------

    fn line(id: &str, t_ms: u32, text: &str, tag: Option<Tag>, kind: LineKind) -> NoteLine {
        NoteLine {
            id: id.to_owned(),
            t_ms,
            text: text.to_owned(),
            tag,
            kind,
        }
    }

    fn pad_lines() -> Vec<NoteLine> {
        vec![
            line("a", 192_400, "probni zadatak pa tim", None, LineKind::Text),
            line("b", 460_000, "sistemski dizajn!!", Some(Tag::Decision), LineKind::Text),
            line("c", 725_900, "referal ove nedelje → ja CV", Some(Tag::Action), LineKind::Text),
            line("d", 1_008_000, "", None, LineKind::Moment),
            line("e", 1_110_000, "hibrid ili kancelarija?", Some(Tag::Question), LineKind::Text),
        ]
    }

    const NOTES_GOLDEN: &str = "---\n\
muninn: 1\n\
source: muninn\n\
kind: meeting\n\
id: 2026-11-17-1405-rivian-prep\n\
date: 2026-11-17T14:05:00+01:00\n\
title: \"Rivian prep\"\n\
duration_min: 38\n\
mode: online\n\
people: [\"Ja\", \"Oni\"]\n\
project: null\n\
language: sr\n\
summary_engine: null\n\
consent: n/a\n\
consent_at: null\n\
audio_deleted: false\n\
url: null\n\
---\n\
\n\
# Rivian prep\n\
\n\
## Sažetak\n\
\n\
Tekst.\n\
\n\
## Moje beleške\n\
\n\
- [03:12] probni zadatak pa tim\n\
- [07:40] {decision} sistemski dizajn!!\n\
- [12:05] {action} referal ove nedelje → ja CV\n\
- [16:48] {moment}\n\
- [18:30] {question} hibrid ili kancelarija?\n\
\n\
> [!note]- Transkript\n\
> [00:00] Oni: Zdravo\n\
> [00:05] Ja: Cao\n";

    #[test]
    fn the_notepad_section_sits_between_the_summary_and_the_transcript() {
        let meta = NoteMeta::meeting("Rivian prep", started(), 38, "sr", None, false);
        let out = render_note_with_notes(
            &meta,
            "## Sažetak\n\nTekst.\n",
            &pad_lines(),
            "[00:00] Oni: Zdravo\n[00:05] Ja: Cao",
        );
        assert_eq!(out, NOTES_GOLDEN);
    }

    #[test]
    fn no_lines_means_no_section_and_the_old_bytes() {
        let meta = NoteMeta::meeting("Rivian prep", started(), 38, "sr", None, false);
        let tr = "[00:00] Oni: Zdravo\n[00:05] Ja: Cao";
        assert_eq!(render_note_with_notes(&meta, "## Sažetak\n\nTekst.\n", &[], tr), GOLDEN);
        // Lines with nothing to show count as none.
        let blank = [line("a", 1_000, "   ", Some(Tag::Action), LineKind::Text)];
        assert_eq!(render_note_with_notes(&meta, "## Sažetak\n\nTekst.\n", &blank, tr), GOLDEN);
    }

    #[test]
    fn the_notepad_round_trips_through_the_file() {
        let note = parse_note(NOTES_GOLDEN).unwrap();
        assert_eq!(note.summary_md, "## Sažetak\n\nTekst.");
        assert_eq!(note.transcript, "[00:00] Oni: Zdravo\n[00:05] Ja: Cao");
        let want = vec![
            ParsedNoteLine { ts_s: 192, tag: None, kind: LineKind::Text, text: "probni zadatak pa tim".to_owned() },
            ParsedNoteLine { ts_s: 460, tag: Some(Tag::Decision), kind: LineKind::Text, text: "sistemski dizajn!!".to_owned() },
            ParsedNoteLine { ts_s: 725, tag: Some(Tag::Action), kind: LineKind::Text, text: "referal ove nedelje → ja CV".to_owned() },
            ParsedNoteLine { ts_s: 1008, tag: None, kind: LineKind::Moment, text: String::new() },
            ParsedNoteLine { ts_s: 1110, tag: Some(Tag::Question), kind: LineKind::Text, text: "hibrid ili kancelarija?".to_owned() },
        ];
        assert_eq!(note.my_notes, want);
        assert_eq!(note.my_notes, ParsedNoteLine::from_lines(&pad_lines()));
    }

    #[test]
    fn hour_long_stamps_use_h_mm_ss_and_read_back() {
        let lines = [line("a", 3_725_000, "kasno", None, LineKind::Text)];
        let meta = NoteMeta::meeting("T", started(), 70, "sr", None, false);
        let out = render_note_with_notes(&meta, "S", &lines, "");
        assert!(out.contains("\n- [1:02:05] kasno\n"), "{out}");
        assert_eq!(parse_note(&out).unwrap().my_notes[0].ts_s, 3725);
    }

    #[test]
    fn hand_edited_junk_is_skipped_and_the_read_never_fails() {
        let text = NOTES_GOLDEN.replace(
            "- [16:48] {moment}\n",
            "- [16:48] {moment}\nslobodan tekst bez liste\n- [xx:yy] pokvaren\n- [99:99:99] pokvaren sat\n- [05:00]\n- [5] bez minuta\n* [06:00] {QUESTION}  zvezdica i velika slova\n- [07:00] {nepoznato} ostaje u tekstu\n",
        );
        let notes = parse_note(&text).unwrap().my_notes;
        let texts: Vec<_> = notes.iter().map(|n| n.text.as_str()).collect();
        assert_eq!(
            texts,
            [
                "probni zadatak pa tim",
                "sistemski dizajn!!",
                "referal ove nedelje → ja CV",
                "",
                "zvezdica i velika slova",
                "{nepoznato} ostaje u tekstu",
                "hibrid ili kancelarija?",
            ]
        );
        assert_eq!(notes[4].tag, Some(Tag::Question));
        assert_eq!(notes[5].tag, None);
    }

    #[test]
    fn a_note_without_the_section_has_no_my_notes() {
        let note = parse_note(GOLDEN).unwrap();
        assert!(note.my_notes.is_empty());
        assert_eq!(note.summary_md, "## Sažetak\n\nTekst.");
    }

    #[test]
    fn a_heading_after_the_notepad_section_stays_in_the_summary() {
        let text = NOTES_GOLDEN.replace("\n\n> [!note]- Transkript", "\n\n## Još nešto\nvažno\n\n> [!note]- Transkript");
        let note = parse_note(&text).unwrap();
        assert_eq!(note.my_notes.len(), 5);
        assert_eq!(note.summary_md, "## Sažetak\n\nTekst.\n\n## Još nešto\nvažno");
    }

    #[test]
    fn replace_summary_keeps_the_rendered_notepad_section() {
        let meta = meta_with(Some("claude"));
        let old = render_note_with_notes(&meta, OLD_SUMMARY, &pad_lines(), TRANSCRIPT);
        let new = replace_summary_text(&old, NEW_SUMMARY, "ollama", None).unwrap();
        let expected = render_note_with_notes(&meta_with(Some("ollama")), NEW_SUMMARY, &pad_lines(), TRANSCRIPT);
        assert_eq!(new, expected);
        let note = parse_note(&new).unwrap();
        assert_eq!(note.my_notes.len(), 5);
        assert_eq!(note.summary_md, NEW_SUMMARY.trim());
    }

    #[test]
    fn write_note_with_notes_reads_back_from_disk() {
        let dir = temp_dir("pad");
        let meta = meta_with(None);
        let path = write_note_with_notes(&dir, started(), &meta, "## Sažetak\n\nX", &pad_lines(), TRANSCRIPT).unwrap();
        let note = read_note(&path).unwrap();
        assert_eq!(note.my_notes.len(), 5);
        assert_eq!(note.summary_md, "## Sažetak\n\nX");
        assert_eq!(note.transcript, TRANSCRIPT);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn replace_summary_on_disk_is_atomic_and_leaves_no_temp_file() {
        let dir = temp_dir("replace");
        let path = write_note(&dir, started(), &meta_with(Some("claude")), OLD_SUMMARY, TRANSCRIPT).unwrap();
        replace_summary(&path, NEW_SUMMARY, "ollama", None).unwrap();
        let note = read_note(&path).unwrap();
        assert_eq!(note.summary_md, NEW_SUMMARY.trim());
        assert_eq!(note.meta.summary_engine.as_deref(), Some("ollama"));
        assert_eq!(note.transcript, TRANSCRIPT);
        let mut files: Vec<_> = std::fs::read_dir(&dir).unwrap().map(|e| e.unwrap().file_name()).collect();
        files.sort();
        // The note and its backup (fix1), no temp file.
        assert_eq!(files.len(), 2, "{files:?}");
        assert_eq!(dir.join(&files[0]), backup_path(&path).unwrap(), "{files:?}");

        // A refused rewrite leaves the file as it was.
        let before = std::fs::read(&path).unwrap();
        assert!(replace_summary(&path, "", "claude", None).is_err());
        assert_eq!(std::fs::read(&path).unwrap(), before);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    // ---------- M9: ideas, moments, append_section, note_files ----------

    const CONTRACT_KEYS: [&str; 16] = [
        "muninn", "source", "kind", "id", "date", "title", "duration_min", "mode", "people", "project",
        "language", "summary_engine", "consent", "consent_at", "audio_deleted", "url",
    ];

    fn front_keys(text: &str) -> Vec<String> {
        text.strip_prefix("---\n")
            .unwrap()
            .split("\n---\n")
            .next()
            .unwrap()
            .lines()
            .map(|l| l.split(':').next().unwrap().to_owned())
            .collect()
    }

    #[test]
    fn an_idea_note_matches_the_contract_golden() {
        let meta = NoteMeta::idea("Naplata po satu", started(), 2, "sr", Some("claude"));
        let out = render_note(&meta, "## What\n\nX\n\n## Next step\n\nNema.", "[00:00] Ja: ideja");
        assert_eq!(
            out,
            "---\n\
             muninn: 1\n\
             source: muninn\n\
             kind: idea\n\
             id: 2026-11-17-1405-naplata-po-satu\n\
             date: 2026-11-17T14:05:00+01:00\n\
             title: \"Naplata po satu\"\n\
             duration_min: 2\n\
             mode: null\n\
             people: [\"Ja\"]\n\
             project: null\n\
             language: sr\n\
             summary_engine: claude\n\
             consent: n/a\n\
             consent_at: null\n\
             audio_deleted: false\n\
             url: null\n\
             ---\n\n\
             # Naplata po satu\n\n\
             ## What\n\nX\n\n## Next step\n\nNema.\n\n\
             > [!note]- Transkript\n\
             > [00:00] Ja: ideja\n"
        );
        assert_eq!(front_keys(&out), CONTRACT_KEYS);
        let back = parse_note(&out).unwrap();
        assert_eq!(back.meta, meta);
        assert_eq!(back.transcript, "[00:00] Ja: ideja");
    }

    #[test]
    fn invited_is_an_optional_last_key_that_round_trips() {
        let plain = NoteMeta::meeting("Kafa", started(), 12, "sr", Some("claude"), false);
        let without = render_note(&plain, "## Sažetak\n\nX", "[00:00] Ja: a");
        // Without names: the contract's sixteen keys, exactly as before M24.
        assert_eq!(front_keys(&without), CONTRACT_KEYS);
        assert!(!without.contains("invited"));
        assert_eq!(parse_note(&without).unwrap().meta, plain);

        let meta = NoteMeta { invited: vec!["Nevena Petrović".to_owned(), "Bob \"B\"".to_owned()], ..plain };
        let with = render_note(&meta, "## Sažetak\n\nX", "[00:00] Ja: a");
        assert_eq!(
            with,
            without.replacen(
                "url: null\n",
                "url: null\ninvited: [\"Nevena Petrović\", \"Bob \\\"B\\\"\"]\n",
                1
            )
        );
        let keys = front_keys(&with);
        assert_eq!(keys[..16], CONTRACT_KEYS);
        assert_eq!(keys[16], "invited");
        assert_eq!(parse_note(&with).unwrap().meta, meta);
        // An old note (no key) parses with no names, and an editor that does not know the key
        // keeps it: renaming a speaker leaves the line alone.
        assert!(parse_note(&without).unwrap().meta.invited.is_empty());
        let renamed = rename_speaker_text(&with, "Ja", "Djole").unwrap();
        assert_eq!(parse_note(&renamed).unwrap().meta.invited, meta.invited);
    }

    #[test]
    fn template_is_an_optional_key_after_invited_that_round_trips() {
        let plain = NoteMeta::meeting("Kafa", started(), 12, "sr", Some("claude"), false);
        let without = render_note(&plain, "## Sažetak\n\nX", "[00:00] Ja: a");
        assert!(!without.contains("template"), "a general note has no key");
        assert_eq!(front_keys(&without), CONTRACT_KEYS);

        let meta = NoteMeta {
            invited: vec!["Nevena".to_owned()],
            template: Some("one_on_one".to_owned()),
            template_by: Some("user".to_owned()),
            ..plain
        };
        let with = render_note(&meta, "## Sažetak\n\nX", "[00:00] Ja: a");
        let keys = front_keys(&with);
        assert_eq!(keys[16], "invited");
        assert_eq!(keys[17], "template");
        assert_eq!(keys[18], "template_by");
        assert!(with.contains("invited: [\"Nevena\"]\ntemplate: one_on_one\ntemplate_by: user\n---\n"));
        assert_eq!(parse_note(&with).unwrap().meta, meta);
        assert_eq!(parse_note(&without).unwrap().meta.template, None);
        // Another editor of the note keeps the line.
        let renamed = rename_speaker_text(&with, "Ja", "Djole").unwrap();
        assert_eq!(parse_note(&renamed).unwrap().meta.template.as_deref(), Some("one_on_one"));
    }

    #[test]
    fn set_project_text_sets_changes_and_clears_only_that_line() {
        let text = render_note(&meta_with(Some("claude")), "## Sažetak\n\nproject: null\n", "[00:00] Ja: a");
        let project = |t: &str| parse_note(t).unwrap().meta.project;

        let set = set_project_text(&text, Some("game-jam")).unwrap();
        assert_eq!(set, text.replacen("\nproject: null\n", "\nproject: \"game-jam\"\n", 1), "the body line stays");
        assert_eq!(project(&set).as_deref(), Some("game-jam"));
        let changed = set_project_text(&set, Some("job-search")).unwrap();
        assert_eq!(project(&changed).as_deref(), Some("job-search"));
        assert_eq!(set_project_text(&changed, None).unwrap(), text, "clearing gives the original bytes");

        // A value typed by hand, without quotes.
        let by_hand = text.replacen("\nproject: null\n", "\nproject: growthq_us\n", 1);
        assert_eq!(set_project_text(&by_hand, None).unwrap(), text);
        assert!(set_project_text("# no frontmatter\n", Some("x")).is_err());
    }

    #[test]
    fn set_project_text_adds_a_missing_line_and_refuses_a_nested_value() {
        let text = render_note(&meta_with(None), "## Sažetak\n\nX", "[00:00] Ja: a");
        let without = text.replacen("project: null\n", "", 1);
        let set = set_project_text(&without, Some("game-jam")).unwrap();
        assert_eq!(set, without.replacen("\n---\n", "\nproject: \"game-jam\"\n---\n", 1));
        // Replacing only the first line of a list would leave broken YAML behind.
        let nested = text.replacen("project: null\n", "project:\n  - a\n", 1);
        assert!(set_project_text(&nested, Some("b")).is_err());
        let nested = text.replacen("project: null\n", "project:\n- a\n", 1);
        assert!(set_project_text(&nested, Some("b")).is_err());
    }

    #[test]
    fn awkward_project_names_survive_the_round_trip() {
        let text = render_note(&meta_with(None), "## Sažetak\n\nX", "[00:00] Ja: a");
        for name in ["null", "true", "42", "a: b # c", "[x]", "- x", "Rivian \"prep\" \\ 1", "Šećer i čaj", "---"] {
            assert_eq!(clean_project(name).as_deref(), Some(name));
            let set = set_project_text(&text, Some(name)).unwrap();
            assert_eq!(parse_note(&set).unwrap().meta.project.as_deref(), Some(name));
            assert_eq!(set.lines().count(), text.lines().count(), "{name}: still one line");
        }
    }

    #[test]
    fn clean_project_drops_control_characters_and_treats_blank_as_none() {
        assert_eq!(clean_project("  game\njam\u{0}\t x\u{2028}y ").as_deref(), Some("game jam x y"));
        assert_eq!(clean_project("a\n---\nid: evil").as_deref(), Some("a --- id: evil"));
        assert_eq!(clean_project(" \n\u{7} "), None);
        assert_eq!(clean_project(&"č".repeat(500)).unwrap().chars().count(), PROJECT_MAX_CHARS);
    }

    #[test]
    fn a_reprocess_keeps_an_awkward_project() {
        let (dir, old, new) = replace_fixture("replace-project");
        let text = std::fs::read_to_string(&old).unwrap();
        std::fs::write(&old, set_project_text(&text, Some("a: \"b\" # c")).unwrap()).unwrap();
        let path = replace_note(&old, &new, &|p| std::fs::remove_file(p).map_err(AppError::io), None).unwrap();
        assert_eq!(read_note(&path).unwrap().meta.project.as_deref(), Some("a: \"b\" # c"));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn set_template_text_sets_replaces_and_removes_only_that_line() {
        let plain = NoteMeta::meeting("Kafa", started(), 12, "sr", Some("claude"), false);
        let without = render_note(&plain, "## Sažetak\n\nX", "[00:00] Ja: a");

        let sales = set_template_text(&without, Some("sales"), false).unwrap();
        assert_eq!(sales, without.replacen("url: null\n", "url: null\ntemplate: sales\n", 1));
        assert_eq!(parse_note(&sales).unwrap().meta.template.as_deref(), Some("sales"));

        // Replacing leaves one line, after `invited`; removing gives back the original bytes.
        let with_invited = render_note(
            &NoteMeta { invited: vec!["Nevena".to_owned()], ..plain.clone() },
            "## Sažetak\n\nX",
            "[00:00] Ja: a",
        );
        let interview = set_template_text(&set_template_text(&with_invited, Some("sales"), false).unwrap(), Some("interview"), false).unwrap();
        assert_eq!(interview.matches("template:").count(), 1);
        assert_eq!(front_keys(&interview)[17], "template");
        assert_eq!(set_template_text(&interview, None, false).unwrap(), with_invited);
        assert_eq!(set_template_text(&without, None, false).unwrap(), without);

        // The user's pick adds `template_by: user` right after; a later pick replaces both lines.
        let mine = set_template_text(&interview, Some("general"), true).unwrap();
        assert!(mine.contains("invited: [\"Nevena\"]\ntemplate: general\ntemplate_by: user\n---\n"), "{mine}");
        let meta = parse_note(&mine).unwrap().meta;
        assert_eq!((meta.template.as_deref(), meta.template_by.as_deref()), (Some("general"), Some("user")));
        let again = set_template_text(&mine, Some("sales"), true).unwrap();
        assert_eq!(again.matches("template_by:").count(), 1);
        assert_eq!(set_template_text(&again, None, false).unwrap(), with_invited);

        assert!(set_template_text("# no frontmatter\n", Some("sales"), false).is_err());
    }

    #[test]
    fn set_template_on_disk_is_atomic_and_keeps_the_backup_of_the_summary_rewrite() {
        let dir = temp_dir("set-template");
        let meta = NoteMeta::meeting("Kafa", started(), 12, "sr", Some("claude"), false);
        let path = write_note(&dir, started(), &meta, "## Sažetak\n\nStaro", "[00:00] Ja: a").unwrap();
        // The rerun order: summary first (writes the backup), then the template.
        replace_summary(&path, NEW_SUMMARY, "claude", None).unwrap();
        let backup = backup_path(&path).unwrap();
        let backup_text = std::fs::read_to_string(&backup).unwrap();
        set_template(&path, Some("interview"), true).unwrap();
        assert_eq!(std::fs::read_to_string(&backup).unwrap(), backup_text);
        let note = read_note(&path).unwrap();
        assert_eq!(note.meta.template.as_deref(), Some("interview"));
        assert!(note.summary_md.contains("Novo."), "{}", note.summary_md);
        assert_eq!(note.meta.template_by.as_deref(), Some("user"));
        set_template(&path, None, false).unwrap();
        assert_eq!(read_note(&path).unwrap().meta.template, None);
        assert_eq!(read_note(&path).unwrap().meta.template_by, None);
        let names: Vec<_> = std::fs::read_dir(&dir).unwrap().map(|e| e.unwrap().file_name()).collect();
        assert!(names.iter().all(|n| !n.to_string_lossy().contains(".tmp")), "{names:?}");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_moment_note_matches_the_contract_and_rounds_minutes_up() {
        let meta = NoteMeta::moment("Talk", started(), 90, Some("https://x.test/a?b=1"), "sr", None);
        assert_eq!(meta.kind, "moment");
        assert_eq!(meta.duration_min, 2);
        assert_eq!(meta.mode, None);
        assert!(meta.people.is_empty());
        assert_eq!(meta.summary_engine, None);
        let out = render_note(&meta, "![[x.png]]\n\nNema govora.", "");
        assert_eq!(front_keys(&out), CONTRACT_KEYS);
        assert!(out.contains("people: []\n"));
        assert!(out.contains("summary_engine: null\n"));
        assert!(out.contains("url: \"https://x.test/a?b=1\"\n"));
        // An empty transcript (music, silence) still reads back.
        let back = parse_note(&out).unwrap();
        assert_eq!(back.meta, meta);
        assert_eq!(back.transcript, "");
        assert_eq!(back.summary_md, "![[x.png]]\n\nNema govora.");
        for (secs, min) in [(1, 1), (60, 1), (61, 2), (180, 3), (0, 1)] {
            assert_eq!(NoteMeta::moment("t", started(), secs, None, "sr", None).duration_min, min);
        }
    }

    #[test]
    fn append_section_inserts_before_the_callout_and_keeps_every_other_byte() {
        let meta = meta_with(Some("claude"));
        for lines in [Vec::new(), pad_lines()] {
            let old = render_note_with_notes(&meta, "## Sažetak\n\nTekst.", &lines, TRANSCRIPT);
            let new = append_section_text(&old, "Moj glas", "Ovo je komentar.\n").unwrap();
            let cut = old.rfind("\n> [!note]- Transkript").unwrap() + 1;
            assert_eq!(new, format!("{}## Moj glas\n\nOvo je komentar.\n\n{}", &old[..cut], &old[cut..]));
            let note = parse_note(&new).unwrap();
            assert!(note.summary_md.ends_with("## Moj glas\n\nOvo je komentar."), "{}", note.summary_md);
            assert_eq!(note.transcript, TRANSCRIPT);
            assert_eq!(note.my_notes.len(), lines.len());
        }
    }

    #[test]
    fn append_section_refuses_empty_text_and_a_note_without_a_callout() {
        assert!(append_section_text("---\nx: 1\n---\n\n# T\n\nbody\n", "H", "text").is_err());
        let old = render_note(&meta_with(None), "## Sažetak\n\nX", TRANSCRIPT);
        assert!(append_section_text(&old, "H", "  \n").is_err());
    }

    #[test]
    fn append_section_on_disk_is_atomic() {
        let dir = temp_dir("append");
        let path = write_note(&dir, started(), &meta_with(None), "## Sažetak\n\nX", TRANSCRIPT).unwrap();
        append_section(&path, "Moj glas", "komentar").unwrap();
        let note = read_note(&path).unwrap();
        assert!(note.summary_md.contains("## Moj glas\n\nkomentar"));
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 1, "no temp file is left");
        let before = std::fs::read(&path).unwrap();
        assert!(append_section(&path, "Moj glas", "").is_err());
        assert_eq!(std::fs::read(&path).unwrap(), before);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn note_files_look_only_in_ideas_and_moments() {
        let dir = temp_dir("files");
        for sub in ["Ideas", "Moments", "Other", "Ideas/deep"] {
            std::fs::create_dir_all(dir.join(sub)).unwrap();
        }
        for f in [
            "a.md", ".hidden.md", "b.txt", "Ideas/i.md", "Ideas/.i.md.muninn-tmp", "Ideas/i.png",
            "Ideas/deep/x.md", "Moments/m.MD", "Other/o.md",
        ] {
            std::fs::write(dir.join(f), "x").unwrap();
        }
        let names: Vec<String> = note_files(&dir)
            .iter()
            .map(|p| {
                let parts: Vec<_> = p
                    .strip_prefix(&dir)
                    .unwrap()
                    .components()
                    .map(|c| c.as_os_str().to_string_lossy().into_owned())
                    .collect();
                parts.join("/")
            })
            .collect();
        // Sorted by path (uppercase before lowercase), so callers see a stable order.
        assert_eq!(names, ["Ideas/i.md", "Moments/m.MD", "a.md"]);
        assert!(note_files(&dir.join("missing")).is_empty());
        // C5: the fallible form tells an unreadable folder from an empty one.
        assert_eq!(try_note_files(&dir).unwrap().len(), 3);
        assert!(try_note_files(&dir.join("missing")).is_err());
        let empty = dir.join("Other");
        std::fs::remove_file(empty.join("o.md")).unwrap();
        assert!(try_note_files(&empty).unwrap().is_empty(), "an empty folder is not an error");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    // ----- in-person notes (M10) -----

    const IN_PERSON_TRANSCRIPT: &str =
        "[00:00] Govornik: Snimam radi beleški, važi?\n[00:07] Govornik: Važi.\n[00:30] Govornik: Pošalji mi ponudu.";

    fn in_person_text() -> String {
        let meta = NoteMeta::in_person("Kafa sa Markom", started(), 12, "sr", Some("claude"), "00:07");
        // A summary line that looks like a transcript line (a quoted moment): it must survive a rename.
        let summary = "## Sažetak\n\n> [00:30] Govornik: Pošalji mi ponudu.\n\n## Akcije\n\n- [ ] Ja: pošaljem ponudu";
        render_note(&meta, summary, IN_PERSON_TRANSCRIPT)
    }

    #[test]
    fn the_in_person_frontmatter_is_exactly_the_contract() {
        let text = in_person_text();
        let front = text.split("\n---\n").next().unwrap();
        assert_eq!(
            front,
            "---\nmuninn: 1\nsource: muninn\nkind: meeting\nid: 2026-11-17-1405-kafa-sa-markom\ndate: 2026-11-17T14:05:00+01:00\ntitle: \"Kafa sa Markom\"\nduration_min: 12\nmode: in_person\npeople: [\"Govornik\"]\nproject: null\nlanguage: sr\nsummary_engine: claude\nconsent: verbal\nconsent_at: \"00:07\"\naudio_deleted: false\nurl: null"
        );
    }

    #[test]
    fn an_in_person_note_reads_back() {
        let dir = temp_dir("inperson-rt");
        let meta = NoteMeta::in_person("Kafa sa Markom", started(), 12, "sr", Some("claude"), "00:07");
        let path = write_note(&dir, started(), &meta, "## Sažetak\n\nTekst.", IN_PERSON_TRANSCRIPT).unwrap();
        let note = read_note(&path).unwrap();
        assert_eq!(note.meta, meta);
        assert_eq!(note.meta.mode.as_deref(), Some("in_person"));
        assert_eq!(note.meta.consent, "verbal");
        assert_eq!(note.meta.consent_at.as_deref(), Some("00:07"));
        assert_eq!(note.transcript, IN_PERSON_TRANSCRIPT);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn rename_speaker_changes_the_transcript_lines_and_people_and_nothing_else() {
        let text = in_person_text();
        let out = rename_speaker_text(&text, "Govornik", "Marko").unwrap();

        // Exactly the golden: the people line and the three transcript lines (below the callout)
        // differ; the summary above it is the same bytes.
        let (above, callout) = text.split_once("\n> [!note]- Transkript\n").unwrap();
        let expected = format!(
            "{}\n> [!note]- Transkript\n{}",
            above.replace("people: [\"Govornik\"]", "people: [\"Marko\"]"),
            callout.replace("Govornik: ", "Marko: ")
        );
        assert_eq!(out, expected);

        // The summary's quoted lookalike and the action owner are byte for byte the same.
        assert!(out.contains("\n> [00:30] Govornik: Pošalji mi ponudu.\n\n## Akcije"), "{out}");
        assert!(out.contains("- [ ] Ja: pošaljem ponudu"));
        let note = parse_note(&out).unwrap();
        assert_eq!(note.meta.people, ["Marko"]);
        assert_eq!(
            note.transcript,
            "[00:00] Marko: Snimam radi beleški, važi?\n[00:07] Marko: Važi.\n[00:30] Marko: Pošalji mi ponudu."
        );
    }

    #[test]
    fn rename_speaker_only_matches_whole_names_at_the_start_of_the_line() {
        let meta = NoteMeta::in_person("T", started(), 1, "sr", None, "00:07");
        let transcript = "[00:00] Govornik: reče [00:01] Govornik: x\n[00:02] Govornik 2: drugi\n[00:03] Govornik: treći";
        let out = rename_speaker_text(&render_note(&meta, "## Sažetak\n\nx", transcript), "Govornik", "Ana").unwrap();
        let note = parse_note(&out).unwrap();
        assert_eq!(
            note.transcript,
            "[00:00] Ana: reče [00:01] Govornik: x\n[00:02] Govornik 2: drugi\n[00:03] Ana: treći"
        );
    }

    #[test]
    fn rename_speaker_does_not_list_a_name_twice_and_keeps_the_other_people() {
        let meta = NoteMeta {
            people: vec!["Govornik".to_owned(), "Ana".to_owned(), "Bob \"B\"".to_owned()],
            ..NoteMeta::in_person("T", started(), 1, "sr", None, "00:07")
        };
        let text = render_note(&meta, "## Sažetak\n\nx", "[00:00] Govornik: a");
        let out = rename_speaker_text(&text, "Govornik", "Ana").unwrap();
        assert_eq!(parse_note(&out).unwrap().meta.people, ["Ana", "Bob \"B\""]);
    }

    #[test]
    fn rename_speaker_errors_leave_the_text_alone() {
        let text = in_person_text();
        // Nobody speaks as this name.
        assert!(rename_speaker_text(&text, "Nikola", "Marko").is_err());
        assert!(rename_speaker_text(&text, "", "Marko").is_err());
        // Invalid new names.
        for bad in ["", "   ", "a>b", "a\nb", "a\rb", "a: b", &"x".repeat(41)] {
            assert!(rename_speaker_text(&text, "Govornik", bad).is_err(), "{bad:?}");
        }
        assert!(rename_speaker_text(&text, "Govornik", &"x".repeat(40)).is_ok());
        // A note without a transcript callout or frontmatter.
        assert!(rename_speaker_text("# x\n", "Govornik", "Marko").is_err());
        assert!(rename_speaker_text("---\nmuninn: 1\n---\n\n# x\n\ntext\n", "Govornik", "Marko").is_err());
        // The name is trimmed.
        let out = rename_speaker_text(&text, "Govornik", "  Marko  ").unwrap();
        assert!(out.contains("\n> [00:07] Marko: Važi."));
    }

    #[test]
    fn rename_speaker_works_on_the_file_atomically_and_a_failure_changes_nothing() {
        let dir = temp_dir("rename");
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("n.md");
        std::fs::write(&path, in_person_text()).unwrap();
        rename_speaker(&path, "Govornik", "Marko").unwrap();
        assert!(read_note(&path).unwrap().transcript.contains("[00:07] Marko: Važi."));
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 1, "no temp file is left");

        let before = std::fs::read(&path).unwrap();
        assert!(rename_speaker(&path, "Govornik", "Ana").is_err(), "Govornik is gone now");
        assert!(rename_speaker(&path, "Marko", "a>b").is_err());
        assert_eq!(std::fs::read(&path).unwrap(), before);
        assert!(rename_speaker(&dir.join("missing.md"), "a", "b").is_err());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn rename_speaker_refuses_a_crlf_file() {
        let text = in_person_text().replace('\n', "\r\n");
        let out = rename_speaker_text(&text, "Govornik", "Marko");
        // The frontmatter markers are `---\n`, so a CRLF file is not a note we write: refused.
        assert!(out.is_err());
    }

    // ---------- the user's own lines survive a rerun (M19) ----------

    /// What Huginn wrote the first time (the sidecar).
    const HUGINN_RAW: &str = "## Sažetak\n\nStaro.\n\n## Odluke\n\n- Stara odluka\n\n## Akcije\n\n- [ ] Ja: poslati ponudu\n- [ ] Oni: stara akcija\n\n## Otvorena pitanja\n\nNema.\n\n## Follow-up mejl\n\nZdravo.";
    /// The note after the user worked in it: Huginn's lines, one ticked, plus hand-added ones.
    const USER_EDITED: &str = "## Sažetak\n\nStaro.\n\n## Odluke\n\n- Stara odluka\n- Ručna odluka\n\n## Akcije\n\n- [x] Ja: poslati ponudu <!--L:3-->\n- [ ] Oni: stara akcija\n- [x] Ja: ručna akcija\n- [ ] Oni: iz predloga (predlog)\n\n## Otvorena pitanja\n\n- Ručno pitanje?\n\n## Follow-up mejl\n\nZdravo.\n- ne spaja se";
    const NEW_RAW: &str = "## Sažetak\n\nNovo.\n\n## Odluke\n\n- Nova odluka\n\n## Akcije\n\n- [ ] Ja: poslati ponudu\n- [ ] Ja: nova akcija\n\n## Otvorena pitanja\n\nNema.\n\n## Follow-up mejl\n\nNovi mejl.";

    fn rerun_text(current: &str, new: &str, sidecar: Option<&str>) -> String {
        let old = render_note(&meta_with(Some("claude")), current, TRANSCRIPT);
        let out = replace_summary_text(&old, new, "claude", sidecar).unwrap();
        parse_note(&out).unwrap().summary_md
    }

    #[test]
    fn a_rerun_keeps_hand_added_lines_and_drops_huginns_old_ones() {
        let summary = rerun_text(USER_EDITED, NEW_RAW, Some(HUGINN_RAW));
        let expected = "## Sažetak\n\nNovo.\n\n## Odluke\n\n- Nova odluka\n- Ručna odluka\n\n## Akcije\n\n- [x] Ja: poslati ponudu\n- [ ] Ja: nova akcija\n- [x] Ja: ručna akcija\n- [ ] Oni: iz predloga (predlog)\n\n## Otvorena pitanja\n\n- Ručno pitanje?\n\n## Follow-up mejl\n\nNovi mejl.";
        // Golden: a ticked hand-added action stays ticked, a `(predlog)` line and a question keep
        // their section, Huginn's "stara akcija" and "Stara odluka" are gone, Follow-up is new.
        assert_eq!(summary, expected);
        assert!(!summary.contains("ne spaja se"), "Follow-up mejl lines are never user lines");
    }

    #[test]
    fn a_user_line_equal_to_a_new_line_is_not_repeated_and_its_tick_moves() {
        let current = "## Akcije\n\n- [x] Ja: Nova akcija. (predlog) <!--L:1-->\n- [ ] Ja: druga (predlog)\n";
        let new = "## Akcije\n\n- [ ] Ja: nova akcija\n  - [ ] Ja: druga\n";
        let summary = rerun_text(current, new, Some("## Akcije\n\n- [ ] Ja: nešto drugo\n"));
        // Same normalized text: kept once, the new line takes the tick; the indented twin too.
        assert_eq!(summary, "## Akcije\n\n- [x] Ja: nova akcija\n  - [ ] Ja: druga");
    }

    #[test]
    fn nema_is_replaced_by_user_lines_and_a_missing_section_is_recreated_in_order() {
        let current = "## Sažetak\n\nS.\n\n## Odluke\n\n- Ručna odluka\n\n## Otvorena pitanja\n\n- Ručno pitanje?\n\n## Akcije\n\n- [ ] Ja: ručno\n";
        let new = "## Sažetak\n\nNovo.\n\n## Odluke\n\nNema.\n\n## Follow-up mejl\n\nMejl.";
        let summary = rerun_text(current, new, Some("## Sažetak\n\nS.\n"));
        assert_eq!(
            summary,
            "## Sažetak\n\nNovo.\n\n## Odluke\n\n- Ručna odluka\n\n## Akcije\n\n- [ ] Ja: ručno\n\n## Otvorena pitanja\n\n- Ručno pitanje?\n\n## Follow-up mejl\n\nMejl."
        );
        // Missing sections at the end of the text, and an empty section, are filled too.
        let only_summary = rerun_text(current, "## Sažetak\n\nNovo.\n\n## Odluke\n", Some("## Sažetak\n\nS.\n"));
        assert_eq!(
            only_summary,
            "## Sažetak\n\nNovo.\n\n## Odluke\n\n- Ručna odluka\n\n## Akcije\n\n- [ ] Ja: ručno\n\n## Otvorena pitanja\n\n- Ručno pitanje?"
        );
    }

    #[test]
    fn without_a_sidecar_only_predlog_lines_are_kept() {
        let current = "## Odluke\n\n- Ručna odluka\n\n## Akcije\n\n- [ ] Ja: ručno\n- [x] Oni: iz predloga (predlog)\n";
        let new = "## Odluke\n\nNema.\n\n## Akcije\n\n- [ ] Ja: novo\n";
        assert_eq!(
            rerun_text(current, new, None),
            "## Odluke\n\nNema.\n\n## Akcije\n\n- [ ] Ja: novo\n- [x] Oni: iz predloga (predlog)"
        );
        // With no user lines the new summary comes back byte for byte.
        assert_eq!(merge_user_lines(NEW_RAW, &[]), NEW_RAW);
        assert_eq!(rerun_text(HUGINN_RAW, NEW_RAW, Some(HUGINN_RAW)), NEW_RAW);
    }

    #[test]
    fn sidecars_are_keyed_by_id_atomic_and_survive_a_rename() {
        let dir = temp_dir("sidecar");
        let side = dir.join("huginn");
        let path = write_note(&dir, started(), &meta_with(Some("claude")), HUGINN_RAW, TRANSCRIPT).unwrap();
        write_sidecar_for_note(&side, &path, HUGINN_RAW).unwrap();
        let id = read_note(&path).unwrap().meta.id;
        assert_eq!(id, "2026-11-17-1405-rivian-prep");
        assert_eq!(read_sidecar(&side, &id).as_deref(), Some(HUGINN_RAW));
        assert!(leftovers(&side).is_empty(), "no temp file is left");

        // A rename changes the title and the file name, never the id.
        let renamed = retitle_text(&std::fs::read_to_string(&path).unwrap(), "Nešto drugo", false).unwrap();
        let moved = dir.join("2026-11-17 1405 Nešto drugo.md");
        std::fs::write(&moved, renamed).unwrap();
        assert_eq!(read_note(&moved).unwrap().meta.id, id);
        assert_eq!(read_sidecar(&side, &read_note(&moved).unwrap().meta.id).as_deref(), Some(HUGINN_RAW));

        // The id is hand-editable: nothing that could leave the folder is used.
        for bad in ["", "../x", "a/b", "a b", "č"] {
            assert!(write_sidecar(&side, bad, "x").is_err(), "{bad:?}");
            assert_eq!(read_sidecar(&side, bad), None);
        }
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn replace_summary_on_disk_uses_the_sidecar_of_the_notes_id() {
        let dir = temp_dir("rs-side");
        let side = dir.join("huginn");
        let path = write_note(&dir, started(), &meta_with(Some("claude")), USER_EDITED, TRANSCRIPT).unwrap();
        write_sidecar_for_note(&side, &path, HUGINN_RAW).unwrap();
        replace_summary(&path, NEW_RAW, "claude", Some(&side)).unwrap();
        let summary = read_note(&path).unwrap().summary_md;
        assert!(summary.contains("- Ručna odluka") && summary.contains("- [x] Ja: ručna akcija"));
        assert!(!summary.contains("stara akcija"));
        // The same call without the sidecar keeps only the `(predlog)` line.
        let path2 = write_note(&dir, started(), &meta_with(Some("claude")), USER_EDITED, TRANSCRIPT).unwrap();
        replace_summary(&path2, NEW_RAW, "claude", Some(&dir.join("elsewhere"))).unwrap();
        let summary = read_note(&path2).unwrap().summary_md;
        assert!(summary.contains("- [ ] Oni: iz predloga (predlog)") && !summary.contains("ručna"));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_reprocess_replace_merges_the_same_user_lines() {
        let dir = temp_dir("replace-user");
        std::fs::create_dir_all(&dir).unwrap();
        let side = dir.join("huginn");
        let mut old_meta = meta_with(Some("claude"));
        old_meta.id = "old-id".to_owned();
        let old = dir.join("2026-11-17 1405 Rivian prep.md");
        std::fs::write(&old, render_note(&old_meta, USER_EDITED, "[00:00] Oni: staro")).unwrap();
        write_sidecar(&side, "old-id", HUGINN_RAW).unwrap();
        let mut new_meta = meta_with(Some("claude"));
        new_meta.id = "new-id".to_owned();
        let new = dir.join("2026-11-17 1405 Rivian prep 2.md");
        std::fs::write(&new, render_note(&new_meta, NEW_RAW, "[00:00] Oni: novo")).unwrap();

        let trash = |p: &Path| std::fs::remove_file(p).map_err(AppError::io);
        let path = replace_note(&old, &new, &trash, Some(&side)).unwrap();
        let note = read_note(&path).unwrap();
        assert_eq!(note.meta.id, "old-id");
        assert_eq!(note.summary_md, rerun_text(USER_EDITED, NEW_RAW, Some(HUGINN_RAW)));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    // ---------- M26: renaming a voice ----------

    const VOICE_SUMMARY: &str = "## Sažetak\n\nOsoba 3 i Osoba 30 su pričali o ceni.\n\n## Odluke\n\n- Nevena (Osoba 3) vodi projekat.\n\n## Akcije\n\n- [ ] Nevena Petrović (Osoba 3): Pošalje ponudu (rok: 2026-11-30)\n- [ ] Ja: Pošalji ugovor Neveni (Osoba 3)\n- [ ] Osoba 30: Javi se\n";
    const VOICE_MY_NOTES: &str = "## Moje beleške\n\n- [00:10] Osoba 3 zvuči zainteresovano";
    const VOICE_TRANSCRIPT: &str = "[00:00] Osoba 3: Zdravo\n[00:05] Osoba 30: Ćao Osoba 3\n[00:09] Ja: Hvala";

    fn voice_meta() -> NoteMeta {
        NoteMeta {
            people: vec!["Ja".to_owned(), "Osoba 3".to_owned(), "Osoba 30".to_owned()],
            ..meta_with(Some("claude"))
        }
    }

    fn voice_note() -> String {
        render_note_with_section(&voice_meta(), VOICE_SUMMARY, Some(VOICE_MY_NOTES.to_owned()), VOICE_TRANSCRIPT)
    }

    #[test]
    fn rename_voice_renames_whole_words_collapses_guessed_names_and_skips_my_notes() {
        let out = rename_voice_text(&voice_note(), "Osoba 3", "Nevena").unwrap();
        let note = parse_note(&out).unwrap();
        assert_eq!(note.meta.people, ["Ja", "Nevena", "Osoba 30"]);
        assert_eq!(
            note.summary_md.trim_end(),
            "## Sažetak\n\nNevena i Osoba 30 su pričali o ceni.\n\n## Odluke\n\n- Nevena vodi projekat.\n\n## Akcije\n\n- [ ] Nevena: Pošalje ponudu (rok: 2026-11-30)\n- [ ] Ja: Pošalji ugovor Neveni\n- [ ] Osoba 30: Javi se"
        );
        // The labels change; words inside the transcript and `Osoba 30` do not.
        assert_eq!(note.transcript, "[00:00] Nevena: Zdravo\n[00:05] Osoba 30: Ćao Osoba 3\n[00:09] Ja: Hvala");
        assert!(out.contains(VOICE_MY_NOTES), "Moje beleške stays byte for byte:\n{out}");
        assert!(out.contains("\n# Rivian prep\n"));
    }

    #[test]
    fn rename_voice_keeps_an_inflected_name_and_replaces_a_wrong_guess() {
        let line = "- [ ] Ja: Pošalji ugovor Neveni (Osoba 3)\n";
        assert_eq!(rename_voice_in_line(line, "Osoba 3", "Nevena"), "- [ ] Ja: Pošalji ugovor Neveni\n");
        assert_eq!(rename_voice_in_line(line, "Osoba 3", "Nevena Petrović"), "- [ ] Ja: Pošalji ugovor Neveni\n");
        assert_eq!(rename_voice_in_line(line, "Osoba 3", "Strahinja"), "- [ ] Ja: Pošalji ugovor Strahinja\n");
    }

    #[test]
    fn rename_voice_renames_an_earlier_name_again() {
        let once = rename_voice_text(&voice_note(), "Osoba 3", "Nevena").unwrap();
        let twice = rename_voice_text(&once, "Nevena", "Neva").unwrap();
        let note = parse_note(&twice).unwrap();
        assert_eq!(note.meta.people, ["Ja", "Neva", "Osoba 30"]);
        assert!(note.summary_md.contains("- [ ] Neva: Pošalje ponudu"));
        assert!(note.transcript.starts_with("[00:00] Neva: Zdravo"));
        assert!(!note.summary_md.contains("Nevena"));
    }

    #[test]
    fn rename_voice_rejects_bad_names_and_unknown_voices_and_leaves_the_file_alone() {
        let dir = temp_dir("voice-bad");
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("n.md");
        std::fs::write(&path, voice_note()).unwrap();
        for bad in ["", "   ", "\"\n", "Ja", "oni", "Osoba 30", "osoba 30", "Osoba 3"] {
            assert!(rename_voice(&path, "Osoba 3", bad, false, None).is_err(), "{bad:?} must be refused");
        }
        assert!(rename_voice(&path, "Osoba 9", "Nevena", false, None).is_err(), "not in people");
        assert!(rename_voice(&path, "Ja", "Nevena", false, None).is_err(), "Ja is not a voice");
        let oni = dir.join("oni.md");
        std::fs::write(&oni, render_note(&meta_with(None), "## Sažetak\n\nx", "[00:00] Oni: a")).unwrap();
        assert!(rename_voice(&oni, "Oni", "Nevena", false, None).is_err(), "Oni is everyone, not one voice");
        assert_eq!(std::fs::read_to_string(&path).unwrap(), voice_note());
        assert!(!backup_path(&path).unwrap().exists());
        // A name is cleaned like an invite name.
        let done = rename_voice(&path, "Osoba 3", "  Nevena\n ", false, None).unwrap();
        assert_eq!(done.to, "Nevena");
        assert_eq!(std::fs::read_to_string(backup_path(&path).unwrap()).unwrap(), voice_note());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn rename_voice_renames_the_huginn_sidecar_so_a_rerun_duplicates_nothing() {
        let dir = temp_dir("voice-rerun");
        let side = dir.join("huginn");
        let path = write_note(&dir, started(), &voice_meta(), VOICE_SUMMARY, VOICE_TRANSCRIPT).unwrap();
        write_sidecar_for_note(&side, &path, VOICE_SUMMARY).unwrap();
        let done = rename_voice(&path, "Osoba 3", "Nevena", false, Some(&side)).unwrap();
        let raw = read_sidecar(&side, &done.id).unwrap();
        assert!(raw.contains("- [ ] Nevena: Pošalje ponudu") && !raw.contains("(Osoba 3)"), "{raw}");

        // A fake summarizer on the renamed transcript: the same lines, now with the name.
        let fresh = rename_voice_in_summary(VOICE_SUMMARY, "Osoba 3", "Nevena");
        replace_summary(&path, &fresh, "claude", Some(&side)).unwrap();
        let summary = read_note(&path).unwrap().summary_md;
        for line in fresh.lines().filter(|l| l.starts_with("- ")) {
            assert_eq!(summary.matches(line).count(), 1, "`{line}` once in:\n{summary}");
        }
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_second_voice_of_one_person_merges_only_when_asked() {
        let people: Vec<String> = ["Me", "Nevena", "Person 3", "Person 4"].map(str::to_owned).to_vec();
        assert!(valid_voice_name("nevena", "Person 3", &people, false).is_err());
        assert_eq!(valid_voice_name("nevena", "Person 3", &people, true).unwrap(), "Nevena");
        assert!(valid_voice_name("Person 4", "Person 3", &people, true).is_err(), "a voice nobody named is no one yet");
        for me in ["Me", "me", "Them", "Ja", "Oni"] {
            assert!(valid_voice_name(me, "Person 3", &people, true).is_err(), "{me} must never take a voice");
        }

        let mut meta = meta_with(Some("claude"));
        meta.people = ["Ja", "Nevena", "Osoba 3"].map(str::to_owned).to_vec();
        let text = render_note(&meta, "## Akcije\n- [ ] Osoba 3: poslati\n- [ ] Nevena: platiti\n", "[00:00] Nevena: a\n[00:05] Osoba 3: b");
        let dir = temp_dir("merge-voice");
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("n.md");
        std::fs::write(&path, &text).unwrap();
        assert!(rename_voice(&path, "Osoba 3", "Nevena", false, None).is_err());
        rename_voice(&path, "Osoba 3", "Nevena", true, None).unwrap();
        let note = read_note(&path).unwrap();
        assert_eq!(note.meta.people, ["Ja", "Nevena"]);
        assert!(note.summary_md.contains("- [ ] Nevena: poslati") && note.transcript.contains("[00:05] Nevena: b"));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_name_in_the_summary_counts_only_at_the_start_of_a_line() {
        let md = "## Sažetak\nDogovor sa Nevenom (Osoba 3) i Petrom (Osoba 30).\n\n## Akcije\n- [ ] Nevena Petrović (Osoba 3): poslati\n";
        assert_eq!(name_given_to(md, "Osoba 3").as_deref(), Some("Nevena Petrović"));
        assert_eq!(name_given_to(md, "Osoba 30"), None);
    }

    #[test]
    fn a_reprocess_puts_the_names_back_before_ticks_are_carried() {
        let (dir, old, new) = replace_fixture("replace-names");
        let mut meta = meta_with(Some("claude"));
        meta.people = ["Ja", "Nevena"].map(str::to_owned).to_vec();
        std::fs::write(&old, render_note(&meta, "## Akcije\n- [x] Nevena: platiti\n", "[00:00] Nevena: a")).unwrap();
        meta.people = ["Ja", "Osoba 2"].map(str::to_owned).to_vec();
        std::fs::write(&new, render_note(&meta, "## Akcije\n- [ ] Osoba 2: platiti\n", "[00:00] Osoba 2: a")).unwrap();
        rename_voices_in_file(&new, &[("Osoba 2".to_owned(), "Nevena".to_owned())]).unwrap();
        let path = replace_note(&old, &new, &|p| std::fs::remove_file(p).map_err(AppError::io), None).unwrap();
        let note = read_note(&path).unwrap();
        assert!(note.summary_md.contains("- [x] Nevena: platiti"), "{}", note.summary_md);
        assert_eq!(note.meta.people, ["Ja", "Nevena"]);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_voice_named_during_a_rerun_is_found_by_its_lines() {
        let before = "[00:00] Osoba 2: a\n[00:05] Ja: b\n[00:09] Osoba 2: c\n[00:12] Osoba 3: d";
        let after = "[00:00] Marko: a\n[00:05] Ja: b\n[00:09] Marko: c\n[00:12] Osoba 3: d";
        assert_eq!(renamed_speakers(before, after), [("Osoba 2".to_owned(), "Marko".to_owned())]);
        assert!(renamed_speakers(before, before).is_empty());
        assert!(renamed_speakers(before, "[00:00] Marko: a").is_empty(), "another transcript: no guess");
    }

    #[test]
    fn only_a_title_that_says_nothing_is_unnamed() {
        for t in ["Sastanak", "sastanak 2", "Meeting", "MEETING", "Razgovor", "Call", "Poziv - 3", "", "Sastanak / Meeting"] {
            assert!(is_unnamed(t), "{t:?}");
        }
        for t in ["HR", "1:1", "Sastanak Acme", "Šef", "Meeting notes", "42", "Razgovori", "Sync"] {
            assert!(!is_unnamed(t), "{t:?}");
        }
    }

    #[test]
    fn huginns_title_is_marked_and_a_typed_one_takes_the_mark_off() {
        let plain = render_note(&meta_with(Some("claude")), "## Sažetak\n\nX", "[00:00] Ja: a");
        assert!(!plain.contains("title_by"), "a note without the mark is as it was");
        let marked = retitle_text(&plain, "Rok i cena", true).unwrap();
        assert!(marked.contains("title_by: huginn\n---\n"), "{marked}");
        assert!(marked.contains("# Rok i cena\n"));
        let note = parse_note(&marked).unwrap();
        assert_eq!((note.meta.title.as_str(), note.meta.title_by.as_deref()), ("Rok i cena", Some("huginn")));
        assert_eq!(render_note(&note.meta, "## Sažetak\n\nX", "[00:00] Ja: a"), marked, "written the same both ways");
        assert_eq!(retitle_text(&marked, "Rok i cena", true).unwrap(), marked, "never twice");
        let typed = retitle_text(&marked, &parse_note(&plain).unwrap().meta.title, false).unwrap();
        assert_eq!(typed, plain, "everything else stays");
    }

    #[test]
    fn a_reprocess_names_an_unnamed_note_and_keeps_the_mark_of_a_named_one() {
        let dir = temp_dir("replace-title");
        let remove = |p: &Path| std::fs::remove_file(p).map_err(AppError::io);
        let write = |title: &str, by: Option<&str>| {
            let mut meta = NoteMeta::meeting(title, started(), 5, "sr", Some("claude"), false);
            meta.title_by = by.map(str::to_owned);
            write_note(&dir, started(), &meta, "## Sažetak\n\nx", "[00:00] Ja: a").unwrap()
        };
        let old = write("Sastanak", None);
        let id = read_note(&old).unwrap().meta.id;
        let named = replace_note(&old, &write("Rok i cena", Some("huginn")), &remove, None).unwrap();
        assert_eq!(named.file_name().unwrap(), note_file_name("Rok i cena", started()).as_str());
        assert!(!old.exists());
        let meta = read_note(&named).unwrap().meta;
        assert_eq!((meta.id, meta.title_by.as_deref()), (id, Some("huginn")));

        // Reprocessed again: the job has the note's title now, so Huginn is not asked for one.
        let again = replace_note(&named, &write("Rok i cena", None), &remove, None).unwrap();
        assert_eq!(again, named);
        assert_eq!(read_note(&again).unwrap().meta.title_by.as_deref(), Some("huginn"), "still not the user's");
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_title_changed_while_its_note_was_reprocessed_stays() {
        let dir = temp_dir("replace-title-edited");
        let remove = |p: &Path| std::fs::remove_file(p).map_err(AppError::io);
        let write = |title: &str, by: Option<&str>| {
            let mut meta = NoteMeta::meeting(title, started(), 5, "sr", Some("claude"), false);
            meta.title_by = by.map(str::to_owned);
            write_note(&dir, started(), &meta, "## Sažetak\n\nx", "[00:00] Ja: a").unwrap()
        };
        // Same file name, other title: the user added a question mark.
        let old = write("Rok i cena?", None);
        let path = replace_note(&old, &write("Rok i cena", Some("huginn")), &remove, None).unwrap();
        assert_eq!(path, old);
        let meta = read_note(&path).unwrap().meta;
        assert_eq!((meta.title.as_str(), meta.title_by), ("Rok i cena?", None));
        std::fs::remove_dir_all(dir).unwrap();
    }
}
