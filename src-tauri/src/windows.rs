//! The Meetings and Settings windows. Created from code on first use (nothing declared in
//! tauri.conf.json), shown and focused on later uses.

use serde::{Deserialize, Serialize};
use specta::Type;
use tauri::{AppHandle, Manager, WebviewUrl, WebviewWindowBuilder};

use crate::error::AppError;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "lowercase")]
pub enum AppWindow {
    Meetings,
    Settings,
}

impl AppWindow {
    /// The window label; `main.tsx` routes on it and `capabilities/default.json` lists it.
    pub fn label(self) -> &'static str {
        match self {
            Self::Meetings => "meetings",
            Self::Settings => "settings",
        }
    }

    fn size(self) -> (f64, f64) {
        match self {
            Self::Meetings => (980.0, 680.0),
            Self::Settings => (640.0, 720.0),
        }
    }
}

/// Shows and focuses the window, creating it the first time (or after it was closed).
pub fn open(app: &AppHandle, which: AppWindow) -> Result<(), AppError> {
    if let Some(window) = app.get_webview_window(which.label()) {
        window.show().map_err(window_err)?;
        window.unminimize().map_err(window_err)?;
        return window.set_focus().map_err(window_err);
    }
    let (width, height) = which.size();
    let window = WebviewWindowBuilder::new(app, which.label(), WebviewUrl::App("index.html".into()))
        .title("Muninn")
        .inner_size(width, height)
        .min_inner_size(560.0, 420.0)
        .resizable(true)
        .decorations(true)
        .build()
        .map_err(window_err)?;
    window.set_focus().map_err(window_err)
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn labels_match_the_frontend_routes() {
        assert_eq!(AppWindow::Meetings.label(), "meetings");
        assert_eq!(AppWindow::Settings.label(), "settings");
        assert_eq!(serde_json::to_string(&AppWindow::Meetings).unwrap(), "\"meetings\"");
    }
}
