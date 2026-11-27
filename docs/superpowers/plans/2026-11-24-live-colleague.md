# Live Colleague Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** During a meeting recording, show a rolling draft transcript of both tracks and let the user press ⌘⇧J for 1 to 3 grounded Huginn notes, without touching capture or the post-Stop note.

**Architecture:** A new `live` module polls the growing `_me.wav` / `_them.wav` (header rewritten every 2 s by `capture/writer.rs`), decodes windows with a held Whisper context, filters them with session-level versions of today's filters, and emits typed events plus an in-memory line buffer. Huginn gets a separate `LIVE_SYSTEM_PROMPT` and a Claude-only on-demand call fed by the brief, invited names, notepad lines and the last 5 min of live lines. The live notepad gets a transcript drawer and a Huginn strip.

**Tech Stack:** Rust (Tauri v2, whisper-rs 0.16 metal, hound, reqwest, tauri-specta rc), React + TS strict.

**Spec:** `docs/superpowers/specs/2026-11-24-live-colleague-design.md` (read it first; this plan argues from it).

## Global Constraints

- Nothing in `src-tauri/src/capture/` changes. Live reads the WAV files only.
- `SYSTEM_PROMPT` and the post-Stop pipeline output stay byte-identical; the note after Stop is as fast as today (±10%).
- Never two Whisper contexts at once: live drops its context while the pipeline is busy and BEFORE the Stop job is enqueued.
- Live lines live in RAM only; nothing live is written to disk or into a note without a click.
- Live Huginn is Claude only. With Ollama selected or no key: the key/button show the reason, no call.
- Prompts: Serbian, Latin script, ekavian, no em dashes (`\u{2014}`), "Nema." style kept out of live (live returns an empty list instead).
- No pop-ups, notifications or sounds during a call.
- No new dependencies. No edits to `Cargo.toml`, `package.json`, scripts or `.env`.
- ML constants (window length, gate numbers) are chosen from the P0 table and the table goes in their doc comment (L16).
- Each phase (P0, P1, P2) ends in a stop-and-report milestone.
- Checks: `./scripts/check.sh` (clippy `-D warnings` with `--all-targets`, `pnpm tsc --noEmit`) and `cd src-tauri && cargo test`. Bindings: `cargo test export_bindings`.

## Review Focus

1. **A WAV read lands mid-write** (data appended past the last header rewrite, or an odd byte count): the tail reader must read only whole i16 samples up to the current file length and never fail or duplicate audio. Test in Task 2.
2. **Mic murmur before the user has spoken** (no session reference yet, L15): windows below the floor must be dropped, not decoded, so no "Taka igrađa" loop appears in the first minute. Test in Task 1.
3. **Stop pressed while a window is decoding**: Stop must not wait more than ~1 s for live (abort flag) and the pipeline job must be enqueued only after the live context is gone. Test in Task 5.
4. **⌘⇧J pressed twice quickly**: the second press while a call is in flight is ignored, not a second Claude request. Test in Task 8.
5. **Notepad window closed and reopened mid-call**: the drawer restores the lines so far from Rust (`live_lines` command), not only from events. Covered in Task 6 (manual) with the command test in Task 5.

---

## Phase P0: replay measurement

### Task 1: Live filters (session gate, rolling repeat filter, window cutter)

**Files:**
- Create: `src-tauri/src/live/mod.rs`, `src-tauri/src/live/filters.rs`
- Modify: `src-tauri/src/lib.rs` (add `mod live;`), `src-tauri/src/transcribe.rs` (make `is_silent`, `drop_hallucinations`, `drop_repeats`, `drop_split_loops`, `normalize`, `build_prompt` `pub(crate)`; no behaviour change)

**Interfaces:**
- Produces:
  - `pub struct SessionGate` with `fn new() -> Self`, `fn admit(&mut self, window: &[f32]) -> bool` (true = decode this window). Keeps a running list of per-window dBFS above `GATE_MIN_REF_DB` (-40); reference = p95 of that list once it holds ≥ `GATE_MIN_SPEECH_WINDOWS` (start 10 × 0.5 s); admits a window whose peak dBFS ≥ reference − 25. Before a reference exists, admits only windows ≥ `GATE_FLOOR_DB` (start -45). A window that is all below the floor never feeds the reference. Used for `Speaker::Me` only; `Others` uses only `is_silent`.
  - `pub struct RollingFilter` with `fn new() -> Self`, `fn push(&mut self, new: Vec<Segment>) -> Vec<Segment>`: runs `drop_hallucinations` on `new`, then `drop_repeats` + `drop_split_loops` over the last `ROLLING_KEEP` (start 40) kept segments + `new`, and returns only the survivors from `new`.
  - `pub fn next_window(levels_db: &[f32], start: usize, min_len: usize, max_len: usize) -> Option<usize>`: given per-0.1 s dBFS levels from `start`, returns the window end index: the first pause (≥ 0.4 s below -45 dBFS) after `min_len`, else `max_len`; `None` if fewer than `min_len` levels are available.

