# Muninn

macOS menu bar app for meeting notes (Tauri v2, React + TypeScript strict, Rust). Single user, this Mac only. The spec is `BRIEF.md`: read it first. Reference only, never ship: `meet.py` and `design/*.dc.html`.

## Rules
- Follow the milestones M0 to M6 in BRIEF.md. Stop after each and report what you verified and how.
- Structure approved 2026-11-18. System audio is our own global Core Audio tap (`capture/tap.rs`, objc2-core-audio); cpal's loopback is not used (device-bound, treats headsets as mics). The mic stays on cpal. Test from the signed bundle (tasks/lessons.md). See handoff.md.
- pnpm, TypeScript strict (no `any`). Verify current crate APIs before using them.
- Never edit `.env` files. No secrets in the repo: the Claude API key lives in the Keychain.
- Checks: `cargo clippy -- -D warnings` (in `src-tauri`) and `pnpm tsc --noEmit`. Wire them into `scripts/check.sh` at M0.
- Flag anything that smells like over-engineering.

## klin
Start with /task, finish with /done, then /clear. One task per session.
.klin/task.md holds Goal and Done-when; append findings as you learn them: `[keep]` reusable lesson, `[todo]` out-of-scope work, `[task]` task-only, `[klin]` a problem with klin itself.
If new information contradicts the Goal, stop and report it.
