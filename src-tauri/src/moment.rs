//! Save moment (M9): the ring buffer of watch mode goes to one WAV, the frontmost app and (for a
//! browser) the tab's title and address are read with `osascript`, a screenshot is taken with
//! `screencapture`, and a Moment job turns it into a note in `Moments/`.
//!
//! Every step after the audio fails softly: a note with less context beats no note. The audio
//! comes first because it is the one thing that can no longer be captured again.
//!
//! The parsers and command builders are pure functions (tested with canned strings); only
//! `run_with_timeout` touches the system.
//!
//! macOS: the frontmost-app lookup (osascript) and the Screen Recording permission (CoreGraphics).
//! Windows: `moment_windows.rs` (user32 FFI for the window, PowerShell for the picture; no permission
//! exists). Elsewhere they are stubs, so no screenshot and no context is taken.
// The AppleScript helpers are pure and tested on every platform, but only macOS calls them yet.
#![cfg_attr(not(target_os = "macos"), allow(dead_code))]

use std::ffi::OsString;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use chrono::Utc;
use chrono_tz::Europe::Belgrade;
use hound::{SampleFormat, WavSpec, WavWriter};
use serde::{Deserialize, Serialize};
use specta::Type;
use tauri::{AppHandle, Manager};
use tauri_specta::Event;

use crate::capture::session::{raw_dir, unique_stamp};
use crate::capture::writer::OUT_RATE;
use crate::error::AppError;
use crate::notes::{self, MOMENTS_DIR, MOMENT_TITLE};
use crate::notify::notify;
use crate::pipeline::{JobKind, MomentCtx};
use crate::state::AppState;
use crate::watch;

// The Windows side (pure helpers are also built under test, so the Mac runs their tests).
#[cfg(any(windows, test))]
#[path = "moment_windows.rs"]
mod win;

const OSASCRIPT: &str = "/usr/bin/osascript";
const SCREENCAPTURE: &str = "/usr/sbin/screencapture";
/// The browser lookup waits on another app: it must never hold the save for long.
const OSASCRIPT_TIMEOUT: Duration = Duration::from_secs(3);
const SCREENSHOT_TIMEOUT: Duration = Duration::from_secs(5);
/// A thumbnail bigger than this is not sent to the popover.
const THUMBNAIL_MAX_BYTES: u64 = 12 * 1024 * 1024;

// ---------- context: frontmost app, browser tab ----------

/// A window's position and size in points, as `screencapture -R` wants it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Bounds {
    pub x: i32,
    pub y: i32,
    pub w: i32,
    pub h: i32,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Context {
    /// The frontmost app's name.
    pub app: Option<String>,
    pub bundle: Option<String>,
    /// The tab title (browsers only).
    pub title: Option<String>,
    pub url: Option<String>,
    /// The front window (browsers only).
    pub bounds: Option<Bounds>,
}

/// The browsers whose front tab can be read. The AppleScript dictionaries differ: Safari has
/// `current tab` and `name`, the Chromium family `active tab` and `title`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Browser {
    Safari,
    Chromium(&'static str),
}

pub fn browser_for(bundle: &str) -> Option<Browser> {
    match bundle {
        "com.apple.Safari" => Some(Browser::Safari),
        "com.google.Chrome" => Some(Browser::Chromium("Google Chrome")),
        "com.brave.Browser" => Some(Browser::Chromium("Brave Browser")),
        "com.microsoft.edgemac" => Some(Browser::Chromium("Microsoft Edge")),
        "company.thebrowser.Browser" => Some(Browser::Chromium("Arc")),
        _ => None,
    }
}

/// AppleScript lines (one `-e` each) that print `bundle id <TAB> app name` of the frontmost app.
pub fn frontmost_script() -> Vec<String> {
    vec![
        "tell application \"System Events\"".to_owned(),
        "set p to first application process whose frontmost is true".to_owned(),
        "return (bundle identifier of p) & tab & (name of p)".to_owned(),
        "end tell".to_owned(),
    ]
}

/// AppleScript lines that print `title <TAB> url <TAB> left,top,right,bottom` of the browser's
/// front window and tab. No Accessibility permission is involved, only Automation.
pub fn browser_script(browser: Browser) -> Vec<String> {
    let (app, tab, title) = match browser {
        Browser::Safari => ("Safari", "current tab", "name"),
        Browser::Chromium(app) => (app, "active tab", "title"),
    };
    vec![
        format!("tell application \"{app}\""),
        "set b to bounds of front window".to_owned(),
        format!("set t to {tab} of front window"),
        format!(
            "return ({title} of t) & tab & (URL of t) & tab & (item 1 of b as text) & \",\" & (item 2 of b as text) & \",\" & (item 3 of b as text) & \",\" & (item 4 of b as text)"
        ),
        "end tell".to_owned(),
    ]
}

/// `osascript -e <line> -e <line> ...`
pub fn osascript_args(script: &[String]) -> Vec<OsString> {
    script
        .iter()
        .flat_map(|line| [OsString::from("-e"), OsString::from(line)])
        .collect()
}

fn present(s: &str) -> Option<String> {
    let s = s.trim();
    (!s.is_empty() && s != "missing value").then(|| s.to_owned())
}

/// `left,top,right,bottom` (AppleScript's bounds) to x, y, width, height. Rejects anything that
/// is not four integers or has no area.
pub fn parse_bounds(s: &str) -> Option<Bounds> {
    let nums: Vec<i32> = s.split(',').map(|n| n.trim().parse().ok()).collect::<Option<_>>()?;
    let [left, top, right, bottom] = nums[..] else {
        return None;
    };
    let (w, h) = (right.checked_sub(left)?, bottom.checked_sub(top)?);
    (w > 0 && h > 0).then_some(Bounds { x: left, y: top, w, h })
}

