Budget: 5
Allow: Bash(cargo add --manifest-path src-tauri/Cargo.toml chrono:*)
Allow: Bash(cargo add --manifest-path src-tauri/Cargo.toml chrono-tz:*)

# Job M2c: the note and the pipeline

Goal: after Stop, the app runs stop -> transcribe -> stub summary -> write the note, with a processing screen. Run AFTER M2a and M2b.

## Do
- Crates (approved): `cargo add --manifest-path src-tauri/Cargo.toml chrono`, `cargo add --manifest-path src-tauri/Cargo.toml chrono-tz`.
- Raw file names: change capture/session.rs from unix seconds to `YYYY-MM-DD_HHMM_me.wav` / `_them.wav` in Europe/Belgrade (if the name exists, add seconds). Update tests and the UI report.
- `src-tauri/src/notes.rs`, a port of meet.py `write_note` (keep the format; read meet.py): filename `YYYY-MM-DD HHMM Title.md`, title cleaned with `[^\w\- ]` removed and "Sastanak" if empty; frontmatter EXACTLY per the note format contract in _rules.md decision 1 (BRIEF2.md section 0: `muninn: 1`, `source`, `kind: meeting`, `id`, `date` with Europe/Belgrade offset, `title`, `duration_min`, `mode: online`, `people`, `project: null`, `language`, `summary_engine`, `consent: n/a`, `consent_at`, `audio_deleted`, `url: null`); body `# Title`, the summary, then the collapsed callout `> [!note]- Transkript` with every transcript line prefixed `> `. Add `read_note(path) -> Note { meta, summary_md, transcript }` (needed later for the list and rerun). Golden-string tests for writing and a write/read round trip.
- `src-tauri/src/summarize.rs`: `pub const SYSTEM_PROMPT` copied VERBATIM from meet.py (do not reword, keep the "Nema." and no-em-dash rules), and a `stub()` that returns the section skeleton ("## Sažetak" ... "## Follow-up mejl") with "Sažetak nije uključen (M3)." Real Claude/Ollama calls are M3, not now.
- `src-tauri/src/settings.rs`: minimal `Settings::default()` for now (notes folder `~/Obsidian/Meetings`, language `sr`, summarizer `claude`, `delete_audio_after_note = false`: do NOT delete audio before M4 is verified). No settings UI yet.
- `src-tauri/src/pipeline.rs`: a serial queue (one job at a time). Stages with typed progress events: `AudioSaved`, `Transcribing { track, percent }`, `Summarizing`, `WritingNote`, `Done { note_path }`, `Failed { message }`. If the model is missing, emit a clear state and keep the audio (a later "reprocess" command can take the two WAV paths and a title). If summarizing fails (it cannot yet) the note is still written with the transcript and the error. A cancel command sets the abort flag used by the transcriber. Stop starts the pipeline automatically; a new recording may start while a job runs.
- Popover: the processing screen from design/Processing.dc.html (steps list, percent bar, "Start new recording", "Cancel"), then a "Note ready" state showing the note path. No "Open in Obsidian" button yet (needs the opener plugin, M4).
- Tests: stage-order test with a fake transcriber (keep it simple: a function parameter, not a trait zoo), notes golden test, filename sanitising.

## Done when
check.sh OK, cargo test passes, bindings regenerated, and `tasks/jobs/LOG.md` lists anything you could not verify without the real model.
