//! Read-only calendar access over EventKit. ALL objc2 EventKit code lives here; the rest of the
//! app sees plain `CalEvent` values. Nothing here creates, edits or deletes an event.
//!
//! Needs `com.apple.security.personal-information.calendars` in entitlements.plist and
//! `NSCalendarsFullAccessUsageDescription` in Info.plist (read-only access needs FULL access;
//! write-only access cannot read events). Without them the permission prompt never appears.

use objc2::rc::Retained;
use objc2::AnyThread;
use objc2_event_kit::{EKAuthorizationStatus, EKEntityType, EKEventStatus, EKEventStore};
use objc2_foundation::NSDate;
use serde::{Deserialize, Serialize};
use specta::Type;

use crate::detect::CalEvent;
use crate::error::AppError;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Type)]
pub enum CalAuth {
    NotDetermined,
    Authorized,
    /// Denied, restricted, or write-only (which cannot read events).
    Denied,
}

thread_local! {
    // EKEventStore is not Send: each thread that reads events (the detector's) keeps its own.
    static STORE: Retained<EKEventStore> = unsafe { EKEventStore::init(EKEventStore::alloc()) };
}

pub fn authorization() -> CalAuth {
    // SAFETY: a plain class method with a valid entity type.
    let status = unsafe { EKEventStore::authorizationStatusForEntityType(EKEntityType::Event) };
    if status == EKAuthorizationStatus::NotDetermined {
        CalAuth::NotDetermined
    } else if status == EKAuthorizationStatus::FullAccess {
        CalAuth::Authorized
    } else {
        CalAuth::Denied
    }
}

/// Asks macOS for full calendar access. Called only from the "Connect calendar" button, never at
/// startup.
// BLOCKED: `requestFullAccessToEventsWithCompletion:` takes an Objective-C block, and building
// one needs the `block2` crate as a DIRECT dependency (objc2-event-kit does not re-export it).
// Cargo.toml may not be edited by the job. Fix: add `block2 = "0.6"` (already in Cargo.lock) and
// see tasks/jobs/BLOCKED.md for the ready-to-paste body.
pub fn request_access() -> Result<(), AppError> {
    Err(AppError::Settings {
        message: "asking for calendar access is not built yet (needs the block2 crate)".to_owned(),
    })
}

/// Events overlapping `[from_ts, to_ts]` (unix seconds), canceled ones skipped. Empty when access
/// was not granted (EventKit returns nothing then).
pub fn fetch_events(from_ts: i64, to_ts: i64) -> Result<Vec<CalEvent>, AppError> {
    if authorization() != CalAuth::Authorized {
        return Ok(Vec::new());
    }
    STORE.with(|store| {
        // SAFETY: valid NSDate arguments; the predicate comes from this store; the returned
        // events are read only (getters), never saved or removed.
        let events = unsafe {
            let start = NSDate::dateWithTimeIntervalSince1970(from_ts as f64);
            let end = NSDate::dateWithTimeIntervalSince1970(to_ts as f64);
            let predicate = store.predicateForEventsWithStartDate_endDate_calendars(&start, &end, None);
            store.eventsMatchingPredicate(&predicate)
        };
        let mut out = Vec::new();
        for event in events.iter() {
            // SAFETY: getters on a live EKEvent.
            let (status, start_ts, end_ts, title, location, url, notes, all_day, identifier) = unsafe {
                (
                    event.status(),
                    event.startDate().timeIntervalSince1970(),
                    event.endDate().timeIntervalSince1970(),
                    event.title().to_string(),
                    event.location().map(|s| s.to_string()),
                    event.URL().and_then(|u| u.absoluteString()).map(|s| s.to_string()),
                    event.notes().map(|s| s.to_string()),
                    event.isAllDay(),
                    event.eventIdentifier().map(|s| s.to_string()),
                )
            };
            if status == EKEventStatus::Canceled {
                continue;
            }
            let (start_ts, end_ts) = (start_ts as i64, end_ts as i64);
            out.push(CalEvent {
                // A recurring event shares its identifier across occurrences: the start time
                // keeps each occurrence a separate "ask once" key.
                id: match identifier {
                    Some(id) if !id.is_empty() => format!("{id}@{start_ts}"),
                    _ => format!("{title}@{start_ts}"),
                },
                title,
                start_ts,
                end_ts,
                location,
                url,
                notes,
                all_day,
            });
        }
        Ok(out)
    })
}

/// Current calendar access, for the Settings row.
#[tauri::command]
#[specta::specta]
pub fn calendar_status() -> CalAuth {
    authorization()
}

/// The "Connect calendar" button. Returns the access state after asking.
#[tauri::command]
#[specta::specta]
pub fn connect_calendar() -> Result<CalAuth, AppError> {
    if authorization() == CalAuth::NotDetermined {
        request_access()?;
    }
    Ok(authorization())
}
