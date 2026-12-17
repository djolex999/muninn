//! Live transcript during a meeting recording (spec: docs/superpowers/specs/2026-11-24-live-colleague-design.md).
//! Reads the growing WAVs the recorder writes; never touches `capture/`.

pub mod filters;
pub mod ask;
pub mod cloud;
pub mod speechmatics;
#[cfg(test)]
mod cloud_replay;
#[cfg(test)]
mod stream_replay;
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
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;

use serde::Serialize;
use specta::Type;
use tauri::{AppHandle, Manager};
use tauri_specta::Event;

use crate::capture::clock::SessionClock;
use crate::error::AppError;
use crate::models;
use crate::settings::{LiveSource, Settings};
use crate::state::AppState;
use crate::transcribe::{build_prompt, Language};
use decoder::LiveDecoder;
use cloud::CloudHandle;
use worker::{them_path, Emitted, Hooks, LiveBuffer, LiveHandle, LiveNotice, POLL};

/// Starts the LOCAL live transcript of a meeting whose `_me.wav` is `me`. The model loads on the
/// live thread, so this returns at once. Errors only when a model file is missing.
fn start_local(
    app: &AppHandle,
    me: PathBuf,
    clock: Arc<SessionClock>,
    settings: &Settings,
    buffer: Option<LiveBuffer>,
) -> Result<LiveHandle, AppError> {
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
        emit: Box::new(move |e| send(&emit_app, e)),
        poll: POLL,
        buffer,
    }))
}
/// Sends a live event to the windows.
fn send(app: &AppHandle, e: Emitted) {
    let sent = match e {
        Emitted::Line(l) => {
            let sent = l.emit(app);
            // The other side's words start Huginn's fast lanes now, not at the next 15 s tick.
            if l.speaker != "Ja" {
                ask::on_their_line(app);
            }
            sent
        }
        Emitted::Paused(p) => p.emit(app),
        Emitted::Extended(x) => x.emit(app),
        Emitted::Partial(p) => p.emit(app),
        Emitted::Notice(n) => n.emit(app),
    };
    if let Err(err) = sent {
        eprintln!("live transcript event: {err}");
    }
}

/// Speechmatics real-time, Enhanced, USD per hour of audio. UNCONFIRMED (2026-11-26): third-party
/// pages give $0.45 to $0.80; Djole chose the upper figure until he checks his account, so the
/// cost line never shows less than he pays. Both tracks count (two sessions).
pub const SPEECHMATICS_USD_PER_HOUR: f64 = 0.80;

pub fn cloud_cost_usd(streamed_seconds: f64) -> f64 {
    streamed_seconds / 3_600.0 * SPEECHMATICS_USD_PER_HOUR
}

/// Which live transcript a meeting gets.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Source {
    Local,
    Cloud,
    /// Cloud was chosen but cannot run; the reason is shown in the drawer.
    LocalBecause(&'static str),
}

pub fn choose_source(live_source: LiveSource, lang: Language) -> Source {
    match (live_source, lang) {
        (LiveSource::Local, _) => Source::Local,
        (LiveSource::Cloud, Language::Auto) => Source::LocalBecause("Cloud needs Serbian or English in Settings"),
        (LiveSource::Cloud, _) => Source::Cloud,
    }
}

/// The live transcript that runs for the current meeting.
pub enum LiveRun {
    Local(LiveHandle),
    /// `id` tells a late failure report which cloud run it belongs to.
    Cloud { id: u64, handle: CloudHandle },
}

static NEXT_CLOUD_ID: AtomicU64 = AtomicU64::new(1);

impl LiveRun {
    pub fn buffer(&self) -> LiveBuffer {
        match self {
            Self::Local(h) => h.buffer(),
            Self::Cloud { handle, .. } => handle.buffer(),
        }
    }

    /// Tells the run to stop without waiting (Stop signals first, finishes capture, then drops).
    pub fn signal(&self) {
        match self {
            Self::Local(h) => h.signal(),
            Self::Cloud { handle, .. } => handle.signal(),
        }
    }

    pub fn stop(self) {
        drop(self);
    }

    pub fn status(&self) -> LiveStatus {
        let notices = self.buffer().notices();
        match self {
            Self::Local(_) => LiveStatus { source: "local".to_owned(), cost_usd: 0.0, notices },
            Self::Cloud { handle, .. } => {
                LiveStatus { source: "cloud".to_owned(), cost_usd: cloud_cost_usd(handle.streamed_seconds()), notices }
            }
        }
    }
}

