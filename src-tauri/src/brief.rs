//! Pre-meeting brief (M23): about 10 minutes before a calendar event that looks like a call, a
//! notification "Brief: <title>"; the Brief pane shows the last related notes, the open
//! commitments with the same people or topic, and the open questions of the newest related note.
//! Muninn side only: no model call, no network. The matching is a pure function (`build_brief`).

use std::collections::HashSet;
use std::sync::Mutex;
use std::time::Duration;

use chrono::{DateTime, TimeZone};
use chrono_tz::Europe::Belgrade;
use rusqlite::Connection;
use serde::{Deserialize, Serialize};
use specta::Type;
use tauri::{AppHandle, Manager};
use tauri_plugin_notification::{ActionPerformed, NotificationExt};
use tauri_specta::Event;

use crate::calendar::{self, CalAuth};
use crate::detect::{classify_event, CalEvent, EventClass};
use crate::error::AppError;
use crate::meetings::blocking;
use crate::queries::{self, fold, Commitment, CommitmentTab, STOP_WORDS};
use crate::state::AppState;
use crate::windows::{self, AppWindow};

/// A brief is made for events that start this many seconds from now, at least and at most
/// (9 to 11 minutes: a check every minute always lands inside it).
const WINDOW_MIN_SECS: i64 = 9 * 60;
const WINDOW_MAX_SECS: i64 = 11 * 60;
const CHECK_EVERY: Duration = Duration::from_secs(60);
/// How far ahead the scheduler looks for events.
const LOOKAHEAD_SECS: i64 = 15 * 60;
/// "Next" for the popover and the Brief pane: an event that started up to 5 minutes ago still counts.
const NEXT_GRACE_SECS: i64 = 5 * 60;
const NEXT_HORIZON_SECS: i64 = 24 * 3600;
/// A brief asked for by id may be about an event that is already running or tomorrow's.
const BY_ID_BEHIND_SECS: i64 = 12 * 3600;
const BY_ID_AHEAD_SECS: i64 = UPCOMING_HORIZON_SECS;
/// The Brief pane looks this far ahead: a call days away is still worth preparing for.
const UPCOMING_HORIZON_SECS: i64 = 7 * 24 * 3600;
/// At most this many upcoming calls are listed.
const UPCOMING_MAX: usize = 12;

const MAX_NOTES: usize = 3;
const MAX_COMMITMENTS: usize = 8;
const MAX_QUESTIONS: usize = 5;
/// Notes read for matching (the newest ones); older meetings rarely matter for the next call.
const MAX_CANDIDATES: usize = 300;
/// Notification ids of briefs, kept apart from the prompt ids (7,000,000 + n).
const NOTIFICATION_ID_BASE: i32 = 8_000_000;
const NOTIFICATION_ID_SPAN: i32 = 1_000_000;
const REMEMBERED_BRIEFS: usize = 20;

/// Words that fill almost every meeting title and say nothing about the topic.
const TITLE_STOP_WORDS: &[&str] = &[
    "sastanak", "sastanci", "razgovor", "poziv", "pozivi", "sync", "meeting", "meet", "call", "online",
    "video", "zoom", "teams", "chat", "check", "catch", "weekly", "daily", "standup", "kafa", "kratak",
    "kratki", "dogovor",
];

// ---------- the brief ----------

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Type)]
pub struct BriefNoteRef {
    pub path: String,
    pub title: String,
    pub date_iso: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Type)]
pub struct Brief {
    pub event_id: String,
    pub title: String,
    /// RFC 3339, Europe/Belgrade.
    pub start_iso: String,
    pub attendees: Vec<String>,
    pub notes: Vec<BriefNoteRef>,
    pub commitments: Vec<Commitment>,
    pub questions: Vec<String>,
}

impl Brief {
    /// Nothing worth a notification: no related note and no open commitment.
    pub fn is_empty(&self) -> bool {
        self.notes.is_empty() && self.commitments.is_empty()
    }
}

/// The next call-like event, for the popover line and the Brief pane header.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Type)]
pub struct BriefEvent {
    pub event_id: String,
    pub title: String,
    pub start_iso: String,
}

/// One note as the matcher sees it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BriefNote {
    pub path: String,
    pub title: String,
    pub date_iso: String,
    pub date_ts: i64,
    /// The user or the calendar gave the title. False for Huginn's, and when the file is unreadable.
    pub own_title: bool,
    /// The `people` frontmatter entries.
    pub people: Vec<String>,
    /// Summary and transcript, for "mentions an attendee's first name".
    pub text: String,
    /// The lines of its `## Otvorena pitanja` section.
    pub questions: Vec<String>,
}

// ---------- matching (pure) ----------

fn is_stop(word: &str) -> bool {
    STOP_WORDS.contains(&word) || TITLE_STOP_WORDS.contains(&word)
}

/// Lowercase words without diacritics (letters and digits only).
fn words(s: &str) -> Vec<String> {
    s.split(|c: char| !c.is_alphanumeric())
        .filter(|w| !w.is_empty())
        .map(fold)
        .collect()
}

/// The significant words of a title: 3+ letters, no stop words, no numbers.
fn title_words(title: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for w in words(title) {
        if w.chars().count() >= 3 && !w.chars().all(|c| c.is_ascii_digit()) && !is_stop(&w) && !out.contains(&w) {
            out.push(w);
        }
    }
    out
}

