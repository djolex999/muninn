//! Huginn on demand during a call (⌘⇧J or the notepad button): gathers what Huginn may see,
//! asks Claude once, and reports the answer and the call's running cost to every open window.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;

use serde::{Deserialize, Serialize};
use specta::Type;
use tauri::{AppHandle, Manager};
use tauri_specta::Event;

use crate::capture::session::SessionKind;
use crate::error::AppError;
use crate::huginn::{self, ChatRole, ChatTurn, LiveAnswer, LiveContext, LiveItem};
use crate::keychain;
use crate::state::AppState;

/// How much of each brief note's summary Huginn reads.
const BRIEF_SUMMARY_CHARS: usize = 600;
/// How much of the live transcript Huginn reads on a press.
const LAST_MINUTES: u32 = 5;
/// A chat question can point further back ("what did he offer earlier?").
const CHAT_MINUTES: u32 = 10;
/// Chat turns kept for the window.
pub const KEEP_CHAT: usize = 60;
/// Huginn looks on his own only when at least this much new talk came in since his last look.
pub const NUDGE_MIN_WORDS: usize = 30;
/// The window asks every `NUDGE_TICK_MS`; outside an interview Huginn still looks at most this often.
pub const NUDGE_EVERY_MS: u32 = 90_000;
/// In an interview, at most one answer this often (M30).
pub const INTERVIEW_GAP_MS: u32 = 20_000;

/// Sent when a press starts (`thinking`), ends with an answer, or fails, so the notepad shows it
/// whether the press came from the shortcut or the button.
#[derive(Debug, Clone, Serialize, Deserialize, Type, Event)]
pub struct LiveHuginn {
    pub thinking: bool,
    pub answer: Option<LiveAnswer>,
    pub error: Option<String>,
    pub presses: u32,
    /// Estimated, from the token counts Claude reports and the model's list price.
    pub cost_usd: f64,
}

/// How many Huginn items a reopened notepad gets back.
pub const KEEP_ITEMS: usize = 20;

/// What a notepad opened mid-call restores: the answers so far (newest first) and the cost.
#[derive(Debug, Clone, Serialize, Deserialize, Type)]
pub struct LiveHuginnState {
    pub items: Vec<LiveItem>,
    pub presses: u32,
    pub cost_usd: f64,
    /// False when the latest answer came from the brief and notes only.
    pub transcript_available: bool,
}

/// The Huginn chat window's state: the conversation so far, what is being answered, the cost.
#[derive(Debug, Clone, Serialize, Deserialize, Type, Event)]
pub struct LiveChat {
    pub turns: Vec<ChatTurn>,
    /// The message being answered now (shown greyed until the answer lands).
    pub pending: Option<String>,
    pub error: Option<String>,
    /// What Huginn has written so far of an answer still being streamed (replaced by the turn
    /// when it lands, or dropped when he ends up staying quiet).
    pub streaming: Option<String>,
    /// All of Huginn this recording (cards and chat), estimated.
    pub cost_usd: f64,
}

/// The Huginn window's two switches for the fast lanes, per recording (spec 2026-12-17).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct LiveToggles {
    /// Answer the other side's questions in any call (interviews always do).
    pub answer_questions: bool,
    /// Note requests and promises aimed at the user as leads for after the call.
    pub catch_asks: bool,
}

/// What the invited people add to a call: one line each, and the paths of every meeting they were
/// in (the only past notes a live search may read).
#[derive(Debug, Clone, Default)]
struct PeopleScope {
    invited: Vec<String>,
    lines: String,
    paths: std::collections::HashSet<String>,
}

#[derive(Debug, Default)]
struct Kept {
    items: Vec<LiveItem>,
    chat: Vec<ChatTurn>,
    /// What Huginn said on his own in a general look, or caught as an ask in the fast lane (never an
    /// answer or an interview hint): kept after the call as leads for the suggestions step. Apart
    /// from `chat`, so chat trimming never drops one.
    nudge_leads: Vec<huginn::NudgeNote>,
    /// The half-written answer of the fast lane that is streaming now.
    streaming: Option<String>,
    /// The chat question being answered now, kept so a streamed chunk's event does not wipe it.
    pending_chat: Option<String>,
    /// When the calendar event of this meeting ends (unix seconds): `None` not looked up yet,
    /// `Some(None)` looked up, no event. Looked up again near the end (it may have been extended).
    event_end_ts: Option<Option<i64>>,
    /// When (unix seconds) the event end was last looked up successfully.
    event_looked_at: i64,
    /// The wrap-up was given (once per recording).
    wrapped_up: bool,
    /// Wrap-up attempts so far: a failed one is tried once more on a later tick.
    wrap_up_tries: u8,
    /// The invited people's lines and meeting paths, computed once per recording (the names are
    /// fixed for it; this is keyed by them in case the invite is read late).
    people: Option<PeopleScope>,
    /// Auto is on in the Huginn window (the window tells Rust; a new recording starts off).
    auto: bool,
    /// The two per-call switches in the Huginn window (default off, cleared by `reset`).
    toggles: LiveToggles,
    /// Start of the newest line the fast lanes have looked at. Apart from `nudged_until_ms`, which
    /// is how the general look counts its 30 new words: sharing it would starve that look.
    fast_until_ms: u32,
    /// Start of the newest live line Huginn has already looked at on his own.
    nudged_until_ms: u32,
    /// Session time of Huginn's last look on his own (general mode: one per `NUDGE_EVERY_MS`).
    last_look_ms: Option<u32>,
    /// Interview mode: when the last answer was asked for, and for which words (normalized).
    last_hint_ms: Option<u32>,
    last_hint_words: String,
    /// Bumped per recording: an answer still in flight from the last one is dropped (review C2).
    generation: u64,
    presses: u32,
    input_tokens: u64,
    output_tokens: u64,
    transcript_available: bool,
    /// The reference text was pasted or edited during this recording.
    reference_touched: bool,
}

/// On-demand state kept in `AppState` for the recording that runs now (RAM only).
#[derive(Default)]
pub struct LiveAsk {
    in_flight: AtomicBool,
    chat_in_flight: AtomicBool,
    /// Auto has its own flag, so a message typed while Huginn looks on his own is not refused
    /// (review C1).
    nudge_in_flight: AtomicBool,
    kept: Mutex<Kept>,
}

impl LiveAsk {
    fn kept(&self) -> std::sync::MutexGuard<'_, Kept> {
        self.kept.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// A new meeting recording starts with no answers and no cost.
    pub fn reset(&self) {
        let mut k = self.kept();
        let generation = k.generation.wrapping_add(1);
        *k = Kept { generation, ..Kept::default() };
    }

    /// The user pasted or edited the reference during this recording.
    pub fn touch_reference(&self) {
        self.kept().reference_touched = true;
    }

    /// The saved reference text goes to Huginn only in an interview, or when it was edited during
    /// this recording. Otherwise last week's CV would show up in an unrelated call.
    fn reference_applies(&self, title: &str) -> bool {
        huginn::pick_template(title) == huginn::Template::Interview || self.kept().reference_touched
    }

    /// The recording this state belongs to now; pass it back to `record_*`.
    pub fn generation(&self) -> u64 {
        self.kept().generation
    }

    /// Counts one answered press and keeps its items, newest first.
    pub fn record(&self, a: &LiveAnswer) {
        let mut k = self.kept();
        k.presses += 1;
        k.input_tokens += u64::from(a.input_tokens);
        k.output_tokens += u64::from(a.output_tokens);
        k.transcript_available = a.transcript_available;
        let mut items = a.items.clone();
        items.append(&mut k.items);
        items.truncate(KEEP_ITEMS);
        k.items = items;
    }

    /// Keeps one answered chat exchange and its cost.
    pub fn record_chat(&self, generation: u64, question: ChatTurn, answer: ChatTurn, input_tokens: u32, output_tokens: u32) {
        let mut k = self.kept();
        if k.generation != generation {
            return;
        }
        k.input_tokens += u64::from(input_tokens);
        k.output_tokens += u64::from(output_tokens);
        k.chat.push(question);
        k.chat.push(answer);
        let extra = k.chat.len().saturating_sub(KEEP_CHAT);
        k.chat.drain(..extra);
    }

    /// Keeps what Huginn said on his own (`None`: he stayed quiet) and its cost.
    /// `lead`: a general look, whose words may be a commitment worth proposing after the call.
    fn record_nudge(&self, generation: u64, said: Option<ChatTurn>, lead: bool, input_tokens: u32, output_tokens: u32, looked_until_ms: u32) {
        let mut k = self.kept();
        if k.generation != generation {
            return;
        }
        k.input_tokens += u64::from(input_tokens);
        k.output_tokens += u64::from(output_tokens);
        k.streaming = None;
        k.nudged_until_ms = k.nudged_until_ms.max(looked_until_ms);
        if let Some(t) = said {
            if lead && k.nudge_leads.len() < huginn::NUDGE_LEADS_MAX {
                k.nudge_leads.push(huginn::NudgeNote { text: t.text.clone(), at_ms: t.at_ms });
            }
            k.chat.push(t);
            let extra = k.chat.len().saturating_sub(KEEP_CHAT);
            k.chat.drain(..extra);
        }
    }

