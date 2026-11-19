//! Desktop notifications. Never fails the caller: a denied permission or a delivery error is
//! logged and ignored, so it cannot break a recording or the pipeline.

use tauri::AppHandle;
use tauri_plugin_notification::NotificationExt;

pub fn notify(app: &AppHandle, body: &str) {
    if let Err(e) = app.notification().builder().title("Muninn").body(body).show() {
        eprintln!("notification not shown: {e}");
    }
}