/// Serbian endings: "ponudu" and "ponuda" are the same word. Both need 5+ letters and a shared
/// start that leaves at most 2 letters of the shorter one over.
fn same_word(a: &str, b: &str) -> bool {
    if a == b {
        return true;
    }
    let (la, lb) = (a.chars().count(), b.chars().count());
    if la < 5 || lb < 5 {
        return false;
    }
    let shared = a.chars().zip(b.chars()).take_while(|(x, y)| x == y).count();
    shared >= la.min(lb).saturating_sub(2).max(4)
}

/// The first name of an attendee, folded. `None` for an email address, a name shorter than 3
/// letters, or a word that is a stop word.
fn first_name(full: &str) -> Option<String> {
    if full.contains('@') {
        return None;
    }
    let first = full.split_whitespace().next()?;
    let name: String = first.chars().filter(|c| c.is_alphanumeric()).collect();
    let name = fold(&name);
    (name.chars().count() >= 3 && !is_stop(&name)).then_some(name)
}

/// Whether a word of some text is the name, in a Serbian ending ("Nevena", "Nevenom", "Nevene").
/// Names of 5+ letters match by their first letters, in a word that is the name's length up to 3
/// letters longer ("Marko" does not match "marketing", "Nevena" does not match "Neven").
fn is_name_word(word: &str, name: &str) -> bool {
    if word == name {
        return true;
    }
    let len = name.chars().count();
    if len < 5 {
        return false;
    }
    let stem: String = name.chars().take(len - 1).collect();
    // At least as long as the name: "Neven" (a man) is not "Nevena" (a woman) in a short form.
    let word_len = word.chars().count();
    word.starts_with(&stem) && (len..=len + 3).contains(&word_len)
}

fn mentions_name(text_words: &[String], name: &str) -> bool {
    text_words.iter().any(|w| is_name_word(w, name))
}

/// The lines of `## Otvorena pitanja`, without the "Nema." placeholder.
pub fn open_questions(summary_md: &str) -> Vec<String> {
    section_lines(summary_md, crate::labels::Section::OpenQuestions)
}

/// The lines of one summary section (list markers and `<!--L:n-->` links removed), either label
/// set, without the "Nema." / "None." placeholder.
pub fn section_lines(summary_md: &str, section: crate::labels::Section) -> Vec<String> {
    let mut in_section = false;
    let mut out = Vec::new();
    for line in summary_md.lines() {
        let line = line.trim();
        if line.starts_with("## ") {
            in_section = crate::labels::section_of_line(line) == Some(section);
            continue;
        }
        if !in_section {
            continue;
        }
        let mut text = crate::actions::strip_line_comment(line).trim();
        text = text.strip_prefix("- ").or_else(|| text.strip_prefix("* ")).unwrap_or(text).trim();
        let bare = text.trim_end_matches('.');
        if text.is_empty() || bare.eq_ignore_ascii_case("nema") || bare.eq_ignore_ascii_case("none") {
            continue;
        }
        out.push(text.to_owned());
    }
    out
}

/// What a brief shows for `event`, from the notes (any order) and the open commitments.
///
/// Related notes: the title shares a significant word with the event title, or `people` or the
/// text mentions an attendee's first name; newest first, at most 3. Commitments: the open actions
/// of those notes, plus any open action whose text mentions an attendee's first name; at most 8,
/// in the order given. Questions: the open questions of the newest related note, at most 5.
pub fn build_brief(event: &CalEvent, notes: &[BriefNote], open: &[Commitment]) -> Brief {
    let event_words = title_words(&event.title);
    let mut names: Vec<String> = Vec::new();
    for name in event.attendees.iter().filter_map(|a| first_name(a)) {
        if !names.contains(&name) {
            names.push(name);
        }
    }
    let related = notes.iter().filter(|n| {
        let by_title = title_words(&n.title)
            .iter()
            .any(|nw| event_words.iter().any(|ew| same_word(nw, ew)));
        if by_title || names.is_empty() {
            return by_title;
        }
        let by_people = n
            .people
            .iter()
            .filter_map(|p| first_name(p))
            .any(|p| names.contains(&p));
        by_people || {
            let text_words = words(&n.text);
            names.iter().any(|name| mentions_name(&text_words, name))
        }
    });
    assemble(event, related.collect(), &names, open)
}

/// `build_brief` for what live Huginn reads during the call, where a wrong match hands one client's
/// notes to another. A note counts only when it lists a guest by full name, or has the event's own
/// title (a recurring meeting). A shared title word or a first name relates nothing: "Marko" and
/// "Ponuda" belong to several clients. `me` is the name in Settings: some feeds list you as an
/// attendee, and you were in every meeting.
fn build_live_brief(event: &CalEvent, me: &str, notes: &[BriefNote], open: &[Commitment]) -> Brief {
    let guests: HashSet<String> = crate::live::ask::without_self(event.attendees.clone(), me)
        .iter()
        .map(|a| crate::people::person_key(a))
        .filter(|k| k.contains(' '))
        .collect();
    let related = notes.iter().filter(|n| {
        // A title Huginn made up ("Rok i cena") can be another client's too.
        (n.own_title && same_title(&n.title, &event.title)) || n.people.iter().any(|p| guests.contains(&crate::people::person_key(p)))
    });
    assemble(event, related.collect(), &[], open)
}

/// The same title apart from numbers, case and punctuation. A title with no word of its own
/// ("Sastanak", "Meeting 2") is never the same as another.
fn same_title(a: &str, b: &str) -> bool {
    let bare = |t: &str| words(t).into_iter().filter(|w| !w.chars().all(|c| c.is_ascii_digit())).collect::<Vec<_>>();
    !title_words(a).is_empty() && bare(a) == bare(b)
}

