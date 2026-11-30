# Handoff (2026-11-30, after the Windows port)

## Where we left off
Muninn now has a Windows (beta) port on main (90d3418): system audio by WASAPI process loopback, mic-user detection from capture sessions, calendar from a secret ICS feed (rrule), moments (browser screenshots only), Windows wording, NSIS installer. Windows CI (`.github/workflows/windows-check.yml`) is green: clippy, all tests on Windows, and the installer published as the `windows-beta` prerelease. Nothing has run on a real Windows PC yet; the user is testing on another device. Plan and decisions: tasks/windows-port.md.

## In flight
- User testing the `windows-beta` installer with tasks/windows-test-plan.md.
- The installed macOS app in /Applications was not rebuilt this session; main's macOS code is unchanged apart from the cfg split (632 tests, check.sh OK).

## Blockers
- Real Windows behaviour (audio capture, alignment, detection exe names, popover placement, PowerShell screenshot/Recycle Bin) is unverified until the user reports back.

## Next session: start here
1. Ask for the Windows test results; fix failures on main (Sonnet by default, Opus only for audio/detection debugging), then re-run Actions > windows-check on main for a new installer.
2. Then tasks/todo.md "Windows port" and the older open items.
