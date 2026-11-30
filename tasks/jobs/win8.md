Model: sonnet
Budget: 4

# win8: Windows wording in the UI (Windows port, see tasks/windows-port.md)

Read first: CLAUDE.md, tasks/jobs/_rules.md (all rules apply: no commits, no installs, no python or other
interpreters), tasks/windows-port.md, and `src/shared/platform.ts` plus the `app_platform` command (added by
win6). macOS text must stay EXACTLY as it is: every change is "on Windows show X instead". Do not edit
Cargo.toml, lockfiles, .cargo/, .github/ or tauri*.json.

## Strings (found by win3; re-grep for more: "⌘", "Cmd", "metaKey", "Finder", "Trash", "Keychain",
"System Settings", "menu bar", "this Mac", "the Mac", "macOS", "lid")
| Where | Text | Windows wording |
|---|---|---|
| src-tauri/src/notice.rs (~101) | "(⌘V)" in the notification | "(Ctrl+V)" (cfg in Rust) |
| src/settings/Settings.tsx (~200) | "Stored in Keychain…" | "Stored in Windows Credential Manager…" |
| src/settings/Settings.tsx (~707) | "System follows macOS light or dark mode" | "…Windows light or dark mode" |
| src/settings/Settings.tsx (~891) | "switch it on in the menu bar popover" | "…in the tray popover" |
| src/settings/Settings.tsx (57, 63, 509, 511, 819, 947, 950), src/popover/Popover.tsx (~230), src/popover/Processing.tsx (~164) | "this Mac" | "this computer" |
| src/popover/InPerson.tsx (~201) | "Keep the lid open, the Mac mic turns off when it closes." | "…the laptop mic turns off…" |
| src/meetings/NoteViewPane.tsx (~649) | "Reveal in Finder" | "Show in Explorer" (check the opener call works for Windows paths) |
| src/meetings/NoteViewPane.tsx (~658, ~598) | "Trash", "Finder's Put Back restores it" | "Recycle Bin", "Restore it from the Recycle Bin" |
| src/notepad/LivePad.tsx (~248) | "⌘1 … ⌘M" | "Ctrl+1 … Ctrl+M" |
| src/settings/shortcut.ts | records `metaKey` as "Cmd", shows ⌘ | on Windows record `ctrlKey` as "Ctrl" and display "Ctrl"; stored shortcuts must still parse in Rust (`CmdOrCtrl` already maps to Ctrl on Windows) |
| src/meetings/Meetings.tsx (~112) and any other key handler checking `metaKey` | Cmd+F etc. | accept `ctrlKey` on Windows |
| Settings.tsx Denied calendar text, Screen Recording hint | System Settings paths | not shown on Windows (calendar is the ICS feed from win6; moments are win9) |

Keep it simple: one helper (e.g. `macOr(mac, win)` or a `MOD_KEY` constant) rather than branching in every
component. Do not rewrite components.

## Done when
`./scripts/check.sh` prints OK, `cargo test --manifest-path src-tauri/Cargo.toml` passes (same count as
before plus any new tests), and `git diff` shows no change to what macOS renders.

## Report (final message)
Outcome first; each check with its actual result; every file changed; each string and its Windows wording;
what is NOT verified (not seen on Windows). Append dated gotchas to tasks/jobs/LOG.md. Do not commit.