/// The brief from its related notes; `names`: first names whose mention in an open action adds it.
fn assemble(event: &CalEvent, mut related: Vec<&BriefNote>, names: &[String], open: &[Commitment]) -> Brief {
    related.sort_by(|a, b| b.date_ts.cmp(&a.date_ts).then_with(|| a.path.cmp(&b.path)));
    related.truncate(MAX_NOTES);

    let paths: HashSet<&str> = related.iter().map(|n| n.path.as_str()).collect();
    let commitments: Vec<Commitment> = open
        .iter()
        .filter(|c| !c.done)
        .filter(|c| {
            paths.contains(c.note_path.as_str()) || {
                let text_words = words(&c.text);
                names.iter().any(|name| mentions_name(&text_words, name))
            }
        })
        .take(MAX_COMMITMENTS)
        .cloned()
        .collect();

    let questions = related
        .first()
        .map(|n| n.questions.iter().take(MAX_QUESTIONS).cloned().collect())
        .unwrap_or_default();

    Brief {
        event_id: event.id.clone(),
        title: event.title.clone(),
        start_iso: iso_of(event.start_ts),
        attendees: event.attendees.clone(),
        notes: related
            .iter()
            .map(|n| BriefNoteRef { path: n.path.clone(), title: n.title.clone(), date_iso: n.date_iso.clone() })
            .collect(),
        commitments,
        questions,
    }
}

fn belgrade(ts: i64) -> DateTime<chrono_tz::Tz> {
    Belgrade
        .timestamp_opt(ts, 0)
        .single()
        .unwrap_or_else(|| Belgrade.timestamp_opt(0, 0).unwrap())
}

fn iso_of(ts: i64) -> String {
    belgrade(ts).to_rfc3339()
}

/// "Brief: <title> (u HH:MM)", the time in Europe/Belgrade.
pub fn notification_body(brief_title: &str, start_ts: i64) -> String {
    format!("Brief: {brief_title} (u {})", belgrade(start_ts).format("%H:%M"))
}

// ---------- scheduling (pure) ----------

/// A call-like event: a video link, or at least one other attendee. All-day events never are.
pub fn looks_like_call(event: &CalEvent) -> bool {
    !event.all_day && (classify_event(event) == EventClass::Online || !event.attendees.is_empty())
}

/// Starts 9 to 11 minutes from `now`.
pub fn in_brief_window(event: &CalEvent, now: i64) -> bool {
    (WINDOW_MIN_SECS..=WINDOW_MAX_SECS).contains(&(event.start_ts - now))
}

/// Remembers which events were briefed this run, so every event gets one chance.
#[derive(Debug, Default)]
pub struct Scheduler {
    briefed: HashSet<String>,
}

impl Scheduler {
    /// One check. Every call-like event inside the window that was not briefed yet gets
    /// `build`; the briefs that have something to show are returned (those get a notification).
    /// An event is marked as briefed when `build` succeeds, empty or not; when it fails (index
    /// unreadable) it is tried again on the next check while the window lasts.
    pub fn tick(
        &mut self,
        events: &[CalEvent],
        now: i64,
        mut build: impl FnMut(&CalEvent) -> Result<Brief, AppError>,
    ) -> Vec<(Brief, i64)> {
        let mut out = Vec::new();
        for event in events {
            if self.briefed.contains(&event.id) || !looks_like_call(event) || !in_brief_window(event, now) {
                continue;
            }
            match build(event) {
                Ok(brief) => {
                    self.briefed.insert(event.id.clone());
                    if !brief.is_empty() {
                        out.push((brief, event.start_ts));
                    }
                }
                Err(e) => eprintln!("brief for \"{}\" failed: {e}", event.title),
            }
        }
        out
    }
}

/// The first call-like event that has not started more than 5 minutes ago.
/// The calls (`looks_like_call`) from now on, earliest first, at most `UPCOMING_MAX`.
pub fn upcoming_calls_in(events: &[CalEvent], now: i64) -> Vec<&CalEvent> {
    let mut calls: Vec<&CalEvent> = events.iter().filter(|e| looks_like_call(e) && e.start_ts >= now - NEXT_GRACE_SECS).collect();
    calls.sort_by_key(|e| e.start_ts);
    calls.truncate(UPCOMING_MAX);
    calls
}

pub fn next_call(events: &[CalEvent], now: i64) -> Option<&CalEvent> {
    events
        .iter()
        .filter(|e| looks_like_call(e) && e.start_ts >= now - NEXT_GRACE_SECS)
        .min_by_key(|e| e.start_ts)
}

// ---------- reading the index ----------

fn db_err(e: impl std::fmt::Display) -> AppError {
    AppError::Internal { message: format!("index: {e}") }
}

/// The newest meeting notes with what the matcher needs. `people` comes from the note file (the
/// index does not hold it); an unreadable file just has none.
fn load_notes(conn: &Connection) -> Result<Vec<BriefNote>, AppError> {
    let mut stmt = conn
        .prepare(
            "SELECT n.path, n.title, n.date_iso, n.date_ts, fts.summary, fts.transcript \
             FROM notes n JOIN fts ON fts.rowid = n.rowid \
             WHERE n.kind = 'meeting' ORDER BY n.date_ts DESC LIMIT ?1",
        )
        .map_err(db_err)?;
    let rows = stmt
        .query_map([MAX_CANDIDATES as i64], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
                r.get::<_, i64>(3)?,
                r.get::<_, String>(4)?,
                r.get::<_, String>(5)?,
            ))
        })
        .map_err(db_err)?;
    let mut out = Vec::new();
    for row in rows {
        let (path, title, date_iso, date_ts, summary, transcript) = row.map_err(db_err)?;
        let meta = std::fs::read_to_string(&path)
            .ok()
            .and_then(|text| crate::notes::parse_note_loose(&text).ok())
            .map(|note| note.meta);
        let own_title = meta.as_ref().is_some_and(|m| m.title_by.is_none());
        let people = meta.map(|m| m.people).unwrap_or_default();
        out.push(BriefNote {
            questions: open_questions(&summary),
            text: format!("{summary}\n{transcript}"),
            path,
            title,
            date_iso,
            date_ts,
            own_title,
            people,
        });
    }
    Ok(out)
}