- [ ] **Step 1: Write failing tests** in `filters.rs` `#[cfg(test)]`:
  - `gate_drops_murmur_before_any_speech`: 20 windows of noise at -55 dBFS → every `admit` false.
  - `gate_admits_speech_and_then_drops_bleed`: 15 windows at -17 dBFS (admitted), then a window at -50 → false, a window at -20 → true.
  - `murmur_never_becomes_the_reference`: 50 windows at -48 then one at -17 → true; then -48 → false.
  - `rolling_filter_drops_a_loop_split_across_pushes`: push "Taka igrađa." ×3 in three separate pushes of 2 segments each → total survivors ≤ `LOOP_RUN - 1`.
  - `rolling_filter_keeps_distinct_lines`: three different sentences in three pushes → all survive.
  - `next_window_cuts_at_pause_after_min`: levels 80 × -20 then 5 × -60 then 50 × -20, min 50, max 300 → `Some(80)` (or the pause start index, assert within 80..=85).
  - `next_window_caps_at_max`: 400 × -20, min 50, max 300 → `Some(300)`; 30 levels → `None`.
- [ ] **Step 2:** `cd src-tauri && cargo test live::filters` → FAIL (items not defined).
- [ ] **Step 3:** Implement the three items in `filters.rs`; re-export from `live/mod.rs`. Make the listed `transcribe.rs` helpers `pub(crate)`.
- [ ] **Step 4:** `cargo test live::filters` → PASS; `cargo test transcribe` → PASS (unchanged).
- [ ] **Step 5:** Commit `feat(live): session gate, rolling filter, pause-cut windows`.

### Task 2: WAV tail reader and held-context decoder

**Files:**
- Create: `src-tauri/src/live/tail.rs`, `src-tauri/src/live/decoder.rs`
- Modify: `src-tauri/src/transcribe.rs` (split `run_whisper` into load + `pub(crate) fn decode_into(state: &mut WhisperState, audio: &[f32], speaker: Speaker, lang: Language, prompt: &str, vad_path: &str, abort: &Arc<AtomicBool>) -> Result<Vec<Segment>, AppError>`; `run_whisper` calls it; segment-time and VAD behaviour unchanged)

**Interfaces:**
- Consumes: Task 1 filters.
- Produces:
  - `pub struct WavTail { path: PathBuf, read_samples: u64 }` with `fn new(path) -> Self`, `fn read_new(&mut self) -> Result<Vec<f32>, AppError>`: opens the file, reads bytes from `44 + read_samples*2` to the current length rounded down to an even count, converts i16 LE → f32 /32768, advances `read_samples`. Missing file → empty vec. (Writer output is 16 kHz mono i16 with a 44-byte header; assert that with hound once on first read.)
  - `pub struct LiveDecoder` with `fn load(model: &Path, vad: &Path, lang: Language, vocabulary: &[String]) -> Result<Self, AppError>` (one `WhisperContext`, one state per `Speaker`), `fn decode(&mut self, speaker: Speaker, audio: &[f32], offset_s: f64) -> Result<Vec<Segment>, AppError>` (returns segments shifted by `offset_s` into session time), `fn abort_flag(&self) -> Arc<AtomicBool>`.

- [ ] **Step 1: Write failing tests** (`tail.rs`):
  - `reads_only_whole_samples_and_never_repeats`: write a hound WAV of 1000 samples, append 3 raw bytes (1.5 samples) → `read_new` returns 1001 samples; append 1 more byte → next call returns exactly 1 sample; a third call returns empty.
  - `missing_file_is_empty`.
  - `values_match_hound`: samples read through `WavTail` equal hound's for a 16 kHz tone.
- [ ] **Step 2:** `cargo test live::tail` → FAIL.
- [ ] **Step 3:** Implement `WavTail`; split `run_whisper`/`decode_into`; implement `LiveDecoder`.
- [ ] **Step 4:** `cargo test live::tail` → PASS; `cargo test transcribe` → PASS; `./scripts/check.sh` → OK.
- [ ] **Step 5:** Commit `feat(live): wav tail reader and held whisper decoder`.

