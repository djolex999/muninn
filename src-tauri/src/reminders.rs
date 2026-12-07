//! "Add to Reminders" (M29): the user's own `Ja:` actions go to Apple Reminders, one way. Ticking a
//! reminder does not tick the note. Nothing here runs unless the user clicks, and it never reads
//! or changes any other reminder.
//!
//! Two layers. The EventKit calls (`authorization`, `request_access`, `add`) are a thin layer that
//! cannot run in tests. Everything else is pure or file-only: which actions qualify, the notes text
//! and due mapping, and the dedupe store `<app data>/reminders.json` that maps
//! `(note id, normalized action text)` to the reminder's identifier.
//!
//! Needs `com.apple.security.personal-information.calendars` in entitlements.plist (it covers
//! Reminders too) and `NSRemindersFullAccessUsageDescription` in Info.plist.

use std::collections::BTreeMap;
use std::path::Path;
use std::sync::{Mutex, PoisonError};

#[cfg(target_os = "macos")]
use std::sync::mpsc;
#[cfg(target_os = "macos")]
use std::time::Duration;

#[cfg(target_os = "macos")]
use block2::RcBlock;
#[cfg(any(target_os = "macos", test))]
use chrono::Datelike;
use chrono::NaiveDate;
#[cfg(target_os = "macos")]
use objc2::rc::Retained;
#[cfg(target_os = "macos")]
use objc2::runtime::Bool;
#[cfg(target_os = "macos")]
use objc2::AnyThread;
#[cfg(target_os = "macos")]
use objc2_event_kit::{EKAuthorizationStatus, EKEntityType, EKEventStore, EKReminder};
#[cfg(target_os = "macos")]
use objc2_foundation::{NSDateComponents, NSError, NSString};
use serde::{Deserialize, Serialize};
use specta::Type;

use crate::actions::{Action, Owner};
use crate::calendar::CalAuth;
use crate::error::AppError;
use crate::notes;

const STORE_VERSION: u32 = 1;
/// How long the first click waits for the person to answer the macOS permission dialog.
#[cfg(target_os = "macos")]
const ACCESS_WAIT: Duration = Duration::from_secs(120);

// ---------- EventKit (thin layer, not testable) ----------

#[cfg(target_os = "macos")]
thread_local! {
    // EKEventStore is not Send: each worker thread that talks to Reminders keeps its own.
    static STORE: Retained<EKEventStore> = unsafe { EKEventStore::init(EKEventStore::alloc()) };
}

#[cfg(target_os = "macos")]
pub fn authorization() -> CalAuth {
    // SAFETY: a plain class method with a valid entity type.
    let status = unsafe { EKEventStore::authorizationStatusForEntityType(EKEntityType::Reminder) };
    if status == EKAuthorizationStatus::NotDetermined {
        CalAuth::NotDetermined
    } else if status == EKAuthorizationStatus::FullAccess {
        CalAuth::Authorized
    } else {
        CalAuth::Denied
    }
}

/// Asks macOS for full Reminders access and waits (up to `ACCESS_WAIT`) for the answer, so the
/// first click can finish its job. Call it from a blocking thread, never the UI thread. Only the
/// "Add to Reminders" buttons and the Settings row call this, never startup.
#[cfg(target_os = "macos")]
pub fn request_access() -> Result<CalAuth, AppError> {
    let (tx, rx) = mpsc::channel::<bool>();
    let handler = RcBlock::new(move |granted: Bool, _error: *mut NSError| {
        // The receiver may be gone after a timeout; nothing to do then.
        let _ = tx.send(granted.as_bool());
    });
    STORE.with(|store| {
        // SAFETY: the block is valid for the call and EventKit copies it before returning; the
        // request runs on the thread that owns this store.
        unsafe {
            store.requestFullAccessToRemindersWithCompletion(RcBlock::as_ptr(&handler));
        }
    });
    // A timeout or a closed channel just means no answer yet: report whatever macOS says now.
    let _ = rx.recv_timeout(ACCESS_WAIT);
    Ok(authorization())
}