/// The brief for one event from the index.
fn brief_from_index(conn: &Connection, event: &CalEvent) -> Result<Brief, AppError> {
    read_brief(conn, event, build_brief)
}

fn read_brief(
    conn: &Connection,
    event: &CalEvent,
    build: impl Fn(&CalEvent, &[BriefNote], &[Commitment]) -> Brief,
) -> Result<Brief, AppError> {
    let today = queries::belgrade_today();
    let mut open = queries::list_commitments_in(conn, CommitmentTab::IOwe, today)?;
    open.extend(queries::list_commitments_in(conn, CommitmentTab::TheyOwe, today)?);
    Ok(build(event, &load_notes(conn)?, &open))
}

fn now_ts() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| i64::try_from(d.as_secs()).unwrap_or(i64::MAX))
}

// ---------- the background check ----------

/// Notification id -> event id, so a click opens the brief of that event.
static SENT: Mutex<Vec<(i32, String)>> = Mutex::new(Vec::new());
/// An event requested before the Meetings window existed. Outer `Some`: a request is waiting.
static PENDING: Mutex<Option<Option<String>>> = Mutex::new(None);

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
}

fn send_notification(app: &AppHandle, brief: &Brief, start_ts: i64) {
    let id = {
        let mut sent = lock(&SENT);
        let next = sent.last().map_or(0, |(id, _)| (id - NOTIFICATION_ID_BASE + 1) % NOTIFICATION_ID_SPAN);
        let id = NOTIFICATION_ID_BASE + next;
        sent.push((id, brief.event_id.clone()));
        if sent.len() > REMEMBERED_BRIEFS {
            sent.remove(0);
        }
        id
    };
    let shown = app
        .notification()
        .builder()
        .id(id)
        .title("Muninn")
        .body(notification_body(&brief.title, start_ts))
        .show();
    if let Err(e) = shown {
        eprintln!("brief notification not shown: {e}");
    }
}

/// A click on a brief notification opens the Brief pane for its event. Other notifications are
/// not ours (the prompt handler in `prompt.rs` ignores ours the same way).
fn on_notification_action(app: &AppHandle, performed: &ActionPerformed) {
    let Some(id) = performed.notification().map(|n| n.id()) else {
        return;
    };
    if !(NOTIFICATION_ID_BASE..NOTIFICATION_ID_BASE + NOTIFICATION_ID_SPAN).contains(&id) {
        return;
    }
    let event_id = lock(&SENT).iter().find(|(sent, _)| *sent == id).map(|(_, e)| e.clone());
    if let Err(e) = open_brief_window(app, event_id) {
        eprintln!("could not open the brief: {e}");
    }
}

fn check_once(app: &AppHandle, scheduler: &mut Scheduler) -> Result<(), AppError> {
    let state = app.state::<AppState>();
    if !state.settings_snapshot().pre_meeting_brief || calendar::authorization() != CalAuth::Authorized {
        return Ok(());
    }
    let now = now_ts();
    let events = calendar::fetch_events(now, now + LOOKAHEAD_SECS)?;
    if !events.iter().any(|e| looks_like_call(e) && in_brief_window(e, now)) {
        return Ok(());
    }
    let conn = queries::open_index(app)?;
    for (brief, start_ts) in scheduler.tick(&events, now, |event| brief_from_index(&conn, event)) {
        send_notification(app, &brief, start_ts);
    }
    Ok(())
}

/// Spawns the `brief` thread: a check every minute. Never stops on one bad round.
pub fn start(app: &AppHandle) {
    if let Err(e) = app.notification().on_action({
        let handle = app.clone();
        move |performed| on_notification_action(&handle, performed)
    }) {
        eprintln!("brief notification clicks not handled: {e}");
    }
    let app = app.clone();
    let spawned = std::thread::Builder::new().name("brief".to_owned()).spawn(move || {
        let mut scheduler = Scheduler::default();
        loop {
            let round = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| check_once(&app, &mut scheduler)));
            match round {
                Ok(Ok(())) => {}
                Ok(Err(e)) => eprintln!("pre-meeting brief: {e}"),
                Err(_) => eprintln!("pre-meeting brief: a check panicked; it keeps running"),
            }
            std::thread::sleep(CHECK_EVERY);
        }
    });
    if let Err(e) = spawned {
        eprintln!("pre-meeting brief not started: {e}");
    }
}

// ---------- commands ----------

/// Asks an open Meetings window to show the Brief pane.
#[derive(Debug, Clone, Serialize, Deserialize, Type, Event)]
pub struct BriefRequested {
    pub event_id: Option<String>,
}

#[derive(Debug, Clone, Serialize, Type)]
pub struct BriefRequest {
    /// `None`: the next upcoming call.
    pub event_id: Option<String>,
}

fn open_brief_window(app: &AppHandle, event_id: Option<String>) -> Result<(), AppError> {
    *lock(&PENDING) = Some(event_id.clone());
    windows::open(app, AppWindow::Meetings)?;
    // An open window listens for this; a new one reads the pending request at start.
    let _ = BriefRequested { event_id }.emit(app);
    Ok(())
}

