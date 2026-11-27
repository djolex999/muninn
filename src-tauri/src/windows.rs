//! The Meetings and Settings windows. Created from code on first use (nothing declared in
//! tauri.conf.json), shown and focused on later uses.

use serde::{Deserialize, Serialize};
use specta::Type;
use tauri::{AppHandle, Manager, State, WebviewUrl, WebviewWindowBuilder};
use tauri_specta::Event;

use crate::error::AppError;
use crate::state::AppState;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "lowercase")]
pub enum AppWindow {
    Meetings,
    Settings,
    Notepad,
    /// The Huginn chat during a call.
    Huginn,
}

impl AppWindow {
    /// The window label; `main.tsx` routes on it and `capabilities/default.json` lists it.
    pub fn label(self) -> &'static str {
        match self {
            Self::Meetings => "meetings",
            Self::Settings => "settings",
            Self::Notepad => "notepad",
            Self::Huginn => "huginn",
        }
    }

    fn size(self) -> (f64, f64) {
        match self {
            Self::Meetings => (980.0, 680.0),
            Self::Settings => (640.0, 720.0),
            Self::Notepad => (760.0, 720.0),
            Self::Huginn => (420.0, 620.0),
        }
    }

    fn min_size(self) -> (f64, f64) {
        match self {
            Self::Huginn => (320.0, 360.0),
            _ => (560.0, 420.0),
        }
    }
}

/// Shows and focuses the window, creating it the first time (or after it was closed).
pub fn open(app: &AppHandle, which: AppWindow) -> Result<(), AppError> {
    if let Some(window) = app.get_webview_window(which.label()) {
        window.show().map_err(window_err)?;
        window.unminimize().map_err(window_err)?;
        window.set_focus().map_err(window_err)?;
        apply_on_top(app);
        return Ok(());
    }
    let (width, height) = which.size();
    let (min_w, min_h) = which.min_size();
    let window = WebviewWindowBuilder::new(app, which.label(), WebviewUrl::App("index.html".into()))
        .title("Muninn")
        .inner_size(width, height)
        .min_inner_size(min_w, min_h)
        .resizable(true)
        .decorations(true)
        .build()
        .map_err(window_err)?;
    window.set_focus().map_err(window_err)?;
    apply_on_top(app);
    Ok(())
}

/// The notepad and the Huginn chat float above the call (Meet, Zoom) while a conversation
/// records, so they stay next to it; after Stop they are normal windows again.
pub fn notepad_on_top(recording: Option<crate::capture::session::SessionKind>) -> bool {
    use crate::capture::session::SessionKind;
    matches!(recording, Some(SessionKind::Meeting | SessionKind::InPerson))
}

/// Applies `notepad_on_top` to the notepad and Huginn windows that are open: on top, and on
/// every Space so a full-screen call does not hide them. Failures only log; they never stop a
/// recording.
pub fn apply_on_top(app: &AppHandle) {
    let kind = app
        .state::<AppState>()
        .recording
        .lock()
        .ok()
        .and_then(|r| r.as_ref().map(crate::capture::session::Active::kind));
    let on = notepad_on_top(kind);
    for which in [AppWindow::Notepad, AppWindow::Huginn] {
        let Some(window) = app.get_webview_window(which.label()) else {
            continue;
        };
        if let Err(e) = window.set_always_on_top(on) {
            eprintln!("{} on top: {e}", which.label());
        }
        if let Err(e) = window.set_visible_on_all_workspaces(on) {
            eprintln!("{} on all Spaces: {e}", which.label());
        }
    }
}

pub const PROMPT_LABEL: &str = "prompt";
const PROMPT_SIZE: (f64, f64) = (380.0, 170.0);
const PROMPT_MARGIN: f64 = 12.0;
/// Clear of the menu bar on every Mac (the notch models are the tallest, about 38 pt).
const PROMPT_TOP: f64 = 44.0;

/// Top right of the primary display, in logical points.
fn prompt_position(app: &AppHandle, width: f64) -> (f64, f64) {
    match app.primary_monitor() {
        Ok(Some(monitor)) => {
            let scale = monitor.scale_factor();
            let origin = monitor.position().to_logical::<f64>(scale);
            let size = monitor.size().to_logical::<f64>(scale);
            (origin.x + size.width - width - PROMPT_MARGIN, origin.y + PROMPT_TOP)
        }
        _ => (PROMPT_MARGIN, PROMPT_TOP),
    }
}

