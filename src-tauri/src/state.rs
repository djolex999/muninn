use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;

use crate::capture::session::Active;
use crate::consent::InPersonRun;
use crate::live::ask::LiveAsk;
use crate::live::worker::LiveHandle;
use crate::error::AppError;
use crate::models::DownloadControl;
use crate::notepad::Notepad;
use crate::pipeline::Pipeline;
use crate::prompt::PromptSlot;
use crate::settings::Settings;
use crate::vir_hook::VirState;
use crate::watch::WatchState;

/// App-wide state. Recording lives here, in Rust; the webview is only a view of it.
pub struct AppState {
    pub recording: Mutex<Option<Active>>,
    /// The live transcript of the meeting that records now, if it is on.
    pub live: Mutex<Option<LiveHandle>>,
    /// Live Huginn: one press at a time, and the recording's running cost.
    pub live_ask: LiveAsk,
    pub download: DownloadControl,
    pub pipeline: Pipeline,
    /// The saved settings; the recorder, pipeline and summarizer read from here.
    pub settings: Mutex<Settings>,
    /// Held while a start or stop is in flight.
    pub busy: BusyFlag,
    /// A note the popover asked the Meetings window to open before that window existed.
    pub pending_note: Mutex<Option<String>>,
    /// The same for the notepad window (`open_notepad` with a note path).
    pub pending_notepad: Mutex<Option<String>>,
    /// The "Snimam?" prompt that is open now (at most one).
    pub prompt: Mutex<PromptSlot>,
    /// Event title of an in-person "Ask and record" until the popover takes it.
    pub pending_in_person: Mutex<Option<String>>,
    /// The in-person recording that runs (or ran last): consent state, "mail after" flag.
    pub in_person: Mutex<InPersonRun>,
    /// Held while the consent check runs, so a Stop does not start a second one.
    pub consent_check: Mutex<()>,
    /// Watch mode (M9): always off at launch.
    pub watch: WatchState,
    /// Vir hand-over (M12): detection cache and busy count.
    pub vir: VirState,
}

impl AppState {
    pub fn new(pipeline: Pipeline, settings: Settings) -> Self {
        Self {
            recording: Mutex::new(None),
            live: Mutex::new(None),
            live_ask: LiveAsk::default(),
            download: DownloadControl::default(),
            pipeline,
            settings: Mutex::new(settings),
            busy: BusyFlag::default(),
            pending_note: Mutex::new(None),
            pending_notepad: Mutex::new(None),
            prompt: Mutex::new(PromptSlot::default()),
            pending_in_person: Mutex::new(None),
            in_person: Mutex::new(InPersonRun::default()),
            consent_check: Mutex::new(()),
            watch: WatchState::default(),
            vir: VirState::default(),
        }
    }

    /// Runs `f` on the notepad of the running recording, with the session clock's time in ms.
    /// `AppError::NotRecording` when nothing is recording.
    pub fn with_notepad<T>(
        &self,
        f: impl FnOnce(&mut Notepad, u32) -> Result<T, AppError>,
    ) -> Result<T, AppError> {
        let guard = self.recording.lock().map_err(|_| AppError::Internal {
            message: "state lock poisoned".to_owned(),
        })?;
        guard.as_ref().ok_or(AppError::NotRecording)?.with_notepad(f)
    }

    /// A copy of the current settings (a poisoned lock still yields the last value).
    pub fn settings_snapshot(&self) -> Settings {
        self.settings
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone()
    }
}

/// A flag that one party at a time can hold.
#[derive(Default)]
pub struct BusyFlag(AtomicBool);

impl BusyFlag {
    pub fn is_set(&self) -> bool {
        self.0.load(Ordering::SeqCst)
    }

    /// Claims the flag, or fails with `AppError::Busy` if it is already held.
    pub fn acquire(&self) -> Result<BusyGuard<'_>, AppError> {
        self.0
            .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
            .map_err(|_| AppError::Busy)?;
        Ok(BusyGuard(&self.0))
    }
}

/// Releases the flag when dropped, on every path including errors.
pub struct BusyGuard<'a>(&'a AtomicBool);

impl Drop for BusyGuard<'_> {
    fn drop(&mut self) {
        self.0.store(false, Ordering::SeqCst);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_busy_flag_is_exclusive_and_released_on_drop() {
        let flag = BusyFlag::default();
        assert!(!flag.is_set());
        let guard = flag.acquire().unwrap();
        assert!(flag.is_set());
        assert!(matches!(flag.acquire(), Err(AppError::Busy)));
        drop(guard);
        assert!(!flag.is_set());
        assert!(flag.acquire().is_ok());
    }
}