### Task 3: Replay harness and P0 measurement (milestone)

**Files:**
- Create: `src-tauri/src/live/replay.rs` (test-only, `#[cfg(test)]`)

**Interfaces:**
- Consumes: `WavTail`-equivalent slicing of a finished WAV, `SessionGate`, `RollingFilter`, `next_window`, `LiveDecoder`.

- [ ] **Step 1:** Write `#[ignore] fn live_replay()` driven by env vars: `MUNINN_LIVE_ME`, `MUNINN_LIVE_THEM` (WAV paths), `MUNINN_LIVE_MODELS` (comma list of model paths), `MUNINN_LIVE_VAD`, `MUNINN_LIVE_WINDOWS` (e.g. `10,15,30,pause`), `MUNINN_LIVE_MINUTES` (excerpt length, default 20). For each model × window it feeds the tracks window by window as live would and prints one row: model, window, mean and p95 decode s per window, decode/window ratio, peak RSS (from `ps -o rss= -p <pid>` via `std::process::Command`), segment count, count of lines matching any loop (same sentence ≥ 4 times), and writes the text to `$TMPDIR/live_replay_<model>_<window>.txt` for reading against the final note.
- [ ] **Step 2:** Ask the user to approve downloading `ggml-medium-q5_0.bin` from `https://huggingface.co/ggerganov/whisper.cpp/resolve/main/ggml-medium-q5_0.bin` (~540 MB) into the models dir (`~/Library/Application Support/com.growthqlab.muninn/models/`). On yes, download and record its size and `shasum -a 256`.
- [ ] **Step 3:** Run on a 20-min excerpt first, then the full 41-min call:
  `cd src-tauri && MUNINN_LIVE_ME=~/Meetings/raw/2026-11-23_1957_me.wav MUNINN_LIVE_THEM=~/Meetings/raw/2026-11-23_1957_them.wav MUNINN_LIVE_MODELS=<turbo>,<medium-q5_0> MUNINN_LIVE_VAD=<vad> MUNINN_LIVE_WINDOWS=10,15,30,pause cargo test --release live_replay -- --ignored --nocapture`
  Pass mark for a model+window: decode/window p95 < 0.33, zero loop lines, Serbian readable next to the note's transcript.
- [ ] **Step 4:** Write the table into the doc comments of `LIVE_MODEL`, `WINDOW_MIN`, `WINDOW_MAX` in `live/mod.rs` and the chosen gate numbers in `filters.rs`. Set the constants.
- [ ] **Step 5:** Commit `test(live): replay harness + measured P0 table`.
- [ ] **Step 6: MILESTONE P0.** Stop and report the table and the pick. If no model passes: stop here, the user decides. If only medium-q5_0 passes, Task 7 is in scope.

---

## Phase P1: live transcript

### Task 4: Pipeline busy flag

**Files:** Modify `src-tauri/src/pipeline.rs` (`Shared` gets `busy: AtomicBool`; `work_loop` takes an `&AtomicBool` it sets true before `run(&job)` and false after, panic included; `pub fn is_busy(&self) -> bool` on `Pipeline`).

- [ ] **Step 1:** Failing test `work_loop_marks_busy_only_while_running`: a `run` closure asserts the flag is true inside; after the loop the flag is false; a panicking job also leaves it false.
- [ ] **Step 2:** `cargo test pipeline::tests::work_loop_marks` → FAIL.
- [ ] **Step 3:** Implement.
- [ ] **Step 4:** `cargo test pipeline` → PASS.
- [ ] **Step 5:** Commit `feat(pipeline): busy flag for live`.

### Task 5: Live worker, events, lines buffer, controller wiring

**Files:**
- Create: `src-tauri/src/live/worker.rs`
- Modify: `src-tauri/src/state.rs` (`pub live: Mutex<Option<LiveHandle>>`), `src-tauri/src/controller.rs` (start/stop), `src-tauri/src/settings.rs` (`live_transcript: bool`, default `true`, serde default for old files), `src-tauri/src/commands.rs` (`live_lines`, `set_live_transcript`), `src-tauri/src/lib.rs` (commands + events), `src/bindings.ts` (regenerated)