/// Opens (or focuses) the Meetings window on the Brief pane.
#[tauri::command]
#[specta::specta]
pub fn open_brief(app: AppHandle, event_id: Option<String>) -> Result<(), AppError> {
    open_brief_window(&app, event_id)
}

/// The brief the Meetings window was asked for before it existed (cleared on read).
#[tauri::command]
#[specta::specta]
pub fn take_pending_brief() -> Option<BriefRequest> {
    lock(&PENDING).take().map(|event_id| BriefRequest { event_id })
}

/// The next call-like event, for the popover line. `None` when the brief is off, the calendar is
/// not connected, or nothing is coming up in the next 24 hours.
#[tauri::command]
#[specta::specta]
pub async fn next_brief_event(app: AppHandle) -> Result<Option<BriefEvent>, AppError> {
    if !app.state::<AppState>().settings_snapshot().pre_meeting_brief {
        return Ok(None);
    }
    blocking(move || {
        let now = now_ts();
        let events = calendar::fetch_events(now - NEXT_GRACE_SECS, now + NEXT_HORIZON_SECS)?;
        Ok(next_call(&events, now).map(|e| BriefEvent {
            event_id: e.id.clone(),
            title: e.title.clone(),
            start_iso: iso_of(e.start_ts),
        }))
    })
    .await
}

/// The calls in the next 7 days, for the Brief pane to pick from. Empty when the calendar is not
/// connected (the pane asks `calendar_status` to tell the two apart).
#[tauri::command]
#[specta::specta]
pub async fn upcoming_calls(app: AppHandle) -> Result<Vec<BriefEvent>, AppError> {
    if !app.state::<AppState>().settings_snapshot().pre_meeting_brief {
        return Ok(Vec::new());
    }
    blocking(move || {
        let now = now_ts();
        let events = calendar::fetch_events(now - NEXT_GRACE_SECS, now + UPCOMING_HORIZON_SECS)?;
        Ok(upcoming_calls_in(&events, now)
            .into_iter()
            .map(|e| BriefEvent { event_id: e.id.clone(), title: e.title.clone(), start_iso: iso_of(e.start_ts) })
            .collect())
    })
    .await
}

/// The brief for one event, or for the next call when `event_id` is `None`. `None` when the
/// calendar is not connected or the event is gone.
#[tauri::command]
#[specta::specta]
pub async fn get_brief(app: AppHandle, event_id: Option<String>) -> Result<Option<Brief>, AppError> {
    blocking(move || brief_for(&app, event_id)).await
}

/// The brief for one event, or for the next call when `event_id` is `None` (blocking: EventKit
/// and the index).
pub fn brief_for(app: &AppHandle, event_id: Option<String>) -> Result<Option<Brief>, AppError> {
    {
        let now = now_ts();
        let event = match &event_id {
            Some(id) => calendar::fetch_events(now - BY_ID_BEHIND_SECS, now + BY_ID_AHEAD_SECS)?
                .into_iter()
                .find(|e| &e.id == id),
            None => {
                let events = calendar::fetch_events(now - NEXT_GRACE_SECS, now + UPCOMING_HORIZON_SECS)?;
                next_call(&events, now).cloned()
            }
        };
        match event {
            Some(event) => Ok(Some(brief_from_index(&queries::open_index(app)?, &event)?)),
            None => Ok(None),
        }
    }
}

/// The brief live Huginn reads during a call (`build_live_brief`).
pub fn brief_for_live(app: &AppHandle, event_id: &str, user_name: &str) -> Result<Option<Brief>, AppError> {
    let now = now_ts();
    let event = calendar::fetch_events(now - BY_ID_BEHIND_SECS, now + BY_ID_AHEAD_SECS)?.into_iter().find(|e| e.id == event_id);
    let Some(event) = event else { return Ok(None) };
    read_brief(&queries::open_index(app)?, &event, |e, notes, open| build_live_brief(e, user_name, notes, open)).map(Some)
}

#[cfg(test)]
mod tests {
    use super::*;

    const NOW: i64 = 1_800_000_000;

    fn event(id: &str, title: &str, start_in: i64) -> CalEvent {
        CalEvent {
            id: id.to_owned(),
            title: title.to_owned(),
            start_ts: NOW + start_in,
            end_ts: NOW + start_in + 3600,
            location: None,
            url: Some("https://meet.google.com/abc-defg-hij".to_owned()),
            notes: None,
            all_day: false,
            attendees: Vec::new(),
        }
    }

    fn note(path: &str, title: &str, age_days: i64) -> BriefNote {
        BriefNote {
            path: path.to_owned(),
            title: title.to_owned(),
            date_iso: format!("d{age_days}"),
            date_ts: NOW - age_days * 86_400,
            own_title: true,
            people: Vec::new(),
            text: String::new(),
            questions: Vec::new(),
        }
    }

    fn action(path: &str, line: u32, text: &str) -> Commitment {
        Commitment {
            note_path: path.to_owned(),
            note_title: "t".to_owned(),
            note_date_iso: "d".to_owned(),
            line_no: line,
            text: text.to_owned(),
            owner: "me".to_owned(),
            owner_name: None,
            due_iso: None,
            overdue_days: None,
            done: false,
        }
    }

    fn paths(b: &Brief) -> Vec<&str> {
        b.notes.iter().map(|n| n.path.as_str()).collect()
    }

    // ----- matching -----