    /// Whether a general (non-interview) look may run at `now_ms`; records it when it may.
    fn general_look_due(&self, now_ms: u32) -> bool {
        let mut k = self.kept();
        if k.last_look_ms.is_some_and(|t| now_ms < t.saturating_add(NUDGE_EVERY_MS)) {
            return false;
        }
        k.last_look_ms = Some(now_ms);
        true
    }

    /// Interview and fast lanes: whether an answer for `words` may be asked for at `now_ms` (one per
    /// `INTERVIEW_GAP_MS`, never twice for the same words); records it when it may.
    fn hint_due(&self, now_ms: u32, words: &str) -> bool {
        let norm = normalize_words(words);
        let mut k = self.kept();
        if norm.is_empty() || norm == k.last_hint_words {
            return false;
        }
        if k.last_hint_ms.is_some_and(|t| now_ms < t.saturating_add(INTERVIEW_GAP_MS)) {
            return false;
        }
        k.last_hint_ms = Some(now_ms);
        k.last_hint_words = norm;
        true
    }

    /// Moves the "seen until" mark without a model call (their new words held no question).
    fn mark_seen(&self, generation: u64, until_ms: u32) {
        let mut k = self.kept();
        if k.generation == generation {
            k.nudged_until_ms = k.nudged_until_ms.max(until_ms);
        }
    }

    fn nudged_until_ms(&self) -> u32 {
        self.kept().nudged_until_ms
    }

    fn event_end(&self) -> (Option<Option<i64>>, i64) {
        let k = self.kept();
        (k.event_end_ts, k.event_looked_at)
    }

    fn set_event_end(&self, generation: u64, end_ts: Option<i64>, looked_at: i64) {
        let mut k = self.kept();
        if k.generation == generation {
            k.event_end_ts = Some(end_ts);
            k.event_looked_at = looked_at;
        }
    }

    /// True while the wrap-up is still mine to give: not given yet and tried fewer than twice.
    /// Counts the attempt.
    fn claim_wrap_up(&self, generation: u64) -> bool {
        let mut k = self.kept();
        if k.generation != generation || k.wrapped_up || k.wrap_up_tries >= WRAP_UP_TRIES {
            return false;
        }
        k.wrap_up_tries += 1;
        true
    }

    /// The wrap-up went through (even if it had nothing to say): no more attempts.
    fn wrap_up_done(&self, generation: u64) {
        let mut k = self.kept();
        if k.generation == generation {
            k.wrapped_up = true;
        }
    }

    /// The people scope of this recording, when it was computed for exactly these invited names.
    fn people_scope(&self, invited: &[String]) -> Option<(String, std::collections::HashSet<String>)> {
        self.kept().people.as_ref().filter(|p| p.invited == invited).map(|p| (p.lines.clone(), p.paths.clone()))
    }

    fn set_people_scope(&self, generation: u64, invited: &[String], lines: String, paths: std::collections::HashSet<String>) {
        let mut k = self.kept();
        if k.generation == generation {
            k.people = Some(PeopleScope { invited: invited.to_vec(), lines, paths });
        }
    }

    pub fn auto(&self) -> bool {
        self.kept().auto
    }

    pub fn set_auto(&self, on: bool) {
        self.kept().auto = on;
    }

    fn set_pending_chat(&self, text: Option<String>) {
        self.kept().pending_chat = text;
    }

    /// The window's state with the chat question still being answered, for events that are about
    /// something else (a streamed chunk) and must not wipe it.
    pub fn chat_state_now(&self, model: &str) -> LiveChat {
        let pending = self.kept().pending_chat.clone();
        self.chat_state(model, pending, None)
    }

    pub fn toggles(&self) -> LiveToggles {
        self.kept().toggles
    }

    pub fn set_toggles(&self, toggles: LiveToggles) {
        self.kept().toggles = toggles;
    }

    fn fast_until_ms(&self) -> u32 {
        self.kept().fast_until_ms
    }

    /// An answer was asked for by hand: the gap and the same-words check start from now.
    fn note_hint(&self, generation: u64, now_ms: u32, words: &str) {
        let mut k = self.kept();
        if k.generation == generation {
            k.last_hint_ms = Some(now_ms);
            k.last_hint_words = normalize_words(words);
        }
    }

    /// Keeps the half-written answer being streamed (`None`: nothing is streaming now).
    fn set_streaming(&self, generation: u64, text: Option<String>) {
        let mut k = self.kept();
        if k.generation == generation {
            k.streaming = text;
        }
    }

    /// A call failed: its words and its gap are free again, so the next tick asks once more.
    fn forget_hint(&self, generation: u64) {
        let mut k = self.kept();
        if k.generation == generation {
            k.last_hint_ms = None;
            k.last_hint_words.clear();
        }
    }

    /// Moves the fast lanes' "seen until" mark; a late call from the last recording is ignored.
    fn mark_fast_seen(&self, generation: u64, until_ms: u32) {
        let mut k = self.kept();
        if k.generation == generation {
            k.fast_until_ms = k.fast_until_ms.max(until_ms);
        }
    }

    /// The general-mode nudges and caught asks of this recording, for saving with its note.
    pub fn nudge_leads(&self) -> Vec<huginn::NudgeNote> {
        self.kept().nudge_leads.clone()
    }

    pub fn chat_history(&self) -> Vec<ChatTurn> {
        self.kept().chat.clone()
    }

    pub fn chat_state(&self, model: &str, pending: Option<String>, error: Option<String>) -> LiveChat {
        let k = self.kept();
        LiveChat {
            turns: k.chat.clone(),
            pending,
            error,
            streaming: k.streaming.clone(),
            cost_usd: huginn::live_cost_usd(model, k.input_tokens, k.output_tokens),
        }
    }

    pub fn snapshot(&self, model: &str) -> LiveHuginnState {
        let k = self.kept();
        LiveHuginnState {
            items: k.items.clone(),
            presses: k.presses,
            cost_usd: huginn::live_cost_usd(model, k.input_tokens, k.output_tokens),
            transcript_available: k.transcript_available || k.presses == 0,
        }
    }
}

/// Held while one press is being answered; a second press meanwhile is refused.
pub struct InFlight<'a>(&'a AtomicBool);

impl<'a> InFlight<'a> {
    pub fn begin(flag: &'a AtomicBool) -> Option<Self> {
        flag.compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst).ok().map(|_| Self(flag))
    }
}

impl Drop for InFlight<'_> {
    fn drop(&mut self) {
        self.0.store(false, Ordering::SeqCst);
    }
}

fn lock_err<T>(_: T) -> AppError {
    AppError::Internal { message: "state lock poisoned".to_owned() }
}

fn report(app: &AppHandle, ev: LiveHuginn) {
    if let Err(e) = ev.emit(app) {
        eprintln!("live Huginn event: {e}");
    }
}

/// Everything Huginn may see for this press.
fn gather(app: &AppHandle, wants_catch_up: bool, minutes: u32) -> Result<LiveContext, AppError> {
    let state = app.state::<AppState>();
    let settings = state.settings_snapshot();
    let (title, session_id) = {
        let rec = state.recording.lock().map_err(lock_err)?;
        let active = rec.as_ref().filter(|a| a.kind() == SessionKind::Meeting).ok_or(AppError::NotRecording)?;
        (active.title().to_owned(), active.id())
    };
    let (elapsed_ms, notepad) = state.with_notepad(|pad, now_ms| Ok((now_ms, pad.lines().to_vec())))?;
    let (lines, live_on) = match state.live.lock().map_err(lock_err)?.as_ref() {
        Some(h) => (h.buffer().last_minutes(elapsed_ms, minutes), true),
        None => (Vec::new(), false),
    };
    let brief = match crate::controller::peek_event(session_id) {
        Some(event_id) if settings.pre_meeting_brief => crate::brief::brief_for(app, Some(event_id)).unwrap_or_else(|e| {
            eprintln!("live Huginn: brief not read: {e}");
            None
        }),
        _ => None,
    };
    let invited = without_self(crate::controller::peek_invited(session_id), &settings.user_name);
    // With the brief switched off no past note goes into a call: not the summaries, not the people.
    let people_lines = if settings.pre_meeting_brief {
        people_of_this_call(app, &invited, brief.as_ref(), state.live_ask.generation()).0
    } else {
        String::new()
    };
    let knowledge = join_knowledge(&brief.as_ref().map(|b| brief_knowledge(app, b)).unwrap_or_default(), &people_lines);
    let ctx = LiveContext {
        elapsed_ms,
        title,
        invited,
        brief,
        notepad,
        lines,
        transcript_available: live_on && !state.pipeline.is_busy(),
        wants_catch_up,
        knowledge,
    };
    Ok(ctx)
}

