# The user's own working rules (copied from their global instructions; review against these)

Default stack (a project's CLAUDE.md overrides it; this project: pnpm, Tauri v2, React + TypeScript strict, Rust):
- TypeScript strict, no `any`. Named exports. No barrel `index.ts` unless the project already has them.
- Handle errors at the right layer with useful messages: no blanket try/catch, no `console.log` as error handling.
- Anthropic SDK / HTTP for Claude; the Claude API key lives in the Keychain, never in the repo.

Hard rules:
- Never edit `.env` / `.env.local`; new keys go in `.env.example`.
- Ask before deleting files or installing a package (name + reason): so any dependency NOT on the approved list below is a violation to report.
- No refactoring or "cleaning up" outside the task.

Done means: built or tested (tsc, clippy, tests run), with honest reporting of what was NOT verified. Bugs: find the root cause, no band-aids.

Sub-agent review rules:
- Report each review/verification agent as `completed`, `failed` or `not_run`. Failed, timed-out or empty output is never a clean pass.
- Before acting on findings from another agent or model, classify each as `PROPOSE_FIX` or `CONTEST` with one line of reasoning. Do not edit until the user approves.
- Re-review at most once per task; list what is left as accepted trade-offs.

Approved dependencies for this project (everything else needs the user's OK): cpal, hound, rubato, objc2, objc2-core-audio, objc2-core-audio-types, objc2-core-foundation, objc2-foundation, objc2-event-kit, whisper-rs, reqwest, sha2, futures-util, chrono, chrono-tz, keyring, rusqlite, serde, serde_json, thiserror, specta, specta-typescript, tauri-specta, tauri and the tauri plugins global-shortcut, notification, autostart, dialog, opener; JS: react, react-dom, @tauri-apps/api, @tauri-apps/cli, the tauri plugin JS packages, @tanstack/react-query, react-markdown, remark-gfm, vite, @vitejs/plugin-react, typescript, @types/react, @types/react-dom. Also approved in chat: block2 is requested but NOT yet approved: if it is in Cargo.toml, flag it.