    #[test]
    fn notes_match_on_a_shared_title_word_newest_first_at_most_three() {
        let e = event("e", "Sync: Pripremi launch", 600);
        let notes = [
            note("old", "Pripremi launch plan", 30),
            note("other", "Frizer", 1),
            note("new", "Launch Pripremi.rs", 2),
            note("mid", "Pripremi cene", 10),
            note("oldest", "Pripremi", 90),
        ];
        let b = build_brief(&e, &notes, &[]);
        assert_eq!(paths(&b), ["new", "mid", "old"]);
    }

    #[test]
    fn stop_words_and_generic_titles_do_not_match() {
        // "Sastanak", "meeting" and "sync" are in half the titles; "the" and "za" are stop words.
        let e = event("e", "Sastanak za the Sync meeting", 600);
        let notes = [note("a", "Sastanak", 1), note("b", "Weekly sync meeting", 2), note("c", "Za the", 3)];
        assert!(build_brief(&e, &notes, &[]).is_empty());
    }

    #[test]
    fn title_words_ignore_case_serbian_letters_and_endings() {
        let e = event("e", "ŠTA JE SA PONUDOM ZA ĐORĐA", 600);
        let notes = [note("a", "sta cemo sa ponudom", 1), note("b", "Dorda i cene", 2), note("c", "Ponude", 3)];
        let b = build_brief(&e, &notes, &[]);
        // "ponudom"/"ponuda"/"ponude" are one word; "đorđa" folds to "dorda".
        assert_eq!(paths(&b), ["a", "b", "c"]);
        assert!(same_word("ponudu", "ponuda"));
        assert!(!same_word("ponuda", "pozicija"));
        assert!(!same_word("cena", "cene"), "under 5 letters needs equality");
    }

    #[test]
    fn an_attendee_first_name_matches_people_and_the_text() {
        let mut e = event("e", "Pozdrav", 600);
        e.attendees = vec!["Nevena Petrović".to_owned(), "milan@firma.rs".to_owned()];
        let mut by_people = note("people", "Nešto drugo", 5);
        by_people.people = vec!["Ja".to_owned(), "NEVENA Jovanović".to_owned()];
        let mut by_text = note("text", "Treće", 1);
        by_text.text = "Pričali smo sa Nevenom o cenama.".to_owned();
        let mut none = note("none", "Četvrto", 2);
        none.text = "Neven je bio tu, i marketing.".to_owned();
        let b = build_brief(&e, &[by_people, by_text, none], &[]);
        assert_eq!(paths(&b), ["text", "people"]);
    }

    #[test]
    fn a_short_first_name_must_match_exactly_and_an_email_is_no_name() {
        assert_eq!(first_name("Đorđe Marković"), Some("dorde".to_owned()));
        assert_eq!(first_name("Al Bundy"), None, "under 3 letters");
        assert_eq!(first_name("djole@example.com"), None);
        assert_eq!(first_name("Oni"), None, "a stop word");
        assert!(is_name_word("markom", "marko"));
        assert!(!is_name_word("marketing", "marko"));
        assert!(is_name_word("mila", "mila"));
        assert!(!is_name_word("milana", "mila"), "4-letter names match exactly");
    }

    #[test]
    fn commitments_come_from_related_notes_or_mention_an_attendee_max_eight() {
        let mut e = event("e", "Pripremi launch", 600);
        e.attendees = vec!["Nevena".to_owned()];
        let notes = [note("n1", "Pripremi launch", 1)];
        let mut open = vec![
            action("n1", 1, "poslati ponudu"),
            action("elsewhere", 1, "pitati Nevenu za račun"),
            action("elsewhere", 2, "kupiti kafu"),
        ];
        let mut done = action("n1", 9, "završeno");
        done.done = true;
        open.push(done);
        let b = build_brief(&e, &notes, &open);
        let texts: Vec<&str> = b.commitments.iter().map(|c| c.text.as_str()).collect();
        assert_eq!(texts, ["poslati ponudu", "pitati Nevenu za račun"]);

        let many: Vec<Commitment> = (0..12).map(|i| action("n1", i, "x")).collect();
        assert_eq!(build_brief(&e, &notes, &many).commitments.len(), 8);
    }

    #[test]
    fn questions_come_from_the_newest_related_note_max_five() {
        let e = event("e", "Pripremi launch", 600);
        let mut newest = note("new", "Pripremi", 1);
        newest.questions = (1..=7).map(|i| format!("Pitanje {i}?")).collect();
        let mut older = note("old", "Pripremi", 9);
        older.questions = vec!["Staro?".to_owned()];
        let b = build_brief(&e, &[older, newest], &[]);
        assert_eq!(b.questions.len(), 5);
        assert_eq!(b.questions[0], "Pitanje 1?");
    }

    #[test]
    fn open_questions_reads_only_its_section() {
        let md = "## Sažetak\n\nTekst?\n\n## Otvorena pitanja\n\n- Ko plaća? <!--L:2-->\n* Kada ide?\n\n## Follow-up mejl\n\n- Nije pitanje";
        assert_eq!(open_questions(md), ["Ko plaća?", "Kada ide?"]);
        assert!(open_questions("## Otvorena pitanja\n\nNema.\n").is_empty());
        assert!(open_questions("## Sažetak\nX").is_empty());
    }

    // ----- window, once per event, nothing to show -----

    #[test]
    fn the_window_is_nine_to_eleven_minutes_before_the_start() {
        let at = |secs: i64| in_brief_window(&event("e", "x", secs), NOW);
        assert!(!at(9 * 60 - 1));
        assert!(at(9 * 60));
        assert!(at(10 * 60));
        assert!(at(11 * 60));
        assert!(!at(11 * 60 + 1));
        assert!(!at(-60), "already started");
    }

