//! Save moment on Windows (win9): the foreground window and app by user32/kernel32 FFI, the
//! screenshot and the JPEG copy for Claude by PowerShell + System.Drawing.
//!
//! The pure parts (exe name to app name, browser title cleanup, the PowerShell scripts and their
//! environment) build on every platform so the Mac runs their tests; only `sys`, `frontmost_context`,
//! `capture_png` and `resize_to_jpeg` are Windows-only. Nothing here ran on Windows yet.
//!
//! Browser tab URL: not read (it needs UI Automation). A browser's window title is its tab title, so
//! the title is kept (minus the browser's name) and the URL stays empty.
//!
//! Why PowerShell for the picture: `Cargo.toml` is frozen for this job and neither `png` nor `image` is a
//! direct dependency, so GDI BitBlt FFI would still need a hand-written PNG encoder. A fixed script
//! (`System.Drawing` `CopyFromScreen`), parameters only through environment variables, no console window
//! (`run_with_env`), matches how the Recycle Bin call works. Cost: a PowerShell cold start (about a
//! second) between the key press and the capture.
#![cfg_attr(not(windows), allow(dead_code))]

use std::ffi::OsString;
use std::path::Path;

use super::{Bounds, Context};

/// A cold PowerShell start plus `Add-Type` is slow on a first run; the timeout is generous.
#[cfg(windows)]
const SHOT_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(20);

// ---------- pure: exe name, title ----------

struct Known {
    /// The exe's file stem, lowercase.
    stem: &'static str,
    /// The name the note shows (what the macOS side shows for the same app, where it has one).
    name: &'static str,
    browser: bool,
}

const KNOWN: &[Known] = &[
    Known { stem: "chrome", name: "Google Chrome", browser: true },
    Known { stem: "msedge", name: "Microsoft Edge", browser: true },
    Known { stem: "firefox", name: "Firefox", browser: true },
    Known { stem: "brave", name: "Brave Browser", browser: true },
    Known { stem: "arc", name: "Arc", browser: true },
    Known { stem: "opera", name: "Opera", browser: true },
    Known { stem: "vivaldi", name: "Vivaldi", browser: true },
    Known { stem: "zoom", name: "Zoom", browser: false },
    Known { stem: "ms-teams", name: "Microsoft Teams", browser: false },
    Known { stem: "teams", name: "Microsoft Teams", browser: false },
    Known { stem: "slack", name: "Slack", browser: false },
    Known { stem: "discord", name: "Discord", browser: false },
    Known { stem: "webex", name: "Webex", browser: false },
    Known { stem: "ciscocollabhost", name: "Webex", browser: false },
    Known { stem: "skype", name: "Skype", browser: false },
];

/// The file name's stem of a Windows (or Unix) path: `C:\x\Chrome.EXE` is `Chrome`.
pub fn exe_stem(path: &str) -> &str {
    let file = path.rsplit(['\\', '/']).next().unwrap_or(path).trim();
    match file.len().checked_sub(4) {
        Some(at) if file.is_char_boundary(at) && file[at..].eq_ignore_ascii_case(".exe") => &file[..at],
        _ => file,
    }
}

fn known(path: &str) -> Option<&'static Known> {
    let stem = exe_stem(path).to_lowercase();
    KNOWN.iter().find(|k| k.stem == stem)
}

/// The app name for an exe path: a friendly name for the browsers and call apps, else the file stem.
pub fn app_name(path: &str) -> Option<String> {
    match known(path) {
        Some(k) => Some(k.name.to_owned()),
        None => Some(exe_stem(path)).filter(|s| !s.is_empty()).map(str::to_owned),
    }
}

/// Characters browsers put inside their own names ("Microsoft<ZWSP> Edge").
fn strip_invisible(s: &str) -> String {
    s.chars().filter(|c| !matches!(c, '\u{200b}' | '\u{200c}' | '\u{200d}' | '\u{feff}')).collect()
}

