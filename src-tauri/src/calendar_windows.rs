//! Calendar on Windows: there is no system calendar API, so the user pastes the calendar's secret
//! ICS address (Google Calendar "Secret address in iCal format", Outlook "Publish calendar").
//! Same public API as `calendar.rs`; the parsing is `calendar_ics.rs`.
//!
//! The address is a credential: it lives in the Windows Credential Manager (`keychain.rs`),
//! never in settings.json, a log or an error message. The feed is downloaded over https only
//! (5 MB cap, 30 s timeout), parsed once and kept for 5 minutes (the detector and the brief ask
//! every 60 s). A failed refresh keeps serving the last good copy for up to an hour.
//!
//! Compiled on every platform under `cfg(test)` (see lib.rs) so the cache logic is tested on
//! the Mac; it is only the app's `calendar` module on Windows.
#![cfg_attr(not(windows), allow(dead_code))]

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use specta::Type;

use crate::calendar_ics::{self, IcsFeed};
use crate::detect::CalEvent;
use crate::error::AppError;
use crate::keychain;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Type)]
pub enum CalAuth {
    NotDetermined,
    Authorized,
    /// Never returned here (a feed address is either stored or not); kept so the type matches
    /// the other platforms' bindings.
    Denied,
}

/// A copy younger than this is used as it is.
const FRESH: Duration = Duration::from_secs(5 * 60);
/// A copy older than `FRESH` but younger than this stands in when a refresh fails.
const STALE_OK: Duration = Duration::from_secs(60 * 60);
const MAX_FEED_BYTES: usize = 5 * 1024 * 1024;
const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
const TOTAL_TIMEOUT: Duration = Duration::from_secs(30);

struct Cached {
    at: Instant,
    feed: Arc<IcsFeed>,
}

/// The parsed feed and when it was fetched.
struct FeedCache {
    slot: Mutex<Option<Cached>>,
}

