# Handoff (2026-11-30, after the Windows port)

## Session 2026-12-06 (open items sweep)
Six sessions took the open todo items. Three were already built (Reprocess keeps hand-added lines, speaker bleed, Osoba N owners) and are ticked. Built and merged on `claude/muninn-remaining-work-cfd741` (base a229020): the speaker-model download card (Whisper downloads first now) and `ekavianize` (ekavian.rs), both Opus-reviewed and fixed; check.sh OK, 19 tests in ekavian/models pass. Not merged: `claude/voice-split-speed-1cf2ee` (see todo). The installed app was not rebuilt; neither change was tried in the running app. Merge this branch into main when ready.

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

---

# Handoff (2026-11-27, afternoon)

## Where we left off
Branch `claude/muninn-completion-status-69017c` (worktree) = everything: the realtime branch `claude/muninn-realtime-transcription-7f703d` (live transcript, Huginn chat + Auto, the Map, VAD and mic fixes, merged side branches; 56 commits past main) merged with M26-M29:
- M26 name a voice in a note ("Osoba 3" -> "Nevena") + per-call voice fingerprints + Settings "Remembered voices".
- M27 one-click name SUGGESTIONS on `Osoba N` chips. Not auto-rename: measured 2026-11-27, different people reach 0.852 cosine, so MATCH_THRESHOLD 0.85 + MATCH_MARGIN 0.05 (table in voices.rs).
- M28 named action owners (`Nevena:` -> owner person, `owner_name`), People page in Meetings. After the merge it reads the Map's `note_people` table (no second people table); index schema 3.
- M29 Add to Reminders for open `Ja:` actions, deduped in `<app data>/reminders.json`.
- Merge fix: a schema bump no longer deletes index.sqlite; it drops only the versioned tables, so the Map's paid Huginn reading (entities) and the Vir queue survive (was an accepted risk).
check.sh OK, 733 tests. Nothing pushed; main is still M25.

Lesson from today: the installed app came from the realtime branch, not main. Before building or answering "what is installed", check which branch the /Applications build came from (backups in ~/Applications-backup).

## Not verified (needs the signed app)
Every M26-M29 UI, the Reminders permission dialog (if none: check entitlements.plist), a real reminder, fingerprints on a new call. From 2026-11-26, still open: Huginn chat + Auto and the graph on a real call; a review pass over 2fbe7c4..0035e1b.

## In flight
- PR https://github.com/djolex999/muninn/pull/1 open (branch pushed, not merged, no CI configured). Last commits 6b58eac, 3b89e41.

## Next session: start here
0. Real-call check of the nudge leads (see todo.md), then merge PR #1.
1. Walk the new screens in the installed build; name the voices on the 19:57 note (Reprocess first if "Remember this voice" is missing).
2. People page vs the Map's person view overlap: decide whether to keep both.
3. Djole to do (from 2026-11-26): Settings > Language to Serbian; rotate the Speechmatics key; Google in Internet Accounts; confirm the Speechmatics price.
4. Merge this branch into main once the walk-through passes.

## Update 2026-12-06 (branch claude/huginn-interview-listening-db8e5f, commit aa2c5ff)
Two Huginn fixes from a live call review: (1) the pasted reference (CV etc.) goes to Huginn only in interview calls or when edited during the current recording (`reference_applies`, `touch_reference`); (2) general-mode nudges no longer repeat (prompt rule + `repeats_earlier` word-overlap guard in huginn.rs). tsc, clippy, targeted tests pass; not verified on a real call. Nothing pushed.

Third fix: general-mode nudges no longer open with "Jeste:" / "Da,". The trigger in `live_nudge_at` is now a statement, not a yes/no question, and `strip_nudge_opener` strips a leftover opener ("Da li ..." untouched). Tests, clippy, tsc pass; not verified on a real call.

## Update 2026-12-06 (commit 6b58eac): nudges as suggestion leads
- General-mode Huginn nudges (not interview hints) are saved at note write to `<app data>/huginn-nudges/<note id>.json` (text + at_ms), keyed by frontmatter id so a rename keeps them. `suggest_for_note_at` adds them to the M13 message as "Šta je Huginn primetio uživo" (leads, not facts). Nothing enters a note without Accept.
- Not verified: no real model call, no signed-bundle run of Stop -> note -> file. Pending leads are RAM-only until the note is written (quit in between loses them). Nudge files are not deleted with their note.
