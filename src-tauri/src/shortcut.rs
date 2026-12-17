//! The global shortcuts: meeting start/stop, idea, save moment (all configurable) and the marked
//! moment (fixed). Only key presses act (the plugin also reports releases).

use std::str::FromStr;

use tauri::AppHandle;
use tauri_plugin_global_shortcut::{GlobalShortcutExt, Shortcut, ShortcutState};

use crate::controller;
use crate::error::AppError;
use crate::moment;

fn shortcut_err(shortcut: &str, e: impl std::fmt::Display) -> AppError {
    AppError::Settings {
        message: format!("shortcut \"{shortcut}\": {e}"),
    }
}

/// Parses the plugin's accelerator syntax without registering anything.
pub fn parse(shortcut: &str) -> Result<Shortcut, AppError> {
    Shortcut::from_str(shortcut).map_err(|e| shortcut_err(shortcut, e))
}

/// Registers `shortcut` to run `handler` on a key press. Fails if it is malformed or taken by
/// another app.
pub fn register_with(
    app: &AppHandle,
    shortcut: &str,
    handler: impl Fn(&AppHandle) + Send + Sync + 'static,
) -> Result<(), AppError> {
    let parsed = parse(shortcut)?;
    app.global_shortcut()
        .on_shortcut(parsed, move |app, _shortcut, event| {
            if event.state == ShortcutState::Pressed {
                handler(app);
            }
        })
        .map_err(|e| shortcut_err(shortcut, e))
}

/// The three user-configurable shortcuts.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Action {
    /// Start and stop a meeting recording.
    Toggle,
    /// Start and stop an idea recording.
    Idea,
    /// Save a moment from watch mode.
    SaveMoment,
}

/// Registers `shortcut` for `action`.
pub fn register_action(app: &AppHandle, shortcut: &str, action: Action) -> Result<(), AppError> {
    match action {
        Action::Toggle => register_with(app, shortcut, |app| {
            let app = app.clone();
            tauri::async_runtime::spawn(async move { controller::toggle(&app).await });
        }),
        Action::Idea => register_with(app, shortcut, |app| {
            let app = app.clone();
            tauri::async_runtime::spawn(async move { controller::toggle_idea(&app).await });
        }),
        Action::SaveMoment => register_with(app, shortcut, |app| {
            let app = app.clone();
            tauri::async_runtime::spawn(async move { moment::save_from_shortcut(&app).await });
        }),
    }
}

/// Registers `shortcut` to toggle a meeting recording.
pub fn register(app: &AppHandle, shortcut: &str) -> Result<(), AppError> {
    register_action(app, shortcut, Action::Toggle)
}

pub fn unregister(app: &AppHandle, shortcut: &str) -> Result<(), AppError> {
    let parsed = parse(shortcut)?;
    app.global_shortcut()
        .unregister(parsed)
        .map_err(|e| shortcut_err(shortcut, e))
}

/// The marked-moment shortcut. Global, but only registered while a recording runs. Not
/// user-configurable yet. Note that another app's own Cmd+M (minimize window) loses to it
/// while recording.
pub const MOMENT_SHORTCUT: &str = "CmdOrCtrl+M";

/// Registers the moment shortcut (call when a recording starts).
pub fn register_moment(app: &AppHandle) -> Result<(), AppError> {
    let parsed = parse(MOMENT_SHORTCUT)?;
    app.global_shortcut()
        .on_shortcut(parsed, |app, _shortcut, event| {
            if event.state == ShortcutState::Pressed {
                let app = app.clone();
                // The notepad write is a small file write: off the shortcut callback's thread.
                tauri::async_runtime::spawn_blocking(move || {
                    if let Err(e) = controller::add_moment(&app) {
                        eprintln!("marked moment: {e}");
                    }
                });
            }
        })
        .map_err(|e| shortcut_err(MOMENT_SHORTCUT, e))
}

/// Forces an answer to what they said last, past the question gate and the gap (a meeting
/// recording only). Fixed, like the moment shortcut. Three modifiers: Cmd/Ctrl+Shift+K belongs to
/// Teams (raise hand) and Firefox (web console), and a global shortcut takes the key from them.
pub const ANSWER_SHORTCUT: &str = "CmdOrCtrl+Alt+Shift+K";

