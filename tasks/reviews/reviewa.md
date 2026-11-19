# Review A: audio, transcription, notes, summaries, pipeline

Date: 2026-11-19. Read-only review. I changed no code and ran no builds or tests (the method forbids it). Everything below comes from reading and tracing.

## Verdict

The area is in good shape for code nobody has run against a real model yet. These are the strong points:

- `SYSTEM_PROMPT` matches meet.py line for line (compared by eye).
- The frontmatter keys and their order match BRIEF2 section 0 and the golden test.
- `delete_audio_after_note` defaults to false, and the only audio deletions are Discard and the half-open-start cleanup.
- The API key lives only in the Keychain and is never logged or returned.
- A failed summary still writes the note.
- The whisper abort-callback workaround is sound. I read `whisper-rs-0.16.0/src/whisper_params.rs:621-655`. The stored pointer is a thin `Box<Box<dyn FnMut>>` and the trampoline reads it as `F = Box<dyn FnMut() -> bool>`, which is correct. Both callbacks leak a small box per track, which is harmless.
- The Core Audio tap's `unsafe` blocks look right: `ctx` outlives the IOProc, and `AudioDeviceStop` and `Destroy` run before the box is freed.

The real risks are data loss at the edges, not the happy path:

- A1: the user's own voice may be silently missing from notes.
- A2: Rerun summary wipes ticked actions and hand edits.
- A3 and A4: some Stop and Quit paths leave audio on disk with no job queued.
- A5: a note write can leave a half-written file under the final name.

Spec deviation, already a logged decision the user can veto: `people` is `["Ja","Oni"]`, where BRIEF2's example shows `["Me","Oni"]`.

## Findings (most severe first)

| id | sev | where | confidence |
|----|-----|-------|------------|
| A1 | HIGH | `capture/input.rs:128-141`, `pipeline.rs:111` | LIKELY (cause), CERTAIN (no safeguard) |
| A2 | HIGH | `notes.rs:630-698`, `summarize.rs:356` | CERTAIN |
| A3 | MED | `controller.rs:107`, `capture/session.rs:356` | CERTAIN |
| A4 | MED | `tray.rs:68` | CERTAIN |
| A5 | MED | `notes.rs:424-429` | CERTAIN |
| A6 | MED | `notes.rs:295`, `notes.rs:417-423` | CERTAIN |
| A7 | LOW | `summarize.rs:214-224` | LIKELY |
| A8 | LOW | `capture/input.rs:156-162` | LIKELY |
| A9 | LOW | `capture/session.rs:217-237`, `:283-291` | CERTAIN |
| A10 | LOW | `settings.rs:92-97` | LIKELY |
| A11 | LOW | `summarize.rs:241`, `:284` | CERTAIN |
| A12 | LOW | `pipeline.rs:196-200`, `controller.rs:113` | GUESS |
| A13 | LOW | `settings.rs:125-126` | CERTAIN |
| A14 | LOW | tests | CERTAIN |

### A1 HIGH: a quiet or silent "Me" track is never flagged and probably yields no "Ja" lines

- **Where:** `capture/input.rs:128-141`, `pipeline.rs:111`, `transcribe.rs:230-232`.
- **What is wrong:**
  - The mic callback averages every channel (`sum / channels`). The built-in MacBook mic reports 3 channels.
  - Nothing normalises or gains the track, and Whisper's default VAD threshold runs on it as is.
  - `run_job` fails only if both tracks are empty. A "Me" track with no detected speech is accepted without a warning.
- **Scenario:**
  - handoff.md says a real 351 s call gave "Me" peak 794 against 8-14k in tests.
  - That is roughly 20-25 dB too low, and this bug is still open.
  - A 3-channel average where one or two channels carry little signal costs up to about 9.5 dB.
  - A track that quiet makes the VAD drop the speech, so a note arrives with only "Oni:" lines and no hint that "Ja" is missing.
  - `RecordingResult.mic_channel_peaks` exists but is shown only under "Recording details".
- **Fix:**
  - Once the Mic2 diagnostics are in, downmix by taking the loudest channel, or by averaging only the channels that carry signal.
  - Add a post-stop check: if the "me" track peak is below about -40 dBFS, mark the note or the Done notification with "Your mic track was very quiet".
  - Consider peak-normalising the track before Whisper.

### A2 HIGH: "Rerun summary" silently destroys ticked actions and hand edits

- **Where:** `notes.rs:630-698` (`replace_summary_text`), called from `summarize.rs:356`.
- **What is wrong:** The replaced region is everything from after `# Title` to the first `## Moje beleške` or callout line. That region includes the whole `## Akcije` list and anything the user wrote there.
- **Scenario:**
  - The user ticks `- [x] Ja: poslati ponudu` through Commitments (M7 write-back), or fixes a name in Obsidian.
  - They then press Rerun summary. Per m6b's LOG, the "Enhance notes" button also calls `rerun_summary` when a note has no markers, so it is easy to hit by accident.
  - Every action returns as `- [ ]`, the edits are gone, and there is no backup.
  - The write is atomic, but atomic does not help here.