    #[test]
    fn only_call_like_events_are_briefed() {
        let online = event("a", "x", 600);
        let mut guests = event("b", "x", 600);
        guests.url = None;
        guests.attendees = vec!["Nevena".to_owned()];
        let mut alone = event("c", "x", 600);
        alone.url = None;
        let mut all_day = event("d", "x", 600);
        all_day.all_day = true;
        all_day.attendees = vec!["Nevena".to_owned()];
        assert!(looks_like_call(&online));
        assert!(looks_like_call(&guests));
        assert!(!looks_like_call(&alone));
        assert!(!looks_like_call(&all_day));
    }

    fn full_brief(e: &CalEvent) -> Result<Brief, AppError> {
        Ok(build_brief(e, &[note("n", &e.title, 1)], &[]))
    }

    #[test]
    fn an_event_is_briefed_once_however_many_checks_land_in_the_window() {
        let events = [event("e", "Pripremi launch", 10 * 60)];
        let mut s = Scheduler::default();
        // Checks one minute apart while the event is 11, 10 and 9 minutes away, then 8.
        let mut sent = 0;
        for minute in [0, 60, 120, 180] {
            sent += s.tick(&events, NOW + minute, full_brief).len();
        }
        assert_eq!(sent, 1);
    }

    #[test]
    fn nothing_to_show_sends_nothing_and_is_not_retried() {
        let events = [event("e", "Pripremi launch", 10 * 60)];
        let mut s = Scheduler::default();
        let mut builds = 0;
        let mut empty = |e: &CalEvent| {
            builds += 1;
            Ok(build_brief(e, &[], &[]))
        };
        assert!(s.tick(&events, NOW, &mut empty).is_empty());
        assert!(s.tick(&events, NOW + 60, &mut empty).is_empty());
        assert_eq!(builds, 1);
    }

    #[test]
    fn a_failed_build_is_tried_again_on_the_next_check() {
        let events = [event("e", "Pripremi launch", 10 * 60)];
        let mut s = Scheduler::default();
        let failing = |_: &CalEvent| Err(AppError::Internal { message: "index locked".to_owned() });
        assert!(s.tick(&events, NOW, failing).is_empty());
        assert_eq!(s.tick(&events, NOW + 60, full_brief).len(), 1);
    }

    #[test]
    fn events_outside_the_window_or_not_calls_are_not_built() {
        let mut s = Scheduler::default();
        let mut alone = event("alone", "x", 600);
        alone.url = None;
        let events = [event("far", "x", 3600), event("past", "x", -600), alone];
        let mut builds = 0;
        let out = s.tick(&events, NOW, |e| {
            builds += 1;
            full_brief(e)
        });
        assert!(out.is_empty());
        assert_eq!(builds, 0);
    }

    #[test]
    fn a_commitment_alone_is_worth_a_notification() {
        let mut e = event("e", "Pozdrav", 600);
        e.attendees = vec!["Nevena".to_owned()];
        let b = build_brief(&e, &[], &[action("x", 1, "javiti Neveni cenu")]);
        assert!(!b.is_empty());
        assert!(b.notes.is_empty());
    }

    #[test]
    fn the_notification_names_the_event_and_its_belgrade_time() {
        // 2027-01-15 08:30:00 UTC is 09:30 in Belgrade (CET, UTC+1).
        let ts = Belgrade.with_ymd_and_hms(2027, 1, 15, 9, 30, 0).unwrap().timestamp();
        assert_eq!(notification_body("Pripremi launch", ts), "Brief: Pripremi launch (u 09:30)");
    }

    #[test]
    fn upcoming_calls_are_calls_only_earliest_first_and_capped() {
        let mut alone = event("alone", "x", 60);
        alone.url = None;
        let mut events = vec![event("b", "x", 3 * 86_400), alone, event("a", "x", 1800), event("gone", "x", -3600)];
        let ids: Vec<&str> = upcoming_calls_in(&events, NOW).iter().map(|e| e.id.as_str()).collect();
        assert_eq!(ids, ["a", "b"], "no solo events, nothing already over");
        events.extend((0..20).map(|i| event(&format!("e{i}"), "x", 7200 + i)));
        assert_eq!(upcoming_calls_in(&events, NOW).len(), UPCOMING_MAX);
    }

    #[test]
    fn next_call_skips_alone_events_and_takes_the_earliest() {
        let mut alone = event("alone", "x", 60);
        alone.url = None;
        let events = [event("later", "x", 7200), alone, event("soon", "x", 1800), event("gone", "x", -3600)];
        assert_eq!(next_call(&events, NOW).map(|e| e.id.as_str()), Some("soon"));
        // One that started 2 minutes ago is still "next"; one that started 6 minutes ago is not.
        assert_eq!(next_call(&[event("run", "x", -120)], NOW).map(|e| e.id.as_str()), Some("run"));
        assert!(next_call(&[event("run", "x", -360)], NOW).is_none());
    }

    // ----- the index loader -----

