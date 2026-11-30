Model: sonnet
Budget: 4

# win3: easy Windows equivalents (Windows port, see tasks/windows-port.md)

Read CLAUDE.md, tasks/jobs/_rules.md (all its rules apply: no commits, no installs, no python or other
interpreters, read crate sources instead of guessing APIs), tasks/windows-port.md, and the win1 commits
(`git log -3 -p`) to see the cfg pattern already in place. macOS behaviour must not change: every
change is either inside `#[cfg(not(target_os = "macos"))]` / `#[cfg(windows)]` code or in a
Windows-only config file. No new crates, no Cargo.toml/package.json edits.

## Do
1. **Clipboard notice** (`src-tauri/src/notice.rs`, Windows stub of `copy_to_clipboard`): use
   `C:\Windows\System32\clip.exe` (resolve via `%SystemRoot%`), writing the text to its stdin as
   UTF-16LE with a BOM so non-ASCII text survives. Spawn without a console window
   (`std::os::windows::process::CommandExt::creation_flags(0x0800_0000)` = CREATE_NO_WINDOW).
2. **Recycle Bin** (`src-tauri/src/meetings.rs`, Windows `move_to_trash`): run
   `powershell.exe -NoProfile -NonInteractive -Command` with a FIXED script that reads the path from an
   environment variable you set on the child (never interpolate the path into the script), calling
   `[Microsoft.VisualBasic.FileIO.FileSystem]::DeleteFile($env:MUNINN_TRASH_PATH, 'OnlyErrorDialogs', 'SendToRecycleBin')`
   after `Add-Type -AssemblyName Microsoft.VisualBasic`. Non-zero exit or a still-existing file =
   AppError. NEVER fall back to a permanent delete. CREATE_NO_WINDOW as above. Use a timeout like the
   existing helpers do (see `moment.rs` `run_with_timeout`; reuse it if it can be shared cleanly).
3. **Tray popover position** (`src-tauri/src/tray.rs` `place_under_tray`): on Windows the taskbar is
   usually at the bottom, so the popover must open ABOVE the icon when the icon is in the lower half of
   its monitor (and below it otherwise), clamped to the monitor on both axes. Keep the macOS result
   identical: write the placement as a pure function (icon rect, window size, monitor rect) -> (x, y)
   with unit tests that pin today's macOS result and cover a bottom taskbar. Check `windows.rs`
   `prompt_position` for the same assumption (prompt near the top right under the menu bar); on
   Windows the prompt belongs at the bottom right above the taskbar. Same pure-function + tests rule.
4. **Windows bundle config**: create `src-tauri/tauri.windows.conf.json` (Tauri v2 merges it over
   tauri.conf.json on Windows only; verify the merge rules in the tauri-utils / tauri-build crate
   source) with bundle targets `["nsis"]` and the icon list including `icons/icon.ico`. Do not edit
   tauri.conf.json. If the transparent, undecorated popover needs different window settings on Windows,
   put them here and say why.
5. **UI text that only makes sense on macOS** (e.g. "System Settings", "⌘", "Finder", "Keychain",
   "menu bar" in src/settings/Settings.tsx, src/meetings/NoteViewPane.tsx, src/notepad/LivePad.tsx and
   anything else you find): LIST them in your report with file:line and a suggested Windows wording.
   Do not change them in this job.

## Not in this job
Whisper GPU on Windows, system audio, meeting detection, calendar, moments (later jobs).

## Done when
`./scripts/check.sh` prints OK and `cargo test --manifest-path src-tauri/Cargo.toml` passes (566 passed
before this job, plus your new tests). Windows code cannot be compiled on this Mac (aws-lc-sys build
script); the Windows CI on push is the compile check, so reread every Windows-only block against the
std / tauri APIs it uses (read the source for `CommandExt`, `Rect`, `Monitor`).

## Report
Outcome first; each check with its actual result; every file changed or created; for each item above
what Windows now does; the UI-text list; what is NOT verified (nothing ran on Windows). Append dated
gotchas to tasks/jobs/LOG.md. Do not commit.