/// `Title and 2 more pages` -> `Title` (Edge's tab groups); anything else unchanged.
fn strip_more_pages(s: &str) -> &str {
    let Some(at) = s.rfind(" and ") else {
        return s;
    };
    let mut words = s[at + 5..].split_whitespace();
    let is_count = words.next().is_some_and(|n| !n.is_empty() && n.chars().all(|c| c.is_ascii_digit()));
    let is_more = words.next() == Some("more");
    let is_page = words.next().is_some_and(|w| w == "page" || w == "pages");
    if is_count && is_more && is_page {
        s[..at].trim_end()
    } else {
        s
    }
}

/// A browser window title without the browser's own name: "Attention - Google Chrome" is
/// "Attention". `None` when nothing is left (a window with no page, or the bare name).
pub fn clean_browser_title(title: &str, browser: &str) -> Option<String> {
    let title = strip_invisible(title);
    let title = title.trim();
    let suffix = match browser {
        "Google Chrome" => "Google Chrome",
        "Microsoft Edge" => "Microsoft Edge",
        "Firefox" => "Mozilla Firefox",
        "Brave Browser" => "Brave",
        other => other,
    };
    let mut rest = title;
    for sep in [" - ", " \u{2014} ", " \u{2013} "] {
        let tail = format!("{sep}{suffix}");
        // Firefox private windows: "Title — Mozilla Firefox (Private Browsing)".
        let private = format!("{tail} (Private Browsing)");
        if let Some(r) = rest.strip_suffix(private.as_str()).or_else(|| rest.strip_suffix(tail.as_str())) {
            rest = r;
            break;
        }
    }
    if rest == suffix {
        return None;
    }
    let rest = if browser == "Microsoft Edge" { strip_more_pages(rest) } else { rest };
    let rest = rest.trim();
    (!rest.is_empty()).then(|| rest.to_owned())
}

/// What the note needs from the foreground window. As on the Mac, the title and the window bounds
/// (so the screenshot) are kept for browsers only; every other app is named by the app and gets no
/// picture, so a password manager or banking app in front is never captured or sent to Claude.
pub fn context_from_window(exe_path: &str, window_title: &str, bounds: Option<Bounds>) -> Context {
    let mut ctx = Context { app: app_name(exe_path), ..Context::default() };
    let stem = exe_stem(exe_path).to_lowercase();
    ctx.bundle = Some(stem).filter(|s| !s.is_empty());
    if let Some(k) = known(exe_path).filter(|k| k.browser) {
        ctx.title = clean_browser_title(window_title, k.name);
        ctx.bounds = bounds;
    }
    ctx
}

/// Window edges to bounds; `None` for a window with no area or edges that overflow.
pub fn bounds_from_edges(left: i32, top: i32, right: i32, bottom: i32) -> Option<Bounds> {
    let (w, h) = (right.checked_sub(left)?, bottom.checked_sub(top)?);
    (w > 0 && h > 0).then_some(Bounds { x: left, y: top, w, h })
}

// ---------- pure: PowerShell scripts and their environment ----------

/// Saves the screen rectangle `MUNINN_SHOT_X/Y/W/H` (physical pixels) to the PNG `MUNINN_SHOT_PATH`.
/// The PowerShell host is DPI-unaware by default and would be handed scaled coordinates, so it first
/// asks for per-monitor awareness (Windows 10 1703+, else system awareness). The rectangle can start at a
/// negative x or y (a monitor left of or above the primary one).
pub const SHOT_SCRIPT: &str = r#"
$ErrorActionPreference = 'Stop'
Add-Type -AssemblyName System.Drawing
Add-Type -Namespace Muninn -Name Dpi -MemberDefinition '[DllImport("user32.dll")] public static extern bool SetProcessDpiAwarenessContext(System.IntPtr value); [DllImport("user32.dll")] public static extern bool SetProcessDPIAware();'
try { [void][Muninn.Dpi]::SetProcessDpiAwarenessContext([System.IntPtr](-4)) } catch { [void][Muninn.Dpi]::SetProcessDPIAware() }
$x = [int]$env:MUNINN_SHOT_X
$y = [int]$env:MUNINN_SHOT_Y
$w = [int]$env:MUNINN_SHOT_W
$h = [int]$env:MUNINN_SHOT_H
$bmp = New-Object System.Drawing.Bitmap $w, $h
try {
  $g = [System.Drawing.Graphics]::FromImage($bmp)
  try { $g.CopyFromScreen($x, $y, 0, 0, $bmp.Size) } finally { $g.Dispose() }
  $bmp.Save($env:MUNINN_SHOT_PATH, [System.Drawing.Imaging.ImageFormat]::Png)
} finally { $bmp.Dispose() }
"#;