**Interfaces:**
- Consumes: Tasks 1, 2, 4.
- Produces:
  - Events (specta `Event`): `LiveSegment { speaker: String /* "Ja" | "Oni" */, start_ms: u32, end_ms: u32, text: String }`, `LivePaused { from_ms: u32, to_ms: u32 }`.
  - `pub struct LiveLine { speaker, start_ms, end_ms, text }` (`Serialize, Type`); `pub struct LiveBuffer` (`Arc<Mutex<Vec<LiveLine>>>`) with `fn last_minutes(&self, now_ms: u32, minutes: u32) -> Vec<LiveLine>` and `fn all(&self) -> Vec<LiveLine>`.
  - `pub fn decide(busy: bool, loaded: bool) -> Step` with `enum Step { Decode, Load, Unload, Wait }` (busy & loaded → Unload; busy & !loaded → Wait; !busy & !loaded → Load; else Decode).
  - `pub fn start(app: AppHandle, me: PathBuf, them: PathBuf, settings: &Settings) -> LiveHandle`; `impl LiveHandle { pub fn buffer(&self) -> LiveBuffer; pub fn stop(self) }`. `stop` sets the decoder abort flag, signals the thread, joins (the thread drops the decoder before exiting).
  - Commands: `live_lines() -> Vec<LiveLine>` (empty when not live), `set_live_transcript(on: bool) -> ()` (saves the setting; starts/stops live for the current meeting).
- Loop: every `POLL` (2 s): `decide(pipeline.is_busy(), decoder.is_some())`. On Unload, drop the decoder and remember `paused_from_ms`; on the next Load after a pause, skip the tails to the current end and emit `LivePaused`. On Decode, read both tails into per-track pending buffers, cut windows with `next_window`, apply `is_silent` / `SessionGate` (Me) , decode, `RollingFilter`, push to buffer, emit `LiveSegment` per line.
- Controller: in `start_kind`, after the session is stored and only for `SessionKind::Meeting` with `settings.live_transcript`, `state.live = Some(live::start(...))` (paths from `active.me_path()` / its them path). In `stop_session`, take and `stop()` the handle right after `recording.take()` and BEFORE `active.finish` / `enqueue` (both Keep and Discard; on Discard the buffer is simply dropped).

- [ ] **Step 1: Failing tests** (`worker.rs`): `decide_covers_all_four_cases`; `last_minutes_returns_only_the_window` (lines at 0, 4, 6, 9 min, now 10 min, 5 → the 6 and 9 min lines); `stop_returns_quickly_with_a_slow_decoder`: drive the loop with a fake decoder (put decoding behind a `trait Decode { fn decode(&mut self, speaker, audio, offset_s) -> Result<Vec<Segment>, AppError>; fn abort_flag(&self) -> Arc<AtomicBool>; }` implemented by `LiveDecoder` and a test fake that sleeps until its abort flag is set) → `stop()` returns in < 1 s.
- [ ] **Step 2:** `cargo test live::worker` → FAIL.
- [ ] **Step 3:** Implement worker, state, settings, commands, controller wiring; register commands/events; `cargo test export_bindings`.
- [ ] **Step 4:** `cargo test` → PASS; `./scripts/check.sh` → OK.
- [ ] **Step 5:** Commit `feat(live): live worker, events and controller wiring`.

### Task 6: Transcript drawer in the live notepad

**Files:** Modify `src/notepad/LivePad.tsx`, `src/notepad/notepad.css` (tokens only, L11). Optionally create `src/notepad/LiveTranscript.tsx` for the drawer.

**Interfaces:** Consumes `commands.liveLines`, `commands.setLiveTranscript`, `events.liveSegment`, `events.livePaused`, `useSettings` (for `live_transcript`).

- Behaviour: the pill's Transcript button is enabled while a meeting records and toggles a drawer. On open it loads `liveLines()` then appends events (dedupe by `start_ms`+speaker). Rows: `mm:ss Ja|Oni text`; a paused row "Live paused mm:ss to mm:ss (making the previous note)". Auto-scroll unless the user scrolled up (resume when back at bottom). Footer toggle "Live transcript" bound to `setLiveTranscript`. When off: "Live transcript is off". Keep the Pill memoized (15 Hz level events must not re-render rows).
- [ ] **Step 1:** Implement. **Step 2:** `pnpm tsc --noEmit` → no errors; `./scripts/check.sh` → OK. **Step 3:** Commit `feat(live): transcript drawer in the live notepad`.

### Task 7 (only if P0 picked medium-q5_0): second model download