/// What the drawer footer shows.
#[derive(Debug, Clone, Serialize, Type)]
pub struct LiveStatus {
    /// "local" or "cloud".
    pub source: String,
    pub cost_usd: f64,
    /// Notices so far (oldest first), for a drawer opened after they were sent.
    pub notices: Vec<String>,
}

/// Starts the live transcript of the meeting whose `_me.wav` is `me`, local or cloud as Settings
/// say. Returns at once: models load and sockets open on their own threads.
pub fn start(app: &AppHandle, me: PathBuf, clock: Arc<SessionClock>, settings: &Settings) -> Result<LiveRun, AppError> {
    match choose_source(settings.live_source, settings.language) {
        Source::Local => start_local(app, me, clock, settings, None).map(LiveRun::Local),
        Source::LocalBecause(reason) => {
            let run = start_local(app, me, clock, settings, None)?;
            run.buffer().push_notice(reason);
            send(app, Emitted::Notice(LiveNotice { text: reason.to_owned() }));
            Ok(LiveRun::Local(run))
        }
        Source::Cloud => Ok(start_cloud(app, me, clock, settings)),
    }
}

fn start_cloud(app: &AppHandle, me: PathBuf, clock: Arc<SessionClock>, settings: &Settings) -> LiveRun {
    let id = NEXT_CLOUD_ID.fetch_add(1, Ordering::SeqCst);
    let (emit_app, fail_app) = (app.clone(), app.clone());
    let (fail_me, fail_settings) = (me.clone(), settings.clone());
    let handle = cloud::spawn_cloud(cloud::CloudHooks {
        them: them_path(&me),
        me,
        url: speechmatics::URL.to_owned(),
        key: Box::new(crate::keychain::get_speechmatics_key),
        lang: settings.language,
        emit: Arc::new(move |e| send(&emit_app, e)),
        on_fail: Box::new(move |reason| fall_back(fail_app, id, reason, fail_me, clock, fail_settings)),
        buffer: None,
    });
    LiveRun::Cloud { id, handle }
}

/// The one automatic fallback: the cloud run `id` failed, so the local live transcript takes
/// over from the live edge. Runs off the cloud thread (dropping the cloud handle joins it).
fn fall_back(app: AppHandle, id: u64, reason: String, me: PathBuf, clock: Arc<SessionClock>, settings: Settings) {
    tauri::async_runtime::spawn_blocking(move || {
        let state = app.state::<AppState>();
        let mut slot = state.live.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        if !matches!(slot.as_ref(), Some(LiveRun::Cloud { id: running, .. }) if *running == id) {
            return; // the recording ended or live was switched: nothing to replace
        }
        eprintln!("cloud live transcript failed, falling back to local: {reason}");
        // The local run continues in the same buffer: lines already shown stay (review I2).
        let buffer = slot.as_ref().map(LiveRun::buffer).unwrap_or_default();
        let text = match start_local(&app, me, clock, &settings, Some(buffer.clone())) {
            Ok(local) => {
                *slot = Some(LiveRun::Local(local));
                format!("Cloud transcript stopped ({reason}); switching to local")
            }
            Err(e) => {
                *slot = None;
                format!("Cloud transcript stopped ({reason}); local live is not available ({e})")
            }
        };
        drop(slot);
        buffer.push_notice(&text);
        send(&app, Emitted::Notice(LiveNotice { text }));
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn choose_source_covers_local_cloud_and_auto() {
        assert_eq!(choose_source(LiveSource::Local, Language::Sr), Source::Local);
        assert_eq!(choose_source(LiveSource::Cloud, Language::Sr), Source::Cloud);
        assert_eq!(choose_source(LiveSource::Cloud, Language::En), Source::Cloud);
        assert_eq!(
            choose_source(LiveSource::Cloud, Language::Auto),
            Source::LocalBecause("Cloud needs Serbian or English in Settings")
        );
    }

    #[test]
    fn cost_from_streamed_seconds() {
        assert!((cloud_cost_usd(3_600.0) - SPEECHMATICS_USD_PER_HOUR).abs() < 1e-9);
        assert_eq!(cloud_cost_usd(0.0), 0.0);
    }
}