/// What the brief's related notes say, a few lines each, so Huginn knows what was agreed last time
/// and not only the titles.
fn brief_knowledge(app: &AppHandle, brief: &crate::brief::Brief) -> String {
    if brief.notes.is_empty() {
        return String::new();
    }
    let Ok(conn) = crate::queries::open_index(app) else {
        return String::new();
    };
    brief
        .notes
        .iter()
        .filter_map(|n| {
            let summary = crate::map::summary_of(&conn, &n.path).ok()?;
            let summary: String = summary.trim().chars().take(BRIEF_SUMMARY_CHARS).collect();
            (!summary.is_empty()).then(|| format!("{} ({}): {summary}", n.title, n.date_iso.get(..10).unwrap_or(&n.date_iso)))
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// Drops your own name from the invited list: some calendar feeds (Outlook ICS) keep you as an
/// attendee, and "you" matches every meeting you were ever in. Needs `user_name` to be set.
fn without_self(invited: Vec<String>, user_name: &str) -> Vec<String> {
    let me = crate::index::person_key(user_name);
    if me.is_empty() {
        return invited;
    }
    invited.into_iter().filter(|n| crate::index::person_key(n) != me).collect()
}

/// A person's view cut down to what belongs to this person's own meetings: an open action or
/// question counts only when its note is one of them. (`person_in` also matches an owner by
/// first name in any note, which could be another client's.)
fn scoped_to_meetings(mut view: crate::queries::PersonView) -> crate::queries::PersonView {
    let paths: std::collections::HashSet<String> = view.meetings.iter().map(|m| m.path.clone()).collect();
    view.their_actions.retain(|c| paths.contains(&c.note_path));
    view.my_actions.retain(|c| paths.contains(&c.note_path));
    view.questions.retain(|q| paths.contains(&q.note_path));
    view
}

/// One line about a person for the live context: when we last met and what is open from those
/// meetings. Items the brief already lists are skipped. `None` when nothing is left.
fn person_line(view: &crate::queries::PersonView, brief: Option<&crate::brief::Brief>) -> Option<String> {
    const MAX_ITEMS: usize = 3;
    const MAX_ITEM_CHARS: usize = 100;
    let cut = |t: &str| -> String { t.chars().take(MAX_ITEM_CHARS).collect() };
    let in_brief = |c: &crate::queries::Commitment| {
        brief.is_some_and(|b| b.commitments.iter().any(|x| x.note_path == c.note_path && x.line_no == c.line_no))
    };
    let mine: Vec<String> = view.my_actions.iter().filter(|c| !in_brief(c)).take(MAX_ITEMS).map(|c| cut(&c.text)).collect();
    let theirs: Vec<String> = view
        .their_actions
        .iter()
        .filter(|c| !in_brief(c))
        .take(MAX_ITEMS)
        .map(|c| match &c.due_iso {
            Some(d) => format!("{} (rok {d})", cut(&c.text)),
            None => cut(&c.text),
        })
        .collect();
    let question = view.questions.iter().find(|q| !brief.is_some_and(|b| b.questions.contains(&q.text)));
    let mut parts: Vec<String> = Vec::new();
    if let Some(m) = view.meetings.first() {
        parts.push(format!("last met {} ({}).", m.date_iso.get(..10).unwrap_or(&m.date_iso), cut(&m.title)));
    }
    if !mine.is_empty() {
        parts.push(format!("My open items from meetings with them: {}.", mine.join("; ")));
    }
    if !theirs.is_empty() {
        parts.push(format!("They owe me: {}.", theirs.join("; ")));
    }
    if let Some(q) = question {
        parts.push(format!("Open question: {}", cut(&q.text)));
    }
    (!parts.is_empty()).then(|| format!("{}: {}", view.name, parts.join(" ")))
}

/// What the invited people add to this call, computed once per recording (the names are fixed for
/// it): one line each for the first four, and the paths of every meeting any of them was in.
/// With no names there is nothing, so nothing is searched either.
fn people_of_this_call(
    app: &AppHandle,
    invited: &[String],
    brief: Option<&crate::brief::Brief>,
    generation: u64,
) -> (String, std::collections::HashSet<String>) {
    const MAX_LINES: usize = 4;
    let live = &app.state::<AppState>().live_ask;
    if let Some(known) = live.people_scope(invited) {
        return known;
    }
    let mut lines: Vec<String> = Vec::new();
    let mut paths = std::collections::HashSet::new();
    if let Ok(conn) = crate::queries::open_index(app) {
        let today = crate::queries::belgrade_today();
        for (i, name) in invited.iter().enumerate() {
            match crate::queries::person_in(&conn, name, today) {
                Ok(view) => {
                    paths.extend(view.meetings.iter().map(|m| m.path.clone()));
                    if i < MAX_LINES {
                        lines.extend(person_line(&scoped_to_meetings(view), brief));
                    }
                }
                Err(e) => eprintln!("live Huginn: {name} not looked up: {e}"),
            }
        }
    }
    let lines = lines.join("\n");
    live.set_people_scope(generation, invited, lines.clone(), paths.clone());
    (lines, paths)
}

/// Two knowledge texts as one block, with a blank line between and no stray gap when one is empty.
fn join_knowledge(base: &str, found: &str) -> String {
    match (base.trim().is_empty(), found.trim().is_empty()) {
        (_, true) => base.trim().to_owned(),
        (true, false) => found.trim().to_owned(),
        (false, false) => format!("{}\n\n{}", base.trim(), found.trim()),
    }
}

/// Searches the past notes of this call's people for `words` and adds what it finds to
/// `ctx.knowledge`. A search may read only the brief's related notes and the meetings the invited
/// people were in (the scope is computed once per recording by `people_of_this_call`): a price
/// agreed with one client must not reach another's call. Nothing is searched when there is no
/// brief and no invited name, or when the brief setting is off. A failed search leaves the
/// context as it was: Huginn answers with less, never not at all.
async fn with_found_notes(app: &AppHandle, mut ctx: LiveContext, words: &str) -> LiveContext {
    let state = app.state::<AppState>();
    if !state.settings_snapshot().pre_meeting_brief {
        return ctx;
    }
    let mut allowed: std::collections::HashSet<String> =
        ctx.brief.iter().flat_map(|b| b.notes.iter().map(|n| n.path.clone())).collect();
    if let Some((_, paths)) = state.live_ask.people_scope(&ctx.invited) {
        allowed.extend(paths);
    }
    let (app2, words2) = (app.clone(), words.to_owned());
    let found = tauri::async_runtime::spawn_blocking(move || {
        let conn = crate::queries::open_index(&app2)?;
        crate::queries::live_knowledge_in(&conn, &words2, crate::queries::belgrade_today(), &allowed)
    })
    .await
    .map_err(|e| AppError::Internal { message: e.to_string() })
    .and_then(|r| r);
    match found {
        Ok(text) => ctx.knowledge = join_knowledge(&ctx.knowledge, &text),
        Err(e) => eprintln!("live Huginn: notes not searched: {e}"),
    }
    ctx
}

/// The brief of the calendar event the running meeting belongs to (`None`: no event, the brief
/// setting is off, or nothing records).
pub fn current_brief(app: &AppHandle) -> Result<Option<crate::brief::Brief>, AppError> {
    let state = app.state::<AppState>();
    if !state.settings_snapshot().pre_meeting_brief {
        return Ok(None);
    }
    let session_id = match state.recording.lock().map_err(lock_err)?.as_ref() {
        Some(a) if a.kind() == SessionKind::Meeting => a.id(),
        _ => return Ok(None),
    };
    match crate::controller::peek_event(session_id) {
        Some(event_id) => crate::brief::brief_for(app, Some(event_id)),
        None => Ok(None),
    }
}

/// One press. A press while another is being answered fails with `AppError::Busy`.
pub async fn ask(app: AppHandle, wants_catch_up: bool) -> Result<LiveAnswer, AppError> {
    let state = app.state::<AppState>();
    let Some(_guard) = InFlight::begin(&state.live_ask.in_flight) else {
        return Err(AppError::Busy);
    };
    let snapshot = |thinking, answer, error| {
        let st = state.live_ask.snapshot(&state.settings_snapshot().claude_model);
        LiveHuginn { thinking, answer, error, presses: st.presses, cost_usd: st.cost_usd }
    };
    report(&app, snapshot(true, None, None));
    let gather_app = app.clone();
    let gathered = tauri::async_runtime::spawn_blocking(move || gather(&gather_app, wants_catch_up, LAST_MINUTES))
        .await
        .map_err(|e| AppError::Internal { message: e.to_string() })
        .and_then(|r| r);
    let result = match gathered {
        Ok(ctx) => {
            let settings = state.settings_snapshot();
            let r = huginn::live_ask(&settings, &keychain::get_key, &ctx).await;
            if let Ok(a) = &r {
                state.live_ask.record(a);
            }
            r
        }
        Err(e) => Err(e),
    };
    match &result {
        Ok(a) => report(&app, snapshot(false, Some(a.clone()), None)),
        Err(e) => report(&app, snapshot(false, None, Some(e.to_string()))),
    }
    result
}

/// One chat message from the Huginn window. A second one while the first is answered fails
/// with `AppError::Busy`; the cards (⌘⇧J) run independently.
pub async fn chat(app: AppHandle, question: String) -> Result<ChatTurn, AppError> {
    let state = app.state::<AppState>();
    let Some(_guard) = InFlight::begin(&state.live_ask.chat_in_flight) else {
        return Err(AppError::Busy);
    };
    let model = state.settings_snapshot().claude_model;
    let emit = |pending: Option<String>, error: Option<String>| {
        state.live_ask.set_pending_chat(pending.clone());
        if let Err(e) = state.live_ask.chat_state(&model, pending, error).emit(&app) {
            eprintln!("live chat event: {e}");
        }
    };
    let question = question.trim().to_owned();
    let generation = state.live_ask.generation();
    emit(Some(question.clone()), None);
    let gather_app = app.clone();
    let gathered = tauri::async_runtime::spawn_blocking(move || gather(&gather_app, false, CHAT_MINUTES))
        .await
        .map_err(|e| AppError::Internal { message: e.to_string() })
        .and_then(|r| r);
    let result = match gathered {
        Ok(ctx) => {
            let ctx = with_found_notes(&app, ctx, &question).await;
            let mut settings = state.settings_snapshot();
            if !state.live_ask.reference_applies(&ctx.title) {
                settings.huginn_reference.clear();
            }
            let history = state.live_ask.chat_history();
            huginn::live_chat(&settings, &keychain::get_key, &ctx, &history, &question).await.map(|r| {
                let asked = ChatTurn { role: ChatRole::User, text: question.clone(), at_ms: ctx.elapsed_ms, proactive: false };
                let answer = ChatTurn { role: ChatRole::Huginn, text: r.text, at_ms: ctx.elapsed_ms, proactive: false };
                state.live_ask.record_chat(generation, asked, answer.clone(), r.input_tokens, r.output_tokens);
                answer
            })
        }
        Err(e) => Err(e),
    };
    match &result {
        Ok(_) => emit(None, None),
        Err(e) => emit(None, Some(e.to_string())),
    }
    result
}

/// Words said after `after_ms` (and where the newest of those lines starts).
pub fn new_talk(lines: &[crate::live::worker::LiveLine], after_ms: u32) -> (usize, u32) {
    lines
        .iter()
        .filter(|l| l.start_ms > after_ms)
        .fold((0, after_ms), |(words, until), l| (words + l.text.split_whitespace().count(), until.max(l.start_ms)))
}

/// Speaker label of the mic track in live lines; everything else is the other side.
const ME: &str = "Ja";

/// The other side's words said after `after_ms` (never the mic), and where the newest starts.
pub fn their_new_talk(lines: &[crate::live::worker::LiveLine], after_ms: u32) -> (String, u32) {
    let mut until = after_ms;
    let text = lines
        .iter()
        .filter(|l| l.start_ms > after_ms && l.speaker != ME)
        .map(|l| {
            until = until.max(l.start_ms);
            l.text.trim()
        })
        .collect::<Vec<_>>()
        .join(" ");
    (text, until)
}

/// Words that open a question in Serbian (Latin, with and without diacritics) or English.
const OPENERS: &[&str] = &[
    "kako", "zašto", "zasto", "šta", "sta", "što", "koji", "koja", "koje", "koliko", "gde", "kada",
    "kad", "da li", "možeš li", "mozes li", "možete li", "mozete li", "reci", "recite", "opiši",
    "opisi", "objasni", "objasnite", "ispričaj", "ispricaj", "how", "why", "what", "which", "when",
    "where", "who", "tell me", "describe", "walk me through", "can you", "could you", "do you",
    "have you", "would you", "explain",
];

/// Whether `text` plausibly holds a question: a `?`, or a sentence that starts with an opener.
pub fn has_question(text: &str) -> bool {
    if text.contains('?') {
        return true;
    }
    text.split(['.', '!', '\n']).map(|s| s.trim().to_lowercase()).any(|s| {
        OPENERS.iter().any(|o| {
            s.strip_prefix(o).is_some_and(|rest| rest.is_empty() || rest.starts_with(|c: char| !c.is_alphanumeric()))
        })
    })
}

/// Phrases that ask for something, in Serbian (Latin, with and without diacritics) or English.
const ASK_PHRASES: &[&str] = &[
    "možeš li", "mozes li", "možete li", "mozete li", "molim te", "molim vas", "pošalji", "posalji",
    "pošaljite", "posaljite", "javi", "javite", "napiši", "napisi", "napišite", "napisite",
    "proveri", "proverite", "treba da", "trebalo bi da", "poslaću", "poslacu", "javiću", "javicu",
    "can you", "could you", "would you", "please", "i need you to", "send me", "let me know",
    "i'll send", "i will send", "i'll let you know",
];

/// Whether `text` asks for something: any phrase in `ASK_PHRASES` appears anywhere in it as
/// whole words (non-alphanumeric or the text edge on both sides).
pub fn has_ask(text: &str) -> bool {
    let chars: Vec<char> = text.to_lowercase().chars().collect();
    ASK_PHRASES.iter().any(|phrase| {
        let p: Vec<char> = phrase.chars().collect();
        !p.is_empty()
            && chars.windows(p.len()).enumerate().any(|(i, w)| {
                w == p.as_slice()
                    && (i == 0 || !chars[i - 1].is_alphanumeric())
                    && (i + p.len() == chars.len() || !chars[i + p.len()].is_alphanumeric())
            })
    })
}

fn normalize_words(text: &str) -> String {
    text.to_lowercase()
        .chars()
        .filter(|c| c.is_alphanumeric() || c.is_whitespace())
        .collect::<String>()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

/// Interview mode (M30): only the other side's lines are read and sent, and Huginn answers as
/// soon as they ask something (a suggested answer plus points), instead of the general look.
async fn nudge_interview(app: &AppHandle, mut ctx: LiveContext, generation: u64) -> Result<bool, AppError> {
    let state = app.state::<AppState>();
    let (words, until) = their_new_talk(&ctx.lines, state.live_ask.nudged_until_ms());
    if words.is_empty() {
        return Ok(false);
    }
    if !has_question(&words) || !state.live_ask.hint_due(ctx.elapsed_ms, &words) {
        state.live_ask.mark_seen(generation, until);
        return Ok(false);
    }
    ctx.lines.retain(|l| l.speaker != ME);
    let settings = state.settings_snapshot();
    let history = state.live_ask.chat_history();
    let r = huginn::live_interview_hint(&settings, &keychain::get_key, &ctx, &history, &words).await?;
    let said = (!r.text.is_empty())
        .then_some(ChatTurn { role: ChatRole::Huginn, text: r.text, at_ms: ctx.elapsed_ms, proactive: true });
    let spoke = said.is_some();
    state.live_ask.record_nudge(generation, said, false, r.input_tokens, r.output_tokens, until);
    if let Err(e) = state.live_ask.chat_state(&settings.claude_model, None, None).emit(app) {
        eprintln!("live chat event: {e}");
    }
    Ok(spoke)
}

/// Which way one Auto tick goes (spec 2026-12-17).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Lane {
    /// An interview title: the candidate hints, whatever the toggles say.
    Interview,
    /// Answer and/or ask, as soon as their new words hold a question or an ask.
    Fast { answer: bool, ask: bool },
    /// The 90 s look.
    General,
}

/// Decides the lane from the title, the toggles and the other side's new words. Pure, so the
/// wiring in `nudge` is tested here.
fn pick_lane(title: &str, toggles: LiveToggles, their_words: &str) -> Lane {
    if huginn::pick_template(title) == huginn::Template::Interview {
        return Lane::Interview;
    }
    let answer = toggles.answer_questions && has_question(their_words);
    let ask = toggles.catch_asks && has_ask(their_words);
    if answer || ask {
        Lane::Fast { answer, ask }
    } else {
        Lane::General
    }
}

/// Whether a tick's new words count as seen when no model call is made for them: only on the
/// general lane. A question inside the 20 s gap is not seen yet (it is asked on a later tick), and
/// with the toggles off the mark still moves, so switching one on never replays old talk.
fn seen_without_a_call(lane: Lane) -> bool {
    lane == Lane::General
}

/// Exactly one invited name means a one on one, where everything they ask is meant for the user.
/// shortcut: calendar attendees may include the user himself, which would make a real 1:1 two names;
/// the cost of a wrong guess is a plain ask marked "maybe for you" or the reverse. Check on a real call.
fn one_on_one(invited: &[String]) -> bool {
    invited.len() == 1
}

/// What the fast lanes said, in order, each with its `lead` flag for `record_nudge`: an answer is
/// never a lead, a caught ask always is. Empty strings are skipped.
fn fast_said(answer: &str, ask: &str, at_ms: u32) -> Vec<(ChatTurn, bool)> {
    let turn = |text: &str| ChatTurn { role: ChatRole::Huginn, text: text.to_owned(), at_ms, proactive: true };
    [(answer, false), (ask, true)].into_iter().filter(|(t, _)| !t.trim().is_empty()).map(|(t, lead)| (turn(t), lead)).collect()
}

/// Records one fast-lane call (never moves the general mark) and says whether Huginn spoke.
fn record_fast(live: &LiveAsk, generation: u64, said: Option<(ChatTurn, bool)>, input_tokens: u32, output_tokens: u32) -> bool {
    let spoke = said.is_some();
    let (turn, lead) = said.map_or((None, false), |(t, lead)| (Some(t), lead));
    live.record_nudge(generation, turn, lead, input_tokens, output_tokens, 0);
    spoke
}

/// The Answer questions / Catch asks lanes: their new words held a question and/or an ask. An
/// error in the second call still records the first.
async fn nudge_fast(
    app: &AppHandle,
    ctx: LiveContext,
    generation: u64,
    (answer, ask): (bool, bool),
    words: String,
    until: u32,
) -> Result<bool, AppError> {
    let state = app.state::<AppState>();
    let started = std::time::Instant::now();
    // For tuning on a real call: how old the newest line of theirs was when the call went out
    // (recording time, so it includes the transcription lag), and how long the answer took.
    let lag_ms = ctx.elapsed_ms.saturating_sub(until);
    let mut settings = state.settings_snapshot();
    if !state.live_ask.reference_applies(&ctx.title) {
        settings.huginn_reference.clear();
    }
    let ctx = with_found_notes(app, ctx, &words).await;
    let mut history = state.live_ask.chat_history();
    let mut spoke = false;
    let mut failure = None;
    let live = &state.live_ask;
    let (emit_app, model) = (app.clone(), settings.claude_model.clone());
    let show_partial = move |text: &str| {
        live.set_streaming(generation, Some(text.to_owned()));
        if let Err(e) = live.chat_state_now(&model).emit(&emit_app) {
            eprintln!("live chat event: {e}");
        }
    };
    if answer {
        match huginn::live_general_hint(&settings, &keychain::get_key, &ctx, &history, &words, &show_partial).await {
            Ok(r) => {
                let said = fast_said(&r.text, "", ctx.elapsed_ms).into_iter().next();
                if let Some((t, _)) = &said {
                    history.push(t.clone());
                }
                spoke |= record_fast(&state.live_ask, generation, said, r.input_tokens, r.output_tokens);
                // The answer is final now: show it before the slower ask call, if there is one.
                if let Err(e) = state.live_ask.chat_state_now(&settings.claude_model).emit(app) {
                    eprintln!("live chat event: {e}");
                }
            }
            Err(e) => failure = Some(e),
        }
    }
    if ask {
        let solo = one_on_one(&ctx.invited);
        match huginn::live_catch_ask(&settings, &keychain::get_key, &ctx, &history, &words, solo).await {
            Ok(r) => {
                let said = fast_said("", &r.text, ctx.elapsed_ms).into_iter().next();
                spoke |= record_fast(&state.live_ask, generation, said, r.input_tokens, r.output_tokens);
            }
            Err(e) => failure = failure.or(Some(e)),
        }
    }
    eprintln!(
        "live Huginn timing: newest line of theirs started {lag_ms} ms before the call; search and answer took {} ms (answer {answer}, ask {ask}, spoke {spoke})",
        started.elapsed().as_millis()
    );
    // A streamed answer that came to nothing (silence, a repeat, an error) must not stay on screen.
    state.live_ask.set_streaming(generation, None);
    if failure.is_none() {
        state.live_ask.mark_fast_seen(generation, until);
    } else {
        state.live_ask.forget_hint(generation);
    }
    if let Err(e) = state.live_ask.chat_state(&settings.claude_model, None, None).emit(app) {
        eprintln!("live chat event: {e}");
    }
    failure.map_or(Ok(spoke), Err)
}

/// How far back "Answer that" reads what they said.
const ANSWER_NOW_WINDOW_MS: u32 = 90_000;

/// The "Answer that" key: Huginn answers what the other side said last, whether or not the
/// question gate or the gap would have let it through. `Ok(false)`: nothing to answer or no
/// transcript. A press while something is being answered fails with `AppError::Busy`.
pub async fn answer_now(app: AppHandle) -> Result<bool, AppError> {
    let state = app.state::<AppState>();
    let Some(_guard) = InFlight::begin(&state.live_ask.nudge_in_flight) else {
        return Err(AppError::Busy);
    };
    let generation = state.live_ask.generation();
    let gather_app = app.clone();
    let ctx = tauri::async_runtime::spawn_blocking(move || gather(&gather_app, false, LAST_MINUTES))
        .await
        .map_err(|e| AppError::Internal { message: e.to_string() })??;
    if !ctx.transcript_available {
        return Ok(false);
    }
    let (words, until) = their_new_talk(&ctx.lines, ctx.elapsed_ms.saturating_sub(ANSWER_NOW_WINDOW_MS));
    if words.is_empty() {
        return Ok(false);
    }
    state.live_ask.note_hint(generation, ctx.elapsed_ms, &words);
    nudge_fast(&app, ctx, generation, (true, false), words, until).await
}

/// Huginn looks at the call on his own (the Huginn window asks every 15 s while Auto is on; a
/// general look runs at most every 90 s; an interview, or a call with Answer questions / Catch asks
/// on, answers as soon as they ask something).
/// Calls Claude only when enough new talk came in and nothing else is being answered. Returns
/// whether he said something; what he says arrives as the `LiveChat` event.
pub async fn nudge(app: AppHandle) -> Result<bool, AppError> {
    nudge_with(app, false).await
}

/// The wrap-up comes this long before the calendar event ends.
const WRAP_UP_BEFORE_SECS: i64 = 5 * 60;
/// A failed wrap-up is tried once more on a later tick.
const WRAP_UP_TRIES: u8 = 2;
/// Within this long of the known end the event is looked up again (it may have been extended),
/// at most once a minute.
const END_RECHECK_FROM_SECS: i64 = 15 * 60;
const END_RECHECK_EVERY_SECS: i64 = 60;
/// ...and only for a call that has substance: at least this much has been recorded.
const WRAP_UP_MIN_ELAPSED_MS: u32 = 5 * 60_000;
/// How much of the call the wrap-up reads (minutes; a call is never longer than this in practice).
const WRAP_UP_MINUTES: u32 = 180;

/// Whether it is time for the wrap-up: the event ends within `WRAP_UP_BEFORE_SECS`, has not ended
/// more than ten minutes ago (a call that overran is wrapped up anyway), and the recording has
/// substance. Pure, so the timing is tested.
fn wrap_up_due(now_ts: i64, end_ts: i64, elapsed_ms: u32) -> bool {
    elapsed_ms >= WRAP_UP_MIN_ELAPSED_MS && now_ts >= end_ts - WRAP_UP_BEFORE_SECS && now_ts <= end_ts + 600
}

/// The id of the running meeting recording (`None`: none runs).
fn meeting_session_id(state: &AppState) -> Option<u32> {
    let rec = state.recording.lock().ok()?;
    rec.as_ref().filter(|a| a.kind() == SessionKind::Meeting).map(|a| a.id())
}

/// Whether the event end must be looked up (again): never looked up, or the known end is near and
/// the last look is over a minute old (the event may have been extended). A call with no event
/// is not asked again. Pure.
fn end_needs_lookup(cached: Option<Option<i64>>, looked_at: i64, now: i64) -> bool {
    match cached {
        None => true,
        Some(None) => false,
        Some(Some(end)) => now >= end - END_RECHECK_FROM_SECS && now - looked_at >= END_RECHECK_EVERY_SECS,
    }
}

/// When the calendar event of this meeting ends (EventKit may take a moment, so off the async
/// thread). `None`: no event. A failed lookup is never remembered as "no event", and an event that
/// is no longer found (moved) keeps its last known end.
async fn event_end_ts(app: &AppHandle, generation: u64) -> Option<i64> {
    let state = app.state::<AppState>();
    let now = chrono::Utc::now().timestamp();
    let (cached, looked_at) = state.live_ask.event_end();
    if !end_needs_lookup(cached, looked_at, now) {
        return cached.flatten();
    }
    let session_id = meeting_session_id(&state)?;
    let looked = tauri::async_runtime::spawn_blocking(move || -> Result<Option<i64>, ()> {
        let Some(event_id) = crate::controller::peek_event(session_id) else {
            return Ok(None);
        };
        let events = crate::calendar::fetch_events(now - 6 * 3600, now + 6 * 3600).map_err(|_| ())?;
        Ok(events.into_iter().find(|e| e.id == event_id).map(|e| e.end_ts))
    })
    .await;
    match looked {
        Ok(Ok(None)) if matches!(cached, Some(Some(_))) => cached.flatten(),
        Ok(Ok(end)) => {
            state.live_ask.set_event_end(generation, end, now);
            end
        }
        _ => cached.flatten(),
    }
}

/// Huginn's last word, a few minutes before the event ends: what is still open in the whole call.
/// Once per recording; a failed call is not retried (the user can ask in the chat).
async fn nudge_wrap_up(app: &AppHandle, generation: u64) -> Result<bool, AppError> {
    let state = app.state::<AppState>();
    let gather_app = app.clone();
    let ctx = tauri::async_runtime::spawn_blocking(move || gather(&gather_app, false, WRAP_UP_MINUTES))
        .await
        .map_err(|e| AppError::Internal { message: e.to_string() })??;
    let settings = state.settings_snapshot();
    let history = state.live_ask.chat_history();
    let r = huginn::live_wrap_up(&settings, &keychain::get_key, &ctx, &history).await?;
    state.live_ask.wrap_up_done(generation);
    let said = (!r.text.is_empty())
        .then_some(ChatTurn { role: ChatRole::Huginn, text: r.text, at_ms: ctx.elapsed_ms, proactive: true });
    let spoke = said.is_some();
    // A lead: "promise without a date" is what the after-call suggestions are for.
    state.live_ask.record_nudge(generation, said, true, r.input_tokens, r.output_tokens, 0);
    if let Err(e) = state.live_ask.chat_state_now(&settings.claude_model).emit(app) {
        eprintln!("live chat event: {e}");
    }
    Ok(spoke)
}

/// Whether a new line from the other side should start a look at once, ahead of the 15 s tick:
/// when a fast lane is switched on, or in an interview (which answers whatever the toggles say).
fn line_trigger_wanted(auto: bool, toggles: LiveToggles, title: &str) -> bool {
    auto && (toggles.answer_questions || toggles.catch_asks || huginn::pick_template(title) == huginn::Template::Interview)
}

/// A new final line from the other side landed (called from the live worker's thread). Starts the
/// fast lanes without waiting for the tick; never the 90 s general look. Only while the Huginn
/// window is open, like the tick, and only when the lanes are on: same cost rules as the tick.
pub fn on_their_line(app: &AppHandle) {
    let state = app.state::<AppState>();
    let title = match state.recording.lock() {
        Ok(rec) => rec.as_ref().filter(|a| a.kind() == SessionKind::Meeting).map(|a| a.title().to_owned()),
        Err(_) => None,
    };
    let Some(title) = title else { return };
    if !line_trigger_wanted(state.live_ask.auto(), state.live_ask.toggles(), &title) {
        return;
    }
    if app.get_webview_window(crate::windows::AppWindow::Huginn.label()).is_none() {
        return;
    }
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        if let Err(e) = nudge_with(app, true).await {
            eprintln!("live Huginn (on line): {e}");
        }
    });
}

/// `nudge`, or with `fast_only` just the lanes that answer what they said (no general look).
async fn nudge_with(app: AppHandle, fast_only: bool) -> Result<bool, AppError> {
    let state = app.state::<AppState>();
    let Some(_guard) = InFlight::begin(&state.live_ask.nudge_in_flight) else {
        return Ok(false);
    };
    // The user's own message comes first: no look on his own while one is being answered.
    if state.live_ask.chat_in_flight.load(Ordering::SeqCst) {
        return Ok(false);
    }
    let generation = state.live_ask.generation();
    let gather_app = app.clone();
    let ctx = tauri::async_runtime::spawn_blocking(move || gather(&gather_app, false, LAST_MINUTES))
        .await
        .map_err(|e| AppError::Internal { message: e.to_string() })??;
    if !ctx.transcript_available {
        return Ok(false);
    }
    let toggles = state.live_ask.toggles();
    // Looked at on every tick, toggles or not, so the mark never lags behind the call.
    let (fast_words, fast_until) = their_new_talk(&ctx.lines, state.live_ask.fast_until_ms());
    match pick_lane(&ctx.title, toggles, &fast_words) {
        // Interviews get hints, not a debrief: no wrap-up for them, on purpose.
        Lane::Interview => return nudge_interview(&app, ctx, generation).await,
        Lane::Fast { answer, ask } if state.live_ask.hint_due(ctx.elapsed_ms, &fast_words) => {
            return nudge_fast(&app, ctx, generation, (answer, ask), fast_words, fast_until).await;
        }
        lane => {
            if seen_without_a_call(lane) {
                state.live_ask.mark_fast_seen(generation, fast_until);
            }
        }
    }
    if fast_only {
        return Ok(false);
    }
    // Five minutes before the event ends, once: what is still open in the whole call.
    // The event is looked up only once the call has substance, so the lookup never beats the start
    // path that remembers which event this recording belongs to.
    if ctx.elapsed_ms >= WRAP_UP_MIN_ELAPSED_MS {
        if let Some(end_ts) = event_end_ts(&app, generation).await {
            if wrap_up_due(chrono::Utc::now().timestamp(), end_ts, ctx.elapsed_ms) && state.live_ask.claim_wrap_up(generation) {
                return nudge_wrap_up(&app, generation).await;
            }
        }
    }
    if !state.live_ask.general_look_due(ctx.elapsed_ms) {
        return Ok(false);
    }
    let (words, until) = new_talk(&ctx.lines, state.live_ask.nudged_until_ms());
    if words < NUDGE_MIN_WORDS {
        return Ok(false);
    }
    let settings = state.settings_snapshot();
    let history = state.live_ask.chat_history();
    let Some(r) = huginn::live_nudge(&settings, &keychain::get_key, &ctx, &history).await? else {
        return Ok(false);
    };
    let said = (!r.text.is_empty())
        .then_some(ChatTurn { role: ChatRole::Huginn, text: r.text, at_ms: ctx.elapsed_ms, proactive: true });
    let spoke = said.is_some();
    state.live_ask.record_nudge(generation, said, true, r.input_tokens, r.output_tokens, until);
    if let Err(e) = state.live_ask.chat_state(&settings.claude_model, None, None).emit(&app) {
        eprintln!("live chat event: {e}");
    }
    Ok(spoke)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::huginn::LiveKind;

    #[test]
    fn second_press_while_in_flight_is_refused() {
        let flag = AtomicBool::new(false);
        let first = InFlight::begin(&flag).expect("first press runs");
        assert!(InFlight::begin(&flag).is_none(), "second press is refused");
        drop(first);
        assert!(InFlight::begin(&flag).is_some(), "free again after the first ends");
    }

    fn answer(texts: &[&str]) -> LiveAnswer {
        LiveAnswer {
            items: texts.iter().map(|t| LiveItem { kind: LiveKind::Reminder, text: (*t).to_owned() }).collect(),
            input_tokens: 1_000,
            output_tokens: 100,
            transcript_available: true,
        }
    }

    #[test]
    fn answers_and_cost_are_kept_for_a_reopened_notepad_and_reset_per_recording() {
        let ask = LiveAsk::default();
        ask.record(&answer(&["a", "b"]));
        ask.record(&answer(&["c"]));
        let st = ask.snapshot("claude-sonnet-5-5");
        assert_eq!(st.items.iter().map(|i| i.text.as_str()).collect::<Vec<_>>(), ["c", "a", "b"], "newest first");
        assert_eq!(st.presses, 2);
        assert!(st.cost_usd > 0.0);
        ask.reset();
        let st = ask.snapshot("claude-sonnet-5-5");
        assert!(st.items.is_empty());
        assert_eq!(st.presses, 0);
    }

    #[test]
    fn saved_reference_applies_to_interviews_or_when_edited_during_the_call() {
        let ask = LiveAsk::default();
        assert!(ask.reference_applies("Interview with Acme"));
        assert!(!ask.reference_applies("Sync with Velja"));
        ask.touch_reference();
        assert!(ask.reference_applies("Sync with Velja"));
        ask.reset();
        assert!(!ask.reference_applies("Sync with Velja"), "a new recording starts without it");
    }

    #[test]
    fn kept_answers_are_capped() {
        let ask = LiveAsk::default();
        for i in 0..40 {
            ask.record(&answer(&[&i.to_string()]));
        }
        assert_eq!(ask.snapshot("claude-sonnet-5-5").items.len(), KEEP_ITEMS);
    }

    #[test]
    fn chat_is_kept_capped_counted_in_the_cost_and_reset_per_recording() {
        let ask = LiveAsk::default();
        let t = |role, text: &str| ChatTurn { role, text: text.to_owned(), at_ms: 0, proactive: false };
        for i in 0..40 {
            ask.record_chat(0, t(ChatRole::User, &format!("q{i}")), t(ChatRole::Huginn, &format!("a{i}")), 1_000, 100);
        }
        let st = ask.chat_state("claude-sonnet-5-5", None, None);
        assert_eq!(st.turns.len(), KEEP_CHAT);
        assert_eq!(st.turns[0].role, ChatRole::User, "the oldest kept turn is still a question");
        assert_eq!(st.turns.last().map(|t| t.text.as_str()), Some("a39"));
        assert!(st.cost_usd > 0.0);
        assert!(ask.snapshot("claude-sonnet-5-5").cost_usd > 0.0, "chat counts in the Huginn cost");
        ask.reset();
        assert!(ask.chat_history().is_empty());
    }

    #[test]
    fn huginn_looks_again_only_at_talk_he_has_not_seen() {
        let line = |start_ms, text: &str| crate::live::worker::LiveLine {
            speaker: "Oni".to_owned(),
            start_ms,
            end_ms: start_ms + 1_000,
            text: text.to_owned(),
        };
        let lines = [line(1_000, "jedan dva tri"), line(5_000, "četiri pet"), line(9_000, "šest")];
        assert_eq!(new_talk(&lines, 0), (6, 9_000));
        assert_eq!(new_talk(&lines, 5_000), (1, 9_000));
        assert_eq!(new_talk(&lines, 9_000), (0, 9_000), "nothing new");
        let ask = LiveAsk::default();
        ask.record_nudge(0, None, true, 500, 3, 9_000);
        assert_eq!(ask.nudged_until_ms(), 9_000);
        assert!(ask.chat_history().is_empty(), "staying quiet adds no turn");
        assert!(ask.snapshot("claude-sonnet-5-5").cost_usd > 0.0, "but it is counted");
        ask.reset();
        assert_eq!(ask.nudged_until_ms(), 0);
    }

    #[test]
    fn only_general_nudges_are_kept_as_leads_and_a_new_recording_clears_them() {
        let ask = LiveAsk::default();
        let said = |text: &str, at_ms| Some(ChatTurn { role: ChatRole::Huginn, text: text.to_owned(), at_ms, proactive: true });
        ask.record_nudge(0, said("Ja: pošalji ponudu", 5_000), true, 1, 1, 5_000);
        ask.record_nudge(0, said("Odgovor za intervju", 6_000), false, 1, 1, 6_000);
        assert_eq!(ask.chat_history().len(), 2, "both are in the chat");
        assert_eq!(ask.nudge_leads(), [huginn::NudgeNote { text: "Ja: pošalji ponudu".to_owned(), at_ms: 5_000 }]);
        ask.reset();
        assert!(ask.nudge_leads().is_empty());
    }

    fn line(speaker: &str, start_ms: u32, text: &str) -> crate::live::worker::LiveLine {
        crate::live::worker::LiveLine { speaker: speaker.to_owned(), start_ms, end_ms: start_ms + 1_000, text: text.to_owned() }
    }

    #[test]
    fn interview_reads_only_their_side() {
        let lines = [line("Oni", 1_000, "Kako ste rešili skaliranje?"), line("Ja", 2_000, "Pa, mi smo"), line("Oni", 3_000, "I zašto Rust")];
        assert_eq!(their_new_talk(&lines, 0), ("Kako ste rešili skaliranje? I zašto Rust".to_owned(), 3_000));
        assert_eq!(their_new_talk(&lines, 1_000), ("I zašto Rust".to_owned(), 3_000));
        let only_me = [line("Ja", 5_000, "Kako da ne?")];
        assert_eq!(their_new_talk(&only_me, 0), (String::new(), 0), "the mic never triggers an answer");
    }

    #[test]
    fn question_mark_or_opener_is_a_question() {
        assert!(has_question("A koliko ste radili sa Rustom?"));
        assert!(has_question("Tell me about a hard bug you fixed."));
        assert!(has_question("Dobro. Kako biste rešili skaliranje"));
        assert!(has_question("Da li ste radili u timu"));
        assert!(has_question("walk me through your last project"));
        assert!(!has_question("Mi smo tim od pet ljudi i radimo u Rustu."));
        assert!(!has_question("Kakao je dobar."), "kako only as a whole word");
        assert!(!has_question("Whatever, we use Postgres."));
        assert!(!has_question(""));
    }

    #[test]
    fn ask_phrases_match_whole_words_in_both_languages() {
        assert!(has_ask("Djordje, molim te napiši u grupi za sutra"));
        assert!(has_ask("Mozes li da mi posaljes ponudu"));
        assert!(has_ask("Javi mi do petka."));
        assert!(has_ask("Treba da proveriš ugovor"));
        assert!(has_ask("Poslaću ti ugovor večeras"));
        assert!(has_ask("Hey, can you send it over"));
        assert!(has_ask("I need you to check the numbers"));
        assert!(has_ask("Please loop in Marko"));
        assert!(has_ask("I'll send the deck tomorrow"));
        assert!(!has_ask("We were pleased with the demo."));
        assert!(!has_ask("Javili su se juče."));
        assert!(!has_ask("Treba dati više vremena"));
        assert!(!has_ask("Mi smo tim od pet ljudi."));
        assert!(!has_ask(""));
    }

    #[test]
    fn toggles_and_fast_mark_reset_per_recording() {
        let ask = LiveAsk::default();
        assert_eq!(ask.toggles(), LiveToggles::default());
        assert!(!ask.toggles().answer_questions && !ask.toggles().catch_asks);
        let on = LiveToggles { answer_questions: true, catch_asks: true };
        ask.set_toggles(on);
        assert_eq!(ask.toggles(), on);
        ask.mark_fast_seen(0, 7_000);
        assert_eq!(ask.fast_until_ms(), 7_000);
        ask.mark_fast_seen(99, 9_000);
        assert_eq!(ask.fast_until_ms(), 7_000, "a stale generation does not move the mark");
        ask.reset();
        assert_eq!(ask.toggles(), LiveToggles::default());
        assert_eq!(ask.fast_until_ms(), 0);
    }

    #[test]
    fn fast_mark_is_apart_from_the_general_mark() {
        let ask = LiveAsk::default();
        ask.mark_fast_seen(0, 5_000);
        assert_eq!(ask.nudged_until_ms(), 0, "the general look still sees that talk");
        ask.record_nudge(0, None, false, 1, 1, 0);
        assert_eq!((ask.nudged_until_ms(), ask.fast_until_ms()), (0, 5_000));
        assert!(ask.snapshot("claude-sonnet-5-5").cost_usd > 0.0, "a quiet fast call is still counted");
        ask.mark_seen(0, 8_000);
        assert_eq!((ask.nudged_until_ms(), ask.fast_until_ms()), (8_000, 5_000));
    }

    #[test]
    fn only_the_general_lane_marks_words_seen_without_a_call() {
        let fast = Lane::Fast { answer: true, ask: false };
        assert!(seen_without_a_call(Lane::General), "toggles off: the mark keeps up, so switching on replays nothing");
        assert!(!seen_without_a_call(fast), "a question inside the gap waits for the next tick");
        assert!(!seen_without_a_call(Lane::Interview));
    }

    #[test]
    fn a_failed_call_lets_the_same_words_be_asked_again() {
        let ask = LiveAsk::default();
        assert!(ask.hint_due(0, "Kako ste?"));
        assert!(!ask.hint_due(30_000, "Kako ste?"), "same words");
        ask.forget_hint(99);
        assert!(!ask.hint_due(30_000, "Kako ste?"), "a stale generation forgets nothing");
        ask.forget_hint(0);
        assert!(ask.hint_due(1_000, "Kako ste?"), "after a failure the words and the gap are free again");
    }

    #[test]
    fn toggles_off_take_the_general_lane() {
        assert_eq!(pick_lane("Sync with Velja", LiveToggles::default(), "Koliko košta?"), Lane::General);
    }

    #[test]
    fn answer_toggle_takes_the_fast_lane_outside_an_interview() {
        let answers = LiveToggles { answer_questions: true, catch_asks: false };
        assert_eq!(pick_lane("Sync with Velja", answers, "Koliko košta paket?"), Lane::Fast { answer: true, ask: false });
        assert_eq!(pick_lane("Sync with Velja", answers, "Mi smo tim od pet ljudi."), Lane::General);
        let asks = LiveToggles { answer_questions: false, catch_asks: true };
        assert_eq!(pick_lane("Sync with Velja", asks, "Pošalji mi ponudu"), Lane::Fast { answer: false, ask: true });
        assert_eq!(pick_lane("Sync with Velja", asks, "Koliko košta paket?"), Lane::General, "not an ask, and answers are off");
    }

    #[test]
    fn interview_title_ignores_the_toggles() {
        let both = LiveToggles { answer_questions: true, catch_asks: true };
        assert_eq!(pick_lane("Interview with Acme", both, "Pošalji mi ponudu. Koliko košta?"), Lane::Interview);
        assert_eq!(pick_lane("Interview with Acme", LiveToggles::default(), ""), Lane::Interview);
    }

    #[test]
    fn asks_are_leads_and_answers_are_not() {
        let ask = LiveAsk::default();
        let said = fast_said("Paket je 49 EUR.", "Traže: pošalji ponudu", 5_000);
        assert_eq!(said.iter().map(|(_, lead)| *lead).collect::<Vec<_>>(), [false, true]);
        for (turn, lead) in said {
            ask.record_nudge(0, Some(turn), lead, 1, 1, 0);
        }
        assert_eq!(ask.chat_history().len(), 2);
        assert!(ask.chat_history().iter().all(|t| t.proactive && t.role == ChatRole::Huginn));
        assert_eq!(ask.nudge_leads(), [huginn::NudgeNote { text: "Traže: pošalji ponudu".to_owned(), at_ms: 5_000 }]);
        assert!(fast_said("", "", 0).is_empty());
    }

    #[test]
    fn found_notes_join_the_brief_summaries_and_nothing_adds_no_gap() {
        assert_eq!(join_knowledge("", ""), "");
        assert_eq!(join_knowledge("A", ""), "A");
        assert_eq!(join_knowledge("", "B"), "B");
        assert_eq!(join_knowledge("A", "B"), "A\n\nB");
    }

    #[test]
    fn auto_and_the_pending_question_are_kept_per_recording_and_survive_a_streamed_chunk() {
        let ask = LiveAsk::default();
        assert!(!ask.auto(), "a new recording starts with Auto unknown, so quiet");
        ask.set_auto(true);
        assert!(ask.auto());
        ask.set_pending_chat(Some("Šta misliš?".to_owned()));
        assert_eq!(ask.chat_state_now("claude-sonnet-5-5").pending.as_deref(), Some("Šta misliš?"));
        ask.reset();
        assert!(!ask.auto());
        assert_eq!(ask.chat_state_now("claude-sonnet-5-5").pending, None);
    }

    #[test]
    fn a_hand_asked_answer_starts_the_gap_and_the_same_words_check() {
        let ask = LiveAsk::default();
        ask.note_hint(0, 40_000, "Koliko košta paket?");
        assert!(!ask.hint_due(50_000, "Zašto Rust?"), "inside the gap after a hand-asked answer");
        assert!(!ask.hint_due(90_000, "koliko košta paket"), "the same words are not answered twice");
        ask.note_hint(99, 0, "stale");
        assert!(ask.hint_due(90_000, "Zašto Rust?"), "a stale generation changes nothing");
    }

    fn commitment(text: &str, due: Option<&str>) -> crate::queries::Commitment {
        crate::queries::Commitment {
            note_path: "n.md".to_owned(),
            note_title: "Dogovor".to_owned(),
            note_date_iso: "2026-12-03T10:00:00+01:00".to_owned(),
            line_no: 1,
            text: text.to_owned(),
            owner: "me".to_owned(),
            owner_name: None,
            due_iso: due.map(str::to_owned),
            overdue_days: None,
            done: false,
        }
    }

    fn person_view() -> crate::queries::PersonView {
        crate::queries::PersonView {
            name: "Marko".to_owned(),
            meetings: vec![crate::queries::PersonMeeting {
                path: "n.md".to_owned(),
                title: "Dogovor o ceni".to_owned(),
                date_iso: "2026-12-03T10:00:00+01:00".to_owned(),
            }],
            their_actions: vec![commitment("pošalje ugovor", Some("2026-12-20"))],
            my_actions: vec![commitment("pošaljem ponudu", None), commitment("javim rok", None)],
            questions: vec![crate::queries::PersonQuestion { text: "Ko plaća?".to_owned(), note_path: "n.md".to_owned(), note_title: "Dogovor".to_owned() }],
        }
    }

    #[test]
    fn a_person_becomes_one_short_line_and_nothing_when_there_is_nothing() {
        let line = person_line(&person_view(), None).unwrap();
        assert!(line.starts_with("Marko: last met 2026-12-03 (Dogovor o ceni)."), "{line}");
        assert!(line.contains("My open items from meetings with them: pošaljem ponudu; javim rok."), "{line}");
        assert!(line.contains("They owe me: pošalje ugovor (rok 2026-12-20)."), "{line}");
        assert!(line.contains("Open question: Ko plaća?"), "{line}");
        let empty = crate::queries::PersonView { name: "Ana".to_owned(), meetings: vec![], their_actions: vec![], my_actions: vec![], questions: vec![] };
        assert_eq!(person_line(&empty, None), None);
        let long = "x".repeat(300);
        let mut v = person_view();
        v.meetings[0].title = long.clone();
        v.questions[0].text = long;
        let line = person_line(&v, None).unwrap();
        assert!(line.chars().count() < 600, "titles and questions are capped too: {}", line.chars().count());
    }

    #[test]
    fn items_from_other_notes_never_reach_the_line_and_the_brief_is_not_repeated() {
        let mut v = person_view();
        v.my_actions[1].line_no = 2;
        v.their_actions[0].line_no = 3;
        let mut elsewhere = commitment("pošalje B ponudu od 400 EUR", None);
        elsewhere.note_path = "client-b.md".to_owned();
        v.their_actions.push(elsewhere);
        v.questions.push(crate::queries::PersonQuestion { text: "Cena za B?".to_owned(), note_path: "client-b.md".to_owned(), note_title: "B".to_owned() });
        let scoped = scoped_to_meetings(v);
        let line = person_line(&scoped, None).unwrap();
        assert!(!line.contains("400 EUR") && !line.contains("Cena za B"), "another client's note is out: {line}");
        assert!(line.contains("pošalje ugovor"));
        // What the brief already lists is not said twice.
        let brief = crate::brief::Brief {
            event_id: "e".to_owned(),
            title: "t".to_owned(),
            start_iso: String::new(),
            attendees: vec![],
            notes: vec![],
            commitments: vec![commitment("pošaljem ponudu", None)],
            questions: vec!["Ko plaća?".to_owned()],
        };
        let line = person_line(&scoped, Some(&brief)).unwrap();
        assert!(!line.contains("pošaljem ponudu") && !line.contains("Ko plaća"), "{line}");
        assert!(line.contains("javim rok") && line.contains("pošalje ugovor"), "only what the brief lacks stays: {line}");
    }

    #[test]
    fn your_own_name_is_not_one_of_the_people_on_the_call() {
        let invited = vec!["Djordje Marković".to_owned(), "Nevena".to_owned()];
        assert_eq!(without_self(invited.clone(), "djordje marković"), vec!["Nevena".to_owned()]);
        assert_eq!(without_self(invited.clone(), ""), invited, "no name set: nothing to remove");
    }

    #[test]
    fn the_wrap_up_comes_five_minutes_before_the_end_for_a_call_with_substance() {
        let end = 10_000;
        let long = 20 * 60_000;
        assert!(!wrap_up_due(end - 301, end, long), "more than five minutes left");
        assert!(wrap_up_due(end - 300, end, long));
        assert!(wrap_up_due(end + 600, end, long), "an overrun is still wrapped up");
        assert!(!wrap_up_due(end + 601, end, long), "long after the event: not now");
        assert!(!wrap_up_due(end - 100, end, 4 * 60_000), "a four-minute call has nothing to wrap up");
    }

    #[test]
    fn the_wrap_up_is_claimed_once_per_recording_and_the_event_end_is_looked_up_once() {
        let ask = LiveAsk::default();
        assert_eq!(ask.event_end(), (None, 0), "not looked up yet");
        ask.set_event_end(0, None, 100);
        assert_eq!(ask.event_end(), (Some(None), 100), "looked up: no event");
        ask.set_event_end(99, Some(5), 200);
        assert_eq!(ask.event_end(), (Some(None), 100), "a stale generation changes nothing");
        assert!(ask.claim_wrap_up(0));
        assert!(ask.claim_wrap_up(0), "a failed attempt is tried once more");
        assert!(!ask.claim_wrap_up(0), "but not a third time");
        assert!(!ask.claim_wrap_up(99), "never for another recording's generation");
        ask.reset();
        assert_eq!(ask.event_end(), (None, 0));
        let g = ask.generation();
        assert!(ask.claim_wrap_up(g), "a new recording gets its own wrap-up");
        ask.wrap_up_done(g);
        assert!(!ask.claim_wrap_up(g), "given once, never again");
    }

    #[test]
    fn the_event_end_is_looked_up_again_near_the_end_only() {
        assert!(end_needs_lookup(None, 0, 1_000), "never looked up");
        assert!(!end_needs_lookup(Some(None), 0, 1_000), "no event: not asked again");
        let end = 10_000;
        assert!(!end_needs_lookup(Some(Some(end)), 0, end - 901), "far from the end: keep what we know");
        assert!(end_needs_lookup(Some(Some(end)), 0, end - 900), "within 15 minutes of the end: look again");
        assert!(!end_needs_lookup(Some(Some(end)), end - 880, end - 850), "but at most once a minute");
        assert!(end_needs_lookup(Some(Some(end)), end - 880, end - 800));
    }

    #[test]
    fn a_new_line_starts_a_look_only_when_a_lane_is_on_or_in_an_interview() {
        let off = LiveToggles::default();
        let answers = LiveToggles { answer_questions: true, catch_asks: false };
        assert!(!line_trigger_wanted(true, off, "Sync with Velja"));
        assert!(line_trigger_wanted(true, answers, "Sync with Velja"));
        assert!(line_trigger_wanted(true, LiveToggles { answer_questions: false, catch_asks: true }, "Sync with Velja"));
        assert!(line_trigger_wanted(true, off, "Interview with Acme"));
        assert!(!line_trigger_wanted(false, answers, "Sync with Velja"), "Auto off: quiet");
        assert!(!line_trigger_wanted(false, off, "Interview with Acme"), "Auto off: quiet, interviews too");
    }

    #[test]
    fn one_invited_name_is_a_one_on_one() {
        assert!(one_on_one(&["Nevena Petrović".to_owned()]));
        assert!(!one_on_one(&[]));
        assert!(!one_on_one(&["A".to_owned(), "B".to_owned()]));
    }

    #[test]
    fn interview_answers_once_per_gap_and_never_twice_for_the_same_words() {
        let ask = LiveAsk::default();
        assert!(ask.hint_due(0, "Kako ste?"));
        assert!(!ask.hint_due(30_000, "kako ste"), "same words");
        assert!(!ask.hint_due(10_000, "Zašto Rust?"), "too soon");
        assert!(ask.hint_due(25_000, "Zašto Rust?"));
        assert!(!ask.hint_due(60_000, " ?? "), "nothing left after normalizing");
        ask.reset();
        assert!(ask.hint_due(0, "Zašto Rust?"), "a new recording starts fresh");
    }

    #[test]
    fn general_look_still_runs_at_most_every_90_s() {
        let ask = LiveAsk::default();
        assert!(ask.general_look_due(0));
        assert!(!ask.general_look_due(15_000));
        assert!(ask.general_look_due(NUDGE_EVERY_MS));
        ask.mark_seen(ask.generation(), 7_000);
        assert_eq!(ask.nudged_until_ms(), 7_000);
        ask.mark_seen(ask.generation().wrapping_add(1), 9_000);
        assert_eq!(ask.nudged_until_ms(), 7_000, "a stale recording does not move the mark");
    }

    #[test]
    fn an_answer_from_the_last_recording_is_dropped() {
        let ask = LiveAsk::default();
        let old = ask.generation();
        ask.reset();
        let t = |role, text: &str| ChatTurn { role, text: text.to_owned(), at_ms: 3_600_000, proactive: true };
        ask.record_chat(old, t(ChatRole::User, "q"), t(ChatRole::Huginn, "a"), 1_000, 100);
        ask.record_nudge(old, Some(t(ChatRole::Huginn, "late")), true, 1_000, 100, 3_600_000);
        assert!(ask.chat_history().is_empty());
        assert_eq!(ask.nudged_until_ms(), 0, "a late look does not silence Auto in the new call");
        assert!(ask.snapshot("claude-sonnet-5-5").cost_usd.abs() < f64::EPSILON);
        ask.record_chat(ask.generation(), t(ChatRole::User, "q"), t(ChatRole::Huginn, "a"), 1_000, 100);
        assert_eq!(ask.chat_history().len(), 2);
    }
}
