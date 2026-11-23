# Handoff (2026-11-22, evening)

## Where we left off
Muninn M0-M12 are built on `build/m2-m7` (main is still the M1 baseline); nothing is pushed. The first hand test passed all 6 steps (solo; tasks/test-report-2026-11-22.md). After it: Move to Trash (b943618), an Obsidian vault check (ae12cf7; ~/Obsidian is now a registered vault), Whisper fixes (27066c6: skip silent tracks, drop repetition loops, ekavian prompt; 405 tests) and the logo switched to 02 Sound wave (edbd322). The signed release build with all of these is installed in /Applications/Muninn.app and running.

## In flight
- Nothing uncommitted.

## Blockers
- A real Meet call with another person: needed to verify the Whisper fixes and the quiet "Ja" mic bug.
- Decisions: M10 voice matching (optional), frontend test runner package (optional), Vir auto-enable.

## Next session: start here
1. Do a real Meet call; check the note for repetition loops, ijekavian forms and silence hallucinations.
2. Look at the 02 tray icon and dark mode by eye.
3. Open work, including the 14:19 auto-detect 1 s recording (detect.rs): tasks/todo.md.