- **Fix:**
  - Make `rerun_summary` write the previous note to `<name>.md.bak`, or keep a sidecar copy, before replacing.
  - Or warn in the UI when the summary region differs from what the pipeline wrote, for example when any `- [x]` line is present.
  - Or carry ticked state over to the new action lines by matching their text.

### A3 MED: a writer error at Stop drops the whole job, even when the audio is fine

- **Where:** `capture/session.rs:356` (`let (me, them) = (me?, them?)`) and `controller.rs:107` (`let result = finished?`).
- **What is wrong:**
  - If either track's writer thread errored, `finish` returns `Err` and `stop` returns before `pipeline.enqueue`.
  - The error carries no file paths.
- **Scenario:**
  - The disk fills 20 minutes into a call, and the "me" writer dies on a failed `write_sample`.
  - Stop shows an error and no job is queued. The WAVs stay in `~/Meetings/raw`, though nothing tells the user their names.
  - The healthy "them" track and the notepad sidecar are stranded too.
  - Under Keep nothing deletes the audio, so this is not audio loss. It is a lost note and a lost recovery path.
- **Fix:**
  - Return the paths and per-track errors in the result, and enqueue anyway with whichever tracks are valid.
  - At minimum, put the paths in the error text.

### A4 MED: Quit while recording leaves WAVs and a sidecar but no note

- **Where:** `tray.rs:68` (`MENU_QUIT => app.exit(0)`).
- **What is wrong:** `app.exit(0)` skips `controller::stop`, so there is no finish and no enqueue. LOG m4b already flags this.
- **Scenario:**
  - The user picks Quit during a meeting.
  - The headers were last flushed up to 2 s earlier and the files are still readable.
  - No job is ever created, and the Reprocess command exists but needs paths the UI no longer has.
- **Fix:** On Quit while recording, call `controller::stop(Keep)` first, or ask. Alternatively, queue a "recover orphaned raw pairs" scan at startup.

### A5 MED: a note is written in place, not atomically

- **Where:** `notes.rs:424-429` (`create_new`, then `write_all`).
- **What is wrong:**
  - The final file name exists the moment `create_new` succeeds.
  - A write failure or crash leaves an empty or truncated note under the final name.
  - Obsidian and the indexer can also read a half-written file.
  - `run_job` has no cleanup.
- **Scenario:**
  - The disk fills during `write_all`. The pipeline reports Failed, and a truncated `2026-11-19 0905 X.md` stays in the vault.
  - A Reprocess then writes `X 2.md`, so the user ends up with a corrupt note beside the good one.
- **Fix:**
  - Write to a dot-prefixed temp file in the same folder, `sync_all`, then link or rename it into place without clobbering. `std::fs::hard_link` plus remove keeps the "never overwrite" rule.
  - Or at least `remove_file` the path on a write error.

### A6 MED: `id` is not unique, so duplicates share one id

- **Where:** `notes.rs:295` (id = date, minute and slug of the title) and `notes.rs:417-423` (the file name gets ` 2`, ` 3`).
- **What is wrong:**
  - The contract calls `id` stable, "used for links and Vir ingest".
  - It is derived only from the start minute and the title. The collision suffix touches the file name, never the `id`.
- **Scenario:**
  - Reprocessing a recording, or two "Sastanak" recordings in the same minute (the shortcut always titles them "Sastanak"), gives two files with the identical `id: 2026-11-19-0905-sastanak`.
  - Anything keyed on `id` merges or overwrites them.
- **Fix:** Append the same suffix to the slug when the file name collides, for example `...-sastanak-2`. Do this inside `write_note_with_notes`, once the free name is known.

### A7 LOW: a summary cut off at `max_tokens` is accepted as complete

- **Where:** `summarize.rs:199-224`. `stop_reason` is never read, and the cap is 4000 tokens.
- **Scenario:**
  - A long meeting with a long follow-up draft is truncated mid-sentence.
  - The note says `summary_engine: claude` with nothing marking it incomplete.
  - meet.py behaves the same, since this is a faithful port, but the new notepad block makes the output longer.
- **Fix:** If `stop_reason == "max_tokens"`, append a line such as `(Sažetak je skraćen.)`, or raise the cap.

### A8 LOW: mic stream errors are only printed, so the track can go silent without notice

- **Where:** `capture/input.rs:156-162`.
- **What is wrong:**
  - Non-Xrun errors go to `eprintln!` only.
  - cpal stops delivering data after a device error.
  - The writer pads zeros to the end, `me_gaps` counts one, and nothing in `RecordingResult` or the notification says the mic died.
- **Scenario:**
  - The mic device disconnects mid-call, or the mic changes when AirPods connect. Only the output switch was tested.
  - The rest of "Ja" is silent.
  - The live meter shows idle, but only if the user is looking at it.
- **Fix:**
  - Count fatal stream errors in `TrackShared`, like xruns.
  - Return the count in the result and raise a notification at the time.

### A9 LOW: a failed start leaves 44-byte stub WAVs

