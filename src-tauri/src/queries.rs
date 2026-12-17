//! What the Commitments and Digest views read from the index, and the commands that expose it.
//! All dates are Europe/Belgrade. The inner functions take `today` so tests can fix it.

use std::path::Path;

use chrono::{Datelike, Duration, NaiveDate, TimeZone, Utc};
use chrono_tz::Europe::Belgrade;
use rusqlite::{params, Connection};
use serde::{Deserialize, Serialize};
use specta::Type;
use tauri::{AppHandle, State};

use crate::actions::{self, Owner};
use crate::error::AppError;
use crate::index::{self, IndexReport};
use crate::meetings::blocking;
use crate::state::AppState;

fn db_err(e: impl std::fmt::Display) -> AppError {
    AppError::Internal {
        message: format!("index: {e}"),
    }
}

/// Today's date in Europe/Belgrade.
pub fn belgrade_today() -> NaiveDate {
    Utc::now().with_timezone(&Belgrade).date_naive()
}

// ---------- commitments ----------

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Type)]
pub enum CommitmentTab {
    IOwe,
    TheyOwe,
    Done,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Type)]
pub struct Commitment {
    pub note_path: String,
    pub note_title: String,
    pub note_date_iso: String,
    pub line_no: u32,
    pub text: String,
    /// `me`, `oni`, `other` or `person`.
    pub owner: String,
    /// The name of a `person` owner (`Nevena`, `Osoba 2`); `None` for the others.
    pub owner_name: Option<String>,
    /// `YYYY-MM-DD`.
    pub due_iso: Option<String>,
    /// Days past the due date; only for open items that are overdue.
    pub overdue_days: Option<u32>,
    pub done: bool,
}

pub(crate) struct Row {
    pub(crate) c: Commitment,
    pub(crate) owner: Owner,
    pub(crate) date_ts: i64,
    pub(crate) due: Option<NaiveDate>,
}

pub(crate) fn load_rows(conn: &Connection, today: NaiveDate) -> Result<Vec<Row>, AppError> {
    let mut stmt = conn
        .prepare(
            "SELECT a.note_path, n.title, n.date_iso, n.date_ts, a.line_no, a.owner, a.owner_name, a.text, a.due, a.done \
             FROM actions a JOIN notes n ON n.path = a.note_path",
        )
        .map_err(db_err)?;
    let rows = stmt
        .query_map([], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
                r.get::<_, i64>(3)?,
                r.get::<_, u32>(4)?,
                r.get::<_, String>(5)?,
                r.get::<_, Option<String>>(6)?,
                r.get::<_, String>(7)?,
                r.get::<_, Option<String>>(8)?,
                r.get::<_, bool>(9)?,
            ))
        })
        .map_err(db_err)?;
    let mut out = Vec::new();
    for row in rows {
        let (note_path, note_title, note_date_iso, date_ts, line_no, owner, owner_name, text, due_s, done) =
            row.map_err(db_err)?;
        let owner = Owner::from_columns(&owner, owner_name);
        let due = due_s.as_deref().and_then(|d| NaiveDate::parse_from_str(d, "%Y-%m-%d").ok());
        let overdue_days = match due {
            Some(d) if !done && d < today => u32::try_from((today - d).num_days()).ok(),
            _ => None,
        };
        out.push(Row {
            c: Commitment {
                note_path,
                note_title,
                note_date_iso,
                line_no,
                text,
                owner: owner.as_str().to_owned(),
                owner_name: owner.name().map(str::to_owned),
                due_iso: due_s,
                overdue_days,
                done,
            },
            owner,
            date_ts,
            due,
        });
    }
    Ok(out)
}

/// Open items: overdue first (most overdue first), then by due date, then without a date; ties by
/// note date, newest first.
pub(crate) fn open_order(r: &Row) -> (u8, Option<NaiveDate>, std::cmp::Reverse<i64>, u32) {
    let group = if r.c.overdue_days.is_some() {
        0
    } else if r.due.is_some() {
        1
    } else {
        2
    };
    (group, r.due, std::cmp::Reverse(r.date_ts), r.c.line_no)
}

/// Which tab shows a row. "They owe" takes every open item that is not mine: `Oni:` and also a
/// line the model wrote with a name (`Marko: ...`), so no open action is in no tab.
fn in_tab(r: &Row, tab: CommitmentTab) -> bool {
    match tab {
        CommitmentTab::IOwe => !r.c.done && r.owner == Owner::Me,
        CommitmentTab::TheyOwe => !r.c.done && r.owner != Owner::Me,
        CommitmentTab::Done => r.c.done,
    }
}

pub fn list_commitments_in(
    conn: &Connection,
    tab: CommitmentTab,
    today: NaiveDate,
) -> Result<Vec<Commitment>, AppError> {
    let rows = load_rows(conn, today)?;
    let mut picked: Vec<Row> = rows.into_iter().filter(|r| in_tab(r, tab)).collect();
    match tab {
        CommitmentTab::Done => picked.sort_by(|a, b| {
            b.date_ts
                .cmp(&a.date_ts)
                .then_with(|| a.c.note_path.cmp(&b.c.note_path))
                .then_with(|| a.c.line_no.cmp(&b.c.line_no))
        }),
        _ => picked.sort_by(|a, b| {
            open_order(a)
                .cmp(&open_order(b))
                .then_with(|| a.c.note_path.cmp(&b.c.note_path))
        }),
    }
    Ok(picked.into_iter().map(|r| r.c).collect())
}

// ---------- people ----------

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Type)]
pub struct PersonSummary {
    pub name: String,
    pub meetings: u32,
    /// `date_iso` of their newest meeting.
    pub last_date: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Type)]
pub struct PersonMeeting {
    pub path: String,
    pub title: String,
    pub date_iso: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Type)]
pub struct PersonQuestion {
    pub text: String,
    pub note_path: String,
    pub note_title: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Type)]
pub struct PersonView {
    pub name: String,
    /// Newest first.
    pub meetings: Vec<PersonMeeting>,
    /// Open actions with this person as the owner (`Nevena:`), from any note.
    pub their_actions: Vec<Commitment>,
    /// My open actions (`Ja:`) from meetings they were in.
    pub my_actions: Vec<Commitment>,
    /// The last 3 open questions, from the newest meetings they were in.
    pub questions: Vec<PersonQuestion>,
}

const PERSON_QUESTIONS: usize = 3;

/// A meeting a person was in: (path, title, date_iso, date_ts, the name as that note spells it).
type PersonNote = (String, String, String, i64, String);

/// Every (meeting, person name) pair of the index, newest meeting first.
fn people_notes(conn: &Connection) -> Result<Vec<PersonNote>, AppError> {
    let mut stmt = conn
        .prepare(
            "SELECT n.path, n.title, n.date_iso, n.date_ts, p.name \
             FROM note_people p JOIN notes n ON n.path = p.note_path \
             WHERE n.kind = 'meeting' ORDER BY n.date_ts DESC, n.path, p.rowid",
        )
        .map_err(db_err)?;
    let rows = stmt
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)))
        .map_err(db_err)?;
    rows.collect::<Result<Vec<_>, _>>().map_err(db_err)
}

/// Everyone who was in a meeting, newest meeting first. People are the same person when
/// `index::person_key` agrees; the name shown is the newest spelling.
pub fn people_list_in(conn: &Connection) -> Result<Vec<PersonSummary>, AppError> {
    let mut order: Vec<String> = Vec::new();
    let mut by_key: std::collections::HashMap<String, PersonSummary> = std::collections::HashMap::new();
    for (_path, _title, date_iso, _ts, name) in people_notes(conn)? {
        let key = index::person_key(&name);
        match by_key.get_mut(&key) {
            Some(p) => p.meetings += 1,
            None => {
                order.push(key.clone());
                by_key.insert(key, PersonSummary { name, meetings: 1, last_date: date_iso });
            }
        }
    }
    // Rows came newest first, so `order` is already by last meeting.
    Ok(order.into_iter().filter_map(|k| by_key.remove(&k)).collect())
}

