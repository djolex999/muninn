//! The "Snimam?" prompt: a small window plus a notification, each with the same two answers.
//! `answer` is the ONLY code path from detection to a recording, and it runs only on a click.
//! Both answer paths (window and notification) can fire; the second one finds the prompt already
//! answered and does nothing.

use std::sync::Mutex;
use std::time::Duration;

use serde::{Deserialize, Serialize};
use specta::Type;
use tauri::{AppHandle, Manager, State};
use tauri_plugin_notification::{Action, ActionPerformed, ActionType, NotificationExt};
use tauri_specta::Event;

use crate::controller::{self, SHORTCUT_TITLE};
use crate::detect::{PromptKind, PromptSpec, PROMPT_TITLE};
use crate::error::AppError;
use crate::notify::notify;
use crate::state::AppState;
use crate::vir_hook::{self, NoteRef};
use crate::{tray, windows};

/// A prompt nobody answers counts as "Not now" after this long.
const AUTO_DISMISS: Duration = Duration::from_secs(60);
/// Notification ids of prompts are `BASE + prompt id`, so a click on any other Muninn
/// notification is not mistaken for an answer.
const NOTIFICATION_ID_BASE: i32 = 7_000_000;
const NOTIFICATION_ID_SPAN: i32 = 1_000_000;

const ONLINE_ACTIONS: &str = "meeting-online";
const IN_PERSON_ACTIONS: &str = "meeting-in-person";
const VIR_ACTIONS: &str = "vir-ask";
const ACTION_RECORD: &str = "record";
const ACTION_NOT_NOW: &str = "not-now";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Type)]
pub enum PromptAnswer {
    Record,
    NotNow,
}

#[derive(Debug, Clone, Serialize, Type)]
pub struct PromptInfo {
    pub id: u32,
    pub kind: PromptKind,
    pub title: String,
    pub body: String,
}

/// The prompt window follows this: re-read `current_prompt` when it fires.
#[derive(Debug, Clone, Serialize, Deserialize, Type, Event)]
pub struct PromptChanged {
    pub id: Option<u32>,
}

/// "Ask and record" was chosen for an in-person event. M10 consumes it.
#[derive(Debug, Clone, Serialize, Deserialize, Type, Event)]
pub struct InPersonRequested {
    pub title: String,
}

/// What an answer asks the app to do.
#[derive(Debug, PartialEq, Eq)]
pub enum Outcome {
    /// Start a recording with this title.
    Start(String),
    /// Hand over to the in-person start screen with this event title.
    InPerson(String),
    /// "Send" on the Vir prompt: hand this note to Vir.
    SendVir(NoteRef),
    /// Answered with "Not now" / "Skip": nothing happens.
    Dismissed,
    /// Not the current prompt (already answered, or replaced): nothing happens.
    Stale,
}

/// At most one prompt is open. Answering removes it, so a second answer is `Stale`.
#[derive(Default)]
pub struct PromptSlot {
    last_id: u32,
    current: Option<(u32, PromptSpec)>,
}

impl PromptSlot {
    /// Opens a prompt (replacing an unanswered one) and returns its id.
    pub fn open(&mut self, spec: PromptSpec) -> u32 {
        self.last_id += 1;
        self.current = Some((self.last_id, spec));
        self.last_id
    }

    pub fn current_id(&self) -> Option<u32> {
        self.current.as_ref().map(|(id, _)| *id)
    }

    pub fn info(&self) -> Option<PromptInfo> {
        self.current.as_ref().map(|(id, spec)| PromptInfo {
            id: *id,
            kind: spec.kind,
            title: spec.title.clone(),
            body: spec.body.clone(),
        })
    }

    pub fn answer(&mut self, id: u32, answer: PromptAnswer) -> Outcome {
        if self.current_id() != Some(id) {
            return Outcome::Stale;
        }
        let Some((_, spec)) = self.current.take() else {
            return Outcome::Stale;
        };
        match (answer, spec.kind) {
            (PromptAnswer::NotNow, _) => Outcome::Dismissed,
            (PromptAnswer::Record, PromptKind::Online) => {
                Outcome::Start(spec.event_title.unwrap_or_else(|| SHORTCUT_TITLE.to_owned()))
            }
            (PromptAnswer::Record, PromptKind::InPerson) => {
                Outcome::InPerson(spec.event_title.unwrap_or_else(|| SHORTCUT_TITLE.to_owned()))
            }
            (PromptAnswer::Record, PromptKind::VirAsk) => {
                spec.vir_note.map_or(Outcome::Dismissed, Outcome::SendVir)
            }
        }
    }
}

