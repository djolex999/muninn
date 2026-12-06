//! The Claude API key lives in the macOS Keychain, never in a file or the settings. Nothing here
//! logs the key and no command returns it.

use keyring::{Entry, Error};

use crate::error::AppError;

const SERVICE: &str = "com.growthqlab.muninn";
const USER: &str = "anthropic-api-key";
/// The Speechmatics key for the cloud live transcript (spec 2026-11-25), saved from Settings so
/// the app owns the Keychain item and reading it never prompts at a meeting's start.
const SPEECHMATICS_USER: &str = "speechmatics-api-key";

fn keychain_err(e: impl std::fmt::Display) -> AppError {
    AppError::Keychain {
        message: e.to_string(),
    }
}

fn get_in(user: &str) -> Result<Option<String>, AppError> {
    let entry = Entry::new(SERVICE, user).map_err(keychain_err)?;
    match entry.get_password() {
        Ok(key) => Ok(Some(key)),
        Err(Error::NoEntry) => Ok(None),
        Err(e) => Err(keychain_err(e)),
    }
}

fn set_in(user: &str, key: &str) -> Result<(), AppError> {
    Entry::new(SERVICE, user)
        .and_then(|e| e.set_password(key))
        .map_err(keychain_err)
}

fn clear_in(user: &str) -> Result<(), AppError> {
    match Entry::new(SERVICE, user).and_then(|e| e.delete_credential()) {
        Ok(()) | Err(Error::NoEntry) => Ok(()),
        Err(e) => Err(keychain_err(e)),
    }
}

/// `None` when no key is stored. A denied Keychain prompt is an error, not `None`.
pub fn get_key() -> Result<Option<String>, AppError> {
    get_in(USER)
}

pub fn set_key(key: &str) -> Result<(), AppError> {
    set_in(USER, key)
}

/// Removing a key that is not there is fine.
pub fn clear_key() -> Result<(), AppError> {
    clear_in(USER)
}

pub fn get_speechmatics_key() -> Result<Option<String>, AppError> {
    get_in(SPEECHMATICS_USER)
}

pub fn set_speechmatics_key(key: &str) -> Result<(), AppError> {
    set_in(SPEECHMATICS_USER, key)
}

pub fn clear_speechmatics_key() -> Result<(), AppError> {
    clear_in(SPEECHMATICS_USER)
}

/// The Windows calendar feed's secret ICS address (`calendar_windows.rs`). Same service as the
/// API key, its own user name; it is a credential, so it never goes in settings.json or a log.
#[cfg(any(windows, test))]
const FEED_USER: &str = "calendar-ics-url";

/// `None` when no feed is stored.
#[cfg(any(windows, test))]
pub fn get_calendar_feed() -> Result<Option<String>, AppError> {
    get_in(FEED_USER)
}

#[cfg(any(windows, test))]
pub fn set_calendar_feed(url: &str) -> Result<(), AppError> {
    set_in(FEED_USER, url)
}

/// Removing a feed that is not there is fine.
#[cfg(any(windows, test))]
pub fn clear_calendar_feed() -> Result<(), AppError> {
    clear_in(FEED_USER)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Touches the real login Keychain (a throwaway entry), which can prompt for access, so it
    /// cannot run unattended: `cargo test keychain_roundtrip -- --ignored` from a terminal.
    #[test]
    #[ignore = "prompts for Keychain access"]
    fn keychain_roundtrip() {
        let user = format!("test-entry-{}", std::process::id());
        assert_eq!(get_in(&user).unwrap(), None);
        set_in(&user, "sk-test").unwrap();
        assert_eq!(get_in(&user).unwrap().as_deref(), Some("sk-test"));
        clear_in(&user).unwrap();
        assert_eq!(get_in(&user).unwrap(), None);
        clear_in(&user).unwrap();
    }

    #[test]
    fn the_two_keys_never_share_an_item() {
        assert_ne!(USER, SPEECHMATICS_USER);
    }
}