/// Creates one reminder in the default Reminders list and returns its `calendarItemIdentifier`.
/// The due date is a date without a time (year, month, day).
#[cfg(target_os = "macos")]
pub fn add(title: &str, notes: &str, due: Option<NaiveDate>) -> Result<String, AppError> {
    STORE.with(|store| {
        // SAFETY: the store is live on this thread; the reminder is created in it, filled with
        // valid NSStrings and saved once. Only this new reminder is touched.
        unsafe {
            let calendar = store.defaultCalendarForNewReminders().ok_or_else(|| AppError::Internal {
                message: "Reminders has no default list: open Reminders and create one".to_owned(),
            })?;
            let reminder = EKReminder::reminderWithEventStore(store);
            reminder.setTitle(Some(&NSString::from_str(title)));
            reminder.setNotes(Some(&NSString::from_str(notes)));
            reminder.setCalendar(Some(&calendar));
            if let Some(date) = due {
                let (year, month, day) = due_parts(date);
                let parts = NSDateComponents::new();
                parts.setYear(year);
                parts.setMonth(month);
                parts.setDay(day);
                reminder.setDueDateComponents(Some(&parts));
            }
            store.saveReminder_commit_error(&reminder, true).map_err(|e| AppError::Internal {
                message: format!("Reminders refused the reminder: {}", e.localizedDescription()),
            })?;
            Ok(reminder.calendarItemIdentifier().to_string())
        }
    })
}

// Windows and other platforms: Apple Reminders does not exist, so access is always "denied" and
// nothing is added. The commands keep the same shape so the UI bindings match on every platform.
// shortcut: the Settings row and "Add to Reminders" buttons still render on Windows; hide them in
// the UI if a tester finds them confusing.
#[cfg(not(target_os = "macos"))]
pub fn authorization() -> CalAuth {
    CalAuth::Denied
}

#[cfg(not(target_os = "macos"))]
pub fn request_access() -> Result<CalAuth, AppError> {
    Ok(CalAuth::Denied)
}

#[cfg(not(target_os = "macos"))]
pub fn add(_title: &str, _notes: &str, _due: Option<NaiveDate>) -> Result<String, AppError> {
    Err(AppError::Internal { message: "Reminders is available on macOS only".to_owned() })
}

// ---------- pure parts ----------

/// `<app data>/reminders.json`.
pub fn store_path(app: &tauri::AppHandle) -> Result<std::path::PathBuf, AppError> {
    use tauri::Manager;
    Ok(app.path().app_data_dir().map_err(AppError::io)?.join("reminders.json"))
}

/// What the Reminders buttons report back to the UI.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Type)]
pub struct AddReport {
    /// `Authorized` when the reminders could be written, `Denied` or `NotDetermined` when the person
    /// said no or has not answered the dialog: nothing was added then.
    pub access: CalAuth,
    pub added: u32,
    pub already_there: u32,
}

/// Only an open `Ja:` action goes to Reminders (not done, not `Oni:`, not `Osoba 2:`).
pub fn qualifies(action: &Action) -> bool {
    action.owner == Owner::Me && !action.done
}

/// The reminder's notes field: where the action came from.
pub fn notes_text(note_title: &str, note_date: NaiveDate) -> String {
    format!("{} ({})", note_title.trim(), note_date.format("%Y-%m-%d"))
}

/// `(year, month, day)` of the due date components. Only EventKit (macOS) and the tests use it.
#[cfg(any(target_os = "macos", test))]
pub fn due_parts(date: NaiveDate) -> (isize, isize, isize) {
    (date.year() as isize, date.month() as isize, date.day() as isize)
}

/// Lowercase, whitespace collapsed: `"Pošalji  ponudu "` and `"pošalji ponudu"` are the same action.
pub fn normalize(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ").to_lowercase()
}

fn key(note_id: &str, text: &str) -> String {
    // The unit separator cannot appear in a note id or in a line of a note.
    format!("{note_id}\u{1f}{}", normalize(text))
}

/// `(note id, normalized action text)` -> reminder identifier.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct ReminderStore {
    #[serde(default)]
    version: u32,
    #[serde(default)]
    sent: BTreeMap<String, String>,
}

impl ReminderStore {
    pub fn contains(&self, note_id: &str, text: &str) -> bool {
        self.sent.contains_key(&key(note_id, text))
    }

