Budget: 3
Allow: Bash(cargo add --manifest-path src-tauri/Cargo.toml reqwest:*)
Allow: Bash(cargo add --manifest-path src-tauri/Cargo.toml sha2:*)
Allow: Bash(cargo add --manifest-path src-tauri/Cargo.toml futures-util:*)

# Job M2a: first-run model download

Goal: the app can download and verify the Whisper model and the VAD model into its app data folder, with progress events, and the popover shows it.

## Facts (verified 2026-11-18 against Hugging Face metadata)
- `ggml-large-v3-turbo.bin`: 1,624,555,275 bytes, sha256 `1fc70f774d38eb169993ac391eea357ef47c88757ef72ee5943879b7e8e2bc69`, URL `https://huggingface.co/ggerganov/whisper.cpp/resolve/main/ggml-large-v3-turbo.bin`
- `ggml-silero-v5.1.2.bin` (VAD): 885,098 bytes, sha256 `29940d98d42b91fbd05ce489f3ecf7c72f0a42f027e4875919a28fb4c04ea2cf`, URL `https://huggingface.co/ggml-org/whisper-vad/resolve/main/ggml-silero-v5.1.2.bin`
- Quantized turbo (q5_0 574 MB, q8_0 874 MB) exists but is NOT used until Serbian quality is compared (M2b follow-up).

## Do
- New `src-tauri/src/models.rs`. Folder: Tauri `app_data_dir()` + `models/`. Stream each download to `<name>.part`, hash while streaming (sha2), emit progress, on success compare the hash, then atomically rename to the final name; on any failure or mismatch delete the `.part` and return an error. If the final file exists and its size matches, treat it as present (do not rehash 1.6 GB on every start; rehash only when a "verify" command asks).
- Crates (approved): `cargo add --manifest-path src-tauri/Cargo.toml reqwest --no-default-features --features stream,rustls-tls` (check the real feature names for the reqwest version you get), `cargo add --manifest-path src-tauri/Cargo.toml sha2`, `cargo add --manifest-path src-tauri/Cargo.toml futures-util`. Use `tauri::async_runtime`, not a new tokio dependency (reqwest brings tokio transitively; fine).
- Typed event `DownloadProgress { file, downloaded_bytes: u32, total_bytes: u32, done: bool }`, emitted at most ~10 Hz (u32 holds 4.29 GB). Commands (specta): `models_status() -> ModelsStatus { turbo_present, vad_present, dir }`, `download_models()` (both files, sequential; refuses a second concurrent call), `cancel_download()` if simple.
- Popover (src/popover): when the turbo model is missing, show a small card above the Start button: "Transcription model not downloaded (1.6 GB)" with a Download button and a progress bar (design/Processing.dc.html bar styling; plain CSS). Recording must still work without the model.
- Tests: hash verification against a small known file, `.part` cleanup on mismatch, progress throttle. One `#[ignore]` integration test that really downloads the 885 KB VAD file and verifies its sha256: run it once (`cargo test --manifest-path src-tauri/Cargo.toml -- --ignored vad`) and report. Do NOT download the 1.6 GB turbo model.

## Done when
check.sh OK, cargo test passes, the ignored VAD download test passed once, bindings regenerated.
