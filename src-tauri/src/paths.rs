//! Where the user's home and the per-user app data live. The one place that knows the platform
//! difference; everything else asks here. macOS returns exactly the paths the app always used.

use std::path::PathBuf;

/// The user's home folder: `$HOME` on macOS, `%USERPROFILE%` elsewhere. `None` when it is unset.
pub fn home_dir() -> Option<PathBuf> {
    #[cfg(target_os = "macos")]
    let var = "HOME";
    #[cfg(not(target_os = "macos"))]
    let var = "USERPROFILE";
    std::env::var_os(var).map(PathBuf::from)
}

/// The per-user application data root: `~/Library/Application Support` on macOS, `%APPDATA%`
/// elsewhere.
pub fn app_support_dir() -> Option<PathBuf> {
    #[cfg(target_os = "macos")]
    {
        home_dir().map(|h| h.join("Library/Application Support"))
    }
    #[cfg(not(target_os = "macos"))]
    {
        std::env::var_os("APPDATA").map(PathBuf::from)
    }
}

/// Obsidian's vault list: `<app support>/obsidian/obsidian.json`.
pub fn obsidian_config_file() -> Option<PathBuf> {
    app_support_dir().map(|d| d.join("obsidian/obsidian.json"))
}
