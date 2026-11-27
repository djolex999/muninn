# Cloud Live Transcript (Speechmatics) Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** An opt-in setting that streams a meeting's two tracks to Speechmatics so the live drawer and Huginn get text about 1 s behind speech, falling back to the local live transcript once if the cloud fails.

**Architecture:** A new `live/speechmatics.rs` holds the pure protocol (start message, message parsing, line joining). A new `live/cloud.rs` runs one WebSocket session per track on the Tauri async runtime, reading the same WAV tails as the local worker, and exposes the same handle surface (`buffer`, `signal`, `stop`, `Drop`). `state.live` holds either kind; `live::start` picks by settings and falls back to the local worker on failure.

**Tech Stack:** Rust (Tauri v2 async runtime, `tokio-tungstenite` + rustls pending approval, keyring), React + TS strict.

**Spec:** `docs/superpowers/specs/2026-11-25-cloud-live-transcript-design.md` (read it first, including "Settled after the builder check"). Measurements: `research_notes/cloud_stt/README.md`.

## Global Constraints

- Off by default: `settings.live_source` defaults to `Local`.
- Meetings only. Idea, in-person and voice-comment recordings never use the cloud.
- Endpoint `wss://eu.rt.speechmatics.com/v2`; header `Authorization: Bearer <key>`; `StartRecognition` with `audio_format {type:"raw", encoding:"pcm_s16le", sample_rate:16000}` and `transcription_config {language, model:"enhanced", enable_partials:true, max_delay:1.0}`.
- Language: Sr → `"hr"`, En → `"en"`, Auto → no cloud (local live, drawer note "Cloud needs Serbian or English in Settings").
- Mic track sent as recorded (no `SessionGate` on the cloud path).
- Key: Keychain service `com.growthqlab.muninn`, user `speechmatics-api-key`, saved from Settings; read on the live task, never on the recording-start path; never in settings.json, logs, events or error strings.
- Nothing in `capture/` changes; the note after Stop is unchanged; the recording never waits on the network.
- One automatic fallback to local per recording; no retry loops.
- No new dependency without Djole's OK (Task 1 stops for it). No edits to `.env`.
- Checks: `./scripts/check.sh`, `cd src-tauri && cargo test --lib`, `cargo test export_bindings` after command/event changes.

## Review Focus

1. **Network drops mid-call** (socket closes, no `EndOfTranscript`): the drawer shows "Cloud transcript stopped (…); switching to local", the local worker starts at the live edge, the recording and note are untouched. Test in Task 4 (fake server closes mid-stream) and Task 5 (fallback decision).
2. **Bad or missing key** (`Error` with type `not_authorised`, or no key): falls back to local once with the reason; no reconnect loop. Tests in Tasks 4 and 5.
3. **Stop while the handshake hangs** (slow or dead network): Stop returns within ~2 s. Test in Task 4 (fake server that accepts TCP and never answers).
4. **The key leaking** into an error, event or log line: test in Task 4 asserts the fake server's 401 path produces an error string without the key.
5. **Language Auto or English**: Auto never opens a socket; En sends `"en"`. Test in Task 2 (`start_message`) and Task 5 (`choose_source`).

---

### Task 1: Dependency approval and the Speechmatics key