/// Writes a JPEG copy of the PNG `MUNINN_SHOT_IN` to `MUNINN_SHOT_OUT`, no side longer than
/// `MUNINN_SHOT_MAX` (never enlarged), like `sips -Z` on the Mac.
pub const RESIZE_SCRIPT: &str = r#"
$ErrorActionPreference = 'Stop'
Add-Type -AssemblyName System.Drawing
$max = [double][int]$env:MUNINN_SHOT_MAX
$src = [System.Drawing.Image]::FromFile($env:MUNINN_SHOT_IN)
try {
  $scale = [Math]::Min(1.0, $max / [Math]::Max($src.Width, $src.Height))
  $w = [Math]::Max(1, [int][Math]::Round($src.Width * $scale))
  $h = [Math]::Max(1, [int][Math]::Round($src.Height * $scale))
  $bmp = New-Object System.Drawing.Bitmap $w, $h
  try {
    $g = [System.Drawing.Graphics]::FromImage($bmp)
    try {
      $g.InterpolationMode = [System.Drawing.Drawing2D.InterpolationMode]::HighQualityBicubic
      $g.DrawImage($src, 0, 0, $w, $h)
    } finally { $g.Dispose() }
    $bmp.Save($env:MUNINN_SHOT_OUT, [System.Drawing.Imaging.ImageFormat]::Jpeg)
  } finally { $bmp.Dispose() }
} finally { $src.Dispose() }
"#;

pub fn shot_env(b: Bounds, png: &Path) -> Vec<(&'static str, OsString)> {
    vec![
        ("MUNINN_SHOT_X", b.x.to_string().into()),
        ("MUNINN_SHOT_Y", b.y.to_string().into()),
        ("MUNINN_SHOT_W", b.w.to_string().into()),
        ("MUNINN_SHOT_H", b.h.to_string().into()),
        ("MUNINN_SHOT_PATH", png.as_os_str().to_owned()),
    ]
}

pub fn resize_env(png: &Path, jpg: &Path, max_side: u32) -> Vec<(&'static str, OsString)> {
    vec![
        ("MUNINN_SHOT_IN", png.as_os_str().to_owned()),
        ("MUNINN_SHOT_OUT", jpg.as_os_str().to_owned()),
        ("MUNINN_SHOT_MAX", max_side.to_string().into()),
    ]
}

// ---------- Windows only ----------

#[cfg(windows)]
mod sys {
    use super::{Bounds, bounds_from_edges};
    use std::ffi::c_void;

    /// Win32 RECT.
    #[repr(C)]
    #[derive(Default, Clone, Copy)]
    pub struct Rect {
        pub left: i32,
        pub top: i32,
        pub right: i32,
        pub bottom: i32,
    }

    // HWND and HANDLE are pointer-sized integers on the wire; `isize` matches them, 0 is NULL.
    #[link(name = "user32")]
    extern "system" {
        fn GetForegroundWindow() -> isize;
        fn GetWindowTextLengthW(hwnd: isize) -> i32;
        fn GetWindowTextW(hwnd: isize, text: *mut u16, max_count: i32) -> i32;
        fn GetWindowThreadProcessId(hwnd: isize, process_id: *mut u32) -> u32;
        fn GetWindowRect(hwnd: isize, rect: *mut Rect) -> i32;
        fn IsIconic(hwnd: isize) -> i32;
    }

