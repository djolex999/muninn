Budget: 3
Model: sonnet
Allow: Bash(cargo add --manifest-path src-tauri/Cargo.toml block2:*)

# Job M8b: the calendar access button (finish the M8 partial blocker)

The user approved the `block2` crate on 2026-11-21; the runner has already added it to Cargo.toml. Read `tasks/jobs/BLOCKED.md` first: it explains exactly what is missing and has an untested sketch.

Do:
- Implement `calendar::request_access()` in `src-tauri/src/calendar.rs` with `block2` and `EKEventStore::requestFullAccessToEventsWithCompletion:`. Check the exact block pointer type in the `objc2-event-kit` source (`EKEventStoreRequestAccessCompletionHandler`) before writing it; do not trust the sketch. The request is asynchronous: do not block on it. After it, the settings UI must be able to read the new status (the class method `authorizationStatusForEntityType:` is global).
- Remove the `// BLOCKED` comment and the "not built yet" error. Check that `src-tauri/Info.plist` has a calendar usage string (`NSCalendarsFullAccessUsageDescription`); add it if missing.
- Rewrite `tasks/jobs/BLOCKED.md` so it starts with `# RESOLVED: m8 calendar access request (2026-11-21)` and says in two lines what was done.
- Tests: do NOT write a test that calls EventKit (it would trigger the real macOS permission prompt). Unit-test only pure logic around it, if any.

Done when: `./scripts/check.sh` OK, `cargo test` passes, and the report says clearly that the permission dialog itself was NOT exercised (it needs the user, in the signed app).