pub fn person_in(conn: &Connection, name: &str, today: NaiveDate) -> Result<PersonView, AppError> {
    let key = index::person_key(name);
    let mut shown = name.trim().to_owned();
    let mut meetings: Vec<PersonMeeting> = Vec::new();
    for (path, title, date_iso, _ts, spelled) in people_notes(conn)? {
        if index::person_key(&spelled) != key {
            continue;
        }
        if meetings.is_empty() {
            shown = spelled;
        }
        meetings.push(PersonMeeting { path, title, date_iso });
    }

    let rows = load_rows(conn, today)?;
    let in_their_meetings = |path: &str| meetings.iter().any(|m| m.path == path);
    let mut their: Vec<Row> = Vec::new();
    let mut mine: Vec<Row> = Vec::new();
    for r in rows.into_iter().filter(|r| !r.c.done) {
        match &r.owner {
            Owner::Person(owner) if index::person_key(owner) == key => their.push(r),
            Owner::Me if in_their_meetings(&r.c.note_path) => mine.push(r),
            _ => {}
        }
    }
    let sorted = |mut v: Vec<Row>| {
        v.sort_by(|a, b| open_order(a).cmp(&open_order(b)).then_with(|| a.c.note_path.cmp(&b.c.note_path)));
        v.into_iter().map(|r| r.c).collect::<Vec<_>>()
    };

    // The summary in the index has no `<!--L:n-->` links; `open_questions` reads its section.
    let mut questions: Vec<PersonQuestion> = Vec::new();
    let mut stmt = conn
        .prepare("SELECT fts.summary FROM notes n JOIN fts ON fts.rowid = n.rowid WHERE n.path = ?1")
        .map_err(db_err)?;
    for m in &meetings {
        if questions.len() >= PERSON_QUESTIONS {
            break;
        }
        let summary: String = stmt.query_row(params![m.path], |r| r.get(0)).map_err(db_err)?;
        for text in crate::brief::open_questions(&summary) {
            if questions.len() < PERSON_QUESTIONS {
                questions.push(PersonQuestion { text, note_path: m.path.clone(), note_title: m.title.clone() });
            }
        }
    }

    Ok(PersonView { name: shown, meetings, their_actions: sorted(their), my_actions: sorted(mine), questions })
}

// ---------- search ----------

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Type)]
pub struct SearchHit {
    pub path: String,
    pub title: String,
    pub date_iso: String,
    /// A text excerpt; the matched words sit between `\u{1}` and `\u{2}`.
    pub snippet: String,
}

/// The user's text as an FTS5 query that cannot be a syntax error: every whitespace-separated
/// token becomes a quoted phrase (so `AND`, `OR`, `NEAR`, `*`, `:` and quotes are plain text),
/// the last one gets a prefix `*`. Tokens without a letter or digit are dropped. `None` when
/// nothing is left.
pub fn match_query(input: &str) -> Option<String> {
    let tokens: Vec<String> = input
        .split_whitespace()
        .filter(|t| t.chars().any(char::is_alphanumeric))
        .map(|t| format!("\"{}\"", t.replace('"', "\"\"")))
        .collect();
    let (last, rest) = tokens.split_last()?;
    let mut parts: Vec<String> = rest.to_vec();
    parts.push(format!("{last}*"));
    Some(parts.join(" "))
}

pub fn search_in(conn: &Connection, query: &str, limit: u32) -> Result<Vec<SearchHit>, AppError> {
    let Some(q) = match_query(query) else {
        return Ok(Vec::new());
    };
    let mut stmt = conn
        .prepare(
            "SELECT n.path, n.title, n.date_iso, snippet(fts, -1, char(1), char(2), '…', 14) \
             FROM fts JOIN notes n ON n.rowid = fts.rowid \
             WHERE fts MATCH ?1 ORDER BY rank LIMIT ?2",
        )
        .map_err(db_err)?;
    let rows = stmt
        .query_map(params![q, limit], |r| {
            Ok(SearchHit {
                path: r.get(0)?,
                title: r.get(1)?,
                date_iso: r.get(2)?,
                snippet: r.get(3)?,
            })
        })
        .map_err(db_err)?;
    rows.collect::<Result<Vec<_>, _>>().map_err(db_err)
}

// ---------- weekly digest ----------

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Type)]
pub struct DigestMeeting {
    pub path: String,
    pub title: String,
    pub date_iso: String,
    pub duration_min: u32,
    pub mode: Option<String>,
    pub action_count: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Type)]
pub struct DigestItem {
    pub path: String,
    pub title: String,
    pub date_iso: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Type)]
pub struct Digest {
    /// Monday, `YYYY-MM-DD`.
    pub week_start_iso: String,
    /// Sunday, `YYYY-MM-DD`.
    pub week_end_iso: String,
    pub is_current_week: bool,
    pub meetings: Vec<DigestMeeting>,
    pub meeting_count: u32,
    pub idea_count: u32,
    pub moment_count: u32,
    /// Every action that is open now, not only this week's.
    pub open_commitments: u32,
    pub ideas: Vec<DigestItem>,
    pub moments: Vec<DigestItem>,
}

pub fn monday_of(d: NaiveDate) -> NaiveDate {
    d - Duration::days(i64::from(d.weekday().num_days_from_monday()))
}

/// The instant of 00:00 Belgrade time on `d`.
fn midnight_ts(d: NaiveDate) -> Result<i64, AppError> {
    let naive = d.and_hms_opt(0, 0, 0).ok_or_else(|| AppError::Internal {
        message: "invalid date".to_owned(),
    })?;
    Belgrade
        .from_local_datetime(&naive)
        .earliest()
        .map(|t| t.timestamp())
        .ok_or_else(|| AppError::Internal {
            message: format!("no midnight on {d} in Europe/Belgrade"),
        })
}

fn count_u32(n: usize) -> u32 {
    u32::try_from(n).unwrap_or(u32::MAX)
}

pub fn weekly_digest_in(
    conn: &Connection,
    week_start: Option<&str>,
    today: NaiveDate,
) -> Result<Digest, AppError> {
    let anchor = match week_start {
        Some(s) => NaiveDate::parse_from_str(s, "%Y-%m-%d").map_err(|_| AppError::Note {
            message: format!("`{s}` is not a YYYY-MM-DD date"),
        })?,
        None => today,
    };
    let start = monday_of(anchor);
    let end = start + Duration::days(6);
    let from = midnight_ts(start)?;
    let to = midnight_ts(start + Duration::days(7))?;

    let mut stmt = conn
        .prepare(
            "SELECT n.path, n.title, n.date_iso, n.kind, n.duration_min, n.mode, \
             (SELECT count(*) FROM actions a WHERE a.note_path = n.path) \
             FROM notes n WHERE n.date_ts >= ?1 AND n.date_ts < ?2 ORDER BY n.date_ts, n.path",
        )
        .map_err(db_err)?;
    let rows = stmt
        .query_map(params![from, to], |r| {
            Ok((
                DigestMeeting {
                    path: r.get(0)?,
                    title: r.get(1)?,
                    date_iso: r.get(2)?,
                    duration_min: r.get(4)?,
                    mode: r.get(5)?,
                    action_count: r.get(6)?,
                },
                r.get::<_, String>(3)?,
            ))
        })
        .map_err(db_err)?;
    let (mut meetings, mut ideas, mut moments) = (Vec::new(), Vec::new(), Vec::new());
    for row in rows {
        let (m, kind) = row.map_err(db_err)?;
        let item = || DigestItem {
            path: m.path.clone(),
            title: m.title.clone(),
            date_iso: m.date_iso.clone(),
        };
        match kind.as_str() {
            "idea" => ideas.push(item()),
            "moment" => moments.push(item()),
            _ => meetings.push(m),
        }
    }
    // The digest tile counts what the two open tabs show, by the same rule, so the number and the
    // lists cannot disagree.
    let open = load_rows(conn, today)?
        .iter()
        .filter(|r| in_tab(r, CommitmentTab::IOwe) || in_tab(r, CommitmentTab::TheyOwe))
        .count();
    Ok(Digest {
        week_start_iso: start.format("%Y-%m-%d").to_string(),
        week_end_iso: end.format("%Y-%m-%d").to_string(),
        is_current_week: start == monday_of(today),
        meeting_count: count_u32(meetings.len()),
        idea_count: count_u32(ideas.len()),
        moment_count: count_u32(moments.len()),
        open_commitments: count_u32(open),
        meetings,
        ideas,
        moments,
    })
}

