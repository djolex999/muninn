# Live colleague: real-time transcript and Huginn during a call

Status: draft for approval (2026-11-24). Reviewed once by a Fable subagent (findings folded in below).

## Intent

Djole wants Huginn to be "a colleague in the background" during a live call: it listens, knows his past meetings and open commitments, and when he glances over it can tell him what he missed, what he promised, and what is still open. Today Muninn does everything after Stop; during the call the live notepad shows only a timer and his own lines (the Transcript button is disabled, `src/notepad/LivePad.tsx:53`).

Success: on a real call he presses one key, and within a few seconds sees 1 to 3 short notes that are useful (grounded in what was said, not generic), plus a rolling transcript he can scan. The note after Stop is exactly as good and as fast as today.

## Goals
- Rolling live transcript of both tracks ("Ja" and "Oni") in the live notepad, draft quality, 5 to 10 s lag.
- On demand Huginn (one key while recording): 1 to 3 notes or a "what did I miss" catch-up, grounded in the last minutes plus history.
- One click turns a Huginn note into a tagged notepad line, so the existing post-Stop summary picks it up with no new note path.
- The pre-meeting brief (M23: last related notes, open commitments with these people, open questions) visible at call start in the live notepad.

## Non-goals (v1)
- Auto mode (Huginn speaking on its own). Phase P3, only if P2 notes prove useful.
- Rule engines (regex detection of promises or unanswered questions): unreliable on Serbian/English draft text.
- Cross-call contradiction checks ("that number differs from last week"): this is Ask (M22), on demand later.
- Ollama for live Huginn: too slow on a 16 GB M1 Pro next to Whisper and Meet. Live Huginn is Claude only; with Ollama selected, the key shows "Live Huginn needs Claude".
- Speaker bleed removal on the Ja track: the user takes calls with headphones.
- Voice split (Osoba N) live. Live lines are "Ja" / "Oni" only.
- Word-by-word streaming.

## Anti-goals (a failure even if it works)
- Anything that changes capture timing, the WAVs, or the post-Stop note (quality or time to ready).
- Pop-ups, notifications or sounds during the call. Huginn never interrupts.
- Anything written into the meeting note without a click.
- The "Taka igrađa" style Whisper loop showing up in the live transcript (L15).

## Constraints
- Mac: M1 Pro, 16 GB. Whisper large-v3-turbo file is ~1.6 GB; Stop loads a second context in the pipeline (`transcribe.rs:517`).
- Capture must not be touched (L1). The writer rewrites the WAV header every 2 s (`capture/writer.rs:25`), so the growing `_me.wav` / `_them.wav` are readable mid-call; `consent.rs` already reads a growing WAV during recording.
- The pipeline worker may be busy with a previous note or a Reprocess while a new call records (`pipeline.rs:464`).
- Huginn's Claude client is non-streaming, `MAX_TOKENS` 4000, 300 s timeout (`huginn.rs:50-52`). `SYSTEM_PROMPT` stays verbatim; live gets its own prompt in `huginn.rs`.
- Project rules: TS strict, `cargo clippy -- -D warnings`, `pnpm tsc --noEmit`, `scripts/check.sh`; no new dependencies without approval; ML thresholds tuned on real recordings (L16).
- Live transcript text goes to Claude during the call only when the user presses the key (approved 2026-11-24).

## Approaches considered (when does Huginn speak)
1. Auto: every ~45 s Claude reads new transcript and posts if worthwhile. Most colleague-like, but costs every minute, risks noise, needs rolling summary and caching. Deferred to P3.
2. On demand: silent until a key press, then reads the last minutes plus history. Cheap, never noisy. **Picked for v1.**
3. Hybrid with non-LLM rules. Rejected: the rules are not detectable reliably in Serbian draft text, so it degrades into 1 or into silence. The only reliable "rule" (commitments owed to these people) needs no transcript: it is the M23 brief, shown at call start.

Where live audio comes from: (a) a second consumer on the capture channels, or (b) polling the growing WAVs. **Picked (b)**: zero changes to `capture/`.

## Design

### P0: replay test (no UI)
An `#[ignore]` test driven by env vars (WAV paths, model path, window list) that runs the live decoder over `~/Meetings/raw/2026-11-23_1957_{me,them}.wav` as if live. For turbo and one smaller model, at 10 / 15 / 30 s windows and pause-cut windows (cap 30 s), it prints: decode seconds per window, peak RSS, and the text next to the final note's transcript for the same span. Pass mark: decode time under a third of the window length on turbo, no loop. The measured table goes into the doc comment of the chosen constants (L16). Model and window choice for P1 come from this table, not a guess.

