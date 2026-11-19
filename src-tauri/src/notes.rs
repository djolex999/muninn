//! The note file: a port of meet.py `write_note` with the v1 note format contract (BRIEF2.md
//! section 0) as frontmatter, plus `read_note` for the meetings list and rerun later.
//!
//! The format is a public API (Vir reads it): change the key order or names only with a version
//! bump. The reader ignores unknown keys.

// `read_note` and the `Note` fields are consumed by the meetings list (M4) and rerun (M3).
#![allow(dead_code)]

use std::collections::HashMap;
use std::fs::OpenOptions;
use std::io::Write;
use std::path::{Path, PathBuf};

use chrono::{DateTime, FixedOffset};
use chrono_tz::Europe::Belgrade;

use crate::error::AppError;

/// Contract version written as `muninn: 1`.
pub const CONTRACT_VERSION: u32 = 1;
const DEFAULT_TITLE: &str = "Sastanak";
const CALLOUT: &str = "> [!note]- Transkript";
const FILE_TITLE_MAX_CHARS: usize = 80;
const SLUG_MAX_CHARS: usize = 40;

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
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Note {
    pub meta: NoteMeta,
    pub summary_md: String,
    /// Transcript lines without the `> ` quote prefix, joined by `\n`.
    pub transcript: String,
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
        }
    }
}

fn yaml_str(s: &str) -> String {
    format!("\"{}\"", s.replace('\\', "\\\\").replace('"', "\\\""))
}

fn yaml_opt(s: Option<&str>) -> String {
    s.map_or_else(|| "null".to_owned(), yaml_str)
}

/// The note, exactly: frontmatter in contract order, `# Title`, the summary, the collapsed
/// transcript callout with every transcript line prefixed `> `.
pub fn render_note(meta: &NoteMeta, summary_md: &str, transcript: &str) -> String {
    let people = meta.people.iter().map(|p| yaml_str(p)).collect::<Vec<_>>().join(", ");
    let transcript_block = transcript
        .lines()
        .map(|l| format!("> {l}"))
        .collect::<Vec<_>>()
        .join("\n");
    let mode = meta.mode.as_deref().map_or_else(|| "null".to_owned(), str::to_owned);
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
         ---\n\n\
         # {}\n\n\
         {}\n\n\
         {CALLOUT}\n\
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
        meta.title,
        summary_md.trim_end(),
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
    std::fs::create_dir_all(dir)
        .map_err(|e| AppError::io(format!("{}: {e}", dir.display())))?;
    let name = note_file_name(&meta.title, started);
    let stem = name.strip_suffix(".md").unwrap_or(&name);
    let text = render_note(meta, summary_md, transcript);
    for n in 1u32.. {
        let file = if n == 1 {
            format!("{stem}.md")
        } else {
            format!("{stem} {n}.md")
        };
        let path = dir.join(file);
        match OpenOptions::new().write(true).create_new(true).open(&path) {
            Ok(mut f) => {
                f.write_all(text.as_bytes())
                    .map_err(|e| AppError::io(format!("{}: {e}", path.display())))?;
                return Ok(path);
            }
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
            Err(e) => return Err(AppError::io(format!("{}: {e}", path.display()))),
        }
    }
    unreachable!("the loop only ends by returning")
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

fn meta_from(map: &HashMap<String, Value>) -> Result<NoteMeta, AppError> {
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
    let Some(Value::Int(version)) = map.get("muninn") else {
        return Err(note_err("frontmatter has no `muninn` version key"));
    };
    Ok(NoteMeta {
        muninn: *version,
        source: text("source"),
        kind: text("kind"),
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
    })
}

pub fn parse_note(text: &str) -> Result<Note, AppError> {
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
    let meta = meta_from(&map)?;

    let (head, transcript_part) = match body.rfind(&format!("\n{CALLOUT}")) {
        Some(i) => (&body[..i], &body[i + 1 + CALLOUT.len()..]),
        None => (body, ""),
    };
    let head = head.trim_start_matches('\n');
    let summary_md = match head.strip_prefix("# ") {
        Some(after) => after.split_once('\n').map_or("", |(_, r)| r),
        None => head,
    }
    .trim();
    let transcript = transcript_part
        .lines()
        .skip(1) // rest of the callout line
        .map_while(|l| l.strip_prefix('>'))
        .map(|l| l.strip_prefix(' ').unwrap_or(l))
        .collect::<Vec<_>>()
        .join("\n");

    Ok(Note {
        meta,
        summary_md: summary_md.to_owned(),
        transcript: transcript.trim_end().to_owned(),
    })
}

pub fn read_note(path: &Path) -> Result<Note, AppError> {
    let text = std::fs::read_to_string(path)
        .map_err(|e| AppError::io(format!("{}: {e}", path.display())))?;
    parse_note(&text)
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
}