**Files:** Modify `src-tauri/src/models.rs` (`pub const LIVE_MEDIUM: ModelSpec` with the size and sha256 recorded in Task 3; add to `ALL` after `TURBO`), `src/popover/ModelCard.tsx` / `useModels.ts` (offer it when missing; label "Live transcript model"). `live::start` uses it when present, else does not start live and the drawer says "Download the live model in the popover".
- [ ] **Step 1:** Failing test `all_lists_live_model_after_turbo` and `status_reports_live_model_missing`. **Step 2:** FAIL. **Step 3:** Implement. **Step 4:** `cargo test models` PASS, `./scripts/check.sh` OK. **Step 5:** Commit `feat(models): live transcript model download`.

### Milestone P1 (real call, no code)

- [ ] Build and install the signed release (L2, L3 swap). On a real call with headphones: lag < 10 s (compare spoken time vs row time), no loop rows; after Stop, `_me`/`_them` frame counts equal and xruns as before; note ready time within ±10% of a comparable call; Activity Monitor shows one Whisper-sized jump at Stop, not two. Stop and report.

---

## Phase P2: Huginn on demand

### Task 8: Live Huginn prompt, parser and Claude call with usage

**Files:** Modify `src-tauri/src/huginn.rs`.

**Interfaces:**
- Produces:
  - `pub const LIVE_SYSTEM_PROMPT: &str` (Serbian, Latin, ekavian, no em dash; filled by `with_user`). Rules: answer only from the given brief, commitments, names, notepad lines and transcript; at most 3 items; each item `kind` is one of `catch_up`, `open_question`, `promise`, `reminder`; one or two short sentences each; return `{"items":[]}` when nothing is worth saying; output only JSON `{"items":[{"kind":"...","text":"..."}]}`.
  - `pub enum LiveKind { CatchUp, OpenQuestion, Promise, Reminder }`, `pub struct LiveItem { kind: LiveKind, text: String }`, `pub struct LiveAnswer { items: Vec<LiveItem>, input_tokens: u32, output_tokens: u32 }` (all `Serialize, Type`).
  - `pub struct LiveContext { elapsed_ms: u32, title: String, invited: Vec<String>, brief: Option<Brief>, notepad: Vec<NoteLine>, lines: Vec<LiveLine>, transcript_available: bool, wants_catch_up: bool }`.
  - `pub fn build_live_message(ctx: &LiveContext, vocabulary: &[String]) -> String`.
  - `pub fn parse_live_items(reply: &str) -> Result<Vec<LiveItem>, AppError>` (strip fences and `<think>` like `parse_suggestions`; unknown kinds dropped; more than 3 → first 3; bad JSON → error).
  - `pub async fn live_ask(settings: &Settings, key_lookup: &KeyLookup<'_>, ctx: &LiveContext) -> Result<LiveAnswer, AppError>`: errors with a clear message when `summarizer` is Ollama or the key is missing; Claude body via `claude_body` with `max_tokens` `LIVE_MAX_TOKENS = 600`, timeout `LIVE_TIMEOUT = 30 s`; reads `usage.input_tokens` / `usage.output_tokens` from the reply. Add a small `claude_reply_with_usage` next to `claude_reply` rather than changing `claude_reply`'s signature.
- [ ] **Step 1: Failing tests:** `live_prompt_rules` (no `\u{2014}`, contains `"items"`, differs from `SYSTEM_PROMPT`; add it to the existing prompt-rule loops at `huginn.rs:1810/1814`); `parse_live_items_handles_fences_think_and_caps_at_three`; `parse_live_items_drops_unknown_kinds`; `parse_live_items_bad_json_is_error`; `live_message_says_when_transcript_is_unavailable` (contains "Transkript nije dostupan" and no transcript block); `live_message_has_only_given_lines_with_timestamps`; `live_ask_refuses_ollama_without_a_request`; `live_ask_reads_usage` (mock server like the existing Claude tests at `huginn.rs:2926`).
- [ ] **Step 2:** `cargo test huginn::tests::live` → FAIL.
- [ ] **Step 3:** Implement.
- [ ] **Step 4:** `cargo test huginn` → PASS.
- [ ] **Step 5:** Commit `feat(huginn): live on-demand prompt and call`.

### Task 9: Context assembly, shortcut, command, per-call cost

