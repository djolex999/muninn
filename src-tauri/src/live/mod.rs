//! Live transcript during a meeting recording (spec: docs/superpowers/specs/2026-11-24-live-colleague-design.md).
//! Reads the growing WAVs the recorder writes; never touches `capture/`.

pub mod filters;
pub mod tail;
pub mod decoder;
#[cfg(test)]
mod replay;

/// P0 measurement (2026-11-24, `live_replay` on the first 20 min of the 2026-11-23 19:57 call,
/// both tracks, M1 Pro 16 GB, release build). decode/audio is total decode time for both tracks
/// over the audio length (pass mark < 0.33); "loop" = lines whose text appears 4+ times.
///
/// | model          | window          | p95 s/window | decode/audio | RSS MB | loop | prompt echo |
/// |----------------|-----------------|--------------|--------------|--------|------|-------------|
/// | turbo          | 10 s fixed      | 5.31         | 0.254        | ~1700  | 6    | 1           |
/// | turbo          | 15 s fixed      | 5.31         | 0.269        | 1669   | 0    | 1           |
/// | turbo          | 30 s fixed      | 7.92         | 0.223        | 1703   | 0    | 2           |
/// | turbo          | pause 10-30 s   | 3.17         | 0.206        | 1689   | 0    | 4 (1 after echo filter) |
/// | turbo          | pause 5-15 s    | 1.57         | 0.220        | 1703   | 4    | 13 (2 after echo filter) |
/// | turbo          | pause 7-20 s *  | 2.09         | 0.184        | 1696   | 9    | 1           |
/// | medium-q5_0    | 15 s fixed      | 2.03         | 0.139        | 964    | 0    | -           |
/// | medium-q5_0    | pause 10-30 s   | 2.10         | 0.142        | 967    | 7    | -           |
///
/// (*) with the echo filter. The remaining "loop" lines on turbo are short replies ("Hvala.",
/// "Vem.") and a YouTube-style "Top 10 ... na svijetu", not the L15 kind. medium-q5_0 is faster but
/// wrote ijekavian and split names ("I Sidora"), so turbo is the live model and no second download
/// ships. Pause-cut 5-15 s keeps the lag near 5-10 s (window + ~1.6 s decode).
pub const LIVE_MODEL: &crate::models::ModelSpec = &crate::models::TURBO;
/// Shortest live window, in 0.1 s levels (`filters::next_window`): 5 s.
pub const WINDOW_MIN: usize = 50;
/// Longest live window, in 0.1 s levels: 15 s.
pub const WINDOW_MAX: usize = 150;
pub mod worker;

use std::path::PathBuf;
use std::sync::Arc;

use tauri::{AppHandle, Manager};
use tauri_specta::Event;

use crate::capture::clock::SessionClock;
use crate::error::AppError;
use crate::models;
use crate::settings::Settings;
use crate::state::AppState;
use crate::transcribe::build_prompt;
use decoder::LiveDecoder;
use worker::{them_path, Emitted, Hooks, LiveHandle, POLL};

/// Starts the live transcript of a meeting whose `_me.wav` is `me`. The model loads on the live
/// thread, so this returns at once. Errors only when a model file is missing.
pub fn start(app: &AppHandle, me: PathBuf, clock: Arc<SessionClock>, settings: &Settings) -> Result<LiveHandle, AppError> {
    let dir = models::models_dir(app)?;
    for spec in [LIVE_MODEL, &models::VAD] {
        if !models::is_present(&dir, spec) {
            return Err(AppError::Transcribe { message: format!("live transcript needs {}", spec.name) });
        }
    }
    let (model, vad) = (dir.join(LIVE_MODEL.name), dir.join(models::VAD.name));
    let (lang, vocabulary) = (settings.language, settings.vocabulary.clone());
    let (busy_app, emit_app) = (app.clone(), app.clone());
    Ok(worker::spawn(Hooks {
        them: them_path(&me),
        me,
        prompt: build_prompt(lang, &vocabulary),
        load: Box::new(move |abort| LiveDecoder::load(&model, &vad, lang, &vocabulary, abort)),
        busy: Arc::new(move || busy_app.state::<AppState>().pipeline.is_busy()),
        now_ms: Box::new(move || clock.elapsed_ms()),
        emit: Box::new(move |e| {
            let sent = match e {
                Emitted::Line(l) => l.emit(&emit_app),
                Emitted::Paused(p) => p.emit(&emit_app),
                Emitted::Extended(x) => x.emit(&emit_app),
                Emitted::Partial(p) => p.emit(&emit_app),
                Emitted::Notice(n) => n.emit(&emit_app),
            };
            if let Err(err) = sent {
                eprintln!("live transcript event: {err}");
            }
        }),
        poll: POLL,
    }))
}
pub mod ask;
#[cfg(test)]
mod stream_replay;
pub mod speechmatics;
pub mod cloud;
