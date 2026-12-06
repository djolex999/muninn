Model: sonnet
Budget: 6

# win6: calendar on Windows from an ICS feed URL (Windows port, see tasks/windows-port.md)

Read first: CLAUDE.md, tasks/jobs/_rules.md (all rules apply: no commits, no installs, no python or other
interpreters, read crate sources instead of guessing APIs), tasks/windows-port.md, `src-tauri/src/calendar.rs`
(macOS EventKit original), `src-tauri/src/calendar_stub.rs` (what Windows uses now), `CalEvent` and its users
in `detect.rs` and `brief.rs` (read only: do not edit detect.rs, another job owns it), `src-tauri/src/keychain.rs`,
and the calendar section of `src/settings/Settings.tsx`. Crate source: `rrule` 0.14.0 and `chrono-tz` in
`~/.cargo/registry/src/*/`.

`rrule = "0.14.0"` is already in `[dependencies]` of Cargo.toml (approved by the user; all platforms so the
parser's tests run on the Mac). reqwest, chrono, chrono-tz and keyring are there already. Do not edit
Cargo.toml, lockfiles, .cargo/, .github/ or tauri*.json. macOS behaviour must not change (EventKit stays the
macOS calendar).

## Goal
Windows has no system calendar API. On Windows the user pastes their calendar's secret ICS address
(Google Calendar "Secret address in iCal format", Outlook "Publish calendar" ICS link) in Settings, and
`calendar::authorization()` / `fetch_events(from_ts, to_ts)` work from that feed with the same `CalEvent`
output EventKit gives on the Mac, so detection, invitee names and the pre-meeting brief work unchanged.

## Build
1. `src-tauri/src/calendar_ics.rs`, platform-neutral, unit-tested on the Mac (gate it
   `#[cfg(any(windows, test))]` or similar so macOS has no dead code):
   - Line unfolding, VEVENT extraction, property params (TZID, VALUE=DATE), text unescaping (`\,` `\;` `\n`).
   - DTSTART/DTEND/DURATION in UTC (`Z`), floating, `TZID=` (chrono-tz; also map common Windows zone names
     such as "Central Europe Standard Time" if Outlook feeds use them: check what rrule/chrono-tz accept and
     keep a small explicit table), and all-day dates.
   - Recurrence with `rrule` (RRULE, EXDATE, RDATE), overrides by RECURRENCE-ID (moved or cancelled
     instances), STATUS:CANCELLED dropped, only instances overlapping [from, to] returned.
   - Fields: id (UID plus instance start), title (SUMMARY), location, url (URL, or the first meeting link
     found in LOCATION/DESCRIPTION the way the macOS side or detect.rs expects; read how `url`/`location`
     are used), notes (DESCRIPTION), attendees (ATTENDEE `CN=` names, else the address part; leave out the
     organizer-as-self only if the feed lets you tell, otherwise keep all and say so).
   - Tests with realistic fixtures: Google-style and Outlook-style feeds, TZID events, an all-day event,
     a weekly RRULE with an EXDATE and one moved instance, a cancelled instance, folded long lines,
     escaped commas. At least 12 tests.
2. Windows `calendar` module (replace `calendar_stub.rs` on Windows; keep the stub for other non-macOS):
   - The feed URL is a credential: store it with keyring (same service as the API key, its own user name),
     never in settings.json or logs. `webcal://` becomes `https://`; only https is accepted.
   - `authorization()`: Authorized when a URL is stored, else NotDetermined. `fetch_events`: download with a
     timeout and a size cap (5 MB), cache the parsed feed for 5 minutes (the detector and the brief poll every
     60 s), parse, expand. A failed download keeps the last good cache for up to 1 hour and returns an
     AppError after that.
   - Commands: `set_calendar_feed(url)` (validates by fetching and parsing once; error message says what was
     wrong) and `clear_calendar_feed()`. Register them in lib.rs on every platform (on macOS they may return
     an AppError saying the Mac uses the system calendar) so bindings stay identical across platforms.
3. A tiny `app_platform()` command returning "macos" | "windows" | "other" (registered everywhere) plus a TS
   helper in `src/shared/` (e.g. `platform.ts` with a cached `isWindows()`); the next job (UI text) reuses it.
4. Settings UI: on Windows the Calendar row shows a URL field (password-style input, never echoes the stored
   URL back: show "Feed connected" plus a Remove button when one is stored) with a one-line hint on where to
   find the secret ICS address in Google Calendar and Outlook. macOS UI unchanged.
5. Regenerate bindings with `cargo test export_bindings --manifest-path src-tauri/Cargo.toml` (never
   hand-edit src/bindings.ts).

## Done when
`./scripts/check.sh` prints OK and `cargo test --manifest-path src-tauri/Cargo.toml` passes (586 before this
job, plus your new tests). The Windows-only code cannot be compiled on this Mac (aws-lc-sys); reread every
Windows-only block against the APIs it uses, and keep it clippy-clean under -D warnings on Windows.

## Report (final message)
Outcome first; each check with its actual result; every file changed or created; what Windows now does;
anything in rrule/ICS that surprised you; what is NOT verified (no real feed fetched, nothing ran on
Windows). Append dated gotchas to tasks/jobs/LOG.md. Do not commit.