    #[test]
    fn the_loader_reads_meetings_with_their_open_questions() {
        let dir = std::env::temp_dir().join(format!("muninn-brief-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("2026-11-20 1000 Pripremi launch.md");
        std::fs::write(
            &file,
            "---\nmuninn: 1\nsource: muninn\nkind: meeting\nid: 2026-11-20-1000-pripremi-launch\n\
date: 2026-11-20T10:00:00+01:00\ntitle: Pripremi launch\nduration_min: 30\nmode: online\n\
people: [Ja, Nevena Petrović]\nproject: null\nlanguage: sr\nsummary_engine: claude\nconsent: unknown\n\
consent_at: null\naudio_deleted: false\nurl: null\n---\n\n## Sažetak\n\nPričali o launch-u.\n\n\
## Akcije\n\n- [ ] Ja: poslati ponudu\n\n## Otvorena pitanja\n\n- Ko plaća domen?\n\n\
> [!note]- Transkript\n> **Nevena** [00:01]: Zdravo\n",
        )
        .unwrap();
        let conn = crate::index::open_in_memory().unwrap();
        crate::index::reindex(&conn, &dir).unwrap();
        let notes = load_notes(&conn).unwrap();
        assert_eq!(notes.len(), 1);
        assert_eq!(notes[0].questions, ["Ko plaća domen?"]);
        assert!(notes[0].people.contains(&"Nevena Petrović".to_owned()));
        let mut e = event("e", "Pripremi", 600);
        e.attendees = vec!["Nevena".to_owned()];
        let b = brief_from_index(&conn, &e).unwrap();
        assert_eq!(b.notes.len(), 1);
        assert_eq!(b.commitments.len(), 1);
        assert_eq!(b.questions, ["Ko plaća domen?"]);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_live_call_gets_past_notes_by_full_name_or_the_same_title_only() {
        let mut e = event("e", "Marko, ponuda 2", 0);
        e.attendees = vec!["Marko Ilić".to_owned(), "Ana".to_owned(), "Djole Marković".to_owned()];
        let with = |path: &str, title: &str, age: i64, people: &[&str]| {
            let mut n = note(path, title, age);
            n.people = people.iter().map(|p| (*p).to_owned()).collect();
            n
        };
        let mut other = with("other", "Marko sastanak", 2, &["Marko", "Ana"]);
        other.text = "Marko plaća 400 evra".to_owned();
        let notes = [
            with("met", "Dogovor", 1, &["Marko Ilić"]),
            other,
            with("word", "Ponuda za sajt", 3, &[]),
            with("recurring", "Marko - Ponuda 1", 4, &[]),
            with("mine", "Djole i Ana", 5, &["Djole Marković"]),
        ];
        let open = [action("other", 1, "Marko šalje ugovor"), action("met", 2, "poslati cenu")];
        let paths = |b: &Brief| b.notes.iter().map(|n| n.path.clone()).collect::<Vec<_>>();
        let live = build_live_brief(&e, "Djole", &notes, &open);
        assert_eq!(paths(&live), ["met", "recurring"]);
        assert_eq!(live.commitments.iter().map(|c| c.note_path.as_str()).collect::<Vec<_>>(), ["met"]);
        assert_eq!(paths(&build_brief(&e, &notes, &open)), ["met", "other", "word"], "the brief you read yourself is as before");
    }

    #[test]
    fn a_name_in_the_title_opens_no_past_notes_in_a_live_call_however_the_guest_is_listed() {
        let notes = [note("a", "Marko, drugi klijent", 1), note("b", "Djole / Marko", 2), note("c", "Sastanak", 3)];
        for guests in [vec![], vec!["marko@firma.rs"], vec!["markopetrovic@firma.rs"], vec!["mpetrovic@firma.rs"], vec!["Marko"]] {
            for title in ["Sync with Marko", "Marko Petrović", "Djole / Ana", "Sastanak"] {
                let mut e = event("e", title, 0);
                e.attendees = guests.iter().map(|g| (*g).to_owned()).collect();
                assert!(build_live_brief(&e, "Djole", &notes, &[]).notes.is_empty(), "{title} {guests:?}");
            }
        }
    }

    #[test]
    fn a_title_huginn_made_up_never_opens_a_note_in_a_live_call() {
        let e = event("e", "Rok i cena", 0);
        let typed = note("typed", "Rok i cena", 1);
        let made_up = BriefNote { own_title: false, ..note("made-up", "Rok i cena", 2) };
        let mut met = BriefNote { own_title: false, ..note("met", "Nešto treće", 3) };
        met.people = vec!["Marko Ilić".to_owned()];
        let paths = |b: Brief| b.notes.into_iter().map(|n| n.path).collect::<Vec<_>>();
        let notes = [typed, made_up, met];
        assert_eq!(paths(build_live_brief(&e, "Djole", &notes, &[])), ["typed"]);
        let with_guest = CalEvent { attendees: vec!["Marko Ilić".to_owned()], ..e };
        assert_eq!(paths(build_live_brief(&with_guest, "Djole", &notes, &[])), ["typed", "met"], "a guest's full name still counts");
    }

    #[test]
    fn the_index_tells_a_made_up_title_from_a_typed_one() {
        let dir = std::env::temp_dir().join(format!("muninn-brief-title-by-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let conn = crate::index::open(&dir.join("index.sqlite")).unwrap();
        let started = chrono::DateTime::parse_from_rfc3339("2026-12-20T10:00:00+01:00").unwrap();
        for (title, by) in [("Rok i cena", Some("huginn")), ("Ponuda za sajt", None)] {
            let mut meta = crate::notes::NoteMeta::meeting(title, started, 5, "sr", Some("claude"), false);
            meta.title_by = by.map(str::to_owned);
            let path = crate::notes::write_note(&dir, started, &meta, "## Sažetak\n\nx", "[00:00] Ja: a").unwrap();
            crate::index::reindex_file(&conn, &path).unwrap();
        }
        let own = |title: &str| load_notes(&conn).unwrap().into_iter().find(|n| n.title == title).unwrap().own_title;
        assert!(!own("Rok i cena"));
        assert!(own("Ponuda za sajt"));
        std::fs::remove_file(dir.join("2026-12-20 1000 Ponuda za sajt.md")).unwrap();
        assert!(!own("Ponuda za sajt"), "a file that cannot be read is not trusted");
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
