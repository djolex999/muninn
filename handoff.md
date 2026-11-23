# Handoff (2026-11-23, 17:45, before two real calls)

## Where we left off
Muninn M0-M12 are built on `build/m2-m7` (main is still the M1 baseline, nothing pushed) and passed the solo hand test on 2026-11-22. Today: a 1.5 s guard on Cmd+Shift+M (28fb9b0; the 1 s "Sastanak" note came from a shortcut double-fire, not detection), a Notes & Enhance button in the note view (b81ddd9), and the Huginn naming: `summarize.rs` is now `huginn.rs` (cfe685f, CLAUDE.md line 5f127c3). The signed release with all of that is installed in /Applications (pid 70419 at 17:40). 406 tests, check.sh OK.

## In flight
- M13 "Huginn suggests" is running as an API job (`tasks/jobs/m13.md`, tab "API: M13 Huginn suggests"); the chain commits it on green. Then rebuild + swap, only if nothing is recording.
- Real calls at 18:00 and 20:00 on the current build: the first real test with another person.

## Blockers
- The call results (quiet "Ja" mic bug, repetition, ijekavian forms).

## Next session: start here
1. Ask how the 18:00 and 20:00 notes look; check "Ja" level, repeats and language in the notes and WAVs.
2. If M13 is committed and not installed yet: build signed release, swap (check no WAV changed in the last minute), try Huginn suggests on a note with empty sections.
3. Open work: tasks/todo.md.