impl FeedCache {
    const fn new() -> Self {
        Self { slot: Mutex::new(None) }
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Option<Cached>> {
        self.slot.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn store(&self, now: Instant, feed: IcsFeed) {
        *self.lock() = Some(Cached { at: now, feed: Arc::new(feed) });
    }

    fn clear(&self) {
        *self.lock() = None;
    }

    /// The feed: the cached copy while it is fresh, else whatever `refresh` returns. If the
    /// refresh fails, a copy up to `STALE_OK` old stands in; an older one (or none) is the error.
    /// The lock is held across `refresh` on purpose: the detector, the brief and a recording
    /// start can ask at the same moment, and only one should download.
    fn get(&self, now: Instant, refresh: impl FnOnce() -> Result<IcsFeed, AppError>) -> Result<Arc<IcsFeed>, AppError> {
        let mut slot = self.lock();
        if let Some(cached) = slot.as_ref() {
            if now.duration_since(cached.at) < FRESH {
                return Ok(Arc::clone(&cached.feed));
            }
        }
        match refresh() {
            Ok(feed) => {
                let feed = Arc::new(feed);
                *slot = Some(Cached { at: now, feed: Arc::clone(&feed) });
                Ok(feed)
            }
            Err(e) => match slot.as_ref() {
                Some(cached) if now.duration_since(cached.at) < STALE_OK => Ok(Arc::clone(&cached.feed)),
                _ => Err(e),
            },
        }
    }
}

static FEED: FeedCache = FeedCache::new();
/// So a feed that stays down is logged once, not every minute.
static FAILING: AtomicBool = AtomicBool::new(false);

/// The stored address, `None` when there is none. A Credential Manager failure is an error.
fn stored_url() -> Result<Option<String>, AppError> {
    Ok(keychain::get_calendar_feed()?.filter(|u| !u.trim().is_empty()))
}

pub fn authorization() -> CalAuth {
    match stored_url() {
        Ok(Some(_)) => CalAuth::Authorized,
        _ => CalAuth::NotDetermined,
    }
}

/// Nothing to ask the system for: the address is entered in Settings.
pub fn request_access() -> Result<(), AppError> {
    Ok(())
}

/// Events overlapping `[from_ts, to_ts]` (unix seconds), from the feed. Empty when no address is
/// stored. An error when the feed cannot be read and no copy under an hour old exists.
pub fn fetch_events(from_ts: i64, to_ts: i64) -> Result<Vec<CalEvent>, AppError> {
    let Some(url) = stored_url()? else {
        return Ok(Vec::new());
    };
    let feed = FEED.get(Instant::now(), || {
        let loaded = download_and_parse(&url);
        match &loaded {
            Ok(_) => FAILING.store(false, Ordering::Relaxed),
            Err(e) => {
                if !FAILING.swap(true, Ordering::Relaxed) {
                    eprintln!("calendar feed not refreshed: {e}");
                }
            }
        }
        loaded
    })?;
    Ok(calendar_ics::events_between(&feed, from_ts, to_ts))
}

fn download_and_parse(url: &str) -> Result<IcsFeed, AppError> {
    let url = calendar_ics::normalize_feed_url(url)?;
    // A thread of its own: the caller may be any thread of the app, including one that already
    // runs inside the async runtime, and `block_on` must not be nested.
    let worker = std::thread::Builder::new()
        .name("calendar-feed".to_owned())
        .spawn(move || tauri::async_runtime::block_on(download(url)))
        .map_err(AppError::io)?;
    let body = match worker.join() {
        Ok(result) => result?,
        Err(_) => {
            return Err(AppError::Internal {
                message: "the calendar download stopped unexpectedly".to_owned(),
            })
        }
    };
    calendar_ics::parse_feed(&body)
}

/// reqwest's own message is only "error sending request"; the cause is in the source chain. The
/// address (the secret) is removed from the error first, and nothing here prints it.
fn net_err(e: reqwest::Error) -> AppError {
    let timed_out = e.is_timeout();
    let e = e.without_url();
    let mut text = e.to_string();
    let mut source = std::error::Error::source(&e);
    while let Some(s) = source {
        text.push_str(": ");
        text.push_str(&s.to_string());
        source = std::error::Error::source(s);
    }
    AppError::Calendar {
        message: format!(
            "Could not download the calendar: {text}{}",
            if timed_out { " (timed out)" } else { "" }
        ),
    }
}

fn status_err(status: reqwest::StatusCode) -> AppError {
    let code = status.as_u16();
    let message = match code {
        404 | 410 => format!(
            "The calendar server does not know this address (HTTP {code}). Copy the secret ICS address again: if it was reset in the calendar, the old one stops working."
        ),
        401 | 403 => format!(
            "The calendar server refused this address (HTTP {code}). Use the secret ICS address, not the public or shared link."
        ),
        300..=399 => format!("The calendar address redirects somewhere that is not https (HTTP {code})."),
        _ => format!("The calendar server answered HTTP {code}."),
    };
    AppError::Calendar { message }
}

fn too_big() -> AppError {
    AppError::Calendar {
        message: format!("The calendar feed is larger than {} MB, which is more than Muninn reads.", MAX_FEED_BYTES / (1024 * 1024)),
    }
}

/// The feed body, https only (a redirect to anything else stops), at most `MAX_FEED_BYTES`.
async fn download(url: reqwest::Url) -> Result<Vec<u8>, AppError> {
    let client = reqwest::Client::builder()
        .connect_timeout(CONNECT_TIMEOUT)
        .timeout(TOTAL_TIMEOUT)
        .user_agent("Muninn")
        .redirect(reqwest::redirect::Policy::custom(|attempt| {
            if attempt.url().scheme() == "https" && attempt.previous().len() < 5 {
                attempt.follow()
            } else {
                attempt.stop()
            }
        }))
        .build()
        .map_err(net_err)?;
    let mut response = client.get(url).send().await.map_err(net_err)?;
    let status = response.status();
    if !status.is_success() {
        return Err(status_err(status));
    }
    if response.content_length().is_some_and(|n| n > MAX_FEED_BYTES as u64) {
        return Err(too_big());
    }
    let mut body: Vec<u8> = Vec::new();
    while let Some(chunk) = response.chunk().await.map_err(net_err)? {
        if body.len() + chunk.len() > MAX_FEED_BYTES {
            return Err(too_big());
        }
        body.extend_from_slice(&chunk);
    }
    Ok(body)
}

/// Saves the calendar feed address after proving it works: it must be https (`webcal://` is
/// accepted and becomes https), download within the limits and parse as an ICS calendar. Nothing
/// is stored otherwise. Error messages never contain the address.
async fn save_feed(url: &str) -> Result<(), AppError> {
    let url = calendar_ics::normalize_feed_url(url)?;
    let stored = url.to_string();
    let feed = calendar_ics::parse_feed(&download(url).await?)?;
    keychain::set_calendar_feed(&stored)?;
    FEED.store(Instant::now(), feed);
    FAILING.store(false, Ordering::Relaxed);
    Ok(())
}

/// Forgets the feed address and its cached copy. Fine when none is stored.
fn remove_feed() -> Result<(), AppError> {
    keychain::clear_calendar_feed()?;
    FEED.clear();
    Ok(())
}

// The commands are Windows-only here: `#[tauri::command]` defines crate-wide macros, so a second
// copy of this file (built under test on the Mac) cannot define them again. They only forward.

// The doc comments of the four commands equal the Mac's: they end up in src/bindings.ts, which
// every platform's debug build rewrites.

/// Current calendar access, for the Settings row.
#[cfg(windows)]
#[tauri::command]
#[specta::specta]
pub fn calendar_status() -> CalAuth {
    authorization()
}

/// The "Connect calendar" button. Returns the access state after asking.
/// (Nothing to ask for here: the Settings row takes the feed address instead.)
#[cfg(windows)]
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
#[cfg(windows)]
#[tauri::command]
#[specta::specta]
pub async fn set_calendar_feed(url: String) -> Result<(), AppError> {
    save_feed(&url).await
}

/// Windows: forgets the stored ICS address. The Mac has none and answers with an error.
#[cfg(windows)]
#[tauri::command]
#[specta::specta]
pub fn clear_calendar_feed() -> Result<(), AppError> {
    remove_feed()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn feed_with(n: usize) -> IcsFeed {
        let body: String = (0..n)
            .map(|i| format!("BEGIN:VEVENT\r\nUID:e{i}\r\nSUMMARY:E{i}\r\nDTSTART:20261201T09{i:02}00Z\r\nEND:VEVENT\r\n"))
            .collect();
        calendar_ics::parse_feed(format!("BEGIN:VCALENDAR\r\n{body}END:VCALENDAR\r\n").as_bytes()).unwrap()
    }

    fn fail() -> Result<IcsFeed, AppError> {
        Err(AppError::Calendar { message: "down".to_owned() })
    }

    #[test]
    fn fresh_copy_is_served_without_refreshing() {
        let cache = FeedCache::new();
        let t0 = Instant::now();
        assert_eq!(cache.get(t0, || Ok(feed_with(1))).unwrap().len(), 1);
        let again = cache.get(t0 + Duration::from_secs(299), || panic!("must not refresh"));
        assert_eq!(again.unwrap().len(), 1);
    }

    #[test]
    fn copy_older_than_five_minutes_is_refreshed() {
        let cache = FeedCache::new();
        let t0 = Instant::now();
        cache.get(t0, || Ok(feed_with(1))).unwrap();
        let later = cache.get(t0 + Duration::from_secs(301), || Ok(feed_with(2))).unwrap();
        assert_eq!(later.len(), 2);
        // The refresh restarted the clock.
        assert_eq!(cache.get(t0 + Duration::from_secs(400), || panic!("fresh")).unwrap().len(), 2);
    }

    #[test]
    fn failed_refresh_serves_the_old_copy_for_an_hour_then_errors() {
        let cache = FeedCache::new();
        let t0 = Instant::now();
        cache.get(t0, || Ok(feed_with(1))).unwrap();
        let stale = cache.get(t0 + Duration::from_secs(3_599), fail).unwrap();
        assert_eq!(stale.len(), 1);
        let err = cache.get(t0 + Duration::from_secs(3_601), fail).unwrap_err();
        assert!(matches!(err, AppError::Calendar { .. }));
        // The failures did not refresh the clock: a working refresh still replaces it.
        assert_eq!(cache.get(t0 + Duration::from_secs(3_700), || Ok(feed_with(3))).unwrap().len(), 3);
    }

    #[test]
    fn failed_first_download_is_an_error_and_clear_empties_the_cache() {
        let cache = FeedCache::new();
        let t0 = Instant::now();
        assert!(cache.get(t0, fail).is_err());
        cache.store(t0, feed_with(1));
        assert!(cache.get(t0, fail).is_ok());
        cache.clear();
        assert!(cache.get(t0, fail).is_err());
    }

    #[test]
    fn http_errors_say_what_to_do_and_never_carry_an_address() {
        for code in [301u16, 401, 403, 404, 410, 500, 503] {
            let status = reqwest::StatusCode::from_u16(code).unwrap();
            let message = status_err(status).to_string();
            assert!(message.contains(&code.to_string()), "{message}");
            assert!(!message.contains("://"), "{message}");
        }
        assert!(status_err(reqwest::StatusCode::NOT_FOUND).to_string().contains("secret ICS address"));
    }
}