/// Applies an answer to the slot and runs the matching closure at most once. Returns whether the
/// answer counted (false: stale, nothing was done). The closures are the seam the tests use.
pub fn apply_answer(
    slot: &Mutex<PromptSlot>,
    id: u32,
    answer: PromptAnswer,
    start: impl FnOnce(String),
    in_person: impl FnOnce(String),
    send_vir: impl FnOnce(NoteRef),
) -> bool {
    let outcome = slot
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .answer(id, answer);
    match outcome {
        Outcome::Start(title) => start(title),
        Outcome::InPerson(title) => in_person(title),
        Outcome::SendVir(note) => send_vir(note),
        Outcome::Dismissed => {}
        Outcome::Stale => return false,
    }
    true
}

/// The shared answer path for the window buttons, the notification buttons and the 60 s timer.
pub fn answer(app: &AppHandle, id: u32, answer: PromptAnswer) {
    let state = app.state::<AppState>();
    let counted = apply_answer(
        &state.prompt,
        id,
        answer,
        |title| {
            let app = app.clone();
            tauri::async_runtime::spawn(async move {
                match controller::start(&app, title).await {
                    Ok(_) | Err(AppError::AlreadyRecording | AppError::Busy) => {}
                    Err(e) => {
                        eprintln!("could not start from the prompt: {e}");
                        notify(&app, &format!("Could not start recording: {e}"));
                    }
                }
            });
        },
        |title| {
            *state
                .pending_in_person
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(title.clone());
            let _ = InPersonRequested { title }.emit(app);
            tray::show_popover(app);
        },
        |note| vir_hook::send_after_ask(app, note),
    );
    if counted {
        windows::close_prompt(app);
        let _ = PromptChanged { id: None }.emit(app);
    }
}

/// Opens the prompt window and sends the notification. Called by the detector thread.
pub fn show(app: &AppHandle, spec: PromptSpec) {
    let state = app.state::<AppState>();
    let kind = spec.kind;
    let notification_title = if spec.title == PROMPT_TITLE || kind == PromptKind::VirAsk {
        spec.title.clone()
    } else {
        format!("{PROMPT_TITLE} {}", spec.title)
    };
    let body = spec.body.clone();
    let id = state
        .prompt
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .open(spec);

    if let Err(e) = windows::open_prompt(app) {
        eprintln!("could not open the prompt window: {e}");
    }
    let _ = PromptChanged { id: Some(id) }.emit(app);

    let shown = app
        .notification()
        .builder()
        .id(NOTIFICATION_ID_BASE + i32::try_from(id % 1_000_000).unwrap_or(0))
        .title(notification_title)
        .body(body)
        .action_type_id(match kind {
            PromptKind::Online => ONLINE_ACTIONS,
            PromptKind::InPerson => IN_PERSON_ACTIONS,
            PromptKind::VirAsk => VIR_ACTIONS,
        })
        .show();
    if let Err(e) = shown {
        eprintln!("prompt notification not shown: {e}");
    }

    let timer_app = app.clone();
    let timer = std::thread::Builder::new()
        .name("prompt-timeout".to_owned())
        .spawn(move || {
            std::thread::sleep(AUTO_DISMISS);
            answer(&timer_app, id, PromptAnswer::NotNow);
        });
    if let Err(e) = timer {
        eprintln!("prompt timeout not started: {e}");
    }
}

// ---------- notification buttons ----------

#[derive(Debug, PartialEq, Eq)]
enum ActionKind {
    Tap,
    Answer(PromptAnswer),
    Other,
}

/// Maps what the notification reports. Desktop notifications report the action id, but macOS
/// tells actions apart by their title, so both spellings are accepted.
fn classify_action(action_id: &str) -> ActionKind {
    match action_id.to_lowercase().as_str() {
        "tap" => ActionKind::Tap,
        "record" | "ask and record" | "send" => ActionKind::Answer(PromptAnswer::Record),
        "not-now" | "not now" | "skip" => ActionKind::Answer(PromptAnswer::NotNow),
        _ => ActionKind::Other,
    }
}

fn prompt_id_of(notification_id: i32) -> Option<u32> {
    let offset = notification_id.checked_sub(NOTIFICATION_ID_BASE)?;
    (0..NOTIFICATION_ID_SPAN)
        .contains(&offset)
        .then(|| u32::try_from(offset).ok())
        .flatten()
}

/// The prompt a notification click may answer. The notification id carries the prompt's id modulo
/// 1,000,000: a readable id that is not ours, or belongs to an older prompt (a banner left in
/// Notification Center), answers nothing, so an old "Send" can never answer a newer question.
/// An unreadable notification is judged by its action alone.
fn action_target(notification_id: Option<i32>, current: Option<u32>) -> Option<u32> {
    let current = current?;
    match notification_id {
        None => Some(current),
        Some(n) => (prompt_id_of(n)? == current % 1_000_000).then_some(current),
    }
}