// ---------- Ask Muninn: retrieval (M22) ----------

/// Notes taken from the full-text search for one question.
pub const ASK_MAX_NOTES: u32 = 8;
/// The whole context sent to the model, in characters (about 10k tokens). Blocks that do not fit
/// are cut or left out, never the question.
pub const ASK_CONTEXT_MAX_CHARS: usize = 40_000;
/// Transcript lines that contain a search term, per note, in characters.
pub const ASK_TRANSCRIPT_MAX_CHARS: usize = 1_500;
/// The summary of one note, in characters; a longer one is cut.
const ASK_SUMMARY_MAX_CHARS: usize = 6_000;
/// Open actions that match the question.
const ASK_MAX_COMMITMENTS: usize = 20;
/// Terms with at least this many characters are matched by their first characters only (Serbian
/// endings: "Neveni" finds "Nevena").
const ASK_STEM_FROM: usize = 5;
const ASK_STEM_MIN: usize = 4;

/// Words that carry no search value, Serbian and English, lowercase with diacritics removed
/// (see `fold`). Words of 1 to 2 letters are dropped separately.
pub(crate) const STOP_WORDS: &[&str] = &[
    // Serbian
    "sta", "ko", "sam", "si", "je", "smo", "ste", "su", "sve", "svi", "sa", "za", "na", "od", "do", "iz",
    "po", "pri", "kod", "kroz", "ali", "ili", "pa", "te", "da", "li", "ne", "se", "mi", "ti", "vi", "oni",
    "ona", "ono", "moj", "moja", "moje", "nas", "nasa", "nase", "kako", "kad", "kada", "gde", "zasto",
    "koji", "koja", "koje", "koga", "kome", "cemu", "cime", "koliko", "ima", "bio", "bila", "bilo",
    "bili", "bile", "biti", "bih", "imam", "imao", "imala", "rekao", "rekla", "pomenuli", "pomenuo",
    "pomenula", "pominjali", "pominjao", "obecao", "obecala", "obecali", "mozes", "moze", "mozemo",
    "treba", "sto", "jos", "samo", "vec", "tamo", "ovde", "ovo", "to", "taj", "ta", "nista", "nesto",
    "svaki", "ovaj", "onaj", "razgovarali", "pricali", "meni", "tebi", "njemu", "njoj", "njima", "nam",
    "vam", "mene", "tebe", "njega", "nju", "nje",
    // English
    "the", "and", "for", "with", "from", "about", "what", "which", "who", "whom", "when", "where", "why",
    "how", "are", "was", "were", "been", "does", "did", "have", "has", "had", "our", "you", "your", "she",
    "they", "them", "their", "that", "this", "these", "those", "any", "all", "can", "could", "should",
    "would", "will", "not", "than", "then", "there", "here", "said", "say", "told", "tell", "mentioned",
    "talked", "discussed", "promised", "much", "many",
];

/// Lowercase, with the Serbian diacritics removed (č, ć → c, š → s, ž → z, đ → d), so a question
/// typed without them still matches.
pub(crate) fn fold(s: &str) -> String {
    s.chars()
        .flat_map(char::to_lowercase)
        .map(|c| match c {
            'č' | 'ć' => 'c',
            'š' => 's',
            'ž' => 'z',
            'đ' => 'd',
            other => other,
        })
        .collect()
}

/// The search terms of a question: words and numbers (everything else splits), lowercase, no
/// stop words, no 1 to 2 letter words (numbers stay), no repeats. Long words are cut to a stem.
/// The terms keep their diacritics: the index folds them itself.
pub fn ask_terms(question: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for word in question.split(|c: char| !c.is_alphanumeric()) {
        let word: String = word.chars().flat_map(char::to_lowercase).collect();
        let len = word.chars().count();
        let numeric = word.chars().all(|c| c.is_ascii_digit());
        if len == 0 || (len <= 2 && !numeric) || STOP_WORDS.contains(&fold(&word).as_str()) {
            continue;
        }
        let kept = if len >= ASK_STEM_FROM { ASK_STEM_MIN.max(len - 2) } else { len };
        let stem: String = word.chars().take(kept).collect();
        if !out.contains(&stem) {
            out.push(stem);
        }
    }
    out
}

/// The terms as one FTS5 query: every term a quoted phrase with a prefix `*`, joined by `OR`.
/// Terms are letters and digits only, and quotes are doubled anyway, so no input is a syntax
/// error. `None` when no term is left.
pub fn ask_match_query(terms: &[String]) -> Option<String> {
    if terms.is_empty() {
        return None;
    }
    Some(
        terms
            .iter()
            .map(|t| format!("\"{}\"*", t.replace('"', "\"\"")))
            .collect::<Vec<_>>()
            .join(" OR "),
    )
}

/// One note that went into the context. `AskContext::sources[n - 1]` is the note numbered `[n]`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AskSource {
    pub path: String,
    pub title: String,
    pub date_iso: String,
}

/// What the model gets to read: numbered notes and open actions as text, and the numbered notes.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct AskContext {
    pub text: String,
    pub sources: Vec<AskSource>,
}

/// The first `max` characters of `s` (never cuts inside a character).
fn take_chars(s: &str, max: usize) -> String {
    s.chars().take(max).collect()
}

/// Transcript lines that contain a term (folded comparison), in order, up to `max` characters in
/// total. A line that does not fit whole is cut and ends the excerpt.
fn matching_lines(transcript: &str, terms: &[String], max: usize) -> String {
    let folded: Vec<String> = terms.iter().map(|t| fold(t)).collect();
    let mut out = String::new();
    let mut used = 0usize;
    for line in transcript.lines() {
        let f = fold(line);
        if !folded.iter().any(|t| f.contains(t.as_str())) {
            continue;
        }
        let line = line.trim();
        let len = line.chars().count() + 1;
        if used + len > max {
            let room = max.saturating_sub(used);
            if room > 20 {
                out.push_str(&take_chars(line, room - 1));
                out.push('…');
            }
            break;
        }
        out.push_str(line);
        out.push('\n');
        used += len;
    }
    out.trim_end().to_owned()
}

struct AskNote {
    source: AskSource,
    kind: String,
    summary: String,
    transcript: String,
}

fn ask_header(n: usize, s: &AskSource, kind: &str) -> String {
    let date = s.date_iso.get(..10).unwrap_or(&s.date_iso);
    format!("[{n}] {} | {date} | {kind}\n", s.title)
}

/// Appends `text` to the context and counts it.
fn ask_push(ctx: &mut AskContext, used: &mut usize, text: &str) {
    *used += text.chars().count();
    ctx.text.push_str(text);
}

/// Most characters of past notes one live Huginn message carries (about 1,500 tokens).
pub const LIVE_KNOWLEDGE_MAX_CHARS: usize = 6_000;