/// Reads the output of the two scripts: line 1 is `bundle<TAB>name`, line 2 (browsers only) is
/// `title<TAB>url<TAB>bounds`. Anything else, an error string or nothing at all, gives the fields
/// it could not read as `None`.
pub fn parse_context(output: &str) -> Context {
    let mut lines = output.lines();
    let mut ctx = Context::default();
    if let Some((bundle, name)) = lines.next().and_then(|l| l.split_once('\t')) {
        ctx.bundle = present(bundle);
        ctx.app = present(name);
    }
    // Title last-but-two: a title that contains a tab still parses.
    if let Some(line) = lines.next() {
        let mut parts = line.rsplitn(3, '\t');
        if let (Some(bounds), Some(url), Some(title)) = (parts.next(), parts.next(), parts.next()) {
            ctx.bounds = parse_bounds(bounds);
            ctx.url = present(url);
            ctx.title = present(title);
        }
    }
    ctx
}

/// The frontmost app and, for a known browser, its tab and window. Soft: whatever fails (no
/// Automation permission, an app that is not scriptable, a timeout) leaves its fields empty.
#[cfg(target_os = "macos")]
pub fn frontmost_context() -> Context {
    let front = match run_with_timeout(OSASCRIPT, &osascript_args(&frontmost_script()), OSASCRIPT_TIMEOUT) {
        Ok(out) => out,
        Err(e) => {
            eprintln!("moment: frontmost app: {e}");
            return Context::default();
        }
    };
    let mut output = front.trim_end().to_owned();
    let first = parse_context(&output);
    if let Some(browser) = first.bundle.as_deref().and_then(browser_for) {
        match run_with_timeout(OSASCRIPT, &osascript_args(&browser_script(browser)), OSASCRIPT_TIMEOUT) {
            Ok(tab) => {
                output.push('\n');
                output.push_str(tab.trim_end());
            }
            // The first use shows an Automation prompt; a refusal lands here.
            Err(e) => eprintln!("moment: browser tab: {e}"),
        }
    }
    parse_context(&output)
}

/// The foreground window's app and, for a browser, its tab title (the URL stays empty).
#[cfg(windows)]
pub fn frontmost_context() -> Context {
    win::frontmost_context()
}

/// No frontmost-app lookup on this platform yet: an empty context.
#[cfg(not(any(target_os = "macos", windows)))]
pub fn frontmost_context() -> Context {
    Context::default()
}

// ---------- screenshot ----------

/// `screencapture -x -R x,y,w,h <png>` for the frontmost window. Without its bounds there are no
/// arguments (`None`): the whole display would put whatever sits next to that window (a chat, a
/// bank) into the vault, so the moment is saved without a picture. `-x` keeps the shutter sound off.
pub fn screenshot_args(bounds: Option<Bounds>, png: &Path) -> Option<Vec<OsString>> {
    let b = bounds?;
    Some(vec![
        OsString::from("-x"),
        "-R".into(),
        format!("{},{},{},{}", b.x, b.y, b.w, b.h).into(),
        png.as_os_str().to_owned(),
    ])
}

// ---------- the picture for Claude (M20) ----------

const SIPS: &str = "/usr/bin/sips";
const SIPS_TIMEOUT: Duration = Duration::from_secs(10);
/// The longest side of the copy sent to Claude (its recommended maximum before it downsizes).
const IMAGE_MAX_SIDE: u32 = 1568;
/// A JPEG bigger than this is not sent (the API limit is 5 MB for the base64 text).
const IMAGE_MAX_BYTES: u64 = 3_500_000;

/// `sips -s format jpeg -Z <side> <png> --out <jpg>`: a smaller JPEG copy, the PNG untouched.
pub fn sips_args(png: &Path, jpg: &Path) -> Vec<OsString> {
    vec![
        OsString::from("-s"),
        "format".into(),
        "jpeg".into(),
        "-Z".into(),
        IMAGE_MAX_SIDE.to_string().into(),
        png.as_os_str().to_owned(),
        "--out".into(),
        jpg.as_os_str().to_owned(),
    ]
}

/// Standard-alphabet base64 with padding (RFC 4648). Small on purpose: no crate for 20 lines.
pub fn base64_encode(bytes: &[u8]) -> String {
    const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let n = chunk.iter().enumerate().fold(0u32, |acc, (i, b)| acc | (u32::from(*b) << (16 - 8 * i)));
        for i in 0..4 {
            if i <= chunk.len() {
                out.push(ALPHABET[((n >> (18 - 6 * i)) & 63) as usize] as char);
            } else {
                out.push('=');
            }
        }
    }
    out
}

/// A smaller JPEG copy of the PNG: sips on the Mac, System.Drawing in PowerShell on Windows.
#[cfg(target_os = "macos")]
fn resize_to_jpeg(png: &Path, jpg: &Path) -> Result<(), AppError> {
    run_with_timeout(SIPS, &sips_args(png, jpg), SIPS_TIMEOUT).map(|_| ())
}

#[cfg(windows)]
fn resize_to_jpeg(png: &Path, jpg: &Path) -> Result<(), AppError> {
    win::resize_to_jpeg(png, jpg, IMAGE_MAX_SIDE)
}

#[cfg(not(any(target_os = "macos", windows)))]
fn resize_to_jpeg(_png: &Path, _jpg: &Path) -> Result<(), AppError> {
    Err(AppError::capture("no image resizer on this platform"))
}

/// The screenshot as a base64 JPEG for Claude, or `None` (with the reason logged) when the resize fails
/// or the copy is too big. The temporary copy is always removed.
fn image_for_claude(png: &Path, tmp_jpg: &Path) -> Option<String> {
    let result = resize_to_jpeg(png, tmp_jpg);
    let bytes = match result {
        Ok(()) => std::fs::metadata(tmp_jpg).ok().and_then(|m| {
            if m.len() > IMAGE_MAX_BYTES {
                eprintln!("moment: image not sent: {} bytes is over the limit", m.len());
                None
            } else {
                std::fs::read(tmp_jpg).ok()
            }
        }),
        Err(e) => {
            eprintln!("moment: image not sent: {e}");
            None
        }
    };
    let _ = std::fs::remove_file(tmp_jpg);
    bytes.filter(|b| !b.is_empty()).map(|b| base64_encode(&b))
}

