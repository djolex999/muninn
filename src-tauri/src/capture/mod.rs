pub mod clock;
pub mod input;
// Pure helpers of the Windows tap; compiled for tests everywhere so the Mac runs them too.
#[cfg(any(windows, test))]
pub mod loopback_math;
pub mod session;
#[cfg(target_os = "macos")]
pub mod tap;
#[cfg(windows)]
#[path = "tap_windows.rs"]
pub mod tap;
#[cfg(not(any(target_os = "macos", windows)))]
#[path = "tap_stub.rs"]
pub mod tap;
pub mod writer;
