Budget: 5

# Review A: audio, transcription, notes, summaries, pipeline
Follow tasks/jobs/_review.md. Report: tasks/reviews/reviewa.md.
Area: `src-tauri/src/capture/**`, `models.rs`, `transcribe.rs`, `notes.rs`, `summarize.rs`, `pipeline.rs`, `settings.rs` and anything they call (use Glob). Pay special attention to: the unsafe Core Audio tap in capture/tap.rs, the whisper-rs worker/cancel code in transcribe.rs, note writing and reading (atomic? contract-exact?), the summarizer error path (a failed summary must still write the note), and the Keychain use for the Claude key.