// ---------- Screen Recording permission (M20) ----------

#[cfg(target_os = "macos")]
#[link(name = "CoreGraphics", kind = "framework")]
extern "C" {
    fn CGPreflightScreenCaptureAccess() -> bool;
    fn CGRequestScreenCaptureAccess() -> bool;
}

/// Whether Muninn may capture the screen. Without it `screencapture` writes the wallpaper only.
#[cfg(target_os = "macos")]
pub fn screen_capture_allowed_now() -> bool {
    // SAFETY: a plain CoreGraphics call with no arguments and no pointers.
    unsafe { CGPreflightScreenCaptureAccess() }
}

/// Windows has no screen-recording permission: any app may capture the screen.
#[cfg(windows)]
pub fn screen_capture_allowed_now() -> bool {
    true
}

/// Screenshots are not available on this platform yet.
#[cfg(not(any(target_os = "macos", windows)))]
pub fn screen_capture_allowed_now() -> bool {
    false
}

#[tauri::command]
#[specta::specta]
pub fn screen_capture_allowed() -> bool {
    screen_capture_allowed_now()
}

/// Shows the system prompt (first time) or just reports (already decided); returns the state now.
#[tauri::command]
#[specta::specta]
pub fn request_screen_capture() -> bool {
    #[cfg(target_os = "macos")]
    {
        // SAFETY: as above.
        unsafe { CGRequestScreenCaptureAccess() }
    }
    #[cfg(windows)]
    {
        // Nothing to ask for on Windows.
        true
    }
    #[cfg(not(any(target_os = "macos", windows)))]
    {
        false
    }
}

pub const SCREEN_OFF_NOTICE: &str = "Screen Recording is off for Muninn: moments are saved without a screenshot. Turn it on in System Settings, Privacy & Security, Screen Recording.";

static SCREEN_NOTICE_SHOWN: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// True the first time it is called with `shown`, false afterwards: the notice appears once per run.
fn first_time(shown: &std::sync::atomic::AtomicBool) -> bool {
    !shown.swap(true, std::sync::atomic::Ordering::SeqCst)
}

/// Tells the user, once per app run, that moments have no screenshot. Returns whether access is on.
pub fn check_screen_access(app: &AppHandle) -> bool {
    let allowed = screen_capture_allowed_now();
    if !allowed && first_time(&SCREEN_NOTICE_SHOWN) {
        notify(app, SCREEN_OFF_NOTICE);
    }
    allowed
}

/// Win32 process creation flag: start the child without a console window.
#[cfg(windows)]
pub const CREATE_NO_WINDOW: u32 = 0x0800_0000;

/// Runs `program` and returns its stdout; kills it when `timeout` passes. A non-zero exit is an error.
pub fn run_with_timeout(program: &str, args: &[OsString], timeout: Duration) -> Result<String, AppError> {
    run_with_env(program, args, &[], timeout)
}

/// `run_with_timeout` with extra environment variables on the child. On Windows the child gets no
/// console window (CREATE_NO_WINDOW), so a tool started from the tray app never flashes one.
pub fn run_with_env(
    program: &str,
    args: &[OsString],
    env: &[(&str, &OsString)],
    timeout: Duration,
) -> Result<String, AppError> {
    let mut command = Command::new(program);
    command
        .args(args)
        .envs(env.iter().map(|(k, v)| (*k, *v)))
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        command.creation_flags(CREATE_NO_WINDOW);
    }
    let mut child = command.spawn().map_err(|e| AppError::capture(format!("{program}: {e}")))?;
    let deadline = Instant::now() + timeout;
    let status = loop {
        match child.try_wait().map_err(|e| AppError::capture(format!("{program}: {e}")))? {
            Some(status) => break status,
            None if Instant::now() >= deadline => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(AppError::capture(format!("{program} timed out after {} s", timeout.as_secs())));
            }
            None => std::thread::sleep(Duration::from_millis(20)),
        }
    };
    let mut out = String::new();
    if let Some(mut stdout) = child.stdout.take() {
        let _ = stdout.read_to_string(&mut out);
    }
    if status.success() {
        Ok(out)
    } else {
        Err(AppError::capture(format!("{program} exited with {status}")))
    }
}

// ---------- names and files ----------

/// The tab title, else the app name, cleaned; "Moment" when there is nothing usable (also when the
/// title is only punctuation, which would otherwise turn into the meeting default).
pub fn moment_title(ctx: &Context) -> String {
    let wanted = ctx.title.as_deref().or(ctx.app.as_deref()).unwrap_or("").trim();
    if wanted.chars().any(char::is_alphanumeric) {
        notes::clean_title(wanted)
    } else {
        MOMENT_TITLE.to_owned()
    }
}

/// The note's file stem (`YYYY-MM-DD HHMM Title`) with no `.md` or `.png` next to it yet, so the
/// screenshot and the note can share one stem.
pub fn free_stem(dir: &Path, base_stem: &str) -> String {
    let taken = |stem: &str| dir.join(format!("{stem}.md")).exists() || dir.join(format!("{stem}.png")).exists();
    if !taken(base_stem) {
        return base_stem.to_owned();
    }
    (2u32..)
        .map(|n| format!("{base_stem} {n}"))
        .find(|s| !taken(s))
        .unwrap_or_else(|| base_stem.to_owned())
}

