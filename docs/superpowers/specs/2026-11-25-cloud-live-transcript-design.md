# Cloud live transcript (Speechmatics), opt-in

Status: draft for approval (2026-11-25). Builds on `2026-11-24-live-colleague-design.md` (P1 live transcript, P2 Huginn on demand, both shipped on this branch). Measurements: `research_notes/cloud_stt/README.md`.

## Intent
Djole wants the live transcript to be real time, so Huginn can act as a colleague who keeps up with the conversation. Local Whisper can't stream on this M1 Pro (measured: GPU load 1.2 to 2.0 at 1 to 2 s steps). The shipped local live transcript stays 7 to 12 s behind. Speechmatics streamed the 19:57 call with partial words about 0.6 s and final text about 1.1 s behind (p95 3 s), with no loops. Djole chose Speechmatics (2026-11-25).

Success: with the setting on, words appear in the Transcript drawer about 1 s after they are said, on a real call, and ⌘⇧J answers from text that is current to the second.

## Goals
- An opt-in setting "Cloud live transcript (Speechmatics)", off by default. When on, a meeting recording's live transcript comes from Speechmatics instead of local Whisper.
- Grey partial words while someone speaks, replaced by final text (the drawer already shows lines; partials are new).
- The same `LiveLine` / `LiveBuffer` / events as the local path, so the drawer and Huginn (⌘⇧J, brief, Add to notes) work unchanged.
- A per-call cost line for the transcript next to Huginn's ("Transcript ~$0.0X").

## Non-goals
- The note after Stop. It stays on the full local Whisper pass, unchanged (quality, Serbian, voice split, filters).
- Event-triggered Huginn (a card after each finished sentence). That is the old P3 and waits for the P2 real-call results. This spec only makes the transcript fast; it leaves the trigger to a later spec.
- Soniox / Deepgram. Not tested; Djole chose Speechmatics. The client is written so a second provider could be added, but no abstraction layer is built for one.
- Idea, in-person and voice-comment recordings: meetings only.

## Anti-goals
- Audio leaving the Mac without Djole having switched it on, or without the Settings text saying so plainly.
- Anything that changes capture (`capture/`), the WAVs, or the note after Stop.
- A network problem that stops or damages the recording. The cloud is never in the recording's critical path.
- The API key in any file, log, or event.

## Constraints
- The key lives in the Keychain, service `muninn-speechmatics`, account `muninn` (already stored by Djole). Never in settings.json.
- EU endpoint `wss://eu.rt.speechmatics.com/v2`, `Authorization: Bearer <key>`, `StartRecognition` with raw `pcm_s16le` 16000 Hz, `language: "hr"` (Speechmatics has no Serbian), `model: "enhanced"`, `enable_partials: true`, `max_delay: 1.0`. These are the settings measured; changing them needs a new measurement.
- Audio source: the same growing WAVs the local live path reads (`live::tail::WavTail`). hound writes through an 8 KB `BufWriter` (about 0.25 s of audio) and flushes every 2 s, so the tail is at most about 0.25 s stale; the builder checks this on a real recording before relying on it (see Builder's calls).
- No new dependency without Djole's OK. A WebSocket client crate is needed (Muninn has `reqwest` and `futures-util`, no WebSocket client). Proposed: `tokio-tungstenite` with `rustls` (matches reqwest's TLS). The plan stops for approval before adding it.
- Project rules: TS strict, clippy `-D warnings`, `scripts/check.sh`, tests first, measured constants (L16).

## Approaches considered
1. **Local streaming Whisper.** Ruled out by measurement (GPU load above 1.0).
2. **Cloud Speechmatics, replacing the local live path while on.** Picked: about 1 s, no GPU, measured on a real call.
3. **Cloud and local live together** (cloud for speed, local as a check). Rejected: costs the GPU for nothing the note doesn't already get after Stop.