/// Registers the "Answer that" shortcut (call when a meeting recording starts).
pub fn register_answer_now(app: &AppHandle) -> Result<(), AppError> {
    register_with(app, ANSWER_SHORTCUT, |app| {
        let app = app.clone();
        tauri::async_runtime::spawn(async move {
            if let Err(e) = crate::live::ask::answer_now(app).await {
                if !matches!(e, AppError::Busy) {
                    eprintln!("answer that: {e}");
                }
            }
        });
    })
}

/// Unregisters the "Answer that" shortcut (call when a recording stops or is discarded).
pub fn unregister_answer_now(app: &AppHandle) -> Result<(), AppError> {
    unregister(app, ANSWER_SHORTCUT)
}

/// Registers the live Huginn shortcut (a meeting recording only; unregistered at stop).
pub fn register_live(app: &AppHandle, shortcut: &str) -> Result<(), AppError> {
    register_with(app, shortcut, |app| {
        let app = app.clone();
        tauri::async_runtime::spawn(async move {
            // The event already tells the notepad; a refused second press needs no noise.
            if let Err(e) = crate::live::ask::ask(app, false).await {
                if !matches!(e, AppError::Busy) {
                    eprintln!("live Huginn: {e}");
                }
            }
        });
    })
}

/// Unregisters the moment shortcut (call when a recording stops or is discarded).
pub fn unregister_moment(app: &AppHandle) -> Result<(), AppError> {
    unregister(app, MOMENT_SHORTCUT)
}

/// Moves the shortcut from `old` to `new`. The new one is registered first, so if that fails
/// the old one keeps working.
pub fn change(app: &AppHandle, action: Action, old: &str, new: &str) -> Result<(), AppError> {
    if old == new {
        return Ok(());
    }
    register_action(app, new, action)?;
    if let Err(e) = unregister(app, old) {
        // The old key may never have been registered (startup failure): not worth failing.
        eprintln!("could not unregister the old shortcut: {e}");
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_default_and_common_forms_parse() {
        assert!(parse("CmdOrCtrl+Shift+M").is_ok());
        assert!(parse("Alt+Shift+R").is_ok());
        assert!(parse("CommandOrControl+Alt+Space").is_ok());
    }

    #[test]
    fn the_moment_shortcut_parses() {
        assert!(parse(MOMENT_SHORTCUT).is_ok());
    }

    #[test]
    fn the_answer_shortcut_parses_and_collides_with_no_default() {
        use crate::settings::{Settings, DEFAULT_IDEA_SHORTCUT, DEFAULT_MOMENT_SHORTCUT, DEFAULT_SHORTCUT};
        let answer = parse(ANSWER_SHORTCUT).unwrap();
        for other in [DEFAULT_SHORTCUT, DEFAULT_IDEA_SHORTCUT, DEFAULT_MOMENT_SHORTCUT, MOMENT_SHORTCUT, &Settings::default().live_shortcut] {
            assert_ne!(answer, parse(other).unwrap(), "{other}");
        }
    }

    #[test]
    fn the_new_defaults_parse_and_do_not_collide() {
        use crate::settings::{DEFAULT_IDEA_SHORTCUT, DEFAULT_MOMENT_SHORTCUT, DEFAULT_SHORTCUT};
        let all = [DEFAULT_SHORTCUT, DEFAULT_IDEA_SHORTCUT, DEFAULT_MOMENT_SHORTCUT, MOMENT_SHORTCUT]
            .map(|s| parse(s).unwrap());
        for (i, a) in all.iter().enumerate() {
            for b in &all[i + 1..] {
                assert_ne!(a, b);
            }
        }
    }

    #[test]
    fn garbage_is_rejected_with_the_string_in_the_message() {
        let err = parse("Hyper+Banana+??").unwrap_err();
        assert!(err.to_string().contains("Hyper+Banana+??"));
        assert!(parse("").is_err());
    }
}