/// What Huginn may read from the past notes about what was just said: `ask_context_in`'s text,
/// capped. Local and instant (FTS5), no model. Empty when nothing matches.
pub fn live_knowledge_in(
    conn: &Connection,
    words: &str,
    today: NaiveDate,
    allowed: &std::collections::HashSet<String>,
) -> Result<String, AppError> {
    if allowed.is_empty() {
        return Ok(String::new());
    }
    Ok(take_chars(&ask_context_filtered(conn, words, today, Some(allowed))?.text, LIVE_KNOWLEDGE_MAX_CHARS))
}

/// Retrieval for "Ask Muninn", no model involved: the top `ASK_MAX_NOTES` notes by FTS5 rank for
/// the question's terms (each with its summary and the transcript lines that contain a term), then
/// the open actions that match. Numbering follows the order of the notes; an action whose note is
/// not among them adds that note as an extra entry that carries only its actions. The text never
/// passes `ASK_CONTEXT_MAX_CHARS`. No sources when nothing matches.
pub fn ask_context_in(conn: &Connection, question: &str, today: NaiveDate) -> Result<AskContext, AppError> {
    ask_context_filtered(conn, question, today, None)
}

/// `ask_context_in`, optionally only over the notes at these paths (notes and the actions in them).
fn ask_context_filtered(
    conn: &Connection,
    question: &str,
    today: NaiveDate,
    only: Option<&std::collections::HashSet<String>>,
) -> Result<AskContext, AppError> {
    let terms = ask_terms(question);
    let Some(q) = ask_match_query(&terms) else {
        return Ok(AskContext::default());
    };
    let mut stmt = conn
        .prepare(
            "SELECT n.path, n.title, n.date_iso, n.kind, fts.summary, fts.transcript \
             FROM fts JOIN notes n ON n.rowid = fts.rowid \
             WHERE fts MATCH ?1 ORDER BY rank LIMIT ?2",
        )
        .map_err(db_err)?;
    let found = stmt
        .query_map(params![q, ASK_MAX_NOTES], |r| {
            Ok(AskNote {
                source: AskSource { path: r.get(0)?, title: r.get(1)?, date_iso: r.get(2)? },
                kind: r.get(3)?,
                summary: r.get(4)?,
                transcript: r.get(5)?,
            })
        })
        .map_err(db_err)?
        .collect::<Result<Vec<_>, _>>()
        .map_err(db_err)?;
    let found: Vec<AskNote> = found.into_iter().filter(|n| only.is_none_or(|o| o.contains(&n.source.path))).collect();

    // Open actions (mine and theirs) that contain a term, newest note first.
    let folded: Vec<String> = terms.iter().map(|t| fold(t)).collect();
    let mut rows: Vec<Row> = load_rows(conn, today)?
        .into_iter()
        .filter(|r| in_tab(r, CommitmentTab::IOwe) || in_tab(r, CommitmentTab::TheyOwe))
        .filter(|r| only.is_none_or(|o| o.contains(&r.c.note_path)))
        .filter(|r| {
            let f = fold(&r.c.text);
            folded.iter().any(|t| f.contains(t.as_str()))
        })
        .collect();
    rows.sort_by(|a, b| b.date_ts.cmp(&a.date_ts).then_with(|| a.c.line_no.cmp(&b.c.line_no)));
    rows.truncate(ASK_MAX_COMMITMENTS);

    let mut ctx = AskContext::default();
    let mut used = 0usize;
    for note in &found {
        let head = ask_header(ctx.sources.len() + 1, &note.source, &note.kind);
        let summary = take_chars(note.summary.trim(), ASK_SUMMARY_MAX_CHARS);
        let mut block = format!("{head}{summary}\n");
        let lines = matching_lines(&note.transcript, &terms, ASK_TRANSCRIPT_MAX_CHARS);
        if !lines.is_empty() {
            block.push_str("Transkript (linije sa traženim rečima):\n");
            block.push_str(&lines);
            block.push('\n');
        }
        block.push('\n');
        let room = ASK_CONTEXT_MAX_CHARS.saturating_sub(used);
        if block.chars().count() > room {
            // Cut this block; a stub too small for its header and some text is not worth a number.
            if room < head.chars().count() + 40 {
                break;
            }
            block = format!("{}\n\n", take_chars(block.trim_end(), room - 2));
        }
        ask_push(&mut ctx, &mut used, &block);
        ctx.sources.push(note.source.clone());
    }

    let mut actions_block = String::from("Otvorene akcije koje se tiču pitanja:\n");
    let header_len = actions_block.chars().count();
    for r in &rows {
        let n = match ctx.sources.iter().position(|s| s.path == r.c.note_path) {
            Some(i) => i + 1,
            None => {
                let s = AskSource {
                    path: r.c.note_path.clone(),
                    title: r.c.note_title.clone(),
                    date_iso: r.c.note_date_iso.clone(),
                };
                let extra = format!("{}(samo akcije)\n\n", ask_header(ctx.sources.len() + 1, &s, "meeting"));
                if used + actions_block.chars().count() + extra.chars().count() > ASK_CONTEXT_MAX_CHARS {
                    continue;
                }
                ask_push(&mut ctx, &mut used, &extra);
                ctx.sources.push(s);
                ctx.sources.len()
            }
        };
        let who = match &r.owner {
            Owner::Me => "Ja",
            Owner::Oni => "Oni",
            Owner::Other => "Drugi",
            Owner::Person(name) => name.as_str(),
        };
        let due = r.c.due_iso.as_deref().map(|d| format!(" (rok: {d})")).unwrap_or_default();
        let line = format!("- {who}: {}{due} [{n}]\n", r.c.text);
        if used + actions_block.chars().count() + line.chars().count() > ASK_CONTEXT_MAX_CHARS {
            break;
        }
        actions_block.push_str(&line);
    }
    if actions_block.chars().count() > header_len {
        ask_push(&mut ctx, &mut used, &actions_block);
    }
    Ok(ctx)
}

// ---------- commands ----------

pub(crate) fn open_index(app: &AppHandle) -> Result<rusqlite::Connection, AppError> {
    index::open(&index::db_path(app)?)
}

fn notes_dir(state: &AppState) -> Result<std::path::PathBuf, AppError> {
    state.settings_snapshot().notes_dir()
}

/// Brings the index up to date with the notes folder.
#[tauri::command]
#[specta::specta]
pub async fn reindex_notes(app: AppHandle, state: State<'_, AppState>) -> Result<IndexReport, AppError> {
    let dir = notes_dir(&state)?;
    blocking(move || index::reindex(&open_index(&app)?, &dir)).await
}

/// Drops the index and reads every note again.
#[tauri::command]
#[specta::specta]
pub async fn rebuild_index(app: AppHandle, state: State<'_, AppState>) -> Result<IndexReport, AppError> {
    let dir = notes_dir(&state)?;
    blocking(move || index::rebuild(&open_index(&app)?, &dir)).await
}

#[tauri::command]
#[specta::specta]
pub async fn list_commitments(app: AppHandle, tab: CommitmentTab) -> Result<Vec<Commitment>, AppError> {
    blocking(move || list_commitments_in(&open_index(&app)?, tab, belgrade_today())).await
}

#[tauri::command]
#[specta::specta]
pub async fn people_list(app: AppHandle) -> Result<Vec<PersonSummary>, AppError> {
    blocking(move || people_list_in(&open_index(&app)?)).await
}

#[tauri::command]
#[specta::specta]
pub async fn person(app: AppHandle, name: String) -> Result<PersonView, AppError> {
    blocking(move || person_in(&open_index(&app)?, &name, belgrade_today())).await
}

/// Ticks or unticks one action in its note file, then reads that file into the index again.
/// `AppError::StaleAction` when the note changed under the UI (it should refetch).
#[tauri::command]
#[specta::specta]
pub async fn tick_commitment(
    app: AppHandle,
    state: State<'_, AppState>,
    note_path: String,
    line_no: u32,
    expected_text: String,
    done: bool,
) -> Result<(), AppError> {
    let dir = notes_dir(&state)?;
    blocking(move || {
        let path = actions::set_action_done(&dir, Path::new(&note_path), line_no, &expected_text, done)?;
        index::reindex_file(&open_index(&app)?, &path)
    })
    .await
}

