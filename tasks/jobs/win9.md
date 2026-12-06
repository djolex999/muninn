Model: sonnet
Budget: 5

# win9: moments on Windows (Windows port, see tasks/windows-port.md; this was "win7" in the first plan)

Read first: CLAUDE.md, tasks/jobs/_rules.md (all rules apply: no commits, no installs, no python or other
interpreters, read crate sources instead of guessing APIs), tasks/windows-port.md, the whole of
`src-tauri/src/moment.rs` (macOS: osascript for the frontmost app and browser tab, /usr/sbin/screencapture,
/usr/bin/sips; the win1 stubs; `run_with_env` and CREATE_NO_WINDOW from win3), and
`src-tauri/src/capture/tap_windows.rs` for how this repo declares small Win32 FFI. No new crates. Do not
edit Cargo.toml, lockfiles, .cargo/, .github/ or tauri*.json. macOS must not change.

## Goal
A moment (CmdOrCtrl+M / the shortcut) on Windows saves what the macOS one saves, as far as Windows allows:
1. Frontmost context: the foreground window's title and the app (exe name, mapped to a friendly name for the
   browsers and call apps the macOS side knows) via user32/kernel32 FFI (GetForegroundWindow,
   GetWindowTextW, GetWindowThreadProcessId, OpenProcess + QueryFullProcessImageNameW). Browser tab URL:
   NOT in this job (needs UI Automation); for browsers use the window title (which is the tab title) and
   leave the URL empty. Say so in the report.
2. Screenshot of the screen the foreground window is on, saved where and how the macOS one is (same file
   naming, same size limits as the sips step). Pick ONE approach without new crates and justify it:
   PowerShell with System.Windows.Forms/System.Drawing `CopyFromScreen` + resize + PNG via `run_with_env`
   (fixed script, parameters through environment variables only, CREATE_NO_WINDOW), or GDI BitBlt FFI plus
   an encoder already in the dependency tree (check `cargo tree` for `png`/`image` usable directly: if it is
   not a direct dependency you cannot use it, since Cargo.toml must not change).
3. Permissions: Windows has no screen-recording permission, so `screen_capture_allowed*` returns true and
   `request_screen_capture` is a no-op true; the Settings Screen Recording hint is hidden on Windows (use
   `src/shared/platform.ts`).
4. Pure parts (exe name -> friendly name, title cleanup) platform-neutral with tests that run on the Mac.

## Done when
`./scripts/check.sh` prints OK and `cargo test --manifest-path src-tauri/Cargo.toml` passes (count before
plus your new tests). The Windows-only code cannot be compiled on this Mac (aws-lc-sys); reread every
Windows-only block and FFI signature against the Win32 docs, and keep it clippy-clean under -D warnings on
Windows. Add a short manual test plan for a real Windows PC.

## Report (final message)
Outcome first; each check with its actual result; every file changed or created; the screenshot approach and
why; what is NOT verified (nothing ran on Windows). Append dated gotchas to tasks/jobs/LOG.md. Do not commit.
