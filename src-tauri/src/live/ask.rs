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
use crate::huginn::{self, LiveAnswer, LiveContext};
use crate::keychain;
use crate::state::AppState;

/// How much of the live transcript Huginn reads on a press.
const LAST_MINUTES: u32 = 5;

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

/// Presses and tokens of the recording that runs now.
#[derive(Debug, Default, Clone)]
pub struct LiveCost {
    pub session_id: u32,
    pub presses: u32,
    pub input_tokens: u64,
    pub output_tokens: u64,
}

impl LiveCost {
    /// Counts one answered press; a new recording starts from zero.
    pub fn add(&mut self, session_id: u32, input_tokens: u32, output_tokens: u32) {
        if self.session_id != session_id {
            *self = Self { session_id, ..Self::default() };
        }
        self.presses += 1;
        self.input_tokens += u64::from(input_tokens);
        self.output_tokens += u64::from(output_tokens);
    }
}

/// On-demand state kept in `AppState`.
#[derive(Default)]
pub struct LiveAsk {
    in_flight: AtomicBool,
    cost: Mutex<LiveCost>,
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

/// Everything Huginn may see for this press, and the recording's session id.
fn gather(app: &AppHandle, wants_catch_up: bool) -> Result<(LiveContext, u32), AppError> {
    let state = app.state::<AppState>();
    let settings = state.settings_snapshot();
    let (title, session_id) = {
        let rec = state.recording.lock().map_err(lock_err)?;
        let active = rec.as_ref().filter(|a| a.kind() == SessionKind::Meeting).ok_or(AppError::NotRecording)?;
        (active.title().to_owned(), active.id())
    };
    let (elapsed_ms, notepad) = state.with_notepad(|pad, now_ms| Ok((now_ms, pad.lines().to_vec())))?;
    let (lines, live_on) = match state.live.lock().map_err(lock_err)?.as_ref() {
        Some(h) => (h.buffer().last_minutes(elapsed_ms, LAST_MINUTES), true),
        None => (Vec::new(), false),
    };
    let brief = if settings.pre_meeting_brief {
        crate::brief::brief_for(app, None).unwrap_or_else(|e| {
            eprintln!("live Huginn: brief not read: {e}");
            None
        })
    } else {
        None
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
    Ok((ctx, session_id))
}

/// One press. A press while another is being answered fails with `AppError::Busy`.
pub async fn ask(app: AppHandle, wants_catch_up: bool) -> Result<LiveAnswer, AppError> {
    let state = app.state::<AppState>();
    let Some(_guard) = InFlight::begin(&state.live_ask.in_flight) else {
        return Err(AppError::Busy);
    };
    let snapshot = |thinking, answer, error| {
        let model = state.settings_snapshot().claude_model;
        let c = state.live_ask.cost.lock().map(|c| c.clone()).unwrap_or_default();
        LiveHuginn {
            thinking,
            answer,
            error,
            presses: c.presses,
            cost_usd: huginn::live_cost_usd(&model, c.input_tokens, c.output_tokens),
        }
    };
    report(&app, snapshot(true, None, None));
    let gather_app = app.clone();
    let gathered = tauri::async_runtime::spawn_blocking(move || gather(&gather_app, wants_catch_up))
        .await
        .map_err(|e| AppError::Internal { message: e.to_string() })
        .and_then(|r| r);
    let result = match gathered {
        Ok((ctx, session_id)) => {
            let settings = state.settings_snapshot();
            let r = huginn::live_ask(&settings, &keychain::get_key, &ctx).await;
            if let Ok(a) = &r {
                state.live_ask.cost.lock().map_err(lock_err)?.add(session_id, a.input_tokens, a.output_tokens);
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn second_press_while_in_flight_is_refused() {
        let flag = AtomicBool::new(false);
        let first = InFlight::begin(&flag).expect("first press runs");
        assert!(InFlight::begin(&flag).is_none(), "second press is refused");
        drop(first);
        assert!(InFlight::begin(&flag).is_some(), "free again after the first ends");
    }

    #[test]
    fn cost_adds_up_within_a_recording_and_resets_for_the_next() {
        let mut c = LiveCost::default();
        c.add(7, 1_000, 100);
        c.add(7, 2_000, 200);
        assert_eq!((c.presses, c.input_tokens, c.output_tokens), (2, 3_000, 300));
        c.add(8, 10, 1);
        assert_eq!((c.session_id, c.presses, c.input_tokens, c.output_tokens), (8, 1, 10, 1));
    }
}
