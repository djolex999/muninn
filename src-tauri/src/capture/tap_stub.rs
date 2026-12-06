//! System audio capture where no tap exists yet (everything but macOS). Same public API as
//! `tap.rs`; `new()` always fails with a clear error, so the other methods are never reached.

use std::sync::mpsc::Sender;
use std::sync::Arc;

use super::clock::SessionClock;
use super::input::TrackShared;
use super::writer::Msg;
use crate::error::AppError;

pub struct SystemTap;

// Mirrors the macOS tap, whose Drop stops the audio; callers drop it explicitly.
impl Drop for SystemTap {
    fn drop(&mut self) {}
}

impl SystemTap {
    pub fn new() -> Result<Self, AppError> {
        Err(AppError::capture("system audio capture is not available on this platform yet"))
    }

    pub fn rate(&self) -> Result<u32, AppError> {
        Err(AppError::capture("system audio capture is not available on this platform yet"))
    }

    pub fn start(
        &mut self,
        _tx: Sender<Msg>,
        _clock: Arc<SessionClock>,
        _shared: Arc<TrackShared>,
    ) -> Result<(), AppError> {
        Err(AppError::capture("system audio capture is not available on this platform yet"))
    }
}
