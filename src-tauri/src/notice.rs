//! The recording notice (M17): when an online meeting recording starts, a short text goes on the
//! clipboard so the user can paste it into the call chat. Never fails or delays a recording.

#[cfg(any(target_os = "macos", windows))]
use std::io::Write;
#[cfg(any(target_os = "macos", windows))]
use std::process::{Command, Stdio};

use tauri::AppHandle;

use crate::capture::session::SessionKind;
use crate::notify::notify;
use crate::settings::Settings;

/// The paste shortcut named in the notification.
#[cfg(target_os = "windows")]
const PASTE_KEYS: &str = "Ctrl+V";
#[cfg(not(target_os = "windows"))]
const PASTE_KEYS: &str = "⌘V";

/// The text to copy for a recording of `kind`, or `None` when nothing should be copied: the
/// notice is off, its text is blank, or the recording is not an online meeting.
pub fn notice_to_copy(settings: &Settings, kind: SessionKind) -> Option<String> {
    if !settings.recording_notice || kind != SessionKind::Meeting {
        return None;
    }
    let text = settings.recording_notice_text.trim();
    (!text.is_empty()).then(|| text.to_owned())
}

#[cfg(target_os = "macos")]
fn copy_to_clipboard(text: &str) -> std::io::Result<()> {
    let mut child = Command::new("/usr/bin/pbcopy")
        // A Finder-launched app has no LANG; without it pbcopy reads the bytes as MacRoman (🔴 garbles).
        .env("LANG", "en_US.UTF-8")
        .stdin(Stdio::piped()).spawn()?;
    // Dropping the handle closes stdin, which is what lets pbcopy finish.
    child
        .stdin
        .take()
        .ok_or_else(|| std::io::Error::other("pbcopy has no stdin"))?
        .write_all(text.as_bytes())?;
    let status = child.wait()?;
    if status.success() {
        Ok(())
    } else {
        Err(std::io::Error::other(format!("pbcopy exited with {status}")))
    }
}

/// What `clip.exe` reads from stdin: UTF-16LE with a byte order mark, so it takes the text as
/// Unicode instead of the OEM code page (which would garble "🔴", "č", "š").
#[cfg(any(windows, test))]
fn clip_bytes(text: &str) -> Vec<u8> {
    let mut bytes = vec![0xFF, 0xFE];
    for unit in text.encode_utf16() {
        bytes.extend_from_slice(&unit.to_le_bytes());
    }
    bytes
}

/// `clip.exe` from the system folder (`%SystemRoot%`, falling back to `C:\Windows`), never a
/// PATH lookup.
#[cfg(windows)]
fn clip_exe() -> std::path::PathBuf {
    let root = std::env::var_os("SystemRoot").unwrap_or_else(|| "C:\\Windows".into());
    std::path::PathBuf::from(root).join("System32").join("clip.exe")
}

#[cfg(windows)]
fn copy_to_clipboard(text: &str) -> std::io::Result<()> {
    use std::os::windows::process::CommandExt;
    let mut child = Command::new(clip_exe())
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .creation_flags(crate::moment::CREATE_NO_WINDOW)
        .spawn()?;
    // Dropping the handle closes stdin, which is what lets clip.exe finish.
    child
        .stdin
        .take()
        .ok_or_else(|| std::io::Error::other("clip.exe has no stdin"))?
        .write_all(&clip_bytes(text))?;
    let status = child.wait()?;
    if status.success() {
        Ok(())
    } else {
        Err(std::io::Error::other(format!("clip.exe exited with {status}")))
    }
}

/// No clipboard access on this platform yet: the caller logs the error and the recording goes on.
#[cfg(not(any(target_os = "macos", windows)))]
fn copy_to_clipboard(_text: &str) -> std::io::Result<()> {
    Err(std::io::Error::other("copying to the clipboard is not available on this platform yet"))
}

/// Copies the notice (if any) on a background thread and says so. A failure is only logged.
pub fn copy_on_start(app: &AppHandle, settings: &Settings, kind: SessionKind) {
    let Some(text) = notice_to_copy(settings, kind) else {
        return;
    };
    let app = app.clone();
    let spawned = std::thread::Builder::new().name("recording-notice".to_owned()).spawn(move || {
        match copy_to_clipboard(&text) {
            Ok(()) => notify(&app, &format!("Recording notice copied: paste it in the call chat ({PASTE_KEYS})")),
            Err(e) => eprintln!("recording notice not copied: {e}"),
        }
    });
    if let Err(e) = spawned {
        eprintln!("recording notice thread not started: {e}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn settings(on: bool, text: &str) -> Settings {
        Settings {
            recording_notice: on,
            recording_notice_text: text.to_owned(),
            ..Settings::default()
        }
    }

    #[test]
    fn an_online_meeting_with_the_notice_on_copies_the_text() {
        let s = Settings::default();
        let got = notice_to_copy(&s, SessionKind::Meeting).unwrap();
        assert!(got.contains("recording this call with Muninn"), "{got}");
        assert_eq!(notice_to_copy(&settings(true, "  Hi  "), SessionKind::Meeting).as_deref(), Some("Hi"));
    }

    #[test]
    fn clip_bytes_are_utf16le_with_a_bom() {
        assert_eq!(clip_bytes("Hi"), [0xFF, 0xFE, b'H', 0, b'i', 0]);
        // "č" is U+010D; "🔴" is U+1F534, a surrogate pair D83D DD34.
        assert_eq!(clip_bytes("č"), [0xFF, 0xFE, 0x0D, 0x01]);
        assert_eq!(clip_bytes("🔴"), [0xFF, 0xFE, 0x3D, 0xD8, 0x34, 0xDD]);
    }

    #[test]
    fn off_or_blank_copies_nothing() {
        assert_eq!(notice_to_copy(&settings(false, "Hi"), SessionKind::Meeting), None);
        assert_eq!(notice_to_copy(&settings(true, ""), SessionKind::Meeting), None);
        assert_eq!(notice_to_copy(&settings(true, " \n\t "), SessionKind::Meeting), None);
    }

    #[test]
    fn nothing_but_an_online_meeting_copies() {
        for kind in [SessionKind::InPerson, SessionKind::Idea, SessionKind::Clip] {
            assert_eq!(notice_to_copy(&Settings::default(), kind), None, "{kind:?}");
        }
    }

    #[test]
    fn old_settings_json_loads_with_the_notice_defaults() {
        let old: Settings = serde_json::from_str(r#"{"notes_folder":"/tmp/n"}"#).unwrap();
        assert!(old.recording_notice);
        assert_eq!(old.recording_notice_text, Settings::default().recording_notice_text);
        assert!(old.recording_notice_text.starts_with("🔴 Heads-up"));
    }
}
