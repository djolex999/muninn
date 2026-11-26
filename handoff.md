# Handoff (2026-11-23, late evening, after the 19:57 call)

## Where we left off
Muninn M0-M18 are on `build/m2-m7` (main is still the M1 baseline, nothing pushed); the signed release with everything (41d1602) is installed in /Applications, 467 tests, check.sh OK. Tonight added: M14 Huginn suggests for filled sections + hints, M15 voice split (sherpa-onnx, threshold 0.55, 5 voices on the 19:57 call), M16 rename, M17 English recording notice on the clipboard, M18 Reprocess + Export PDF (summary-first, no Odluke/Akcije). The 19:57 "Sastanak" whisper loop ("Taka igrađa" x374) was traced to speaker bleed on the mic passing VAD and fixed at the cause with a relative mic gate (verified on the real WAV). The 19:57 note was reprocessed, cleaned and renamed by the user ("Game Jam Sastanak").

## In flight
- Nothing running. Recording notice (M17) and the mic gate are untried on a live call.

## Blockers
- None. Open decisions: cloud transcription option (compare services first), M10-style voice matching across calls, Vir auto-enable, frontend test runner.

## Next session: start here
1. After the next real call: check the note for loops/junk (gate), voice count, how long the note took after Stop, and that ⌘V pastes the English notice.
2. Then tasks/todo.md: voice-model download button, Reprocess keeping hand-added lines, narrow Opus /klin:verify, merge build/m2-m7 into main, rotate the API key.

## 2026-11-26: Oni opening missing on the 09:27 call (fixed, branch claude/peaceful-cori-cb8247)
- Cause: VAD never ran (L18), so silence before the call produced "Thank you." that carried into the first 90 s of speech. Fixed in transcribe.rs (47eb980, on top of 2f88ea1); real-WAV probe `real_them_wav_prints_segments_per_filter` shows 18 Oni lines in 04:35-05:59; check.sh OK.
- Todo: port `speech_only` / `to_original` to the realtime branch's `decode_into` (live decoder has the same no-op VAD); rebuild + Reprocess the 09:27 note; watch the next call for changed timing or line splits (VAD now on for every track).
