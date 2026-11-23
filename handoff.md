# Handoff (2026-11-23, 18:40, between two real calls)

## Where we left off
Muninn M0-M13 are on `build/m2-m7` (main is still the M1 baseline, nothing pushed). Today it recorded its first real calls with other people (18:04, 18:10 Game Jam, 18 min): notes ready about a minute after Stop, "Ja" healthy (quiet-mic bug not reproduced), summaries usable. Built today: Cmd+Shift+M 1.5 s guard, Notes & Enhance button, `summarize.rs` renamed to `huginn.rs` (Huginn = thinking layer, see CLAUDE.md), M13 Huginn suggests (API job) with auto-scroll, a Muninn & Huginn backstory in Settings, and a Whisper junk filter (known phrases, date-only segments, laughter). The signed release with all of it (fc4cc73) is installed in /Applications; 424 tests, check.sh OK.

## In flight
- A 20:00 call will be recorded on the installed build (headphones advised).

## Blockers
- Nothing blocking. Decisions still open: M10 voice matching, frontend test runner, Vir auto-enable.

## Next session: start here
1. Check the 20:00 note: is the Whisper junk gone, does "Ja" still duplicate "Oni" (bleed), any ijekavian words; run Huginn suggests on it.
2. Then tasks/todo.md: speaker-bleed fix, narrow Opus /klin:verify, merge to main, key rotation.
