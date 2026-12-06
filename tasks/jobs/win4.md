Model: opus
Budget: 10

# win4: system audio on Windows by WASAPI process loopback (Windows port, see tasks/windows-port.md)

Read first: CLAUDE.md, tasks/jobs/_rules.md (all rules apply: no commits, no installs, no python or other
interpreters, read crate sources instead of guessing APIs), tasks/windows-port.md, tasks/lessons.md (L1 and
L9 above all: idle output gives no callbacks; shared clock and resampling), and the whole of
`src-tauri/src/capture/` (tap.rs is the macOS original you are porting; session.rs, clock.rs, input.rs and
writer.rs are what it feeds). Then the `wasapi` 0.28.0 crate source in
`~/.cargo/registry/src/*/wasapi-0.28.0/` (src/api.rs and examples/record_application.rs, loopback.rs).

`wasapi = "0.28.0"` is already a `[target.'cfg(windows)'.dependencies]` entry in Cargo.toml (approved by the
user). Do not edit Cargo.toml, lockfiles, .cargo/, .github/ or tauri*.json.

## Goal
`src-tauri/src/capture/tap_windows.rs`: a `SystemTap` with the SAME public API and semantics as the macOS
`tap.rs` (`new`, `rate`, `start(tx, clock, shared)`, Drop stops capture), so session.rs and watch.rs work
unchanged on Windows. Wire it in `capture/mod.rs` under `#[cfg(windows)]`; keep `tap_stub.rs` for other
non-macOS targets. macOS must not change at all.

## Design decisions already made
- Capture with `AudioClient::new_application_loopback_client(<Muninn's own pid>, false)`: false =
  PROCESS_LOOPBACK_MODE_EXCLUDE_TARGET_PROCESS_TREE, i.e. every app's audio except Muninn's, independent of
  which output device is in use (the Windows equivalent of our global Core Audio tap; it also avoids L1's
  device-bound problem). Needs Windows 10 2004 (build 19041) or later; on failure return a clear AppError
  naming that requirement.
- Process loopback has a limited AudioClient (no GetMixFormat, no device period query): request a fixed
  format you choose (read how record_application.rs does it, autoconvert) and make `rate()` report it.

## You decide, and write down why (in the report and one line in tasks/jobs/LOG.md)
- Threading and COM init (which apartment, on which thread), event-driven vs polling.
- How capture timestamps map onto the session clock (`SessionClock`) so system and mic stay aligned the way
  the macOS tap does it; how silence/no-packets periods are handled (L1: the Mac tap gets no callbacks when
  nothing plays; match whatever the writer already expects); AUDCLNT_BUFFERFLAGS_SILENT and discontinuity.
- What happens when the default output device changes mid-call (process loopback should not care; confirm in
  the docs/source).

## Testability
Put the pure parts (sample format conversion, downmix to mono if needed, frame-position to session-time
mapping, gap/silence handling) in platform-neutral functions with unit tests that run on macOS too
(e.g. a small `capture/loopback_math.rs` or inside tap_windows.rs behind no cfg), so `cargo test` on the Mac
covers the logic. Only the WASAPI calls themselves are `#[cfg(windows)]`.

## Done when
- `./scripts/check.sh` prints OK and `cargo test --manifest-path src-tauri/Cargo.toml` passes (576 before
  this job, plus your new tests).
- The Windows side cannot be compiled on this Mac (aws-lc-sys build script). Read every wasapi and windows
  API you call in the crate source and check signatures by hand; the Windows CI on push is the compile check.
  Keep it clippy-clean under `-D warnings` on Windows (no unused imports on either platform).
- A manual test plan for a real Windows PC in your report (5 to 8 steps: e.g. play a YouTube video and
  record 30 s, then a Zoom/Teams/Meet call with a headset, then switch output device mid-recording, then
  check mic/system alignment in the WAVs), with what "pass" looks like for each.

## Report (final message)
Outcome first; each check with its actual result; every file changed or created; the decisions above with
reasons; anything in the wasapi API that surprised you; what is NOT verified (nothing ran on Windows).
Append dated gotchas to tasks/jobs/LOG.md. Do not commit.
