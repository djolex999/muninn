# Rules for every job (headless, unattended)

You run with `claude -p`: nobody can answer questions. Work from the files, make decisions, and write down the reason.

Read first: CLAUDE.md, handoff.md, tasks/lessons.md, tasks/todo.md, BRIEF.md (the M2 section and Gotchas), `src-tauri/src/capture/` (how recording works), and your job file.

## You may
- Edit and create files in this repo (src, src-tauri, scripts, tasks/jobs/LOG.md).
- Run: `./scripts/check.sh`, `cargo test --manifest-path src-tauri/Cargo.toml`, `pnpm tsc --noEmit`, git status/diff/log, ls, afinfo. No python, no other interpreters.
- Dependencies named in your job header are ALREADY installed by the runner with fixed flags. Do NOT run `cargo add` or `pnpm add`, and do not edit Cargo.toml, package.json or lockfiles; read the crate sources instead. (Job text that says to run `cargo add` is superseded by this rule.)

## You must not
- Commit, push, delete files you did not create, install anything else (no brew, npm, pnpm add, other crates), edit `.env*`, touch `meet.py` or `design/`, or put any key or secret anywhere.
- Rely on memory for crate APIs. Read the crate source in `~/.cargo/registry/src/*/<crate>-<version>/` (run `cargo fetch` first) before using an API. Lesson: this repo had three API surprises already (rubato 5, tauri-specta rc, cpal 0.18).

## Always
- TypeScript strict, no `any`. Named exports. Errors through `AppError` (src-tauri/src/error.rs), no blanket try/catch, no `println!` as error handling. Bindings come from `cargo test export_bindings` (never hand-edit src/bindings.ts). f32 is `number | null` in TS.
- Recording state lives in Rust; the UI is a view. Do not break the recorder (capture/).
- Done means: `./scripts/check.sh` prints OK and `cargo test --manifest-path src-tauri/Cargo.toml` passes. If a check cannot pass, say so; do not hide it.
- When blocked, stop. Write the blocker and what you tried to `tasks/jobs/BLOCKED.md`, then finish with a report.
- Append dated findings worth remembering (a gotcha, a decision and why, a dead end) to `tasks/jobs/LOG.md`, one line each. They are filed into lessons later.

## Final report (your last message)
Outcome first. Then each check with its actual result. Then every file you changed or created. Then what was NOT verified (for example: no model on disk, so no real transcription ran).

## Spec decisions (2026-11-19, from the v2 kit; the user can veto any of them)
1. The note format contract (BRIEF2.md section 0) REPLACES meet.py's frontmatter: write exactly `muninn: 1, source, kind, id, date, title, duration_min, mode, people, project, language, summary_engine, consent, consent_at, audio_deleted, url` in that order, `null` for unset. `id` = `YYYY-MM-DD-HHMM-<slug>` (lowercase ASCII, hyphens). File name stays `YYYY-MM-DD HHMM Title.md`. Body sections, action lines (`- [ ] Ja: ...` / `- [ ] Oni: ...`, optional `(rok: YYYY-MM-DD)`) and the collapsed `> [!note]- Transkript` callout as in meet.py. The reader ignores unknown keys.
2. `SYSTEM_PROMPT` stays VERBATIM from meet.py. Anything new (vocabulary, notepad outline, "use `(rok: YYYY-MM-DD)` for deadlines") goes in the USER message.
3. The bundle id stays `com.growthqlab.muninn` (BRIEF.md says `rs.growthq.muninn`; changing it would reset the microphone, system-audio and Keychain grants). Do not change it.
4. Milestones: M2 to M5 as in BRIEF.md; M6 (notepad) and M7 (commitments + digest) from BRIEF2.md. M8 to M12 are NOT part of this work.
5. Build only the Settings sections for features that exist. "Your voice" (M10) and "Integrations" (M12) are not built.
6. `delete_audio_after_note` stays false by default until the user has verified transcription quality.
7. Spending: the whole chain has a hard total of $97; per-job caps are in each job header. Stay inside the job's scope.

## Job header (top of each job file, read by tasks/jobs/run.sh)
`Budget: <usd>` once, `Allow: <cargo add or pnpm add pattern>` per dependency to install (only the NAME is used: the runner installs it with fixed flags), `Needs: <binary>` per required binary.