## Design
- New module `src-tauri/src/live/cloud.rs`: one WebSocket session per track (Ja, Oni), started and stopped exactly where the local worker is today (`controller::start_live`, the stop path, `set_live_transcript`). It reads each track's WAV tail every ~100 ms and sends the new samples as binary frames; keeps `seq_no`; sends `EndOfStream` with `last_seq_no` at Stop and waits up to 2 s for `EndOfTranscript`, then closes.
- Results: `AddTranscript` becomes `LiveLine`s in the shared `LiveBuffer` (consecutive finals of one speaker within 1.5 s merged into one line, as Speechmatics sends a few words per message). `AddPartialTranscript` becomes a new event `LivePartial { speaker, text, start_ms }` (not stored; the newest partial per speaker replaces the previous one in the drawer).
- Which path runs: `settings.live_source: Local | Cloud` (default Local). `live_transcript` (on/off) stays as is. With Cloud selected and no key in the Keychain, live falls back to Local and the drawer says why.
- Failure handling: connection refused, auth error, quota, or a drop mid-call: log, emit `LivePaused`-style row "Cloud transcript stopped (reason); switching to local", and start the local worker from the live edge. One automatic fallback per recording; no retry loops. The recording never waits on the network.
- The pipeline-busy rule (never two Whisper models) doesn't apply to the cloud path: it holds no model. Cloud keeps running while a note job runs.
- Cost: count streamed seconds per recording; show "Transcript ~$X" in the Huginn strip footer, using a price constant with its source and date. Djole confirms the price from his Speechmatics account before the constant is set.
- Croatian spelling: shown as Speechmatics returns it. No ijekavian-to-ekavian rewriting in v1 (a word-list rewrite would also corrupt correct words). Huginn's prompt already says the transcript is automatic and has errors.
- Settings: a "Live transcript source" choice (On this Mac / Speechmatics cloud) with the hint "Cloud: about 1 s behind instead of 7 to 12 s. Call audio goes to Speechmatics (EU) while recording. Needs a key in the Keychain." Plus a "Key found / missing" status, read-only.
- Privacy line in the recording notice (M17) is not changed automatically; the Settings hint tells Djole to mention it if he wants.

## Verification
- Unit tests: message parsing (partial, final, Error, EndOfTranscript), line merging, seq_no counting, fallback decision, cost counting, the key never appearing in an emitted event or error string. A fake WebSocket server for the session tests.
- Replay test (`#[ignore]`): stream the 19:57 excerpt through the module itself and compare with `research_notes/cloud_stt/compare.py` numbers (final p50 about 1.1 s).
- Real call: drawer delay about 1 s; pull the network mid-call and see the switch to local; note after Stop unchanged.

## Settled after the builder check
- **Mic track as recorded, no bleed gate.** Djole takes calls with headphones (2026-11-24), and the measured run sent the mic ungated. Sending zeros from a gate would differ from what was measured.
- **Language follows `settings.language`:** Sr → `hr` (measured), En → `en` (not measured; Speechmatics' English is its strongest language), Auto → no cloud, local live with a drawer note "Cloud needs Serbian or English in Settings".
- **Finals are shown at once and grow in place.** A final from the same speaker within 1.5 s of the previous one extends that line instead of starting a new one, so text is never held back (the ~1 s target is the point). This changes two shipped pieces a little: `LiveBuffer` gets "extend last line of this speaker", and a new event `LiveLineExtended { speaker, start_ms, text }` tells the drawer to replace that line's text. The local path keeps emitting whole lines as today.
- **The key is saved from Settings, like the Claude key.** A "Speechmatics key" field (save / clear, never shown back) writes it through the app, so the app owns the Keychain item and no access prompt appears at a meeting's start. This is also how Djole puts in the rotated key (the current one was pasted in chat). The existing `security`-made item is replaced on first save. The key is read off the recording-start path (on the live thread), so even a prompt could never delay a recording.

## Builder's calls
- Exact crate API usage (verify current `tokio-tungstenite` docs), task layout, message structs.
- How often to read the WAV tail (about 100 ms) and the chunk size.
- Whether the WAV data really reaches disk every ~0.25 s; if it is much slower, stop and report (reading audio any other way touches capture).

## Calls made by Claude (check these)
- Speechmatics replaces local live while on (not both).
- One automatic fallback to local per recording.
- No Croatian-to-Serbian rewriting in v1.
- Partials are not stored, only shown.
- `tokio-tungstenite` + rustls as the WebSocket client, pending approval.
- Mic ungated; language follows Settings (En unmeasured); finals grow in place (small drawer/buffer change); key saved from a Settings field.