#[tauri::command]
#[specta::specta]
pub async fn search(app: AppHandle, query: String, limit: u32) -> Result<Vec<SearchHit>, AppError> {
    blocking(move || search_in(&open_index(&app)?, &query, limit.min(100))).await
}

/// The week (Monday to Sunday, Belgrade) that starts on or contains `week_start`; the current
/// week when `None`.
#[tauri::command]
#[specta::specta]
pub async fn weekly_digest(app: AppHandle, week_start: Option<String>) -> Result<Digest, AppError> {
    blocking(move || weekly_digest_in(&open_index(&app)?, week_start.as_deref(), belgrade_today())).await
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::index::tests::{note_text, temp_dir, write};

    fn d(y: i32, m: u32, day: u32) -> NaiveDate {
        NaiveDate::from_ymd_opt(y, m, day).unwrap()
    }

    fn texts(v: &[Commitment]) -> Vec<&str> {
        v.iter().map(|c| c.text.as_str()).collect()
    }

    fn fixture() -> (Connection, std::path::PathBuf) {
        let dir = temp_dir("q");
        write(
            &dir,
            "a.md",
            &note_text(
                "2026-11-10T10:00:00+01:00",
                "Old call",
                "meeting",
                "## Akcije\n- [ ] Ja: far overdue (rok: 2026-11-01)\n- [ ] Ja: no date old\n- [ ] Oni: they late (rok: 2026-11-12)\n- [x] Ja: finished\n- [ ] Someone: other owner\n- [x] Someone: other done\n",
                "[00:01] Ja: x",
            ),
        );
        write(
            &dir,
            "b.md",
            &note_text(
                "2026-11-18T09:00:00+01:00",
                "New call",
                "meeting",
                "## Akcije\n- [ ] Ja: today item (rok: 2026-11-19)\n- [ ] Ja: later (rok: 2026-11-25)\n- [ ] Ja: sooner (rok: 2026-11-20)\n- [ ] Ja: overdue less (rok: 2026-11-17)\n- [ ] Ja: no date new\n- [ ] Oni: they later (rok: 2026-11-30)\n",
                "[00:01] Oni: hello",
            ),
        );
        let conn = index::open_in_memory().unwrap();
        index::reindex(&conn, &dir).unwrap();
        (conn, dir)
    }

    #[test]
    fn i_owe_sorts_overdue_then_due_then_undated_newest_first() {
        let (conn, _dir) = fixture();
        let v = list_commitments_in(&conn, CommitmentTab::IOwe, d(2026, 11, 19)).unwrap();
        assert_eq!(
            texts(&v),
            vec![
                "far overdue",
                "overdue less",
                "today item",
                "sooner",
                "later",
                "no date new",
                "no date old",
            ]
        );
        assert_eq!(v[0].overdue_days, Some(18));
        assert_eq!(v[1].overdue_days, Some(2));
        assert_eq!(v[2].overdue_days, None); // due today is not overdue
        assert_eq!(v[2].due_iso.as_deref(), Some("2026-11-19"));
        assert_eq!(v[5].due_iso, None);
        assert_eq!(v[0].note_title, "Old call");
        // 17 frontmatter lines, `---`, blank, `# Old call`, blank, `## Akcije`, then the first action.
        assert_eq!(v[0].line_no, 23);
    }

    #[test]
    fn they_owe_and_done_tabs() {
        let (conn, _dir) = fixture();
        let they = list_commitments_in(&conn, CommitmentTab::TheyOwe, d(2026, 11, 19)).unwrap();
        // An owner that is neither `Ja:` nor `Oni:` is somebody else's: it shows under "They owe",
        // with the name in `owner_name` (M28; it used to stay in the text, C2).
        assert_eq!(texts(&they), vec!["they late", "they later", "other owner"]);
        assert_eq!(they[2].owner, "person");
        assert_eq!(they[2].owner_name.as_deref(), Some("Someone"));
        assert_eq!((they[0].owner.as_str(), they[0].owner_name.as_deref()), ("oni", None));
        assert_eq!(they[0].overdue_days, Some(7));
        let done = list_commitments_in(&conn, CommitmentTab::Done, d(2026, 11, 19)).unwrap();
        assert_eq!(texts(&done), vec!["finished", "other done"]);
        assert!(done.iter().all(|c| c.done && c.overdue_days.is_none()));
    }

    /// Two meetings share Nevena (spelled `Nevena` and `nevena`); a third has Mila only.
    fn people_fixture() -> Connection {
        use crate::index::tests::note_with_people;
        let dir = temp_dir("people-q");
        write(
            &dir,
            "a.md",
            &note_with_people(
                "Prvi",
                "2026-11-10T10:00:00+01:00",
                "\"Ja\", \"Osoba 2\", \"Nevena\"",
                "",
                "## Akcije\n- [ ] Ja: Pošalji ponudu\n- [ ] Nevena: Pošalje ugovor (rok: 2026-11-12)\n- [x] Nevena: Gotovo\n\n## Otvorena pitanja\n- Ko plaća?\n- Kada ide?\n",
            ),
        );
        write(
            &dir,
            "b.md",
            &note_with_people(
                "Drugi",
                "2026-11-18T09:00:00+01:00",
                "\"Ja\", \"Oni\"",
                "\"nevena\", \"Mila\"",
                "## Akcije\n- [ ] Ja: Javi se Mili\n- [ ] Osoba 2: Nije Nevena\n\n## Otvorena pitanja\n- Rok za pilot?\n- Cena?\n",
            ),
        );
        write(
            &dir,
            "c.md",
            &note_with_people(
                "Treći",
                "2026-11-19T09:00:00+01:00",
                "\"Mila\"",
                "",
                "## Akcije\n- [ ] Ja: Samo sa Milom\n- [ ] NEVENA: velika slova\n\n## Otvorena pitanja\nNema.\n",
            ),
        );
        let conn = index::open_in_memory().unwrap();
        index::reindex(&conn, &dir).unwrap();
        conn
    }

    #[test]
    fn people_list_groups_by_folded_name_newest_meeting_first() {
        let conn = people_fixture();
        let list = people_list_in(&conn).unwrap();
        let got: Vec<_> = list.iter().map(|p| (p.name.as_str(), p.meetings, p.last_date.get(..10))).collect();
        assert_eq!(
            got,
            vec![("Mila", 2, Some("2026-11-19")), ("nevena", 2, Some("2026-11-18"))],
            "newest spelling is shown; Ja, Oni and Osoba N are not people"
        );
    }

    #[test]
    fn person_page_has_meetings_actions_and_the_last_three_questions() {
        let conn = people_fixture();
        let v = person_in(&conn, "NEVENA", d(2026, 11, 19)).unwrap();
        assert_eq!(v.name, "nevena");
        let titles: Vec<_> = v.meetings.iter().map(|m| m.title.as_str()).collect();
        assert_eq!(titles, vec!["Drugi", "Prvi"]);
        // Open, owned by her (any spelling), from any note: the ticked one and Osoba 2 are out.
        assert_eq!(texts(&v.their_actions), vec!["Pošalje ugovor", "velika slova"]);
        assert_eq!(v.their_actions[0].overdue_days, Some(7));
        // Mine, from her meetings only (not the one with Mila alone), undated: newest note first.
        assert_eq!(texts(&v.my_actions), vec!["Javi se Mili", "Pošalji ponudu"]);
        // The newest meeting's questions first, then the older one, 3 in all.
        let qs: Vec<_> = v.questions.iter().map(|q| (q.text.as_str(), q.note_title.as_str())).collect();
        assert_eq!(qs, vec![("Rok za pilot?", "Drugi"), ("Cena?", "Drugi"), ("Ko plaća?", "Prvi")]);
    }

    #[test]
    fn an_unknown_person_is_an_empty_page_not_an_error() {
        let conn = people_fixture();
        let v = person_in(&conn, "Nikola", d(2026, 11, 19)).unwrap();
        assert_eq!(v.name, "Nikola");
        assert!(v.meetings.is_empty() && v.their_actions.is_empty() && v.my_actions.is_empty() && v.questions.is_empty());
    }

    #[test]
    fn the_digest_counts_exactly_what_the_open_tabs_show() {
        let (conn, _dir) = fixture();
        let today = d(2026, 11, 19);
        let shown = list_commitments_in(&conn, CommitmentTab::IOwe, today).unwrap().len()
            + list_commitments_in(&conn, CommitmentTab::TheyOwe, today).unwrap().len();
        let dg = weekly_digest_in(&conn, None, today).unwrap();
        assert_eq!(shown, 10, "7 mine, 2 Oni, 1 other owner");
        assert_eq!(dg.open_commitments as usize, shown);
    }

    #[test]
    fn match_query_is_safe() {
        assert_eq!(match_query("C++"), Some("\"C++\"*".to_owned()));
        assert_eq!(match_query("\""), None);
        assert_eq!(match_query("   "), None);
        assert_eq!(match_query(""), None);
        assert_eq!(match_query("OR"), Some("\"OR\"*".to_owned()));
        assert_eq!(match_query("pricing AND qu"), Some("\"pricing\" \"AND\" \"qu\"*".to_owned()));
        assert_eq!(match_query("say \"hi\" now"), Some("\"say\" \"\"\"hi\"\"\" \"now\"*".to_owned()));
        assert_eq!(match_query("a:b NEAR( x*"), Some("\"a:b\" \"NEAR(\" \"x*\"*".to_owned()));
    }

    #[test]
    fn hostile_input_never_errors() {
        let (conn, _dir) = fixture();
        for q in ["C++", "\"", "OR", "AND", "NEAR(", "a\"b", "*", "-", "title:x", "(", "^foo", "x OR", ""] {
            assert!(search_in(&conn, q, 10).is_ok(), "query {q:?} failed");
        }
    }

    #[test]
    fn search_hits_every_column() {
        let dir = temp_dir("fts");
        write(
            &dir,
            "t.md",
            &note_text("2026-11-18T09:00:00+01:00", "Zebrastripe title", "meeting", "## Sažetak\nGiraffeword in summary.\n", "[00:01] Ja: okapiword spoken"),
        );
        // `## Moje beleške` is split out of the summary into my_notes.
        write(
            &dir,
            "n.md",
            &note_text(
                "2026-11-18T10:00:00+01:00",
                "Other",
                "meeting",
                "## Sažetak\nPlain.\n\n## Moje beleške\n- [00:05] {decision} narwhalword chosen\n",
                "[00:01] Ja: x",
            ),
        );
        let conn = index::open_in_memory().unwrap();
        index::reindex(&conn, &dir).unwrap();
        let hit = |q: &str| search_in(&conn, q, 10).unwrap();
        assert_eq!(hit("zebrastripe")[0].title, "Zebrastripe title"); // title
        assert_eq!(hit("giraffeword")[0].title, "Zebrastripe title"); // summary
        assert_eq!(hit("okapiword")[0].title, "Zebrastripe title"); // transcript
        let mine = hit("narwhalword");
        assert_eq!(mine.len(), 1);
        assert_eq!(mine[0].title, "Other"); // my notes
        assert!(mine[0].snippet.contains("\u{1}narwhalword\u{2}"), "{}", mine[0].snippet);
        // Prefix on the last token, diacritics folded.
        assert_eq!(hit("giraffe")[0].title, "Zebrastripe title");
        assert_eq!(hit("sazetak").len(), 2);
        assert!(hit("nothingmatches").is_empty());
        assert_eq!(hit("zebrastripe giraffeword").len(), 1);
    }

    #[test]
    fn ideas_and_moments_in_their_subfolders_are_indexed_listed_and_in_the_digest() {
        use chrono::TimeZone;
        use crate::notes::{render_note, NoteMeta};
        let dir = temp_dir("sub");
        let at = chrono_tz::Europe::Belgrade.with_ymd_and_hms(2026, 11, 18, 12, 0, 0).unwrap().fixed_offset();
        let idea = render_note(
            &NoteMeta::idea("Naplata po satu", at, 1, "sr", Some("claude")),
            "## What\nZebrafish pricing\n\n## Next step\nNema.",
            "[00:00] Ja: x",
        );
        let moment = render_note(
            &NoteMeta::moment("Karpathy talk", at, 90, Some("https://x.test"), "sr", None),
            "![[a.png]]\n\nNema govora.",
            "",
        );
        std::fs::create_dir_all(dir.join("Ideas")).unwrap();
        std::fs::create_dir_all(dir.join("Moments")).unwrap();
        std::fs::create_dir_all(dir.join("Elsewhere")).unwrap();
        write(&dir, "Ideas/2026-11-18 1200 Naplata po satu.md", &idea);
        write(&dir, "Moments/2026-11-18 1200 Karpathy talk.md", &moment);
        write(&dir, "Elsewhere/2026-11-18 1200 Ignored.md", &idea);
        write(&dir, "2026-11-18 0900 Meeting.md", &note_text("2026-11-18T09:00:00+01:00", "Meeting", "meeting", "## Akcije\n", "t"));

        let conn = index::open_in_memory().unwrap();
        let report = index::reindex(&conn, &dir).unwrap();
        assert_eq!((report.notes, report.skipped), (3, 0), "the foreign subfolder is not scanned");

        let dg = weekly_digest_in(&conn, None, d(2026, 11, 19)).unwrap();
        assert_eq!((dg.meeting_count, dg.idea_count, dg.moment_count), (1, 1, 1));
        assert_eq!(dg.ideas[0].title, "Naplata po satu");
        assert!(std::path::Path::new(&dg.ideas[0].path).ends_with("Ideas/2026-11-18 1200 Naplata po satu.md"));
        assert_eq!(dg.moments[0].title, "Karpathy talk");

        // Search finds the idea's text, and the list shows all three kinds.
        assert_eq!(search_in(&conn, "zebrafish", 10).unwrap()[0].title, "Naplata po satu");
        let list = crate::meetings::list_notes_in(&dir, None);
        let kinds: Vec<&str> = list.items.iter().map(|i| i.kind.as_str()).collect();
        assert_eq!(list.items.len(), 3, "{kinds:?}");
        assert!(kinds.contains(&"idea") && kinds.contains(&"moment") && kinds.contains(&"meeting"));
        assert_eq!(list.skipped, 0);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    fn week_fixture(dates: &[(&str, &str)]) -> Connection {
        let dir = temp_dir("wk");
        for (i, (date, kind)) in dates.iter().enumerate() {
            write(
                &dir,
                &format!("n{i}.md"),
                &note_text(date, &format!("N{i}"), kind, "## Akcije\n- [ ] Ja: open\n- [x] Oni: shut\n", "t"),
            );
        }
        let conn = index::open_in_memory().unwrap();
        index::reindex(&conn, &dir).unwrap();
        conn
    }

    #[test]
    fn digest_week_boundaries_and_kinds() {
        let conn = week_fixture(&[
            ("2026-11-15T23:59:00+01:00", "meeting"), // Sunday, previous week
            ("2026-11-16T00:00:00+01:00", "meeting"), // Monday 00:00
            ("2026-11-22T23:59:00+01:00", "meeting"), // Sunday 23:59
            ("2026-11-23T00:00:00+01:00", "meeting"), // next Monday
            ("2026-11-18T12:00:00+01:00", "idea"),
            ("2026-11-19T12:00:00+01:00", "moment"),
        ]);
        let dg = weekly_digest_in(&conn, None, d(2026, 11, 19)).unwrap();
        assert_eq!((dg.week_start_iso.as_str(), dg.week_end_iso.as_str()), ("2026-11-16", "2026-11-22"));
        assert!(dg.is_current_week);
        let titles: Vec<_> = dg.meetings.iter().map(|m| m.title.as_str()).collect();
        assert_eq!(titles, vec!["N1", "N2"]);
        assert_eq!((dg.meeting_count, dg.idea_count, dg.moment_count), (2, 1, 1));
        assert_eq!(dg.ideas[0].title, "N4");
        assert_eq!(dg.moments[0].title, "N5");
        assert_eq!(dg.meetings[0].action_count, 2);
        assert_eq!(dg.meetings[0].mode.as_deref(), Some("online"));
        // Open commitments are everything open now (6 notes, 1 open each).
        assert_eq!(dg.open_commitments, 6);

        // An explicit week, snapped to its Monday; the current-week flag follows `today`.
        let prev = weekly_digest_in(&conn, Some("2026-11-18"), d(2026, 11, 25)).unwrap();
        assert_eq!(prev.week_start_iso, "2026-11-16");
        assert!(!prev.is_current_week);
        let earlier = weekly_digest_in(&conn, Some("2026-11-09"), d(2026, 11, 19)).unwrap();
        assert_eq!(earlier.meeting_count, 1);
        assert_eq!(earlier.meetings[0].title, "N0");
        assert!(weekly_digest_in(&conn, Some("nonsense"), d(2026, 11, 19)).is_err());
    }

    #[test]
    fn digest_a_note_at_the_week_edge_uses_belgrade_time_not_its_stored_offset() {
        // 22:30 UTC on Sunday is 23:30 in Belgrade (still this week); 23:30 UTC is Monday 00:30.
        let conn = week_fixture(&[
            ("2026-11-22T22:30:00+00:00", "meeting"),
            ("2026-11-22T23:30:00+00:00", "meeting"),
        ]);
        let dg = weekly_digest_in(&conn, Some("2026-11-16"), d(2026, 11, 19)).unwrap();
        assert_eq!(dg.meetings.len(), 1);
        assert_eq!(dg.meetings[0].title, "N0");
    }

    #[test]
    fn digest_weeks_across_the_october_dst_change() {
        // Europe/Belgrade went back to +01:00 on Sunday 2026-10-25 at 03:00: that week has 169 hours.
        let conn = week_fixture(&[
            ("2026-10-25T23:59:00+01:00", "meeting"), // Sunday 23:59, in week 10-19
            ("2026-10-26T00:00:00+01:00", "meeting"), // Monday 00:00, next week
            ("2026-10-19T00:00:00+02:00", "meeting"), // Monday 00:00 in CEST
            ("2026-10-18T23:59:00+02:00", "meeting"), // Sunday before
        ]);
        let wk = weekly_digest_in(&conn, Some("2026-10-19"), d(2026, 11, 19)).unwrap();
        let titles: Vec<_> = wk.meetings.iter().map(|m| m.title.as_str()).collect();
        assert_eq!(titles, vec!["N2", "N0"]);
        let next = weekly_digest_in(&conn, Some("2026-10-26"), d(2026, 11, 19)).unwrap();
        assert_eq!(next.meetings.iter().map(|m| m.title.as_str()).collect::<Vec<_>>(), vec!["N1"]);
        let before = weekly_digest_in(&conn, Some("2026-10-12"), d(2026, 11, 19)).unwrap();
        assert_eq!(before.meetings.iter().map(|m| m.title.as_str()).collect::<Vec<_>>(), vec!["N3"]);
    }

    #[test]
    fn digest_weeks_across_the_march_dst_change() {
        // Went forward to +02:00 on Sunday 2026-03-29 at 02:00: that week has 167 hours.
        let conn = week_fixture(&[
            ("2026-03-29T23:59:00+02:00", "meeting"), // Sunday 23:59, week of 03-23
            ("2026-03-30T00:00:00+02:00", "meeting"), // Monday 00:00 CEST, next week
            ("2026-03-23T00:00:00+01:00", "meeting"), // Monday 00:00 CET
            ("2026-03-22T23:59:00+01:00", "meeting"), // Sunday before
        ]);
        let wk = weekly_digest_in(&conn, Some("2026-03-23"), d(2026, 4, 2)).unwrap();
        assert_eq!(wk.meetings.iter().map(|m| m.title.as_str()).collect::<Vec<_>>(), vec!["N2", "N0"]);
        let next = weekly_digest_in(&conn, Some("2026-03-30"), d(2026, 4, 2)).unwrap();
        assert_eq!(next.meetings.iter().map(|m| m.title.as_str()).collect::<Vec<_>>(), vec!["N1"]);
        assert_eq!(next.week_end_iso, "2026-04-05");
    }

    #[test]
    fn monday_of_works_for_every_weekday() {
        for day in 16..=22 {
            assert_eq!(monday_of(d(2026, 11, day)), d(2026, 11, 16));
        }
    }

    #[test]
    fn tick_updates_the_file_and_the_index() {
        let (conn, dir) = fixture();
        let path = dir.join("b.md").canonicalize().unwrap();
        let before = list_commitments_in(&conn, CommitmentTab::IOwe, d(2026, 11, 19)).unwrap();
        let target = before.iter().find(|c| c.text == "sooner").unwrap();
        let p = actions::set_action_done(&dir, &path, target.line_no, &target.text, true).unwrap();
        index::reindex_file(&conn, &p).unwrap();
        let after = list_commitments_in(&conn, CommitmentTab::IOwe, d(2026, 11, 19)).unwrap();
        assert!(!texts(&after).contains(&"sooner"));
        let done = list_commitments_in(&conn, CommitmentTab::Done, d(2026, 11, 19)).unwrap();
        assert!(texts(&done).contains(&"sooner"));
    }

    // ---- Ask Muninn retrieval (M22) ----

    fn terms(q: &str) -> Vec<String> {
        ask_terms(q)
    }

    #[test]
    fn terms_drop_stop_words_in_both_languages_and_short_words() {
        assert_eq!(terms("Šta sam obećao Neveni?"), vec!["neve"]);
        assert_eq!(terms("What did we say about the pricing?"), vec!["prici"]);
        assert_eq!(terms("koje cene smo pominjali u oktobru"), vec!["cene", "oktob"]);
        assert!(terms("a i u o").is_empty());
    }

    #[test]
    fn terms_keep_serbian_letters_numbers_and_stem_long_words() {
        assert_eq!(terms("šđčćž"), vec!["šđčć"]);
        assert_eq!(terms("ugovor 2026"), vec!["ugov", "2026"]);
        // Short words are kept whole, repeats once.
        assert_eq!(terms("API api Api"), vec!["api"]);
    }

    #[test]
    fn match_query_is_or_of_quoted_prefixes_and_never_a_syntax_error() {
        assert_eq!(ask_match_query(&terms("Nevena cena")), Some("\"neve\"* OR \"cena\"*".to_owned()));
        assert_eq!(ask_match_query(&[]), None);
        let (conn, _dir) = fixture();
        for nasty in [
            "\"quoted\" AND OR NOT NEAR(", "col:umn*", "-- ; DROP TABLE notes", "'single' \"\"\" ()", "{} [] ^ ~ *",
            "NEAR/3 a b",
        ] {
            let ctx = ask_context_in(&conn, nasty, d(2026, 11, 19));
            assert!(ctx.is_ok(), "`{nasty}` must not be an error: {ctx:?}");
        }
    }

    fn ask_fixture() -> Connection {
        let dir = temp_dir("ask");
        write(
            &dir,
            "a.md",
            &note_text(
                "2026-10-10T10:00:00+02:00",
                "Cenovnik sa Nevenom",
                "meeting",
                "## Sažetak\nDogovorena cena paketa je 400 evra.\n## Akcije\n- [ ] Ja: poslati ponudu Neveni (rok: 2026-11-30)\n- [ ] Oni: potvrditi budžet\n",
                "[00:01] Ja: Cao Nevena\n[00:30] Oni: Cena je 400 evra mesečno\n[01:10] Ja: Važi",
            ),
        );
        write(
            &dir,
            "b.md",
            &note_text(
                "2026-11-18T09:00:00+01:00",
                "Sastanak o dizajnu",
                "meeting",
                "## Sažetak\nBoje i logo.\n## Akcije\n- [ ] Ja: poslati ponudu dizajneru\n",
                "[00:01] Oni: logo je plav",
            ),
        );
        let conn = index::open_in_memory().unwrap();
        index::reindex(&conn, &dir).unwrap();
        conn
    }

    #[test]
    fn live_knowledge_is_the_ask_text_capped_and_empty_without_a_match() {
        let conn = ask_fixture();
        let path = ask_context_in(&conn, "Koja cena je dogovorena?", d(2026, 11, 24)).unwrap().sources[0].path.clone();
        let allowed: std::collections::HashSet<String> = [path].into_iter().collect();
        let found = live_knowledge_in(&conn, "Koja cena je dogovorena?", d(2026, 11, 24), &allowed).unwrap();
        assert!(found.contains("Dogovorena cena paketa je 400 evra."), "{found}");
        assert!(found.chars().count() <= LIVE_KNOWLEDGE_MAX_CHARS);
        assert_eq!(live_knowledge_in(&conn, "zzzz qqqq", d(2026, 11, 24), &allowed).unwrap(), "");
        assert_eq!(live_knowledge_in(&conn, "", d(2026, 11, 24), &allowed).unwrap(), "");
        // Notes of other people never reach a call: nothing allowed, or another note allowed, finds nothing.
        let none = std::collections::HashSet::new();
        assert_eq!(live_knowledge_in(&conn, "Koja cena je dogovorena?", d(2026, 11, 24), &none).unwrap(), "");
        let other: std::collections::HashSet<String> = ["nema/te/beleske.md".to_owned()].into_iter().collect();
        assert_eq!(live_knowledge_in(&conn, "Koja cena je dogovorena?", d(2026, 11, 24), &other).unwrap(), "");
    }

    #[test]
    fn context_numbers_notes_by_rank_with_summary_and_matching_transcript_lines() {
        let conn = ask_fixture();
        let ctx = ask_context_in(&conn, "Koja cena je dogovorena?", d(2026, 11, 24)).unwrap();
        assert_eq!(ctx.sources.len(), 1);
        assert_eq!(ctx.sources[0].title, "Cenovnik sa Nevenom");
        assert!(ctx.text.starts_with("[1] Cenovnik sa Nevenom | 2026-10-10 | meeting\n"), "{}", ctx.text);
        assert!(ctx.text.contains("Dogovorena cena paketa je 400 evra."));
        assert!(ctx.text.contains("[00:30] Oni: Cena je 400 evra mesečno"));
        assert!(!ctx.text.contains("Cao Nevena"), "lines without a term are left out");
    }

    #[test]
    fn serbian_endings_and_missing_diacritics_still_match() {
        let conn = ask_fixture();
        // "Neveni" (dative) finds Nevenom/Nevena; the open action is added with its note's number.
        let ctx = ask_context_in(&conn, "Šta sam obećao Neveni?", d(2026, 11, 24)).unwrap();
        assert_eq!(ctx.sources.len(), 1);
        assert!(ctx.text.contains("Otvorene akcije koje se tiču pitanja:\n- Ja: poslati ponudu Neveni (rok: 2026-11-30) [1]\n"));
        // Typed without diacritics, the transcript line with "mesečno" is found through "mesecno".
        let ctx = ask_context_in(&conn, "cena mesecno", d(2026, 11, 24)).unwrap();
        assert!(ctx.text.contains("mesečno"));
    }

    #[test]
    fn an_action_from_a_note_that_did_not_match_adds_that_note_as_the_next_number() {
        let conn = ask_fixture();
        let ctx = ask_context_in(&conn, "ponudu", d(2026, 11, 24)).unwrap();
        // Neither note's summary or transcript has "ponud*"... the summaries do (in Akcije).
        assert!(ctx.sources.len() >= 2);
        let n_design = ctx.sources.iter().position(|s| s.title == "Sastanak o dizajnu").unwrap() + 1;
        assert!(ctx.text.contains(&format!("- Ja: poslati ponudu dizajneru [{n_design}]")));
    }

    #[test]
    fn open_actions_only_and_done_ones_are_not_offered() {
        let dir = temp_dir("ask-done");
        write(
            &dir,
            "c.md",
            &note_text(
                "2026-11-01T10:00:00+01:00",
                "Zavrseno",
                "meeting",
                "## Akcije\n- [x] Ja: poslati racun\n",
                "[00:01] Ja: x",
            ),
        );
        let conn = index::open_in_memory().unwrap();
        index::reindex(&conn, &dir).unwrap();
        let ctx = ask_context_in(&conn, "racun", d(2026, 11, 24)).unwrap();
        assert!(!ctx.text.contains("Otvorene akcije"), "{}", ctx.text);
    }

    #[test]
    fn nothing_found_gives_no_sources() {
        let conn = ask_fixture();
        let ctx = ask_context_in(&conn, "kvantna fizika", d(2026, 11, 24)).unwrap();
        assert!(ctx.sources.is_empty() && ctx.text.is_empty());
        let ctx = ask_context_in(&conn, "šta je to?", d(2026, 11, 24)).unwrap();
        assert!(ctx.sources.is_empty(), "only stop words: no search at all");
    }

    #[test]
    fn at_most_eight_notes_and_the_cap_holds_with_the_best_ranked_first() {
        let dir = temp_dir("ask-cap");
        for i in 0..12 {
            let filler = "reč ".repeat(2_500); // 10k characters of summary, cut to 6k each
            write(
                &dir,
                &format!("n{i:02}.md"),
                &note_text(
                    &format!("2026-11-{:02}T10:00:00+01:00", i + 1),
                    &format!("Projekat {i}"),
                    "meeting",
                    &format!("## Sažetak\nprojekat {filler}"),
                    &format!("[00:01] Ja: projekat broj {i}\n{}", "[00:02] Oni: projekat dalje\n".repeat(200)),
                ),
            );
        }
        let conn = index::open_in_memory().unwrap();
        index::reindex(&conn, &dir).unwrap();
        let ctx = ask_context_in(&conn, "projekat", d(2026, 11, 24)).unwrap();
        assert!(ctx.sources.len() <= ASK_MAX_NOTES as usize);
        assert!(ctx.text.chars().count() <= ASK_CONTEXT_MAX_CHARS, "{}", ctx.text.chars().count());
        // 8 notes x (6k summary + 1.5k transcript) would be 60k: the cap cut the tail, in order.
        assert!(ctx.sources.len() >= 4 && ctx.sources.len() < 8, "{}", ctx.sources.len());
        for (i, _) in ctx.sources.iter().enumerate() {
            assert!(ctx.text.contains(&format!("[{}] Projekat", i + 1)), "note {} is in the text", i + 1);
        }
        assert!(!ctx.text.contains(&format!("[{}] Projekat", ctx.sources.len() + 1)));
    }

    #[test]
    fn transcript_excerpt_stays_under_its_limit_and_keeps_order() {
        let transcript = (0..100).map(|i| format!("[00:{i:02}] Ja: cena stavka {i}")).collect::<Vec<_>>().join("\n");
        let out = matching_lines(&transcript, &["cena".to_owned()], ASK_TRANSCRIPT_MAX_CHARS);
        assert!(out.chars().count() <= ASK_TRANSCRIPT_MAX_CHARS);
        assert!(out.starts_with("[00:00] Ja: cena stavka 0\n[00:01]"));
        assert!(out.lines().count() > 20);
    }
}