    #[link(name = "kernel32")]
    extern "system" {
        fn OpenProcess(desired_access: u32, inherit_handle: i32, process_id: u32) -> isize;
        fn CloseHandle(handle: isize) -> i32;
        fn QueryFullProcessImageNameW(process: isize, flags: u32, exe_name: *mut u16, size: *mut u32) -> i32;
    }

    #[link(name = "dwmapi")]
    extern "system" {
        fn DwmGetWindowAttribute(hwnd: isize, attribute: u32, value: *mut c_void, size: u32) -> i32;
    }

    const PROCESS_QUERY_LIMITED_INFORMATION: u32 = 0x1000;
    /// DWMWA_EXTENDED_FRAME_BOUNDS: the visible frame, without the invisible resize border and shadow
    /// that GetWindowRect includes on Windows 10 and 11.
    const DWMWA_EXTENDED_FRAME_BOUNDS: u32 = 9;
    /// Longest window title read (UTF-16 units).
    const MAX_TITLE: usize = 1024;
    const MAX_PATH_UNITS: usize = 4096;

    struct Handle(isize);
    impl Drop for Handle {
        fn drop(&mut self) {
            // SAFETY: the handle came from a successful OpenProcess and is closed exactly once.
            unsafe { CloseHandle(self.0) };
        }
    }

    /// The foreground window, `None` when there is none (the lock screen, a desktop switch).
    pub fn foreground() -> Option<isize> {
        // SAFETY: no arguments, no pointers.
        let hwnd = unsafe { GetForegroundWindow() };
        (hwnd != 0).then_some(hwnd)
    }

    pub fn title(hwnd: isize) -> String {
        // SAFETY: plain value argument.
        let len = unsafe { GetWindowTextLengthW(hwnd) };
        let Ok(len) = usize::try_from(len) else {
            return String::new();
        };
        if len == 0 {
            return String::new();
        }
        let cap = len.min(MAX_TITLE) + 1;
        let mut buf = vec![0u16; cap];
        // SAFETY: `buf` holds `cap` u16 and we pass exactly `cap` (it includes room for the NUL).
        let got = unsafe { GetWindowTextW(hwnd, buf.as_mut_ptr(), cap as i32) };
        let got = usize::try_from(got).unwrap_or(0).min(cap - 1);
        String::from_utf16_lossy(&buf[..got])
    }

    /// The full path of the window's exe, `None` for a protected or vanished process.
    pub fn exe_path(hwnd: isize) -> Option<String> {
        let mut pid = 0_u32;
        // SAFETY: `pid` is a valid out-parameter for the call.
        unsafe { GetWindowThreadProcessId(hwnd, &mut pid) };
        if pid == 0 {
            return None;
        }
        // SAFETY: plain value arguments; the result is checked and closed by `Handle`.
        let process = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid) };
        if process == 0 {
            return None;
        }
        let process = Handle(process);
        let mut buf = vec![0u16; MAX_PATH_UNITS];
        let mut size = MAX_PATH_UNITS as u32;
        // SAFETY: `buf` holds `size` u16; on success `size` is the length written, without the NUL.
        let ok = unsafe { QueryFullProcessImageNameW(process.0, 0, buf.as_mut_ptr(), &mut size) };
        if ok == 0 {
            return None;
        }
        let len = (size as usize).min(buf.len());
        Some(String::from_utf16_lossy(&buf[..len]))
    }

    /// The visible frame of the window in physical pixels; `None` when it is minimized or has no area.
    pub fn bounds(hwnd: isize) -> Option<Bounds> {
        // SAFETY: plain value argument.
        if unsafe { IsIconic(hwnd) } != 0 {
            return None;
        }
        let mut rect = Rect::default();
        // SAFETY: `rect` is a #[repr(C)] RECT and the size passed is its size.
        let hr = unsafe {
            DwmGetWindowAttribute(
                hwnd,
                DWMWA_EXTENDED_FRAME_BOUNDS,
                std::ptr::from_mut(&mut rect).cast::<c_void>(),
                std::mem::size_of::<Rect>() as u32,
            )
        };
        if hr != 0 {
            // SAFETY: `rect` is a valid out-parameter.
            if unsafe { GetWindowRect(hwnd, &mut rect) } == 0 {
                return None;
            }
        }
        bounds_from_edges(rect.left, rect.top, rect.right, rect.bottom)
    }
}