### P1: live transcript
- New `src-tauri/src/live.rs`. Started by the controller when a Meeting session starts, stopped on Stop / Discard.
- Holds one `WhisperContext` for the call and one state per track. Polls both WAVs every ~2 s, reads the new tail, decodes the next window per track (window rule from P0).
- Filters, live versions: silence gate (L12) per window; mic gate relative to a running session-level speech reference, not the window (a window of only murmur must not set its own reference, L15); the existing hallucination filter on each segment; repeat and split-loop filters over a rolling list of recent segments.
- Emits a typed event (`LiveSegment { speaker, start_ms, end_ms, text }`) and keeps the session's live lines in memory (RAM only, never written to disk; the note comes from the post-Stop pass).
- Pauses while the pipeline worker is busy and resumes after; on Stop it drops its context BEFORE the pipeline job is enqueued.
- UI: the Transcript button in the live notepad opens a drawer with the rolling lines (Ja / Oni, mm:ss), auto-scrolling unless the user scrolled up. A small "live off" toggle in the drawer; the setting persists.
- Verify on a real call: frame counts and xruns same as before; note ready time after Stop unchanged (±10%); lag under 10 s; no loop.

### P2: Huginn on demand
- A global shortcut registered only while a meeting records (like ⌘M), default ⌘⇧J, configurable in Settings. Also a "Huginn" button in the live notepad pill.
- On press: build the context (brief for this call if any, open commitments with the invited people, invited names (M24), the user's notepad lines so far, and the last 5 min of live lines, plus a one-line "call is at mm:ss"), call Claude with a new `LIVE_SYSTEM_PROMPT` (Serbian, Latin, ekavian, no em dashes; answer only from what is given; at most 3 items; each item is one of: catch-up, open question, promise made, reminder from history; empty list when nothing is worth saying). Output JSON `{ items: [{ kind, text }] }`, parsed defensively like M13. Small output cap (~600 tokens), 30 s timeout.
- The notes appear in a side strip of the live notepad, newest on top, with "Add to notes" (writes a notepad line via the existing upsert, tagged Action for a promise, Question for an open question, untagged otherwise) and "Dismiss". Nothing else persists them.
- A per-call press counter and the call's live Claude cost estimate are shown in the strip.
- No key / Ollama: the button and shortcut show the reason instead of calling.
- Verify on a real call: 5 presses, count useful vs wrong items; latency key-to-notes under ~8 s.

### Start-of-call brief
If M23 found a brief for the current event, the live notepad shows it collapsed at the top ("Brief: N notes, M open commitments"). No LLM call.

### P3: auto mode (later, separate approval)
Only if most P2 items were useful. A timer every 2 to 3 min while speech is flowing; a rolling summary plus the new delta; prompt caching; hard spend cap per call (start ~$1); off by default.

## Settled after the builder check
- **P0 models:** turbo (already installed) and ggml `medium-q5_0` as the smaller candidate (~540 MB), downloaded by hand into the models dir for the test only. If turbo passes, P1 uses turbo and nothing new ships. If only the smaller model passes, it ships as a second `ModelSpec` download (~540 MB, hash checked, offered in the existing model card; approved by the user 2026-11-24), used for live only; the post-Stop note keeps turbo. If neither passes, stop after P0 and report.
- **Each phase is a milestone:** stop and report after P0, P1 and P2 (project rule). P0 runs interactively (it needs the real WAVs and models); whether P1/P2 run as headless jobs is decided in the plan.
- **Pipeline busy during a call:** `live.rs` drops its context (frees ~1.6 GB) and does not decode; when the pipeline is idle it reloads and resumes at the live edge, skipping the missed audio. The drawer shows one line "Live paused mm:ss to mm:ss (making the previous note)". The pipeline gets a busy flag in its shared state for this. Reason: never two Whisper contexts at once on 16 GB, and a backlog would compete with the next note.
- **Huginn without a live transcript** (live off or paused): the key still works with the brief, commitments, invited names and notepad lines; the prompt is told the transcript is unavailable, and the strip says "No live transcript, notes are from your history only".

## Builder's calls (left to the plan)
- Exact module and command names, event payload shape, CSS.
- How the controller hands the session's WAV paths to `live.rs`.
- Polling interval and the precise overlap/re-decode rule at window edges, within P0's measured choice.
- Whether the live decoder reuses helpers from `transcribe.rs` by making them `pub(crate)` (preferred) or copies small pieces.

## Calls made by Claude (check these)
- Shortcut default ⌘⇧J, registered only while recording (a bare ⌘J would steal app shortcuts globally).
- Live lines stay in RAM only.
- Live is on by default for meetings, off for Idea / InPerson / Clip sessions.
- P2 cost display is an estimate from token counts in Claude's response.
