use std::sync::Mutex;

use crate::capture::session::Active;

/// App-wide state. Recording lives here, in Rust; the webview is only a view of it.
#[derive(Default)]
pub struct AppState {
    pub recording: Mutex<Option<Active>>,
}