fn on_notification_action(app: &AppHandle, performed: &ActionPerformed) {
    let state = app.state::<AppState>();
    let current = state
        .prompt
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .current_id();
    let Some(id) = action_target(performed.notification().map(|n| n.id()), current) else {
        return;
    };
    match classify_action(performed.action_id()) {
        ActionKind::Tap => windows::focus_prompt(app),
        ActionKind::Answer(a) => answer(app, id, a),
        ActionKind::Other => {}
    }
}

/// Registers the two button sets and the handler. Called once at startup.
pub fn register_notification_actions(app: &AppHandle) -> Result<(), AppError> {
    let notification_err = |e: tauri_plugin_notification::Error| AppError::Internal {
        message: format!("notification actions: {e}"),
    };
    let set = |id: &str, record: &str, skip: &str| {
        ActionType::builder(id)
            .actions(vec![
                Action::builder(ACTION_RECORD, record).build(),
                Action::builder(ACTION_NOT_NOW, skip).build(),
            ])
            .build()
    };
    let notifications = app.notification();
    notifications
        .register_action_types(vec![
            set(ONLINE_ACTIONS, "Record", "Not now"),
            set(IN_PERSON_ACTIONS, "Ask and record", "Skip"),
            set(VIR_ACTIONS, "Send", "Skip"),
        ])
        .map_err(notification_err)?;
    let handle = app.clone();
    notifications
        .on_action(move |performed| on_notification_action(&handle, performed))
        .map_err(notification_err)
}

// ---------- commands ----------

#[tauri::command]
#[specta::specta]
pub fn current_prompt(state: State<'_, AppState>) -> Option<PromptInfo> {
    state
        .prompt
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .info()
}

#[tauri::command]
#[specta::specta]
pub fn answer_prompt(app: AppHandle, id: u32, answer: PromptAnswer) {
    self::answer(&app, id, answer);
}

