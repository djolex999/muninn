use std::sync::Mutex;

use crate::capture::session::Active;
use crate::models::DownloadControl;
use crate::pipeline::Pipeline;

/// App-wide state. Recording lives here, in Rust; the webview is only a view of it.
pub struct AppState {
    pub recording: Mutex<Option<Active>>,
    pub download: DownloadControl,
    pub pipeline: Pipeline,
}

impl AppState {
    pub fn new(pipeline: Pipeline) -> Self {
        Self {
            recording: Mutex::new(None),
            download: DownloadControl::default(),
            pipeline,
        }
    }
}
