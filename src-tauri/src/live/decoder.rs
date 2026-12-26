//! A Whisper model held for the whole call, one state per track (the post-Stop pass loads and
//! drops its own per track; see `transcribe::run_whisper`).

use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicI32};
use std::sync::{Arc, Mutex, PoisonError};

use whisper_rs::{WhisperState, WhisperVadContext};

use super::filters::drop_prompt_echoes;
use crate::error::AppError;
use crate::transcribe::{
    build_prompt, decode_into, language_of, load_context, load_vad, new_state, speech_in, Language, Segment, Speaker,
    DETECT_SPEECH_S, SAMPLE_RATE,
};

/// The call's one language. Whisper asked window by window (5 to 15 s) wrote 42% of a Serbian
/// opening as made-up English (2026-12-26), so on `Auto` every window follows all the speech
/// heard so far, both tracks, and from `DETECT_SPEECH_S` of it the answer stays.
/// Shared, because the worker drops the decoder and loads a new one whenever the note pipeline
/// runs a job during the call.
/// shortcut: a call that changes language keeps the first one live, detect again if that happens.
pub struct CallLanguage {
    settled: Option<Language>,
    heard: Vec<f32>,
}

impl CallLanguage {
    pub fn new(setting: Language) -> Self {
        Self { settled: (setting != Language::Auto).then_some(setting), heard: Vec::new() }
    }

    pub fn shared(setting: Language) -> Arc<Mutex<Self>> {
        Arc::new(Mutex::new(Self::new(setting)))
    }

    /// The language for a window with this speech; `detect` is asked only until it is settled.
    fn hear(
        &mut self,
        speech: &[f32],
        detect: impl FnOnce(&[f32]) -> Result<Language, AppError>,
    ) -> Result<Language, AppError> {
        if let Some(lang) = self.settled {
            return Ok(lang);
        }
        let full = (DETECT_SPEECH_S * SAMPLE_RATE) as usize;
        self.heard.extend_from_slice(&speech[..speech.len().min(full - self.heard.len())]);
        let lang = detect(&self.heard)?;
        if self.heard.len() == full {
            self.settled = Some(lang);
            self.heard = Vec::new();
        }
        Ok(lang)
    }
}

pub struct LiveDecoder {
    // Each state keeps the model alive (whisper-rs 0.16 holds an Arc to the context).
    me: WhisperState,
    them: WhisperState,
    vad: WhisperVadContext,
    lang: Arc<Mutex<CallLanguage>>,
    vocabulary: Vec<String>,
    pct: Arc<AtomicI32>,
    abort: Arc<AtomicBool>,
}

impl LiveDecoder {
    /// `abort`: setting it makes a running `decode` return early (Stop must not wait for a window).
    pub fn load(
        model: &Path,
        vad: &Path,
        lang: Arc<Mutex<CallLanguage>>,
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
            vocabulary: vocabulary.to_vec(),
            pct: Arc::new(AtomicI32::new(-1)),
            abort,
        })
    }

    /// Decodes one window of `speaker`'s track; segment times are moved by `offset_s` into
    /// session time. Only lines that repeat the window's own prompt are dropped here; the caller
    /// runs the rest of `live::filters`.
    pub fn decode(&mut self, speaker: Speaker, audio: &[f32], offset_s: f64) -> Result<Vec<Segment>, AppError> {
        let state = match speaker {
            Speaker::Me | Speaker::Room => &mut self.me,
            Speaker::Others => &mut self.them,
        };
        let mut call = self.lang.lock().unwrap_or_else(PoisonError::into_inner);
        let lang = match call.settled {
            Some(lang) => lang,
            None => {
                let speech = speech_in(&mut self.vad, audio)?;
                if speech.is_empty() {
                    return Ok(Vec::new());
                }
                call.hear(&speech, |heard| language_of(state, heard))?
            }
        };
        drop(call);
        let prompt = build_prompt(lang, &self.vocabulary);
        let mut segs = decode_into(state, &mut self.vad, audio, speaker, lang, &prompt, &self.pct, &self.abort)?;
        drop_prompt_echoes(&mut segs, &prompt);
        for s in &mut segs {
            s.start_s += offset_s;
            s.end_s += offset_s;
        }
        Ok(segs)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn auto_follows_all_the_speech_so_far_and_settles_after_thirty_seconds() {
        let window = vec![0.1; (12.0 * SAMPLE_RATE) as usize];
        let mut lang = CallLanguage::new(Language::Auto);
        let mut asked = Vec::new();
        for answer in [Language::En, Language::Sr, Language::Sr] {
            let got = lang.hear(&window, |heard| {
                asked.push((heard.len() as f64 / SAMPLE_RATE) as u32);
                Ok(answer)
            });
            assert_eq!(got.unwrap(), answer);
        }
        assert_eq!(asked, [12, 24, 30], "each time on everything heard, never more than 30 s");
        let later = lang.hear(&window, |_| panic!("settled: not asked again"));
        assert_eq!(later.unwrap(), Language::Sr);
    }

    #[test]
    fn a_decoder_loaded_again_during_the_call_keeps_the_language() {
        let call = CallLanguage::shared(Language::Auto);
        let speech = vec![0.1; (DETECT_SPEECH_S * SAMPLE_RATE) as usize];
        call.lock().unwrap().hear(&speech, |_| Ok(Language::Sr)).unwrap();
        // What `start_local` hands to the next `LiveDecoder::load`.
        let next = Arc::clone(&call);
        assert_eq!(next.lock().unwrap().hear(&speech, |_| panic!("settled")).unwrap(), Language::Sr);
    }

    #[test]
    fn a_language_chosen_in_settings_is_never_detected() {
        let mut lang = CallLanguage::new(Language::En);
        assert_eq!(lang.hear(&[0.1; 16], |_| panic!("not asked")).unwrap(), Language::En);
    }

    #[test]
    fn a_failed_detection_is_asked_again_on_the_next_window() {
        let mut lang = CallLanguage::new(Language::Auto);
        let failed = lang.hear(&[0.1; 16], |_| Err(AppError::Transcribe { message: "x".to_owned() }));
        assert!(failed.is_err());
        assert_eq!(lang.hear(&[0.1; 16], |_| Ok(Language::Sr)).unwrap(), Language::Sr);
    }
}