/// The event title "Ask and record" stored before the in-person start screen (M10) exists
/// (cleared on read).
#[tauri::command]
#[specta::specta]
pub fn take_pending_in_person(state: State<'_, AppState>) -> Option<String> {
    state
        .pending_in_person
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .take()
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;

    use super::*;

    fn spec(kind: PromptKind, event_title: Option<&str>) -> PromptSpec {
        PromptSpec {
            kind,
            title: "Snimam?".to_owned(),
            body: "Zoom is using your mic.".to_owned(),
            event_title: event_title.map(str::to_owned),
            source: "mic:Zoom".to_owned(),
            vir_note: None,
        }
    }

    fn vir_note() -> NoteRef {
        NoteRef { path: "/n/a.md".to_owned(), kind: "meeting".to_owned(), title: "A".to_owned() }
    }

    /// Runs an answer with counting closures: (counted, starts, in_persons, titles seen).
    fn run(
        slot: &Mutex<PromptSlot>,
        id: u32,
        a: PromptAnswer,
    ) -> (bool, u32, u32, Vec<String>) {
        let starts = Cell::new(0);
        let people = Cell::new(0);
        let titles = std::cell::RefCell::new(Vec::new());
        let counted = apply_answer(
            slot,
            id,
            a,
            |t| {
                starts.set(starts.get() + 1);
                titles.borrow_mut().push(t);
            },
            |t| {
                people.set(people.get() + 1);
                titles.borrow_mut().push(t);
            },
            |n| titles.borrow_mut().push(format!("vir:{}", n.path)),
        );
        (counted, starts.get(), people.get(), titles.into_inner())
    }

    #[test]
    fn the_vir_prompt_sends_only_on_send_and_skip_sends_nothing() {
        let slot = Mutex::new(PromptSlot::default());
        let ask = PromptSpec {
            kind: PromptKind::VirAsk,
            vir_note: Some(vir_note()),
            ..spec(PromptKind::VirAsk, None)
        };
        let id = slot.lock().unwrap().open(ask.clone());
        assert_eq!(run(&slot, id, PromptAnswer::Record), (true, 0, 0, vec!["vir:/n/a.md".to_owned()]));
        assert_eq!(run(&slot, id, PromptAnswer::Record), (false, 0, 0, vec![]), "answered once");
        let id = slot.lock().unwrap().open(ask);
        assert_eq!(run(&slot, id, PromptAnswer::NotNow), (true, 0, 0, vec![]), "Skip and the 60 s timer send nothing");
    }

    #[test]
    fn record_starts_once_and_a_second_answer_does_nothing() {
        let slot = Mutex::new(PromptSlot::default());
        let id = slot.lock().unwrap().open(spec(PromptKind::Online, Some("Rivian prep")));
        assert_eq!(run(&slot, id, PromptAnswer::Record), (true, 1, 0, vec!["Rivian prep".to_owned()]));
        assert_eq!(run(&slot, id, PromptAnswer::Record), (false, 0, 0, vec![]));
        assert_eq!(run(&slot, id, PromptAnswer::NotNow), (false, 0, 0, vec![]));
        assert!(slot.lock().unwrap().info().is_none());
    }

    #[test]
    fn record_without_an_event_uses_the_default_title() {
        let slot = Mutex::new(PromptSlot::default());
        let id = slot.lock().unwrap().open(spec(PromptKind::Online, None));
        assert_eq!(run(&slot, id, PromptAnswer::Record).3, vec![SHORTCUT_TITLE.to_owned()]);
    }

    #[test]
    fn not_now_and_skip_never_start_anything() {
        for kind in [PromptKind::Online, PromptKind::InPerson] {
            let slot = Mutex::new(PromptSlot::default());
            let id = slot.lock().unwrap().open(spec(kind, Some("x")));
            assert_eq!(run(&slot, id, PromptAnswer::NotNow), (true, 0, 0, vec![]));
        }
    }

    #[test]
    fn ask_and_record_hands_over_instead_of_starting() {
        let slot = Mutex::new(PromptSlot::default());
        let id = slot.lock().unwrap().open(spec(PromptKind::InPerson, Some("Mentor coffee")));
        assert_eq!(run(&slot, id, PromptAnswer::Record), (true, 0, 1, vec!["Mentor coffee".to_owned()]));
    }

    #[test]
    fn an_answer_for_a_replaced_prompt_is_stale() {
        let slot = Mutex::new(PromptSlot::default());
        let old = slot.lock().unwrap().open(spec(PromptKind::Online, None));
        let new = slot.lock().unwrap().open(spec(PromptKind::Online, None));
        assert_ne!(old, new);
        assert_eq!(run(&slot, old, PromptAnswer::Record), (false, 0, 0, vec![]));
        assert_eq!(run(&slot, new, PromptAnswer::Record).1, 1);
    }

    #[test]
    fn the_window_reads_the_open_prompt() {
        let mut slot = PromptSlot::default();
        assert!(slot.info().is_none());
        let id = slot.open(spec(PromptKind::InPerson, None));
        let info = slot.info().unwrap();
        assert_eq!((info.id, info.kind), (id, PromptKind::InPerson));
        assert_eq!(info.body, "Zoom is using your mic.");
    }

    #[test]
    fn notification_actions_are_read_by_id_and_by_title() {
        assert_eq!(classify_action("tap"), ActionKind::Tap);
        for a in ["record", "Record", "Ask and record", "Send"] {
            assert_eq!(classify_action(a), ActionKind::Answer(PromptAnswer::Record), "{a}");
        }
        for a in ["not-now", "Not now", "Skip"] {
            assert_eq!(classify_action(a), ActionKind::Answer(PromptAnswer::NotNow), "{a}");
        }
        assert_eq!(classify_action("dismiss"), ActionKind::Other);
    }

    #[test]
    fn an_old_banner_cannot_answer_a_newer_prompt() {
        // E2: prompt 5 timed out, prompt 6 is open; a click on prompt 5's banner is ignored.
        assert_eq!(action_target(Some(NOTIFICATION_ID_BASE + 5), Some(6)), None);
        assert_eq!(action_target(Some(NOTIFICATION_ID_BASE + 6), Some(6)), Some(6));
        // The id wraps at 1,000,000, as `show` builds it.
        assert_eq!(action_target(Some(NOTIFICATION_ID_BASE + 2), Some(1_000_002)), Some(1_000_002));
        // Not a prompt notification, or nothing open.
        assert_eq!(action_target(Some(12), Some(6)), None);
        assert_eq!(action_target(Some(NOTIFICATION_ID_BASE + 6), None), None);
        // Unreadable: judged by its action alone.
        assert_eq!(action_target(None, Some(6)), Some(6));
    }

    #[test]
    fn only_our_notification_ids_are_prompts() {
        assert_eq!(prompt_id_of(NOTIFICATION_ID_BASE + 5), Some(5));
        assert_eq!(prompt_id_of(0), None);
        assert_eq!(prompt_id_of(NOTIFICATION_ID_BASE - 1), None);
        assert_eq!(prompt_id_of(NOTIFICATION_ID_BASE + NOTIFICATION_ID_SPAN), None);
    }
}