- **Where:** `capture/session.rs:217-219`, `:232-237` and `:283-291`.
- **What is wrong:**
  - `writer::spawn` creates the file before the capture device starts.
  - If `input::open_mic` or `tap.start` then fails, the writer is dropped and its thread finishes a valid empty WAV.
  - `Rig::open` removes only `me.path`, and only when the tap fails. A mic failure after spawn, or a tap failure, leaves `_them.wav` or `_me.wav` behind.
- **Scenario:**
  - System Audio permission is denied, so `tap.start` fails.
  - `_them.wav` (44 bytes) stays in `~/Meetings/raw`, and the next recording in that minute uses the seconds form of the stamp.
  - It is clutter, not loss.
- **Fix:** Create the writer after the device opens, or remove the file on every error path in `open_mic` and `open_system`.

### A10 LOW: a relative notes folder resolves against `/`

- **Where:** `settings.rs:92-97`. `normalize` only expands `~`.
- **Scenario:**
  - The user types `Notes` in Settings.
  - The bundled app runs with cwd `/` (lesson L3), so the note write fails on `/Notes` after the whole transcription and summary have been paid for.
  - The audio is kept and the user can reprocess, but pays the cost again.
- **Fix:** Reject non-absolute folders in `normalize`.

### A11 LOW: Ollama mode sends the transcript to any URL, over plain HTTP

- **Where:** `summarize.rs:241` and `:284`, with `settings.ollama_url` taken as typed.
- **What is wrong:**
  - Nothing checks that the host is loopback.
  - The note then records `summary_engine: ollama`, which reads as "local".
- **Scenario:**
  - The user points the URL at a LAN or remote host, or a typo does.
  - The full meeting transcript goes out in clear text.
- **Fix:** Warn in Settings when the host is not localhost or 127.0.0.1, or reject `http://` for non-loopback hosts.

### A12 LOW (GUESS): a panic in the pipeline worker kills it for the session

- **Where:** `pipeline.rs:196-200` has no `catch_unwind`, and `controller.rs:113` would then fail every later `enqueue` with "pipeline worker is gone".
- **What is wrong:**
  - The whisper worker panic is caught by `join`.
  - Any other panic in `process`, `publish` or `block_on` ends the thread.
  - I did not find a concrete panic path, so this is a guess.
- **Fix:** Wrap `process` in `catch_unwind` and emit `Failed`.

### A13 LOW: a second corrupt `settings.json` overwrites the first `.bad` copy

- **Where:** `settings.rs:125-126`. `rename(path, bad)` replaces an existing `settings.json.bad`.
- **Scenario:** The settings file is corrupted twice. The second corruption destroys the evidence and any recoverable values from the first.
- **Fix:** Use a timestamp in the `.bad` name.

### A14 LOW: test gaps in the paths that matter most

- **No test for `input.rs` downmix.** This is the suspected cause of A1. Only the tap's downmix is tested.
- **No test for `Rig::finish` or `controller::stop` error paths** (A3).
- **No real-whisper test.** `bench_transcribe` is `#[ignore]` and the pipeline uses a fake transcriber, so cancel latency, the VAD behaviour and the progress callback are all unexercised. The reports say so.
- **No test for `write_note` failing mid-write** (A5).
- The tests that exist (writer gap and rate change, note golden, replace-summary, summarizer HTTP) do assert real outputs.
- **Fix:** Add a downmix test over a synthetic 3-channel buffer. Add an error-injection test for stop.

## Spec checks that passed

- Frontmatter key order matches the contract. `null` is used for unset values. The file name is `YYYY-MM-DD HHMM Title.md`. Times are Europe/Belgrade, including the DST offset (tested).
- The title cannot traverse paths: `safe_file_title` keeps only alphanumerics, `_`, `-` and space. `note_inside` canonicalises both paths.
- A failed summary writes the note with the engine that was attempted (`pipeline.rs:128-131`, tested).
- Action line format is `Ja:` or `Oni:` with `(rok: YYYY-MM-DD)`, via the user message only. The system prompt is untouched.
- `delete_audio_after_note` defaults to false and nothing reads it.
- The key is never logged. `request_err` and `error_message` carry only the URL, status and body, never headers.

## What I could not check

- **Real Core Audio behaviour.** I verified the tap's lifetime logic by reading it. I did not verify that mic and tap `mach_absolute_time` clocks agree, that a tap rate change reaches the writer in time, or what happens when the system-audio permission is denied after start. The M1 handoff says alignment was tested on a real call.
- **Whisper at runtime.**
  - Model load, Metal use, the VAD segment remapping and cancel latency.
  - Whether ggml calls the abort callback from several threads at once. The closure only reads an atomic, so I expect it to be harmless.
- **Keychain.** Access prompts on a signed rebuild and `keyring` 4.x default-store behaviour. The `keychain_roundtrip` test is ignored and I could not run it.
- **Real notes folder.** Obsidian's behaviour when `replace_summary` renames over an open note.
- **Proxies.** Whether reqwest routes `http://localhost:11434` through a system proxy, which would matter for the Ollama privacy claim.
- **`actions.rs`, `index.rs`, `meetings.rs` and the UI.** They are outside this area, except where noted.
- **Build state.** I did not run `./scripts/check.sh` or `cargo test`.