/// 16 kHz mono 16-bit, the same format as the recorder's files.
fn write_wav(path: &Path, samples: &[i16]) -> Result<(), AppError> {
    let spec = WavSpec {
        channels: 1,
        sample_rate: OUT_RATE,
        bits_per_sample: 16,
        sample_format: SampleFormat::Int,
    };
    let mut wav = WavWriter::create(path, spec).map_err(AppError::io)?;
    for s in samples {
        wav.write_sample(*s).map_err(AppError::io)?;
    }
    wav.finalize().map_err(AppError::io)
}

// ---------- saving ----------

/// Tells the popover a moment was saved (also returned by `save_moment`). The note itself
/// arrives later, through the pipeline's `Done` for `job_id`.
#[derive(Debug, Clone, Serialize, Deserialize, Type, Event)]
pub struct MomentSaved {
    pub job_id: u32,
    pub title: String,
    pub app: Option<String>,
    pub url: Option<String>,
    /// The screenshot's path, `None` when it could not be taken.
    pub screenshot: Option<String>,
    /// The dumped audio in the raw folder.
    pub wav_path: String,
    pub seconds: u32,
}

/// Saves the moment now. Blocking (a few seconds at most): call from a blocking worker.
pub fn save(app: &AppHandle) -> Result<MomentSaved, AppError> {
    // (a) The audio first: copy the ring out and write it before anything slow happens.
    let samples = watch::dump(app)?;
    let started = Utc::now().with_timezone(&Belgrade);
    let raw = raw_dir()?;
    std::fs::create_dir_all(&raw).map_err(AppError::io)?;
    let stamp = unique_stamp(started, |s| raw.join(format!("{s}_moment.wav")).exists());
    let wav = raw.join(format!("{stamp}_moment.wav"));
    write_wav(&wav, &samples)?;
    let seconds = u32::try_from(samples.len() / OUT_RATE as usize).unwrap_or(u32::MAX);

    // (b) Where it came from.
    let ctx = frontmost_context();
    let title = moment_title(&ctx);

    // (c) The screenshot goes straight into Moments/ under the stem the note will have.
    let state = app.state::<AppState>();
    let notes_dir = state.settings_snapshot().notes_dir()?;
    // Without Screen Recording macOS returns the wallpaper alone: no picture at all is better.
    let screenshot = if check_screen_access(app) {
        take_screenshot(&notes_dir.join(MOMENTS_DIR), &title, started.fixed_offset(), ctx.bounds)
    } else {
        None
    };
    // Only Claude gets the picture (Ollama keeps today's text-only request).
    let image_b64 = screenshot
        .as_deref()
        .filter(|_| state.settings_snapshot().summarizer == crate::settings::Summarizer::Claude)
        .and_then(|png| image_for_claude(png, &raw.join(format!("{stamp}_moment_shot.jpg"))));

    // (d) The note, in the background.
    let job_ctx = MomentCtx {
        title: title.clone(),
        url: ctx.url.clone(),
        app: ctx.app.clone(),
        screenshot: screenshot.clone(),
        image_b64,
        seconds,
    };
    let job_id = state.pipeline.enqueue(
        JobKind::Moment(job_ctx),
        title.clone(),
        started.fixed_offset(),
        u32::try_from(samples.len() as u64 * 1000 / u64::from(OUT_RATE)).unwrap_or(u32::MAX),
        wav.clone(),
        raw.join(format!("{stamp}_them.wav")),
    )?;
    let saved = MomentSaved {
        job_id,
        title,
        app: ctx.app,
        url: ctx.url,
        screenshot: screenshot.map(|p| p.to_string_lossy().into_owned()),
        wav_path: wav.to_string_lossy().into_owned(),
        seconds,
    };
    let _ = saved.clone().emit(app);
    Ok(saved)
}

/// Writes the window's rectangle to `png`: `screencapture` on the Mac, PowerShell on Windows.
#[cfg(target_os = "macos")]
fn capture_png(window: Bounds, png: &Path) -> Result<(), AppError> {
    let args = screenshot_args(Some(window), png).ok_or_else(|| AppError::capture("no screenshot arguments"))?;
    run_with_timeout(SCREENCAPTURE, &args, SCREENSHOT_TIMEOUT).map(|_| ())
}

#[cfg(windows)]
fn capture_png(window: Bounds, png: &Path) -> Result<(), AppError> {
    win::capture_png(window, png)
}

#[cfg(not(any(target_os = "macos", windows)))]
fn capture_png(_window: Bounds, _png: &Path) -> Result<(), AppError> {
    Err(AppError::capture("screenshots are not available on this platform yet"))
}

/// Takes the screenshot into `moments_dir`; `None` (and no empty file left) if anything fails. Without
/// the Screen Recording permission macOS still writes a picture, only with the wallpaper alone.
fn take_screenshot(
    moments_dir: &Path,
    title: &str,
    started: chrono::DateTime<chrono::FixedOffset>,
    bounds: Option<Bounds>,
) -> Option<PathBuf> {
    // Checked before anything is created: no window bounds, no picture.
    let window = bounds?;
    if let Err(e) = std::fs::create_dir_all(moments_dir) {
        eprintln!("moment: {}: {e}", moments_dir.display());
        return None;
    }
    let name = notes::note_file_name(title, started);
    let base = name.strip_suffix(".md").unwrap_or(&name);
    let png = moments_dir.join(format!("{}.png", free_stem(moments_dir, base)));
    let result = capture_png(window, &png);
    let has_picture = std::fs::metadata(&png).is_ok_and(|m| m.len() > 0);
    match (result, has_picture) {
        (Ok(_), true) => Some(png),
        (result, _) => {
            if let Err(e) = result {
                eprintln!("moment: screenshot: {e}");
            }
            let _ = std::fs::remove_file(&png);
            None
        }
    }
}

/// The shortcut's action: errors are shown as notifications, nobody is looking at a popover.
pub async fn save_from_shortcut(app: &AppHandle) {
    let task_app = app.clone();
    let outcome = tauri::async_runtime::spawn_blocking(move || save(&task_app)).await;
    notify(app, &shortcut_notice(outcome.map(|saved| saved.map(|m| m.title))));
}