/// The foreground window's app, (browser) tab title and rectangle. Soft: what cannot be read stays empty.
#[cfg(windows)]
pub fn frontmost_context() -> Context {
    let Some(hwnd) = sys::foreground() else {
        return Context::default();
    };
    let exe = sys::exe_path(hwnd).unwrap_or_default();
    context_from_window(&exe, &sys::title(hwnd), sys::bounds(hwnd))
}

/// `powershell.exe` from the system folder, never a PATH lookup (same rule as clip.exe in notice.rs).
#[cfg(windows)]
fn powershell() -> String {
    let root = std::env::var_os("SystemRoot").unwrap_or_else(|| "C:\\Windows".into());
    std::path::PathBuf::from(root)
        .join("System32\\WindowsPowerShell\\v1.0\\powershell.exe")
        .to_string_lossy()
        .into_owned()
}

#[cfg(windows)]
fn run_script(script: &str, vars: &[(&'static str, OsString)]) -> Result<(), crate::error::AppError> {
    let args: Vec<OsString> = ["-NoProfile", "-NonInteractive", "-Command", script].map(OsString::from).to_vec();
    let env: Vec<(&str, &OsString)> = vars.iter().map(|(k, v)| (*k, v)).collect();
    super::run_with_env(&powershell(), &args, &env, SHOT_TIMEOUT).map(|_| ())
}

/// Saves the rectangle to `png`.
#[cfg(windows)]
pub fn capture_png(bounds: Bounds, png: &Path) -> Result<(), crate::error::AppError> {
    run_script(SHOT_SCRIPT, &shot_env(bounds, png))
}

/// Writes a JPEG copy of `png` to `jpg`, longest side at most `max_side`.
#[cfg(windows)]
pub fn resize_to_jpeg(png: &Path, jpg: &Path, max_side: u32) -> Result<(), crate::error::AppError> {
    run_script(RESIZE_SCRIPT, &resize_env(png, jpg, max_side))
}

#[cfg(test)]
mod tests {
    use super::*;

    const CHROME: &str = "C:\\Program Files\\Google\\Chrome\\Application\\chrome.exe";

    #[test]
    fn exe_names_become_app_names() {
        assert_eq!(app_name(CHROME).as_deref(), Some("Google Chrome"));
        assert_eq!(app_name("C:\\Windows\\SystemApps\\Microsoft Edge\\MSEDGE.EXE").as_deref(), Some("Microsoft Edge"));
        assert_eq!(app_name("C:\\Users\\a\\AppData\\Roaming\\Zoom\\bin\\Zoom.exe").as_deref(), Some("Zoom"));
        assert_eq!(app_name("ms-teams.exe").as_deref(), Some("Microsoft Teams"));
        // Unknown apps keep their file stem, any case; a path with forward slashes works too.
        assert_eq!(app_name("C:\\Users\\a\\AppData\\Local\\Programs\\Microsoft VS Code\\Code.exe").as_deref(), Some("Code"));
        assert_eq!(app_name("D:/tools/Obsidian.exe").as_deref(), Some("Obsidian"));
        assert_eq!(app_name("notes").as_deref(), Some("notes"));
        assert_eq!(app_name(""), None);
        assert_eq!(app_name("C:\\x\\.exe"), None);
    }

    #[test]
    fn a_browser_title_loses_the_browsers_name() {
        let t = |title: &str, b: &str| clean_browser_title(title, b);
        assert_eq!(t("Attention is all you need - Google Chrome", "Google Chrome").as_deref(), Some("Attention is all you need"));
        assert_eq!(t("Docs \u{2014} Mozilla Firefox", "Firefox").as_deref(), Some("Docs"));
        assert_eq!(t("Docs \u{2014} Mozilla Firefox (Private Browsing)", "Firefox").as_deref(), Some("Docs"));
        // A dash inside the title stays; only the trailing browser name goes (Brave says just "Brave").
        assert_eq!(t("A - B - Brave", "Brave Browser").as_deref(), Some("A - B"));
        assert_eq!(t("A - B - Opera", "Opera").as_deref(), Some("A - B"));
        // Edge: a zero-width space inside its name, and tab groups.
        assert_eq!(t("Inbox - Microsoft\u{200b} Edge", "Microsoft Edge").as_deref(), Some("Inbox"));
        assert_eq!(
            t("Inbox and 2 more pages - Personal - Microsoft\u{200b} Edge", "Microsoft Edge").as_deref(),
            Some("Inbox")
        );
        assert_eq!(t("War and Peace - Microsoft Edge", "Microsoft Edge").as_deref(), Some("War and Peace"));
        // No page, only the browser.
        assert_eq!(t("Google Chrome", "Google Chrome"), None);
        assert_eq!(t("   ", "Google Chrome"), None);
    }

    #[test]
    fn a_browser_window_gives_the_tab_title_and_no_url() {
        let b = Some(Bounds { x: -1920, y: 0, w: 1920, h: 1040 });
        let ctx = context_from_window(CHROME, "Karpathy: state of GPT - Google Chrome", b);
        assert_eq!(
            ctx,
            Context {
                app: Some("Google Chrome".to_owned()),
                bundle: Some("chrome".to_owned()),
                title: Some("Karpathy: state of GPT".to_owned()),
                url: None,
                bounds: b,
            }
        );
        assert_eq!(crate::moment::moment_title(&ctx), "Karpathy: state of GPT");
    }

    #[test]
    fn another_app_is_named_by_the_app_not_its_window_title() {
        let ctx = context_from_window("C:\\x\\Zoom.exe", "Zoom Meeting", Some(Bounds { x: 0, y: 0, w: 800, h: 600 }));
        assert_eq!(ctx.app.as_deref(), Some("Zoom"));
        assert_eq!(ctx.title, None);
        assert_eq!(ctx.bounds, None);
        assert_eq!(crate::moment::moment_title(&ctx), "Zoom");
        // A process that could not be opened: nothing known, the moment is still saved as "Moment".
        let none = context_from_window("", "Secret.docx - Word", None);
        assert_eq!(none, Context::default());
        assert_eq!(crate::moment::moment_title(&none), "Moment");
    }

    #[test]
    fn window_edges_become_bounds() {
        assert_eq!(bounds_from_edges(10, 20, 110, 220), Some(Bounds { x: 10, y: 20, w: 100, h: 200 }));
        assert_eq!(bounds_from_edges(-1920, 0, 0, 1080), Some(Bounds { x: -1920, y: 0, w: 1920, h: 1080 }));
        assert_eq!(bounds_from_edges(5, 5, 5, 50), None);
        assert_eq!(bounds_from_edges(10, 0, 0, 10), None);
        assert_eq!(bounds_from_edges(i32::MIN, 0, i32::MAX, 10), None);
    }

    #[test]
    fn the_scripts_read_exactly_the_variables_we_set() {
        let png = Path::new("C:\\n\\Moments\\a.png");
        let b = Bounds { x: -1920, y: 15, w: 800, h: 600 };
        let shot = shot_env(b, png);
        for (name, _) in &shot {
            assert!(SHOT_SCRIPT.contains(&format!("$env:{name}")), "{name}");
        }
        assert_eq!(shot[0].1, OsString::from("-1920"));
        assert_eq!(shot[4].1, OsString::from("C:\\n\\Moments\\a.png"));
        let resize = resize_env(png, Path::new("C:\\r\\a.jpg"), 1568);
        for (name, _) in &resize {
            assert!(RESIZE_SCRIPT.contains(&format!("$env:{name}")), "{name}");
        }
        assert_eq!(resize[2].1, OsString::from("1568"));
        // Fixed scripts: no path, no number is ever pasted into them.
        assert!(!SHOT_SCRIPT.contains("Moments") && !RESIZE_SCRIPT.contains("1568"));
    }
}
