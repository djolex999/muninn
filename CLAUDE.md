# Muninn

macOS menu bar app for meeting notes, with a Windows (beta) port (Tauri v2, React + TypeScript strict, Rust). Single user. The spec is `BRIEF.md` (core, M0 to M5) plus `BRIEF2.md` (note contract, M6 to M12): read both first. Reference only, never ship: `meet.py` and `design/*.dc.html`.

## Rules
- Follow the milestones in BRIEF.md (M0 to M5) and BRIEF2.md (M6 to M12); M13 to M18 (Huginn suggests, voice split, rename, recording notice, Reprocess + PDF) were added on request 2026-11-23 with specs in tasks/jobs/. All are on branch build/m2-m7; real calls ran 2026-11-23. Stop after each milestone and report what you verified and how.
- Windows port (2026-11-30, plan and decisions in tasks/windows-port.md): macOS code stays behind `cfg(target_os = "macos")`, Windows code lives in `*_windows.rs`, and pure helpers are `cfg(any(windows, test))` so the Mac tests them. The Mac cannot compile Windows: `.github/workflows/windows-check.yml` (clippy, tests, installer as the `windows-beta` prerelease) is the check. Windows-only crate: `wasapi`; `rrule` parses ICS feeds.
- Voice split (M15) is local: sherpa-onnx (=2.0.3, static) in `src-tauri/src/voices.rs`, models downloaded like Whisper; `CLUSTER_THRESHOLD` is tuned on real calls (see L16), never guessed.
- Unattended builds run as headless API jobs via tasks/jobs/run.sh and chain.sh (rules: tasks/jobs/_rules.md; lessons L5 to L8). Jobs never edit scripts, manifests or .git; the runner installs approved dependencies.
- Structure approved 2026-11-18. System audio is our own global Core Audio tap (`capture/tap.rs`, objc2-core-audio); cpal's loopback is not used (device-bound, treats headsets as mics). The mic stays on cpal. Test from the signed bundle (tasks/lessons.md). See handoff.md.
- pnpm, TypeScript strict (no `any`). Verify current crate APIs before using them.
- Never edit `.env` files. No secrets in the repo: the Claude API key lives in the Keychain.
- Checks: `cargo clippy -- -D warnings` (in `src-tauri`) and `pnpm tsc --noEmit`. Wire them into `scripts/check.sh` at M0.
- Flag anything that smells like over-engineering.
- Names: `Muninn` = memory (capture, transcripts, notes, commitments index). `Huginn` = the thinking layer: summaries, rerun, Enhance notes and idea shaping, Claude or Ollama, all in `src-tauri/src/huginn.rs`. In the UI keep plain labels ("Enhance notes"); Huginn is an internal name.

## klin
Start with /task, finish with /done, then /clear. One task per session.
.klin/task.md holds Goal and Done-when; append findings as you learn them: `[keep]` reusable lesson, `[todo]` out-of-scope work, `[task]` task-only, `[klin]` a problem with klin itself.
If new information contradicts the Goal, stop and report it.
