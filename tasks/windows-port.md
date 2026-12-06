# Windows port: plan and job split (2026-11-30)

Out of scope per BRIEF.md ("Windows or any second user"); started on the user's request 2026-11-30.
Branch: claude/windows-port-timeline-fb57a6. macOS behaviour must not change in any job.

## Verification limits
- On this Mac, `cargo check --target x86_64-pc-windows-msvc` stops at `aws-lc-sys` (C build script, no MSVC
  toolchain), so the Windows side cannot be typechecked locally. Options: a GitHub Actions `windows-latest`
  check (needs a push) or `cargo-xwin` (needs an install). Real behaviour needs a real Windows PC.
- Audio capture and meeting detection cannot be verified in a VM on Apple Silicon.

## Decisions
- 2026-11-30: win4 uses the `wasapi` crate (0.28.0, Windows-only dependency section in Cargo.toml),
  approved by the user. It has process loopback (`AudioClient::new_application_loopback_client`):
  Muninn's own pid with include_tree = false captures every app except Muninn, regardless of the
  output device (the Windows equivalent of our global Core Audio tap, see lesson L1).
- Order: win3, then win4, then the rest.
- 2026-11-30: win6 uses the `rrule` crate (0.14.0, all platforms so the ICS parser's tests run on the Mac),
  approved by the user, to expand recurring meetings in ICS feeds.
- Order for the rest: win6 and win5 in parallel (different files), then win8, then win9 (both touch Settings.tsx).

## Jobs
| Job | Model | What | Depends on |
|---|---|---|---|
| win1 | Sonnet | cfg split: macOS code behind `cfg(target_os = "macos")`, Windows stubs with the same API, one place for app paths | Cargo.toml gating (done) |
| win2 | Sonnet | Windows CI check (`cargo check` + clippy on windows-latest) | win1, a push |
| win3 | Sonnet | Easy Windows equivalents: clipboard notice, Trash (Recycle Bin), Obsidian vault path, tray/window behaviour, NSIS bundle config, Whisper GPU feature (Vulkan/CPU) | win2 green |
| win4 | **Opus** | System audio: WASAPI loopback capture replacing `capture/tap.rs`, same clock/resample/writer path as the Mac tap | win2 green, new crate (`wasapi` or `windows`) needs approval |
| win5 | **Opus** | Meeting detection: which apps use the mic (CapabilityAccessManager registry or audio sessions), Teams/Zoom/browser edge cases | win2 green |
| win6 | Sonnet | Calendar on Windows: ICS feed URL in Settings (no system calendar API) | win1 |
| win8 | Sonnet | Windows wording in the UI (⌘ → Ctrl, Finder → Explorer, Trash → Recycle Bin, "this Mac") | win6 (platform helper) |
| win9 | Sonnet (Opus if it stalls) | Moments on Windows: foreground window title, screenshot (no browser URL yet) | win8 (Settings.tsx) |
| debug | **Opus** | Fixing what real calls on the Windows PC show (silent tracks, drift, missed detection) | a Windows PC |

## Status (2026-11-30)
All coding jobs done and pushed: win1 to win6, win8, win9 (win7 was renumbered win9). Mac: check.sh OK,
632 tests. Windows: compile-checked by CI only. Next: run `tasks/windows-test-plan.md` on a real Windows
PC; failures go to Opus ("debug" row). Open: Whisper GPU on Windows (CPU only), browser tab URLs in
moments (needs UI Automation), code signing (SmartScreen warns on the unsigned installer).
