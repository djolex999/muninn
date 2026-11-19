//! The global start/stop shortcut. Only key presses act (the plugin also reports releases).

use std::str::FromStr;

use tauri::AppHandle;
use tauri_plugin_global_shortcut::{GlobalShortcutExt, Shortcut, ShortcutState};

use crate::controller;
use crate::error::AppError;

fn shortcut_err(shortcut: &str, e: impl std::fmt::Display) -> AppError {
    AppError::Settings {
        message: format!("shortcut \"{shortcut}\": {e}"),
    }
}

/// Parses the plugin's accelerator syntax without registering anything.
pub fn parse(shortcut: &str) -> Result<Shortcut, AppError> {
    Shortcut::from_str(shortcut).map_err(|e| shortcut_err(shortcut, e))
}

/// Registers `shortcut` to toggle recording. Fails if it is malformed or taken by another app.
pub fn register(app: &AppHandle, shortcut: &str) -> Result<(), AppError> {
    let parsed = parse(shortcut)?;
    app.global_shortcut()
        .on_shortcut(parsed, |app, _shortcut, event| {
            if event.state == ShortcutState::Pressed {
                let app = app.clone();
                tauri::async_runtime::spawn(async move { controller::toggle(&app).await });
            }
        })
        .map_err(|e| shortcut_err(shortcut, e))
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

/// Unregisters the moment shortcut (call when a recording stops or is discarded).
pub fn unregister_moment(app: &AppHandle) -> Result<(), AppError> {
    unregister(app, MOMENT_SHORTCUT)
}

/// Moves the shortcut from `old` to `new`. The new one is registered first, so if that fails
/// the old one keeps working.
pub fn change(app: &AppHandle, old: &str, new: &str) -> Result<(), AppError> {
    if old == new {
        return Ok(());
    }
    register(app, new)?;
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
    fn garbage_is_rejected_with_the_string_in_the_message() {
        let err = parse("Hyper+Banana+??").unwrap_err();
        assert!(err.to_string().contains("Hyper+Banana+??"));
        assert!(parse("").is_err());
    }
}
