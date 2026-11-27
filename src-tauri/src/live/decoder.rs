//! A Whisper model held for the whole call, one state per track (the post-Stop pass loads and
//! drops its own per track; see `transcribe::run_whisper`).

use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicI32};
use std::sync::Arc;

use whisper_rs::{WhisperState, WhisperVadContext};

use crate::error::AppError;
use crate::transcribe::{build_prompt, decode_into, load_context, load_vad, new_state, Language, Segment, Speaker};

pub struct LiveDecoder {
    // Each state keeps the model alive (whisper-rs 0.16 holds an Arc to the context).
    me: WhisperState,
    them: WhisperState,
    vad: WhisperVadContext,
    lang: Language,
    prompt: String,
    pct: Arc<AtomicI32>,
    abort: Arc<AtomicBool>,
}

impl LiveDecoder {
    /// `abort`: setting it makes a running `decode` return early (Stop must not wait for a window).
    pub fn load(
        model: &Path,
        vad: &Path,
        lang: Language,
        vocabulary: &[String],
        abort: Arc<AtomicBool>,
    ) -> Result<Self, AppError> {
        let vad = vad
            .to_str()
            .ok_or_else(|| AppError::Transcribe { message: format!("VAD path is not valid UTF-8: {}", vad.display()) })?
            .to_owned();
        let vad = load_vad(&vad)?;
        let ctx = load_context(model)?;
        Ok(Self {
            me: new_state(&ctx)?,
            them: new_state(&ctx)?,
            vad,
            lang,
            prompt: build_prompt(lang, vocabulary),
            pct: Arc::new(AtomicI32::new(-1)),
            abort,
        })
    }

    /// Decodes one window of `speaker`'s track; segment times are moved by `offset_s` into
    /// session time. Unfiltered: the caller runs `live::filters`.
    pub fn decode(&mut self, speaker: Speaker, audio: &[f32], offset_s: f64) -> Result<Vec<Segment>, AppError> {
        let state = match speaker {
            Speaker::Me | Speaker::Room => &mut self.me,
            Speaker::Others => &mut self.them,
        };
        let mut segs = decode_into(state, &mut self.vad, audio, speaker, self.lang, &self.prompt, &self.pct, &self.abort)?;
        for s in &mut segs {
            s.start_s += offset_s;
            s.end_s += offset_s;
        }
        Ok(segs)
    }
}