/// What the shortcut tells the user. A panic in `save` (the join fails) gets a notice too: the
/// shortcut has no popover, so silence would look like a saved moment.
fn shortcut_notice<E: std::fmt::Display>(outcome: Result<Result<String, AppError>, E>) -> String {
    match outcome {
        Ok(Ok(title)) => format!("Moment saved: {title}"),
        Ok(Err(e)) => {
            eprintln!("save moment: {e}");
            // "Watch mode is off" reads better without the error class in front of it.
            match e {
                AppError::Capture { message } => message,
                other => other.to_string(),
            }
        }
        Err(e) => {
            eprintln!("save moment: {e}");
            format!("The moment could not be saved: the save stopped unexpectedly ({e}).")
        }
    }
}

#[tauri::command]
#[specta::specta]
pub async fn save_moment(app: AppHandle) -> Result<MomentSaved, AppError> {
    tauri::async_runtime::spawn_blocking(move || save(&app))
        .await
        .map_err(|e| AppError::Internal {
            message: e.to_string(),
        })?
}

// ---------- delete ----------

/// The file name inside `![[...]]` of the first PNG embed in a note, if any.
fn embedded_png(note_text: &str) -> Option<String> {
    let start = note_text.find("![[")? + 3;
    let end = start + note_text[start..].find("]]")?;
    let name = &note_text[start..end];
    let ok = name.to_ascii_lowercase().ends_with(".png") && !name.contains(['/', '\\']) && !name.starts_with('.');
    ok.then(|| name.to_owned())
}

/// Every file a moment owns, each checked to sit where it must: the note directly in
/// `<notes>/Moments/`, its picture in the same folder, the audio in the raw folder with a
/// `_moment.wav` name. Anything else is refused and nothing is deleted.
pub fn moment_files(
    notes_dir: &Path,
    raw_dir: &Path,
    note: &Path,
    wav: Option<&Path>,
) -> Result<Vec<PathBuf>, AppError> {
    let refuse = |what: &str, p: &Path| AppError::Note {
        message: format!("{} is not {what}: nothing was deleted", p.display()),
    };
    let moments = notes_dir
        .join(MOMENTS_DIR)
        .canonicalize()
        .map_err(|e| AppError::io(format!("{}: {e}", notes_dir.join(MOMENTS_DIR).display())))?;
    let note = note
        .canonicalize()
        .map_err(|e| AppError::io(format!("{}: {e}", note.display())))?;
    let is_md = note.extension().is_some_and(|e| e.eq_ignore_ascii_case("md"));
    if !is_md || note.parent() != Some(moments.as_path()) {
        return Err(refuse("a note in the Moments folder", &note));
    }
    let mut files = vec![note.clone()];

    // Only the picture the note embeds. A picture that merely shares its stem can belong to a later
    // moment (`free_stem` cannot see notes that are still queued), so it is never guessed.
    let text = std::fs::read_to_string(&note).unwrap_or_default();
    let png = embedded_png(&text).map(|n| moments.join(n));
    if let Some(png) = png.filter(|p| p.is_file()) {
        files.push(png);
    }

    if let Some(wav) = wav {
        let raw = raw_dir
            .canonicalize()
            .map_err(|e| AppError::io(format!("{}: {e}", raw_dir.display())))?;
        let wav = wav
            .canonicalize()
            .map_err(|e| AppError::io(format!("{}: {e}", wav.display())))?;
        let is_moment_wav = wav
            .file_name()
            .is_some_and(|n| n.to_string_lossy().ends_with("_moment.wav"));
        if !is_moment_wav || wav.parent() != Some(raw.as_path()) {
            return Err(refuse("a moment recording in the raw folder", &wav));
        }
        files.push(wav);
    }
    Ok(files)
}

/// Deletes a moment: its note, picture and audio. The index row goes with the next reindex.
#[tauri::command]
#[specta::specta]
pub async fn delete_moment(
    app: AppHandle,
    note_path: String,
    wav_path: Option<String>,
) -> Result<(), AppError> {
    let result = tauri::async_runtime::spawn_blocking({
        let app = app.clone();
        move || {
            let notes_dir = app.state::<AppState>().settings_snapshot().notes_dir()?;
            let files = moment_files(
                &notes_dir,
                &raw_dir()?,
                Path::new(&note_path),
                wav_path.as_deref().map(Path::new),
            )?;
            for f in files {
                std::fs::remove_file(&f).map_err(|e| AppError::io(format!("{}: {e}", f.display())))?;
            }
            Ok(())
        }
    })
    .await
    .map_err(|e| AppError::Internal {
        message: e.to_string(),
    })?;
    crate::index::reindex_in_background(&app);
    result
}

// ---------- thumbnail ----------

const B64: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

/// Standard base64 with padding (no crate for it is installed).
pub fn base64(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let n = (u32::from(chunk[0]) << 16)
            | (u32::from(*chunk.get(1).unwrap_or(&0)) << 8)
            | u32::from(*chunk.get(2).unwrap_or(&0));
        out.push(B64[(n >> 18) as usize & 63] as char);
        out.push(B64[(n >> 12) as usize & 63] as char);
        out.push(if chunk.len() > 1 { B64[(n >> 6) as usize & 63] as char } else { '=' });
        out.push(if chunk.len() > 2 { B64[n as usize & 63] as char } else { '=' });
    }
    out
}