**Files:**
- Modify: `src-tauri/Cargo.toml` (only after Djole's OK), `src-tauri/src/keychain.rs`, `src-tauri/src/commands.rs`, `src-tauri/src/lib.rs`, `src/bindings.ts` (regenerated), `src/settings/Settings.tsx`

**Interfaces:**
- Produces: `keychain::get_speechmatics_key() -> Result<Option<String>, AppError>`, `set_speechmatics_key(&str)`, `clear_speechmatics_key()`; commands `set_speechmatics_key(key: String)`, `has_speechmatics_key() -> bool`, `clear_speechmatics_key()`.

- [ ] **Step 1: STOP and ask Djole** to approve `tokio-tungstenite` (rustls TLS, `connect` feature) — name, reason ("WebSocket client for Speechmatics; Muninn has none"), and the exact version line after checking crates.io for the current release and its rustls feature names. Add it only on a yes; on a no, stop the plan and report.
- [ ] **Step 2:** In `keychain.rs` add `const SPEECHMATICS_USER: &str = "speechmatics-api-key";` and the three functions above via the existing `get_in` / `set_in` / `clear_in`. Extend the ignored `keychain_roundtrip` test to cover the second user.
- [ ] **Step 3:** Commands mirroring `set_claude_key` / `has_claude_key` / `clear_claude_key` (`commands.rs:251-275`); register in `lib.rs`; `cargo test export_bindings`.
- [ ] **Step 4:** In `Settings.tsx`, turn `ClaudeKeyRow` into `KeyRow({ label, hint, has, set, clear, queryKey })` and render it twice (Claude unchanged in copy; "Speechmatics key", hint "For the cloud live transcript. Saved in the Keychain, never shown again"). The Claude row must behave exactly as before.
- [ ] **Step 5:** `./scripts/check.sh` → OK; `cargo test --lib` → all pass. Commit `feat(live): Speechmatics key in the Keychain, saved from Settings` (plus `Cargo.toml`/`Cargo.lock` if approved).

### Task 2: Speechmatics protocol (pure)

**Files:** Create `src-tauri/src/live/speechmatics.rs`; modify `src-tauri/src/live/mod.rs`.

**Interfaces:**
- Produces:
  - `pub const URL: &str = "wss://eu.rt.speechmatics.com/v2";`
  - `pub fn start_message(lang: Language) -> Option<String>` (JSON text; `None` for Auto).
  - `pub enum Msg { Started, Partial { start_s: f64, end_s: f64, text: String }, Final { start_s: f64, end_s: f64, text: String }, AudioAdded(u64), EndOfTranscript, Error(String), Other }` and `pub fn parse(raw: &str) -> Msg` (uses `metadata.transcript`, `metadata.start_time`, `metadata.end_time`; `Error` carries `type` + `reason`).
  - `pub fn end_message(last_seq_no: u64) -> String`.
  - `pub struct LineJoiner` with `fn new(speaker: &str) -> Self` and `fn push(&mut self, start_s: f64, end_s: f64, text: &str) -> Option<Joined>`; `pub enum Joined { New(LiveLine), Extended { start_ms: u32, text: String } }`. A final whose start is within `JOIN_GAP_S = 1.5` of the current line's end extends it (punctuation-only text attaches without a space); empty text returns `None`.

- [ ] **Step 1: Failing tests:** `start_message_maps_language` (Sr → contains `"language":"hr"`, `"model":"enhanced"`, `"enable_partials":true`, `"max_delay":1.0`, `"encoding":"pcm_s16le"`, `"sample_rate":16000`; En → `"en"`; Auto → `None`); `parse_reads_partial_final_error_and_end` (one JSON sample each, including `{"message":"Error","type":"not_authorised","reason":"..."}`); `end_message_carries_last_seq_no`; `joiner_extends_within_gap_and_starts_new_after` (finals at 0.0–0.8 "Dobar", 0.9–1.4 "dan", then 4.0 "Ko" → New, Extended "Dobar dan", New); `joiner_attaches_punctuation_without_space` ("Dobar dan" + "." → "Dobar dan.").
- [ ] **Step 2:** `cargo test --lib live::speechmatics` → FAIL (not defined).
- [ ] **Step 3:** Implement.
- [ ] **Step 4:** PASS. Commit `feat(live): Speechmatics protocol and line joining`.

### Task 3: Buffer and events for growing lines, partials and notices

**Files:** Modify `src-tauri/src/live/worker.rs` (LiveBuffer, events, `Emitted`), `src-tauri/src/lib.rs`, `src/bindings.ts`.

**Interfaces:**
- Produces:
  - `LiveBuffer::extend(&self, speaker: &str, start_ms: u32, text: &str)` (replaces that line's text; no-op if absent).
  - Events (specta `Event`): `LiveLineExtended { speaker: String, start_ms: u32, text: String }`, `LivePartial { speaker: String, start_ms: u32, text: String }`, `LiveNotice { text: String }`.
  - `Emitted` gains `Extended(LiveLineExtended)`, `Partial(LivePartial)`, `Notice(LiveNotice)`; `live::start`'s emit closure sends each.
- [ ] **Step 1: Failing test** `extend_replaces_the_text_of_that_line_only` (two speakers, extend Oni's line, Ja's unchanged; unknown start_ms is a no-op).
- [ ] **Step 2:** FAIL. **Step 3:** Implement; register events; bindings. **Step 4:** `cargo test --lib` PASS, check.sh OK. Commit `feat(live): growing lines, partials and notices`.

### Task 4: Cloud session

**Files:** Create `src-tauri/src/live/cloud.rs`.

**Interfaces:**
- Consumes: Task 2 protocol, Task 3 events, `tail::WavTail`, `worker::{LiveBuffer, Emitted}`.
- Produces:
  - `pub struct CloudHooks { pub me: PathBuf, pub them: PathBuf, pub url: String, pub key: Box<dyn FnOnce() -> Result<Option<String>, AppError> + Send>, pub lang: Language, pub emit: Box<dyn Fn(Emitted) + Send + Sync>, pub on_fail: Box<dyn FnOnce(String) + Send> }` (`url` is a parameter so tests use a local fake server; `key` is called on the task, not by the caller).
  - `pub fn spawn_cloud(hooks: CloudHooks) -> CloudHandle`; `CloudHandle` has `buffer() -> LiveBuffer`, `signal()`, `stop(self)`, `streamed_seconds() -> f64`, and `Drop` (signal + wait up to 2 s).
- Behaviour: one session per track (`"Ja"` / `"Oni"`); connect with the Bearer header; send `start_message`; wait for `Started` (timeout 10 s); then every ~100 ms send the tail's new samples as one binary frame (i16 LE), counting frames; on stop send `end_message(frames)` and wait up to 2 s for `EndOfTranscript`. `Final` → `LineJoiner` → buffer push/extend + emit; `Partial` → emit only. Any `Error`, unexpected close, connect/handshake failure or timeout calls `on_fail` once (reason without the key) and ends both sessions. Missing key → `on_fail("no Speechmatics key in Settings")`.
- [ ] **Step 1: Failing tests** with a fake server (tokio `TcpListener` + `tokio_tungstenite::accept_hdr_async`) and a 20 s tone WAV:
  - `streams_audio_and_turns_finals_into_lines`: server checks `Authorization: Bearer test-key`, replies Started, after the first binary frame sends one `AddPartialTranscript` and one `AddTranscript`; buffer gets one `Oni` line, a `Partial` was emitted; after `stop()` the server saw `EndOfStream` with `last_seq_no` equal to the binary frames it received.
  - `a_dropped_connection_fails_over_once`: server closes after Started; `on_fail` called exactly once.
  - `a_bad_key_fails_without_leaking_it`: server replies `Error not_authorised`; `on_fail` reason contains "not_authorised" and not "test-key".
  - `stop_is_quick_when_the_handshake_hangs`: server accepts TCP and never upgrades; `stop()` returns in < 2.5 s.
  - `no_key_fails_without_connecting`: `key` returns `Ok(None)`; `on_fail` reason mentions Settings; server never accepted.
- [ ] **Step 2:** FAIL. **Step 3:** Implement. **Step 4:** PASS (run the module's tests 5× for timing flakes). Commit `feat(live): Speechmatics cloud session`.

### Task 5: Choosing the source, fallback, cost, wiring

**Files:** Modify `src-tauri/src/settings.rs` (`live_source`), `src-tauri/src/live/mod.rs` (`start`, `LiveRun`), `src-tauri/src/state.rs`, `src-tauri/src/controller.rs`, `src-tauri/src/commands.rs`, `src-tauri/src/live/ask.rs` (buffer access), `src-tauri/src/lib.rs`, `src/bindings.ts`.

**Interfaces:**
- Produces:
  - `pub enum LiveSource { Local, Cloud }` in settings (serde default `Local`), field `live_source`.
  - `pub enum Source { Local, Cloud, LocalBecause(&'static str) }` and `pub fn choose_source(live_source: LiveSource, lang: Language) -> Source` (Cloud + Auto → `LocalBecause("Cloud needs Serbian or English in Settings")`).
  - `pub enum LiveRun { Local(LiveHandle), Cloud(CloudHandle) }` with `buffer()`, `signal()`, `stop()`; `state.live: Mutex<Option<LiveRun>>` (every current user of `state.live` goes through these methods).
  - Fallback: `on_fail` emits `LiveNotice("Cloud transcript stopped (<reason>); switching to local")` and replaces the slot with a local `LiveRun` started via the existing path (it starts at the live edge because the clock is past 10 s), only if the slot still holds this recording's cloud run.
  - `SPEECHMATICS_USD_PER_HOUR: f64` with source and date in its doc comment; command `live_status() -> LiveStatus { source: String /* "local" | "cloud" */, cost_usd: f64 }`.
- [ ] **Step 1: Failing tests:** `choose_source_covers_local_cloud_and_auto`; `live_source_defaults_to_local_and_old_settings_load` (a settings JSON without the field); `cost_from_streamed_seconds` (3600 s → the constant).
- [ ] **Step 2:** FAIL. **Step 3: STOP and ask Djole** for the real-time price shown in his Speechmatics account (enhanced, real-time, per hour) and set the constant. **Step 4:** Implement the wiring (controller start/stop and `set_live_transcript` go through `live::start` / `LiveRun`; Stop still signals before `finish` and joins after). **Step 5:** `cargo test --lib` PASS, check.sh OK, bindings. Commit `feat(live): cloud or local live source with one fallback`.

### Task 6: Drawer and Settings UI

**Files:** Modify `src/notepad/LiveTranscript.tsx`, `src/notepad/notepad.css`, `src/settings/Settings.tsx`.

- Drawer: on `liveLineExtended`, replace the matching row's text (key `speaker-start_ms`); on `livePartial`, show one grey row per speaker at the bottom (replaced by each new partial, removed when a final from that speaker arrives); `liveNotice` adds a notice row like the paused row; footer shows "Cloud · ~$0.0X" when `liveStatus().source === "cloud"` (refreshed on `liveLine` / `liveNotice` events, not on a timer).
- Settings: "Live transcript source" with two options, "On this Mac" / "Speechmatics cloud", and the spec's hint text verbatim: "Cloud: about 1 s behind instead of 7 to 12 s. Call audio goes to Speechmatics (EU) while recording. Needs a key in the Keychain." Applies from the next recording (say so in the hint).
- [ ] **Step 1:** Implement. **Step 2:** `pnpm tsc --noEmit` and check.sh OK. Commit `feat(live): cloud partials, growing lines and source setting in the UI`.

### Task 7: Replay against the real service (manual)

**Files:** Create `src-tauri/src/live/cloud_replay.rs` (`#[cfg(test)]`, `#[ignore]`).

- [ ] **Step 1:** `#[ignore] fn cloud_replay()`: env `MUNINN_LIVE_ME`, `MUNINN_LIVE_THEM`, `MUNINN_LIVE_MINUTES` (default 5); copies the excerpts into two growing temp WAVs at real speed (a writer thread appending 100 ms at a time), runs `spawn_cloud` with the URL constant and the Keychain key, and prints final-line delay p50/p95 and line count.
- [ ] **Step 2:** Run on the 19:57 excerpt. Expected: final p50 about 1.1 s (±0.5 s), no errors. Commit `test(live): cloud replay` with the numbers in the doc comment.

### Milestone (real call, no code)

- [ ] Swap in the signed build (L2, L3). With "Speechmatics cloud" on: drawer lines about 1 s behind, grey partials while speaking, ⌘⇧J works; turn Wi-Fi off for 20 s mid-call and see the notice and local lines resume; after Stop the note is as before; the cost footer is plausible against the Speechmatics usage page. Stop and report.
