# Muninn

macOS menu bar app for meeting notes, with a Windows (beta) port (Tauri v2, React + TypeScript strict, Rust). Single user. The spec is `BRIEF.md` (core, M0 to M5) plus `BRIEF2.md` (note contract, M6 to M12): read both first. Reference only, never ship: `meet.py` and `design/*.dc.html`.

## Rules
- Follow the milestones in BRIEF.md (M0 to M5) and BRIEF2.md (M6 to M12); M13 to M18 (Huginn suggests, voice split, rename, recording notice, Reprocess + PDF) were added on request 2026-11-23 with specs in tasks/jobs/. All are on branch build/m2-m7; real calls ran 2026-11-23. Stop after each milestone and report what you verified and how.
- Windows port (2026-11-30, plan and decisions in tasks/windows-port.md): macOS code stays behind `cfg(target_os = "macos")`, Windows code lives in `*_windows.rs`, and pure helpers are `cfg(any(windows, test))` so the Mac tests them. The Mac cannot compile Windows: `.github/workflows/windows-check.yml` (clippy, tests, installer as the `windows-beta` prerelease) is the check. Windows-only crate: `wasapi`; `rrule` parses ICS feeds.
- Voice split (M15) is local: sherpa-onnx (=2.0.3, static) in `src-tauri/src/voices.rs`, models downloaded like Whisper; `CLUSTER_THRESHOLD` is tuned on real calls (see L16), never guessed.
- Live transcript (2026-11-24..26, `src-tauri/src/live/`): local Whisper by default; opt-in Speechmatics cloud (EU, `hr`), one fallback to local. The note after Stop is always the full local pass. Local streaming was measured and ruled out (L18); call `live::cloud::ensure_tls()` before any default-builder rustls client (L20).
- Unattended builds run as headless API jobs via tasks/jobs/run.sh and chain.sh (rules: tasks/jobs/_rules.md; lessons L5 to L8). Jobs never edit scripts, manifests or .git; the runner installs approved dependencies.
- Structure approved 2026-11-18. System audio is our own global Core Audio tap (`capture/tap.rs`, objc2-core-audio); cpal's loopback is not used (device-bound, treats headsets as mics). The mic stays on cpal. Test from the signed bundle (tasks/lessons.md). See handoff.md.
- pnpm, TypeScript strict (no `any`). Verify current crate APIs before using them.
- Never edit `.env` files. No secrets in the repo: the Claude API key lives in the Keychain.
- Checks: `cargo clippy -- -D warnings` (in `src-tauri`) and `pnpm tsc --noEmit`. Wire them into `scripts/check.sh` at M0.
- Flag anything that smells like over-engineering.
- Names: `Muninn` = memory (capture, transcripts, notes, commitments index). `Huginn` = the thinking layer: summaries, rerun, Enhance notes and idea shaping, the live chat/Auto and map extraction, Claude or Ollama, prompts in `src-tauri/src/huginn.rs`. In the UI keep plain labels for note actions ("Enhance notes"); during a call Huginn is shown by name (Huginn window, "Ask Huginn").
- Map (2026-11-26, `src-tauri/src/entities.rs`): Huginn's per-note extraction lives in its own tables outside the versioned index schema, keyed by content hash (L26); never add them to the rebuild DROP list or the schema bump.

## klin
Start with /task, finish with /done, then /clear. One task per session.
.klin/task.md holds Goal and Done-when; append findings as you learn them: `[keep]` reusable lesson, `[todo]` out-of-scope work, `[task]` task-only, `[klin]` a problem with klin itself.
If new information contradicts the Goal, stop and report it.
