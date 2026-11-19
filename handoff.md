# Handoff (2026-11-19, interim: M1 not closed)

## Where we left off
M1 recorder works on the signed bundle: two aligned 16 kHz mono WAVs, live meters, AirPods switch and AirPods start OK, kill -9 safe, memory flat. A real 351 s Meet call exposed one bug: "Me" was 20-25 dB too quiet (peak 794 vs 8-14k in tests) although you spoke into the built-in mic. A diagnostics build (real mic name, channel count, per-channel peaks in the Saved report and /tmp/muninn.err) is running as pid 57831. Full findings: `.klin/task.md`.

## In flight
- Nothing from M1 is committed (capture/, state.rs, tap.rs, Meter, useRecorder, Cargo changes). Last commit is 7544255.
- Approvals given in chat for M1: hound, rubato, objc2 crates (objc2, objc2-core-audio, -types, objc2-core-foundation, objc2-foundation). M0-era decisions still hold: no AudioCapture trait, no tokio crate, plain CSS, Discard/Cancel/Start-new yes, Pause and import no, delete raw audio only when transcript and summary both succeeded, `language` and `summary_engine` frontmatter keys.
- System audio is now our own global tap (cpal loopback is NOT used); the mic still uses cpal.
- Key for `claude-api` is in `~/.anthropic-api-key` (mode 600, gitignored); never print it.

## Blockers
- Needs the user's `Mic2` recording: Meet open, built-in mic, unmuted, talk 20 s, then paste the Saved report with its `Mic:` line.

## Next session: start here
1. Read `.klin/task.md`. Get the `Mic2` report; compare per-channel peaks (channels cancelling under the mono average, or Meet/macOS processing the mic) and fix the downmix if it is the former.
2. Build/launch: `APPLE_SIGNING_IDENTITY=3C918E969D6487235A31F411629632772397307B pnpm tauri build --debug --bundles app`, then `open -n --stderr /tmp/muninn.err .../Muninn.app` from the Terminal panel (L2, L3).
3. Commit the M1 work, `/klin:done`, report M1. Then M2 (see tasks/todo.md). Lessons: tasks/lessons.md.
