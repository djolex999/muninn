Model: opus
Budget: 8

# win5: meeting detection on Windows (which apps hold the mic) (Windows port, see tasks/windows-port.md)

Read first: CLAUDE.md, tasks/jobs/_rules.md (all rules apply: no commits, no installs, no python or other
interpreters, read crate sources instead of guessing APIs), tasks/windows-port.md, the whole of
`src-tauri/src/detect.rs` (the macOS `read_mic_users`, `MicUser`, `APP_TABLE`/`classify`, the Detector and
its tests), and `src-tauri/src/capture/tap_windows.rs` (win4: how this repo already does Windows FFI and
COM threading with the `wasapi` 0.28.0 crate). Crate source: `~/.cargo/registry/src/*/wasapi-0.28.0/`
(src/api.rs, examples/named_sessions.rs, examples/processes.rs).

No new crates. Do not edit Cargo.toml, lockfiles, .cargo/, .github/ or tauri*.json. macOS must not change.

## Goal
A Windows `read_mic_users()` (replacing the empty stub in detect.rs) that returns the apps currently
capturing from a microphone, so the existing Detector shows the "Snimam?" prompt for Zoom, Teams, Meet in a
browser, Slack huddles, etc. exactly as on macOS (same SUSTAIN/SNOOZE logic, untouched).

## Options (pick one, or combine; write down why)
1. Audio sessions on capture endpoints (IAudioSessionManager2 / IAudioSessionEnumerator through `wasapi`):
   gives a pid and an active/inactive state per session. Enumerate all active capture devices, not only the
   default one (a headset mic may not be default). pid -> executable name via
   `QueryFullProcessImageNameW` (kernel32 FFI, like the QPC declaration in tap_windows.rs).
2. The privacy registry
   `HKCU\Software\Microsoft\Windows\CurrentVersion\CapabilityAccessManager\ConsentStore\microphone`
   (`NonPackaged\<exe path with # for \>` and packaged `<PackageFamilyName>` subkeys; in use when
   `LastUsedTimeStop` is 0). No pid; covers packaged apps such as new Teams (MSIX). Raw advapi32 FFI if used.
Consider: COM thread/apartment (the detector polls every 3 s on its own thread), cost per poll, browsers'
helper processes (the capturing pid of Chrome/Edge is a child process, and Muninn itself must never count:
its own pid and its WebView2 children; our own mic stream is a capture session too).

## App identity
`MicUser.bundle_id` is a macOS bundle id. On Windows decide what goes there (e.g. the lowercase exe file
name such as `zoom.exe`, or a package family name) and extend the classification so Windows names map to
the same `AppKind`s (Zoom.exe, ms-teams.exe / Teams.exe, slack.exe, chrome.exe, msedge.exe, firefox.exe,
brave.exe, Discord, Webex...). Keep the macOS table and its behaviour exactly as is; add Windows entries in
a way that does not change any macOS test.

## Testability
Pure parts (exe-path -> name normalisation, classification of Windows names, registry key name decoding if
you use it, filtering out our own process) platform-neutral with unit tests that run on the Mac. Only the
OS calls are `#[cfg(windows)]`. Keep the `#[ignore]` smoke test style for the real call.

## Done when
`./scripts/check.sh` prints OK and `cargo test --manifest-path src-tauri/Cargo.toml` passes (586 before
this job, plus your new tests). The Windows side cannot be compiled on this Mac (aws-lc-sys); check every
wasapi / Win32 signature you use against the crate source or the Win32 docs by hand, and stay
clippy-clean under `-D warnings` on Windows. Add a manual test plan for a real Windows PC (Zoom desktop,
new Teams, Meet in Chrome and Edge, Slack huddle, a headset mic that is not the default device, and Muninn's
own recording never triggering the prompt), with what "pass" looks like.

## Report (final message)
Outcome first; each check with its actual result; every file changed or created; the option you chose and
why; Windows app names mapped; what is NOT verified (nothing ran on Windows). Append dated gotchas to
tasks/jobs/LOG.md. Do not commit.