/// `data:image/png;base64,...` for a PNG in `<notes>/Moments/`, for the popover's thumbnail. Any
/// other path is refused.
#[tauri::command]
#[specta::specta]
pub async fn moment_thumbnail(app: AppHandle, path: String) -> Result<String, AppError> {
    tauri::async_runtime::spawn_blocking(move || {
        let notes_dir = app.state::<AppState>().settings_snapshot().notes_dir()?;
        let moments = notes_dir
            .join(MOMENTS_DIR)
            .canonicalize()
            .map_err(|e| AppError::io(format!("{}: {e}", notes_dir.join(MOMENTS_DIR).display())))?;
        let png = Path::new(&path)
            .canonicalize()
            .map_err(|e| AppError::io(format!("{path}: {e}")))?;
        let is_png = png.extension().is_some_and(|e| e.eq_ignore_ascii_case("png"));
        if !is_png || png.parent() != Some(moments.as_path()) {
            return Err(AppError::Note {
                message: format!("{path} is not a picture in the Moments folder"),
            });
        }
        let size = std::fs::metadata(&png).map_err(AppError::io)?.len();
        if size > THUMBNAIL_MAX_BYTES {
            return Err(AppError::Note {
                message: format!("{path} is too large for a thumbnail ({size} bytes)"),
            });
        }
        let bytes = std::fs::read(&png).map_err(AppError::io)?;
        Ok(format!("data:image/png;base64,{}", base64(&bytes)))
    })
    .await
    .map_err(|e| AppError::Internal {
        message: e.to_string(),
    })?
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_shortcut_always_tells_the_user_what_happened() {
        let ok: Result<Result<String, AppError>, String> = Ok(Ok("Rivian call".to_owned()));
        assert_eq!(shortcut_notice(ok), "Moment saved: Rivian call");
        let off: Result<Result<String, AppError>, String> =
            Ok(Err(AppError::capture("Watch mode is off")));
        assert_eq!(shortcut_notice(off), "Watch mode is off");
        // The panic branch used to print to stderr only and notify nothing.
        let panicked: Result<Result<String, AppError>, String> = Err("task 7 panicked".to_owned());
        let text = shortcut_notice(panicked);
        assert!(text.contains("could not be saved") && text.contains("task 7 panicked"), "{text}");
    }

    fn temp_dir(tag: &str) -> PathBuf {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!("muninn-moment-{tag}-{}-{nanos}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn a_safari_tab_is_read() {
        let ctx = parse_context(
            "com.apple.Safari\tSafari\nAttention is all you need\thttps://arxiv.org/abs/1706.03762\t0,25,1440,900\n",
        );
        assert_eq!(
            ctx,
            Context {
                app: Some("Safari".to_owned()),
                bundle: Some("com.apple.Safari".to_owned()),
                title: Some("Attention is all you need".to_owned()),
                url: Some("https://arxiv.org/abs/1706.03762".to_owned()),
                bounds: Some(Bounds { x: 0, y: 25, w: 1440, h: 875 }),
            }
        );
    }

    #[test]
    fn a_chrome_tab_with_a_tab_in_its_title_and_odd_bounds() {
        let ctx = parse_context(
            "com.google.Chrome\tGoogle Chrome\nA\tB talk\thttps://youtu.be/x?t=5\t-1440, 0, 0, 900",
        );
        assert_eq!(ctx.title.as_deref(), Some("A\tB talk"));
        assert_eq!(ctx.url.as_deref(), Some("https://youtu.be/x?t=5"));
        // A window on a display to the left has negative coordinates.
        assert_eq!(ctx.bounds, Some(Bounds { x: -1440, y: 0, w: 1440, h: 900 }));
    }

    #[test]
    fn a_non_browser_app_has_only_its_name() {
        let ctx = parse_context("com.tinyspeck.slackmacgap\tSlack\n");
        assert_eq!(ctx.app.as_deref(), Some("Slack"));
        assert_eq!(ctx.bundle.as_deref(), Some("com.tinyspeck.slackmacgap"));
        assert_eq!((ctx.title, ctx.url, ctx.bounds), (None, None, None));
    }

    #[test]
    fn empty_and_error_output_gives_an_empty_context() {
        assert_eq!(parse_context(""), Context::default());
        assert_eq!(parse_context("\n\n"), Context::default());
        assert_eq!(
            parse_context("execution error: Not authorized to send Apple events to Google Chrome. (-1743)"),
            Context::default()
        );
        // A browser line that is not three fields is ignored, the app still counts.
        let ctx = parse_context("com.apple.Safari\tSafari\nexecution error: Can't get window 1. (-1728)");
        assert_eq!(ctx.app.as_deref(), Some("Safari"));
        assert_eq!((ctx.title, ctx.url, ctx.bounds), (None, None, None));
        // AppleScript's `missing value` is not a URL.
        let ctx = parse_context("com.apple.Safari\tSafari\nNew tab\tmissing value\t0,0,10,10");
        assert_eq!((ctx.title.as_deref(), ctx.url), (Some("New tab"), None));
    }

    #[test]
    fn bounds_need_four_integers_and_an_area() {
        assert_eq!(parse_bounds("10,20,110,220"), Some(Bounds { x: 10, y: 20, w: 100, h: 200 }));
        for bad in ["", "1,2,3", "1,2,3,4,5", "a,b,c,d", "10,10,10,50", "10,10,50,10", "50,0,10,10"] {
            assert_eq!(parse_bounds(bad), None, "{bad}");
        }
        assert_eq!(parse_bounds(&format!("{},0,{},10", i32::MIN, i32::MAX)), None, "no overflow panic");
    }

    #[test]
    fn browsers_are_told_apart_and_scripts_are_built_per_browser() {
        assert_eq!(browser_for("com.apple.Safari"), Some(Browser::Safari));
        assert_eq!(browser_for("company.thebrowser.Browser"), Some(Browser::Chromium("Arc")));
        assert_eq!(browser_for("com.tinyspeck.slackmacgap"), None);
        let safari = browser_script(Browser::Safari).join("\n");
        assert!(safari.contains("tell application \"Safari\"") && safari.contains("current tab") && safari.contains("name of t"));
        let chrome = browser_script(Browser::Chromium("Google Chrome")).join("\n");
        assert!(chrome.contains("tell application \"Google Chrome\"") && chrome.contains("active tab") && chrome.contains("title of t"));
        // The app is only ever named for a browser that is the frontmost app, so a missing
        // browser never makes AppleScript ask "where is X".
        assert!(!frontmost_script().join("\n").contains("Safari"));
        let args = osascript_args(&["a".to_owned(), "b".to_owned()]);
        assert_eq!(args, ["-e", "a", "-e", "b"].map(OsString::from));
    }

    #[test]
    fn base64_matches_the_rfc_4648_vectors() {
        for (input, want) in [
            ("", ""),
            ("f", "Zg=="),
            ("fo", "Zm8="),
            ("foo", "Zm9v"),
            ("foob", "Zm9vYg=="),
            ("fooba", "Zm9vYmE="),
            ("foobar", "Zm9vYmFy"),
        ] {
            assert_eq!(base64_encode(input.as_bytes()), want, "input {input:?}");
        }
    }

    #[test]
    fn base64_of_binary_has_the_right_shape() {
        let blob: Vec<u8> = (0..=255u8).collect();
        let out = base64_encode(&blob);
        assert_eq!(out.len(), 256usize.div_ceil(3) * 4);
        assert!(out.ends_with('='), "256 bytes leave one byte over: two padding signs");
        assert!(out.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '/' | '=')));
        assert_eq!(&out[..8], "AAECAwQF", "bytes 0,1,2,3,4,5");
        assert_eq!(base64_encode(&[0xFB, 0xFF, 0xBF]), "+/+/", "the two non-alphanumeric symbols");
    }

    #[test]
    fn sips_makes_a_1568_px_jpeg_next_to_the_png() {
        let args = sips_args(Path::new("/r/a.png"), Path::new("/r/a.jpg"));
        let got: Vec<&str> = args.iter().map(|a| a.to_str().unwrap()).collect();
        assert_eq!(got, ["-s", "format", "jpeg", "-Z", "1568", "/r/a.png", "--out", "/r/a.jpg"]);
    }

    #[test]
    fn a_failed_resize_sends_no_image_and_leaves_no_temp_file() {
        let dir = std::env::temp_dir().join(format!("muninn-m20-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let jpg = dir.join("x.jpg");
        // The source does not exist, so sips fails.
        assert_eq!(image_for_claude(&dir.join("missing.png"), &jpg), None);
        assert!(!jpg.exists());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn the_screen_notice_shows_once_per_run() {
        let flag = std::sync::atomic::AtomicBool::new(false);
        assert!(first_time(&flag));
        assert!(!first_time(&flag));
        assert!(SCREEN_OFF_NOTICE.starts_with("Screen Recording is off for Muninn"));
    }

    #[test]
    fn the_screenshot_command_is_the_window_never_the_whole_display() {
        let png = Path::new("/n/Moments/x.png");
        assert_eq!(
            screenshot_args(Some(Bounds { x: 0, y: 25, w: 1440, h: 875 }), png),
            Some(["-x", "-R", "0,25,1440,875", "/n/Moments/x.png"].map(OsString::from).to_vec())
        );
        // E4: no window bounds (Zoom, Slack, Mail...) means no picture, not the main display.
        assert_eq!(screenshot_args(None, png), None);
        assert_eq!(
            screenshot_args(Some(Bounds { x: -1440, y: 0, w: 1440, h: 900 }), png).unwrap()[2],
            OsString::from("-1440,0,1440,900")
        );
    }

    #[test]
    fn without_bounds_no_screenshot_is_taken_and_nothing_is_created() {
        let dir = std::env::temp_dir().join(format!("muninn-e4-{}", std::process::id()));
        let moments = dir.join("Moments");
        let started = chrono::Utc::now().fixed_offset();
        assert_eq!(take_screenshot(&moments, "Zoom call", started, None), None);
        assert!(!moments.exists());
    }

    #[cfg(unix)]
    #[test]
    fn a_command_that_hangs_is_killed_at_the_timeout() {
        let t = Instant::now();
        let err = run_with_timeout("/bin/sleep", &["30".into()], Duration::from_millis(200)).unwrap_err();
        assert!(err.to_string().contains("timed out"), "{err}");
        assert!(t.elapsed() < Duration::from_secs(5));
        assert_eq!(run_with_timeout("/bin/echo", &["hi".into()], Duration::from_secs(5)).unwrap(), "hi\n");
        assert!(run_with_timeout("/usr/bin/false", &[], Duration::from_secs(5)).is_err());
        assert!(run_with_timeout("/no/such/tool", &[], Duration::from_secs(1)).is_err());
    }

    #[test]
    fn the_title_is_the_tab_then_the_app_then_moment() {
        let ctx = |title: Option<&str>, app: Option<&str>| Context {
            title: title.map(str::to_owned),
            app: app.map(str::to_owned),
            ..Context::default()
        };
        assert_eq!(moment_title(&ctx(Some("  Karpathy:  state of GPT "), Some("Safari"))), "Karpathy: state of GPT");
        assert_eq!(moment_title(&ctx(None, Some("Slack"))), "Slack");
        assert_eq!(moment_title(&ctx(Some(""), None)), "Moment");
        assert_eq!(moment_title(&ctx(None, None)), "Moment");
        // Only punctuation would make a nameless file: fall back.
        assert_eq!(moment_title(&ctx(Some("???"), None)), "Moment");
    }

    #[test]
    fn a_stem_is_free_of_both_the_note_and_the_picture() {
        let dir = temp_dir("stem");
        assert_eq!(free_stem(&dir, "2026-11-19 1100 X"), "2026-11-19 1100 X");
        std::fs::write(dir.join("2026-11-19 1100 X.png"), "x").unwrap();
        assert_eq!(free_stem(&dir, "2026-11-19 1100 X"), "2026-11-19 1100 X 2");
        std::fs::write(dir.join("2026-11-19 1100 X 2.md"), "x").unwrap();
        assert_eq!(free_stem(&dir, "2026-11-19 1100 X"), "2026-11-19 1100 X 3");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn the_dumped_wav_is_16k_mono_and_readable() {
        let dir = temp_dir("wav");
        let path = dir.join("m_moment.wav");
        let samples: Vec<i16> = (0..32_000).map(|i| (i % 1000) as i16).collect();
        write_wav(&path, &samples).unwrap();
        let reader = hound::WavReader::open(&path).unwrap();
        let spec = reader.spec();
        assert_eq!((spec.channels, spec.sample_rate, spec.bits_per_sample), (1, 16_000, 16));
        assert_eq!(reader.duration(), 32_000);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn base64_matches_the_standard_vectors() {
        for (input, want) in [("", ""), ("f", "Zg=="), ("fo", "Zm8="), ("foo", "Zm9v"), ("foob", "Zm9vYg=="), ("fooba", "Zm9vYmE="), ("foobar", "Zm9vYmFy")] {
            assert_eq!(base64(input.as_bytes()), want);
        }
        assert_eq!(base64(&[0xFF, 0xFE, 0xFD, 0x00]), "//79AA==");
    }

    #[test]
    fn the_embedded_picture_is_found_and_paths_are_refused() {
        assert_eq!(embedded_png("# T\n\n![[2026 X.png]]\n\ntext").as_deref(), Some("2026 X.png"));
        assert_eq!(embedded_png("no embed"), None);
        assert_eq!(embedded_png("![[../../etc/passwd.png]]"), None);
        assert_eq!(embedded_png("![[note.md]]"), None);
    }

    /// A notes folder with a moment (note + picture), a meeting note, and a raw folder.
    fn vault() -> (PathBuf, PathBuf, PathBuf, PathBuf, PathBuf) {
        let root = temp_dir("vault");
        let notes = root.join("notes");
        let raw = root.join("raw");
        std::fs::create_dir_all(notes.join("Moments")).unwrap();
        std::fs::create_dir_all(&raw).unwrap();
        let note = notes.join("Moments/2026-11-19 1100 X.md");
        std::fs::write(&note, "---\nx: 1\n---\n\n# X\n\n![[2026-11-19 1100 X.png]]\n\nNema govora.\n").unwrap();
        std::fs::write(notes.join("Moments/2026-11-19 1100 X.png"), "png").unwrap();
        let wav = raw.join("2026-11-19_1100_moment.wav");
        std::fs::write(&wav, "wav").unwrap();
        (root, notes, raw, note, wav)
    }

    #[test]
    fn a_moment_owns_its_note_picture_and_audio() {
        let (root, notes, raw, note, wav) = vault();
        let files = moment_files(&notes, &raw, &note, Some(&wav)).unwrap();
        let names: Vec<String> = files.iter().map(|f| f.file_name().unwrap().to_string_lossy().into_owned()).collect();
        assert_eq!(names, ["2026-11-19 1100 X.md", "2026-11-19 1100 X.png", "2026-11-19_1100_moment.wav"]);
        // Without a wav path only the note and its picture.
        assert_eq!(moment_files(&notes, &raw, &note, None).unwrap().len(), 2);
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn delete_refuses_anything_outside_the_moments_and_raw_folders() {
        let (root, notes, raw, note, wav) = vault();
        // A meeting note in the notes folder itself, an idea, a file elsewhere, a `..` escape.
        let meeting = notes.join("2026-11-19 0900 Sastanak.md");
        std::fs::write(&meeting, "x").unwrap();
        std::fs::create_dir_all(notes.join("Ideas")).unwrap();
        let idea = notes.join("Ideas/i.md");
        std::fs::write(&idea, "x").unwrap();
        let stray = root.join("stray.md");
        std::fs::write(&stray, "x").unwrap();
        let sneaky = notes.join("Moments/../2026-11-19 0900 Sastanak.md");
        for bad in [&meeting, &idea, &stray, &sneaky] {
            assert!(matches!(moment_files(&notes, &raw, bad, None), Err(AppError::Note { .. })), "{}", bad.display());
        }
        // A picture is not a note.
        assert!(moment_files(&notes, &raw, &notes.join("Moments/2026-11-19 1100 X.png"), None).is_err());
        // The audio must be a _moment.wav directly in the raw folder.
        let me = raw.join("2026-11-19_1100_me.wav");
        std::fs::write(&me, "x").unwrap();
        let elsewhere = root.join("x_moment.wav");
        std::fs::write(&elsewhere, "x").unwrap();
        for bad in [&me, &elsewhere, &stray] {
            assert!(moment_files(&notes, &raw, &note, Some(bad)).is_err(), "{}", bad.display());
        }
        // Nothing was deleted by any of the refusals (this function never deletes).
        assert!(meeting.exists() && idea.exists() && stray.exists() && wav.exists() && note.exists());
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn a_note_without_an_embed_never_takes_a_picture_that_only_shares_its_stem() {
        // E8: moment 1 has no picture; moment 2 (`X 2.md`) embeds `X.png`.
        let (root, notes, raw, note, _wav) = vault();
        std::fs::write(&note, "# X\n\nNema govora.\n").unwrap();
        let files = moment_files(&notes, &raw, &note, None).unwrap();
        assert_eq!(files, vec![note.canonicalize().unwrap()]);
        assert!(notes.join("Moments/2026-11-19 1100 X.png").exists());
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn a_note_that_embeds_a_picture_with_another_stem_still_deletes_it() {
        let (root, notes, raw, note, _wav) = vault();
        std::fs::write(&note, "# X\n\n![[other.png]]\n").unwrap();
        std::fs::write(notes.join("Moments/other.png"), "p").unwrap();
        let files = moment_files(&notes, &raw, &note, None).unwrap();
        assert!(files.iter().any(|f| f.ends_with("other.png")));
        std::fs::remove_dir_all(&root).unwrap();
    }
}