    pub fn insert(&mut self, note_id: &str, text: &str, identifier: String) {
        self.sent.insert(key(note_id, text), identifier);
    }

    /// The store at `path`; a missing file is an empty store. A damaged file is an error rather
    /// than an empty store, because an empty store would send every action a second time.
    pub fn load(path: &Path) -> Result<Self, AppError> {
        match std::fs::read_to_string(path) {
            Ok(text) => serde_json::from_str(&text)
                .map_err(|e| AppError::io(format!("{} is damaged: {e}", path.display()))),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Self::default()),
            Err(e) => Err(AppError::io(format!("{}: {e}", path.display()))),
        }
    }

    pub fn save(&self, path: &Path) -> Result<(), AppError> {
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir).map_err(|e| AppError::io(format!("{}: {e}", dir.display())))?;
        }
        let mut copy = self.clone();
        copy.version = STORE_VERSION;
        let text = serde_json::to_string(&copy).map_err(|e| AppError::Internal { message: e.to_string() })?;
        notes::write_atomic(path, &text)
    }
}

/// One click at a time: the store is read, the reminder created and the store written under this
/// lock, so a double click cannot send the same action twice.
static SEND_LOCK: Mutex<()> = Mutex::new(());

/// Sends the qualifying actions that are not in the store yet through `create` (title, notes, due
/// -> identifier) and records each one. Returns `(added, already_there)`. The store is saved after
/// every reminder, so a failure half way never loses what already went out.
pub fn send_actions(
    store_path: &Path,
    note_id: &str,
    note_title: &str,
    note_date: NaiveDate,
    actions: &[&Action],
    mut create: impl FnMut(&str, &str, Option<NaiveDate>) -> Result<String, AppError>,
) -> Result<(u32, u32), AppError> {
    let _guard = SEND_LOCK.lock().unwrap_or_else(PoisonError::into_inner);
    let mut store = ReminderStore::load(store_path)?;
    let notes = notes_text(note_title, note_date);
    let (mut added, mut already) = (0, 0);
    for action in actions {
        if !qualifies(action) {
            return Err(AppError::Note {
                message: "Only an open action of yours (Ja:) can go to Reminders".to_owned(),
            });
        }
        if store.contains(note_id, &action.text) {
            already += 1;
            continue;
        }
        let identifier = create(&action.text, &notes, action.due)?;
        store.insert(note_id, &action.text, identifier);
        store.save(store_path)?;
        added += 1;
    }
    Ok((added, already))
}

