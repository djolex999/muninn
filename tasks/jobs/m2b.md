Budget: 5
Allow: Bash(cargo add --manifest-path src-tauri/Cargo.toml whisper-rs:*)
Needs: cmake

# Job M2b: transcription and merge

Goal: given the two WAVs from a recording, produce merged, speaker-labelled segments with whisper-rs, matching meet.py. Run AFTER M2a is merged and `brew install cmake` is done.

## Do
- Crate (approved): `cargo add --manifest-path src-tauri/Cargo.toml whisper-rs --features metal` (0.16 line; whisper.cpp 1.8.3; needs cmake). Read the whisper-rs source for `FullParams`, VAD (`enable_vad`, `set_vad_model_path`, `set_vad_params`), `set_no_context`, `set_initial_prompt`, `set_language`, progress and abort callbacks, segment accessors (including any no-speech probability).
- New `src-tauri/src/transcribe.rs`: `transcribe_track(model: &Path, vad: &Path, wav: &Path, speaker: Speaker, lang: Language, vocabulary: &[String], progress: impl FnMut(u8), cancel: &AtomicBool) -> Result<Vec<Segment>, AppError>`.
  - Read the 16 kHz mono i16 WAV with hound, convert to f32 (/32768), one track at a time, drop the whisper context when done (RAM: 16 GB machine, one whole track is about 460 MB for 2 h).
  - Greedy sampling, `set_no_context(true)` (== meet.py `condition_on_previous_text=False`), VAD on with the Silero file, language `sr` / `en` / auto (None).
  - Initial prompt from meet.py `WHISPER_PROMPTS` (sr: "Sastanak na srpskom, latinicom. Pominju se Next.js, Supabase, deploy, klijent, rok." en: "A work meeting about software, clients and deadlines.") plus the vocabulary words appended; whisper's prompt budget is about 224 tokens, so cap the vocabulary part by characters at word boundaries.
  - Drop empty text and no-speech segments (meet.py drops `no_speech_prob > 0.6`; if whisper-rs exposes it use that, otherwise rely on VAD and say so in LOG.md).
  - Verify (read the source) that segment times are in ORIGINAL audio time when VAD is on; if not, remap.
- `Segment { start_s: f64, end_s: f64, speaker: Speaker, text: String }`, `Speaker::{Me, Others}` rendered as "Ja" / "Oni" (UI shows Me/Others, notes use Ja/Oni).
- Port from meet.py exactly, with unit tests: `merge` (sort by start; same speaker and gap < 2.0 s becomes one line, texts joined by one space), `fmt_ts` (`mm:ss`, or `h:mm:ss` from one hour), `render_transcript` (`[ts] Speaker: text` per line).
- Add an `#[ignore]` benchmark test `bench_transcribe` that, if the model files exist in the app data folder, transcribes the newest `~/Meetings/raw/*_them.wav` and prints audio seconds, wall seconds and the real-time factor. It cannot run in your sandbox (no model); say so.

## Done when
check.sh OK (including a successful metal build), cargo test passes (merge/fmt tests), `cargo test --no-run` compiles the ignored benchmark.
