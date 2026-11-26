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

/// How much of the live transcript Huginn reads on a press.
const LAST_MINUTES: u32 = 5;
/// A chat question can point further back ("what did he offer earlier?").
const CHAT_MINUTES: u32 = 10;
/// Chat turns kept for the window (user and Huginn alternate, so this stays even).
pub const KEEP_CHAT: usize = 60;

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
    /// All of Huginn this recording (cards and chat), estimated.
    pub cost_usd: f64,
}

#[derive(Debug, Default)]
struct Kept {
    items: Vec<LiveItem>,
    chat: Vec<ChatTurn>,
    presses: u32,
    input_tokens: u64,
    output_tokens: u64,
    transcript_available: bool,
}

/// On-demand state kept in `AppState` for the recording that runs now (RAM only).
#[derive(Default)]
pub struct LiveAsk {
    in_flight: AtomicBool,
    chat_in_flight: AtomicBool,
    kept: Mutex<Kept>,
}

impl LiveAsk {
    fn kept(&self) -> std::sync::MutexGuard<'_, Kept> {
        self.kept.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// A new meeting recording starts with no answers and no cost.
    pub fn reset(&self) {
        *self.kept() = Kept::default();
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
    pub fn record_chat(&self, question: ChatTurn, answer: ChatTurn, input_tokens: u32, output_tokens: u32) {
        let mut k = self.kept();
        k.input_tokens += u64::from(input_tokens);
        k.output_tokens += u64::from(output_tokens);
        k.chat.push(question);
        k.chat.push(answer);
        let extra = k.chat.len().saturating_sub(KEEP_CHAT);
        k.chat.drain(..extra);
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
    let ctx = LiveContext {
        elapsed_ms,
        title,
        invited: crate::controller::peek_invited(session_id),
        brief,
        notepad,
        lines,
        transcript_available: live_on && !state.pipeline.is_busy(),
        wants_catch_up,
    };
    Ok(ctx)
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
        if let Err(e) = state.live_ask.chat_state(&model, pending, error).emit(&app) {
            eprintln!("live chat event: {e}");
        }
    };
    let question = question.trim().to_owned();
    emit(Some(question.clone()), None);
    let gather_app = app.clone();
    let gathered = tauri::async_runtime::spawn_blocking(move || gather(&gather_app, false, CHAT_MINUTES))
        .await
        .map_err(|e| AppError::Internal { message: e.to_string() })
        .and_then(|r| r);
    let result = match gathered {
        Ok(ctx) => {
            let settings = state.settings_snapshot();
            let history = state.live_ask.chat_history();
            huginn::live_chat(&settings, &keychain::get_key, &ctx, &history, &question).await.map(|r| {
                let asked = ChatTurn { role: ChatRole::User, text: question.clone(), at_ms: ctx.elapsed_ms };
                let answer = ChatTurn { role: ChatRole::Huginn, text: r.text, at_ms: ctx.elapsed_ms };
                state.live_ask.record_chat(asked, answer.clone(), r.input_tokens, r.output_tokens);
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
        let t = |role, text: &str| ChatTurn { role, text: text.to_owned(), at_ms: 0 };
        for i in 0..40 {
            ask.record_chat(t(ChatRole::User, &format!("q{i}")), t(ChatRole::Huginn, &format!("a{i}")), 1_000, 100);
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
}