/// Shows the small "Snimam?" window: borderless, always on top, in no Dock or app switcher, and
/// created unfocused so it never pulls the keyboard away from the call. The first click still
/// works on it (`accept_first_mouse`). Built per prompt and destroyed on the answer; an open one
/// is only shown again.
pub fn open_prompt(app: &AppHandle) -> Result<(), AppError> {
    if let Some(window) = app.get_webview_window(PROMPT_LABEL) {
        return window.show().map_err(window_err);
    }
    let (width, height) = PROMPT_SIZE;
    let (x, y) = prompt_position(app, width);
    WebviewWindowBuilder::new(app, PROMPT_LABEL, WebviewUrl::App("index.html".into()))
        .title("Muninn")
        .inner_size(width, height)
        .position(x, y)
        .resizable(false)
        .decorations(false)
        .transparent(true)
        .shadow(true)
        .always_on_top(true)
        .visible_on_all_workspaces(true)
        .skip_taskbar(true)
        .focused(false)
        .accept_first_mouse(true)
        .build()
        .map(|_| ())
        .map_err(window_err)
}

pub fn close_prompt(app: &AppHandle) {
    if let Some(window) = app.get_webview_window(PROMPT_LABEL) {
        if let Err(e) = window.destroy() {
            eprintln!("could not close the prompt window: {e}");
        }
    }
}

/// A click on the notification brings the prompt window forward; it never answers.
pub fn focus_prompt(app: &AppHandle) {
    if let Some(window) = app.get_webview_window(PROMPT_LABEL) {
        let _ = window.show();
        let _ = window.set_focus();
    }
}

fn window_err(e: tauri::Error) -> AppError {
    AppError::Internal {
        message: format!("window: {e}"),
    }
}

#[tauri::command]
#[specta::specta]
pub fn open_window(app: AppHandle, label: AppWindow) -> Result<(), AppError> {
    open(&app, label)
}

/// Asks the notepad window which note to show. `path: None` means the live recording.
#[derive(Debug, Clone, Serialize, Deserialize, Type, Event)]
pub struct NotepadRequested {
    pub path: Option<String>,
}

/// Opens (or focuses) the notepad window. With a `path` it shows that note; without one it shows
/// the live recording (or, when nothing records, an empty state). A window that does not exist
/// yet reads the pending path with `take_pending_notepad` when it starts; an open one hears
/// `NotepadRequested`.
#[tauri::command]
#[specta::specta]
pub fn open_notepad(app: AppHandle, state: State<'_, AppState>, path: Option<String>) -> Result<(), AppError> {
    *state
        .pending_notepad
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner) = path.clone();
    open(&app, AppWindow::Notepad)?;
    let _ = NotepadRequested { path }.emit(&app);
    Ok(())
}

/// The note path the notepad window was asked to show before it existed (cleared on read).
#[tauri::command]
#[specta::specta]
pub fn take_pending_notepad(state: State<'_, AppState>) -> Option<String> {
    state
        .pending_notepad
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .take()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_notepad_stays_on_top_only_while_a_conversation_records() {
        use crate::capture::session::SessionKind;
        assert!(notepad_on_top(Some(SessionKind::Meeting)));
        assert!(notepad_on_top(Some(SessionKind::InPerson)));
        assert!(!notepad_on_top(Some(SessionKind::Idea)));
        assert!(!notepad_on_top(Some(SessionKind::Clip)));
        assert!(!notepad_on_top(None), "after Stop it is a normal window again");
    }

    #[test]
    fn labels_match_the_frontend_routes() {
        assert_eq!(AppWindow::Meetings.label(), "meetings");
        assert_eq!(AppWindow::Settings.label(), "settings");
        assert_eq!(AppWindow::Notepad.label(), "notepad");
        assert_eq!(AppWindow::Huginn.label(), "huginn");
        assert_eq!(serde_json::to_string(&AppWindow::Notepad).unwrap(), "\"notepad\"");
        assert_eq!(serde_json::to_string(&AppWindow::Meetings).unwrap(), "\"meetings\"");
    }
}
