//! Read-only calendar access over EventKit. ALL objc2 EventKit code lives here; the rest of the
//! app sees plain `CalEvent` values. Nothing here creates, edits or deletes an event.
//!
//! Needs `com.apple.security.personal-information.calendars` in entitlements.plist and
//! `NSCalendarsFullAccessUsageDescription` in Info.plist (read-only access needs FULL access;
//! write-only access cannot read events). Without them the permission prompt never appears.

use block2::RcBlock;
use objc2::rc::{autoreleasepool, Retained};
use objc2::runtime::Bool;
use objc2::AnyThread;
use objc2_event_kit::{EKAuthorizationStatus, EKEntityType, EKEventStatus, EKEventStore};
use objc2_foundation::{NSDate, NSError};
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
///
/// The dialog is asynchronous and this does not wait for it: the completion block is empty, and
/// the Settings row re-reads `authorization()` (a global class method) afterwards.
pub fn request_access() -> Result<(), AppError> {
    let handler = RcBlock::new(|_granted: Bool, _error: *mut NSError| {});
    STORE.with(|store| {
        // SAFETY: the block is valid for the call and EventKit copies it before returning; the
        // request runs on the thread that owns this store.
        unsafe {
            store.requestFullAccessToEventsWithCompletion(RcBlock::as_ptr(&handler));
        }
    });
    Ok(())
}

/// Events overlapping `[from_ts, to_ts]` (unix seconds), canceled ones skipped. Empty when access
/// was not granted (EventKit returns nothing then).
pub fn fetch_events(from_ts: i64, to_ts: i64) -> Result<Vec<CalEvent>, AppError> {
    if authorization() != CalAuth::Authorized {
        return Ok(Vec::new());
    }
    // The detector and brief threads never exit and have no run loop: without a pool of our own
    // every EventKit object of every read stays in memory (measured 2.3 KB per empty read).
    autoreleasepool(|_| read_events(from_ts, to_ts))
}

fn read_events(from_ts: i64, to_ts: i64) -> Result<Vec<CalEvent>, AppError> {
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
            // SAFETY: getters on a live EKEvent and its participants; `attendees` is nil for an
            // event nobody was invited to.
            let mut attendees: Vec<String> = Vec::new();
            if let Some(people) = unsafe { event.attendees() } {
                for person in people.iter() {
                    if unsafe { person.isCurrentUser() } {
                        continue;
                    }
                    let Some(name) = (unsafe { person.name() }).map(|n| n.to_string()) else {
                        continue;
                    };
                    let name = name.trim().to_owned();
                    if !name.is_empty() && !attendees.contains(&name) {
                        attendees.push(name);
                    }
                }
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
                attendees,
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

/// Windows: saves the calendar's secret ICS address after checking that it downloads and parses.
/// The Mac reads the system calendar and answers with an error; the command exists so the
/// bindings are the same on every platform.
#[tauri::command]
#[specta::specta]
#[allow(unused_variables)]
pub async fn set_calendar_feed(url: String) -> Result<(), AppError> {
    Err(AppError::Calendar {
        message: "This Mac uses the system calendar: use Connect calendar.".to_owned(),
    })
}

/// Windows: forgets the stored ICS address. The Mac has none and answers with an error.
#[tauri::command]
#[specta::specta]
pub fn clear_calendar_feed() -> Result<(), AppError> {
    Err(AppError::Calendar {
        message: "This Mac uses the system calendar: there is no feed address to remove.".to_owned(),
    })
}
