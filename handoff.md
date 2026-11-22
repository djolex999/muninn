# Handoff (2026-11-22)

## Where we are
Muninn M0 to M12 are built and committed on branch `build/m2-m7` (main is still the M1 baseline). M2-M12 ran as headless API jobs (`tasks/jobs/run.sh` / `chain.sh`, see L5-L8); gates: check.sh OK, 399 tests. First hand test done 2026-11-22: all 6 steps pass (solo, no real Meet call); results in tasks/test-report-2026-11-22.md. Notes now have Move to Trash.
2026-11-22, a side session added the Memory ring raven logo (design/logo, pick 04; commits 50a2b4b, 4c54a04) and dark mode with a System/Light/Dark switch in Settings → Appearance (b839499). Checks pass. The signed release build with both is installed in /Applications/Muninn.app and running. Neither has been checked by eye. Map: L11.

## In flight
- Fix what the test found (whisper loop/hallucinations, Discard, 0-min auto notes): see the report's "What broke".

## Blockers
- A real Meet call with another person is still untested; the quiet-mic fix needs their Mic2 recording.
- Decisions: M10 voice matching (optional), frontend test runner package (optional), Vir auto-enable.

## Next session: start here
1. Read tasks/test-report-2026-11-22.md; dark mode is still not checked by eye.
2. Whatever broke + the data-touching code (notes write-back fix1-3, tap.rs and calendar.rs unsafe) goes into a narrow Opus /klin:verify; classify PROPOSE_FIX/CONTEST; fixes run as API jobs.
3. Open work: tasks/todo.md.