**Files:** Modify `src-tauri/src/brief.rs` (extract the body of `get_brief` into `pub fn brief_for(event_id: Option<String>) -> Result<Option<Brief>, AppError>`; `get_brief` calls it), `src-tauri/src/controller.rs` (`peek_invited(session_id) -> Vec<String>`, non-consuming), `src-tauri/src/shortcut.rs` (`LIVE_SHORTCUT` default from settings, `register_live` / `unregister_live`, registered and unregistered next to `register_moment` / `unregister_moment`), `src-tauri/src/settings.rs` (`live_shortcut: String`, default `"CmdOrCtrl+Shift+J"`), `src-tauri/src/live/worker.rs` or a new `src-tauri/src/live/ask.rs`, `src-tauri/src/commands.rs`, `src-tauri/src/lib.rs`, `src/bindings.ts`.

**Interfaces:**
- Produces:
  - Command `huginn_live(wants_catch_up: bool) -> LiveAnswer` and event `LiveHuginn { answer: Option<LiveAnswer>, error: Option<String>, presses: u32, cost_usd: f32 }` (the shortcut path emits it; the command returns the answer AND emits the same event so both UIs stay in sync).
  - `pub struct LiveCost { presses: u32, input_tokens: u64, output_tokens: u64 }` per recording, reset at start; `fn usd(&self, price_in_per_mtok: f32, price_out_per_mtok: f32) -> f32`. Prices are constants next to it; verify current prices for the configured Claude model (use the claude-api skill) at implementation time and note the date in the doc comment.
  - In-flight guard: an `AtomicBool`; a press while set returns `AppError` "Huginn is still thinking" (command) or is ignored (shortcut).
  - Context: `elapsed_ms` from the session clock, title from the active session, `invited` via `peek_invited`, `brief` via `brief_for(None)` only when `settings.pre_meeting_brief` (errors → `None`, logged), notepad lines via `state.with_notepad`, `lines` = `LiveBuffer::last_minutes(now, 5)`, `transcript_available` = live running and not paused.
- [ ] **Step 1: Failing tests:** `cost_usd_from_tokens`; `second_press_while_in_flight_is_refused`; `peek_invited_does_not_consume` (then `take_invited` still returns the names); `brief_for` keeps `get_brief`'s behaviour (existing brief tests still pass).
- [ ] **Step 2:** `cargo test` → FAIL on the new tests.
- [ ] **Step 3:** Implement; `cargo test export_bindings`.
- [ ] **Step 4:** `cargo test` → PASS; `./scripts/check.sh` → OK.
- [ ] **Step 5:** Commit `feat(live): Huginn on demand, ⌘⇧J, per-call cost`.

### Task 10: Huginn strip and start-of-call brief in the live notepad

**Files:** Modify `src/notepad/LivePad.tsx`, `src/notepad/notepad.css`; create `src/notepad/HuginnStrip.tsx`. Settings: add the live shortcut field next to the moment shortcut in `src/settings/Settings.tsx` (reuse `shortcut.ts`).

**Interfaces:** Consumes `commands.huginnLive`, `events.liveHuginn`, `commands.getBrief(null)`, `commands.notepadUpsertLine`.

- Behaviour: a "Huginn" button in the pill (title "⌘⇧J") and a "What did I miss?" button (calls with `wants_catch_up: true`). Strip shows answers newest on top; each item: kind label (Catch-up / Open question / Promise / Reminder), text, "Add to notes" → `notepadUpsertLine(newId, text, tag)` with `Promise → "Action"`, `OpenQuestion → "Question"`, else `null`, then marks the item added; "Dismiss" hides it (state only). Footer: "N asks · ~$0.0X this call". Thinking state while in flight; error text from the event (Ollama / no key / still thinking). Empty answer → "Nothing worth saying right now." Brief: on mount, `getBrief(null)`; if non-empty, a collapsed row "Brief: N notes, M open commitments" that expands to the same lists the Brief pane shows (reuse its markup if it is a component, else plain lists).
- [ ] **Step 1:** Implement. **Step 2:** `pnpm tsc --noEmit` and `./scripts/check.sh` → OK. **Step 3:** Commit `feat(live): Huginn strip and brief in the live notepad`.

### Milestone P2 (real call, no code)

- [ ] Install the signed release. On a real call: press ⌘⇧J 5 times at different moments plus "What did I miss?" once; record per press: latency key-to-strip (target < 8 s), items useful / wrong / empty; "Add to notes" lines appear in the note after Stop under the right tags; cost footer matches the Anthropic console within ~20%. With Ollama selected, the key shows the reason and sends nothing. Stop and report; P3 (auto) needs a separate approval.
