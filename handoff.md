# Handoff (2026-11-18)

M0 done (commit 286ca4a). Goal met partially: scaffold, tray, popover, typed `ping`, check.sh, signed bundle, mic and system tap capture verified; permission persistence and `tauri dev` attribution not verified.

State: `scripts/check.sh` passes. Bundle: `APPLE_SIGNING_IDENTITY=<sha1> pnpm tauri build --debug --bundles app` (see L2). Launch from the Terminal panel (L3). `src/bindings.ts` is generated; `cargo test export_bindings` regenerates it.

Approved decisions (2026-11-18 proposal): process tap via cpal first, direct global tap as fallback; no AudioCapture trait; no tokio crate or positioner plugin (tray click rect); plain CSS; Discard, Cancel, "Start new recording" yes, Pause and voice-memo import no; delete raw audio only when transcript and summary both succeeded; add `language` and `summary_engine` frontmatter keys; system prompt verbatim, vocabulary goes in the user message; Silero VAD ggml-silero-v5.1.2.bin plus `set_no_context(true)`.

Next: M1 (capture). Open work: see tasks/todo.md. Lessons: see tasks/lessons.md.