/// The actions of a note that are already in Reminders (so the UI shows "In Reminders").
pub fn already_sent(store_path: &Path, note_id: &str, actions: &[Action]) -> Result<Vec<u32>, AppError> {
    let store = ReminderStore::load(store_path)?;
    Ok(actions
        .iter()
        .filter(|a| qualifies(a) && store.contains(note_id, &a.text))
        .map(|a| a.line_no)
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::actions::parse_actions;

    fn temp_file(tag: &str) -> std::path::PathBuf {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let dir = std::env::temp_dir().join(format!("muninn-reminders-{tag}-{}-{nanos}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        dir.join("reminders.json")
    }

    fn date(s: &str) -> NaiveDate {
        NaiveDate::parse_from_str(s, "%Y-%m-%d").unwrap()
    }

    const NOTE: &str = "## Akcije\n\
- [ ] Ja: Pošalji ponudu (rok: 2026-12-01)\n\
- [ ] Ja: Zovi Nevenu\n\
- [x] Ja: Već gotovo\n\
- [ ] Oni: Pošalju ugovor\n\
- [ ] Osoba 2: Proveri budžet\n";

    #[test]
    fn only_open_ja_actions_qualify() {
        let actions = parse_actions(NOTE);
        let flags: Vec<bool> = actions.iter().map(qualifies).collect();
        assert_eq!(flags, vec![true, true, false, false, false]);
    }

    #[test]
    fn notes_text_and_due_mapping() {
        assert_eq!(notes_text(" Rivian prep ", date("2026-11-17")), "Rivian prep (2026-11-17)");
        assert_eq!(due_parts(date("2026-12-01")), (2026, 12, 1));
        let actions = parse_actions(NOTE);
        assert_eq!(actions[0].due, Some(date("2026-12-01")));
        assert_eq!(actions[1].due, None);
    }

    #[test]
    fn normalize_ignores_case_and_spacing() {
        assert_eq!(normalize("  Pošalji   PONUDU "), "pošalji ponudu");
        let mut store = ReminderStore::default();
        store.insert("n1", "Pošalji ponudu", "id-1".to_owned());
        assert!(store.contains("n1", "pošalji  ponudu"));
        assert!(!store.contains("n2", "Pošalji ponudu"));
        assert!(!store.contains("n1", "Pošalji ponudu sutra"));
    }

    #[test]
    fn store_round_trips_and_a_missing_file_is_empty() {
        let path = temp_file("rt");
        assert_eq!(ReminderStore::load(&path).unwrap(), ReminderStore::default());
        let mut store = ReminderStore::default();
        store.insert("n1", "Zovi Nevenu", "id-9".to_owned());
        store.save(&path).unwrap();
        let back = ReminderStore::load(&path).unwrap();
        assert!(back.contains("n1", "zovi nevenu"));
        std::fs::remove_dir_all(path.parent().unwrap()).unwrap();
    }

    #[test]
    fn a_damaged_store_is_an_error_not_an_empty_store() {
        let path = temp_file("bad");
        std::fs::write(&path, "{not json").unwrap();
        assert!(ReminderStore::load(&path).is_err());
        std::fs::remove_dir_all(path.parent().unwrap()).unwrap();
    }

    #[test]
    fn a_second_send_says_already_there_and_creates_nothing() {
        let path = temp_file("dedupe");
        let actions = parse_actions(NOTE);
        let open: Vec<&Action> = actions.iter().filter(|a| qualifies(a)).collect();
        let mut made: Vec<(String, String, Option<NaiveDate>)> = Vec::new();
        let mut create = |t: &str, n: &str, d: Option<NaiveDate>| {
            made.push((t.to_owned(), n.to_owned(), d));
            Ok(format!("id-{}", made.len()))
        };
        let first = send_actions(&path, "n1", "Rivian prep", date("2026-11-17"), &open, &mut create).unwrap();
        assert_eq!(first, (2, 0));
        let second = send_actions(&path, "n1", "Rivian prep", date("2026-11-17"), &open, &mut create).unwrap();
        assert_eq!(second, (0, 2));
        assert_eq!(made.len(), 2);
        assert_eq!(made[0].0, "Pošalji ponudu");
        assert_eq!(made[0].1, "Rivian prep (2026-11-17)");
        assert_eq!(made[0].2, Some(date("2026-12-01")));
        assert_eq!(made[1].2, None);
        assert_eq!(already_sent(&path, "n1", &actions).unwrap(), vec![2, 3]);
        assert!(already_sent(&path, "other-note", &actions).unwrap().is_empty());
        std::fs::remove_dir_all(path.parent().unwrap()).unwrap();
    }

    #[test]
    fn done_oni_and_person_actions_are_rejected() {
        let path = temp_file("reject");
        let actions = parse_actions(NOTE);
        for a in &actions[2..] {
            let r = send_actions(&path, "n1", "T", date("2026-11-17"), &[a], |_, _, _| Ok("x".to_owned()));
            assert!(r.is_err(), "{a:?} should be rejected");
        }
        assert!(!path.exists());
        std::fs::remove_dir_all(path.parent().unwrap()).unwrap();
    }

    #[test]
    fn a_failed_create_keeps_what_was_already_sent() {
        let path = temp_file("partial");
        let actions = parse_actions(NOTE);
        let open: Vec<&Action> = actions.iter().filter(|a| qualifies(a)).collect();
        let mut calls = 0;
        let r = send_actions(&path, "n1", "T", date("2026-11-17"), &open, |_, _, _| {
            calls += 1;
            if calls == 1 {
                Ok("id-1".to_owned())
            } else {
                Err(AppError::Internal { message: "boom".to_owned() })
            }
        });
        assert!(r.is_err());
        assert!(ReminderStore::load(&path).unwrap().contains("n1", "Pošalji ponudu"));
        std::fs::remove_dir_all(path.parent().unwrap()).unwrap();
    }
}
