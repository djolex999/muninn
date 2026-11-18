> App name: **Muninn**. This brief calls the app "meet" and the CLI `meet.py`; the app, repo and bundle are named Muninn.

# Build: meet, a macOS menu bar app for meeting notes (Tauri v2)

## Context
`meet.py` (in repo root, reference only, do not ship it) is a working Python CLI: it records two tracks (mic = "Ja", system audio via BlackHole = "Oni"), transcribes locally with Whisper large-v3-turbo, summarizes with Claude or Ollama, and writes a Markdown note to Obsidian.

Port it to a native-feeling macOS menu bar app for me (MacBook Pro, Apple Silicon, single user, nobody else will run it). Drop Python and BlackHole entirely. No bot ever joins a call: all capture is local on this Mac. macOS only, no cross-platform abstractions beyond what keeps the code clean.

## Design
The UI is designed already: `design/*.dc.html` (5 screens: popover ready, popover recording, popover making notes, meetings window, settings). Treat them as the visual spec: match layout, copy, spacing, colors (neutral greys, #D92D20 only for recording) and Inter as a stand-in for the system font (use -apple-system in the app). Rebuild them as React components; don't ship the .dc.html files.

Optimize for "I use it on real calls this week". Flag anything that smells like over-engineering.

## Non-goals
- Windows or any second user
- Accounts, backend, sync, telemetry, auto-update, code signing, notarization
- A bot that joins calls, a diarization model

## Stack
- pnpm, Tauri v2, React + TypeScript strict (no `any`), Vite, plain CSS or Tailwind
- Rust (verify current crate APIs before using them):
  - mic: `cpal`
  - system audio: Core Audio process tap (macOS 14.2+, audio-capture permission). Fallback ScreenCaptureKit audio-only if the tap is not workable from Rust. Tell me which and why before building M1.
  - `hound` (WAV), `rubato` (resample to 16 kHz mono)
  - `whisper-rs` with `metal`
  - `reqwest`, `keyring` (API key in Keychain), `serde`, `thiserror`, `tokio`
  - `tauri-specta` so UI and Rust commands share generated TS types
- Tauri plugins: tray, global-shortcut, notification, autostart (opt-in)

## Structure (propose first, then build)
```
src-tauri/src/
  capture/{mod.rs, macos.rs}   trait AudioCapture { start(), stop() -> Tracks { me, them } }
  transcribe.rs                whisper-rs per track, merge by timestamp
  summarize.rs                 Claude + Ollama, prompt ported verbatim from meet.py
  notes.rs                     Markdown writer, same format as meet.py
  models.rs                    first-run model download with progress events
  commands.rs, state.rs, error.rs
src/                           React: popover, meetings list, note view, settings
```

## Features
1. Menu bar icon (red dot while recording). Click: popover with title field, Record/Stop, timer, live level meters for both tracks (a silent track must be obvious).
2. Global shortcut (default Cmd+Shift+M) toggles recording; a notification shows "Recording" and "Note ready".
3. On Stop: transcribe, merge, summarize, write the note, notify, and offer "Open in Obsidian" (obsidian:// URL) and "Reveal in Finder".
4. Meetings list from the notes folder, newest first; click to view rendered Markdown; button to rerun the summary.
5. Settings: notes folder (default ~/Obsidian/Meetings), language (sr / en / auto), summarizer (Claude / Ollama + model), Claude API key (Keychain), mic picker, "delete raw audio after a successful note".
6. Vocabulary: a settings list of names and terms (people, products, tech like Supabase, Pripremi, Tauri). Feed it into the Whisper initial prompt and into the summary prompt as "correct spellings". Biggest cheap win for Serbian/English code-switching.
7. First run: download ggml large-v3-turbo into app data with a progress bar and a checksum check. Use a quantized variant only if Serbian quality holds on my test clip.

## Port from meet.py exactly
- Serbian Whisper initial prompt (Latin script nudge), skip no-speech segments or use whisper.cpp VAD so a silent track does not hallucinate
- Merge: same speaker with a gap under 2 s becomes one line
- SYSTEM_PROMPT verbatim (Serbian sections, no em dashes, "Nema." for empty sections)
- If summarization fails, still write the note with the transcript and the error
- Timestamps in Europe/Belgrade; note filename `YYYY-MM-DD HHMM Title.md`, frontmatter + collapsed transcript callout

## Milestones (stop after each, report what you verified and how)
- M0: scaffold, menu bar icon, popover, typed command round-trip
- M1: capture, both tracks non-silent on a real Google Meet call, live meters, streamed to disk (never hold the recording in memory)
- M2: transcription + merge, note written with a stubbed summary
- M3: Claude + Ollama summarizers, Keychain key, rerun summary
- M4: global shortcut, notifications, meetings list, settings
- M5: `pnpm tauri build` produces an .app I can drop in /Applications; README with the permission steps
- M6 (after I've used it for a week): commitments ledger, one view of every "Ja" and "Oni" action item across all notes (parsed from the Akcije checkboxes), grouped by meeting, overdue first, ticking a box writes back to the note file

## Acceptance
- A 30-minute Meet call gives a note with both "Ja" and "Oni" lines, ready within 3 minutes of Stop
- Works with AirPods and built-in speakers as output, no BlackHole installed
- In Ollama mode nothing leaves the machine
- `cargo clippy -- -D warnings` and `tsc --noEmit` clean

## Gotchas
- Info.plist: NSMicrophoneUsageDescription plus the audio-capture (or screen-recording) usage string. Hardened-runtime entitlements even unsigned, or permissions silently fail.
- Ad-hoc signed dev builds lose TCC permissions on each rebuild. Use a stable bundle id and tell me when I have to re-grant.
- Both tracks share one start timestamp; resample before writing.
- Long calls: chunked transcription so a 2-hour call does not blow memory.
