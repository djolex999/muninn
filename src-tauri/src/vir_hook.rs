//! The optional Vir hand-over (M12). After a note is written, Muninn runs the user's command
//! template (default `vir ingest --source muninn {file}`) on a background thread. Vir is never in
//! the critical path: everything here runs off the pipeline thread, panics are contained, and a
//! failure goes to the retry queue in `vir_store`. No Vir code lives here, only a command call.
//!
//! A bundled GUI app has a minimal PATH, and `vir` is an npm CLI whose launcher needs `node`, so
//! both are looked up once through the user's login shell and the shell's PATH is handed to the
//! child. The command itself never runs through a shell: the template is split into arguments
//! here and `{file}` is substituted per argument.
//!
//! The real `vir` command line was NEVER checked while building this: the default template is a
//! guess, which is why it is a setting.

use std::io::Read;
#[cfg(unix)]
use std::os::unix::fs::PermissionsExt;
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{mpsc, Mutex};
use std::time::{Duration, Instant};

use rusqlite::Connection;
use serde::{Deserialize, Serialize};
use specta::Type;
use tauri::{AppHandle, Manager, State};
use tauri_specta::Event;

use crate::detect::{PromptKind, PromptSpec};
use crate::error::AppError;
use crate::settings::{Summarizer, VirSend};
use crate::state::AppState;
use crate::{index, prompt, vir_store};

pub const DEFAULT_COMMAND: &str = "vir ingest --source muninn {file}";
/// A hand-over that runs longer than this is killed and queued.
const RUN_TIMEOUT: Duration = Duration::from_secs(60);
/// Looking up `vir` and `PATH` through the login shell.
const DETECT_TIMEOUT: Duration = Duration::from_secs(10);
/// The startup retry waits this long so launch stays quick.
const STARTUP_RETRY_DELAY: Duration = Duration::from_secs(30);
const ERROR_TEXT_CHARS: usize = 500;
// The login-shell lookup runs on unix only; the parser stays tested everywhere.
#[cfg_attr(not(unix), allow(dead_code))]
const VIR_MARK: &str = "__MUNINN_VIR__";
#[cfg_attr(not(unix), allow(dead_code))]
const PATH_MARK: &str = "__MUNINN_PATH__";
#[cfg(unix)]
const DETECT_SCRIPT: &str =
    r#"printf '__MUNINN_VIR__%s\n__MUNINN_PATH__%s\n' "$(command -v vir)" "$PATH""#;

// ---------- detection ----------

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Detected {
    /// Absolute path of `vir` as the login shell resolves it.
    pub vir: Option<PathBuf>,
    /// The login shell's PATH, handed to the child so `#!/usr/bin/env node` works.
    pub path: Option<String>,
}

/// Reads only the marked lines: rc files may print anything. The marker is searched inside the
/// line, so output that had no trailing newline before ours does not hide it. `command -v` can
/// also print an alias or function text, so only an absolute path counts as `vir`.
#[cfg_attr(not(unix), allow(dead_code))]
pub fn parse_login_shell_output(out: &str) -> Detected {
    let marked = |mark: &str| {
        out.lines()
            .find_map(|l| l.find(mark).map(|at| l[at + mark.len()..].trim().to_owned()))
            .filter(|v| !v.is_empty())
    };
    Detected {
        vir: marked(VIR_MARK).filter(|v| v.starts_with('/')).map(PathBuf::from),
        path: marked(PATH_MARK),
    }
}

/// Runs `zsh -lic` once (about half a second) with a timeout. A hang, a missing shell or an
/// error gives an empty result: detection failing must never be more than "not found".
#[cfg(unix)]
pub fn detect_login_shell(timeout: Duration) -> Detected {
    let args = ["-lic".to_owned(), DETECT_SCRIPT.to_owned()];
    match exec(Path::new("/bin/zsh"), &args, None, timeout) {
        Ok(out) => parse_login_shell_output(&out.stdout),
        Err(e) => {
            eprintln!("vir: login shell lookup failed: {e}");
            Detected::default()
        }
    }
}

/// No login-shell lookup off Unix: `vir` is reported as not found, so the hand-over stays off.
#[cfg(not(unix))]
pub fn detect_login_shell(_timeout: Duration) -> Detected {
    Detected::default()
}

// ---------- command building ----------

/// Splits a template into arguments: whitespace separates, single or double quotes group. No
/// escapes, no expansion: nothing here is ever given to a shell.
pub fn split_template(template: &str) -> Result<Vec<String>, String> {
    let mut args = Vec::new();
    let mut cur = String::new();
    let mut in_word = false;
    let mut quote: Option<char> = None;
    for c in template.chars() {
        match (quote, c) {
            (Some(q), c) if c == q => quote = None,
            (Some(_), c) => cur.push(c),
            (None, '\'' | '"') => {
                quote = Some(c);
                in_word = true;
            }
            (None, c) if c.is_whitespace() => {
                if in_word {
                    args.push(std::mem::take(&mut cur));
                    in_word = false;
                }
            }
            (None, c) => {
                cur.push(c);
                in_word = true;
            }
        }
    }
    if quote.is_some() {
        return Err("the command has an unclosed quote".to_owned());
    }
    if in_word {
        args.push(cur);
    }
    Ok(args)
}

/// What Settings checks: a usable first word and a `{file}` somewhere.
pub fn check_template(template: &str) -> Result<(), String> {
    let words = split_template(template)?;
    match words.first() {
        None => Err("the Vir command must not be empty".to_owned()),
        Some(first) if first.trim().is_empty() => {
            Err("the Vir command must start with a program name".to_owned())
        }
        Some(_) if !template.contains("{file}") => {
            Err("the Vir command must contain {file}, where the note's path goes".to_owned())
        }
        Some(_) => Ok(()),
    }
}

#[cfg(unix)]
fn is_executable_file(p: &Path) -> bool {
    std::fs::metadata(p).is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
}

#[cfg(not(unix))]
fn is_executable_file(p: &Path) -> bool {
    std::fs::metadata(p).is_ok_and(|m| m.is_file())
}

fn find_in_path(word: &str, path: &str) -> Option<PathBuf> {
    path.split(':')
        .filter(|d| !d.is_empty())
        .map(|d| Path::new(d).join(word))
        .find(|c| is_executable_file(c))
}

/// Turns the template into a program and its arguments. Bare `vir` is the detected absolute
/// path; any other bare word is looked up in the detected PATH; an absolute path is used as is.
pub fn build_command(
    template: &str,
    file: &Path,
    detected: &Detected,
) -> Result<(PathBuf, Vec<String>), AppError> {
    let err = |message: String| AppError::Settings { message };
    let words = split_template(template).map_err(err)?;
    let Some((first, rest)) = words.split_first() else {
        return Err(err("the Vir command is empty".to_owned()));
    };
    let program = if first.starts_with('/') {
        PathBuf::from(first)
    } else if first.contains('/') {
        return Err(err(format!("\"{first}\" is not an absolute path or a bare program name")));
    } else {
        let search = detected
            .path
            .clone()
            .or_else(|| std::env::var("PATH").ok())
            .unwrap_or_default();
        let found = if first == "vir" {
            detected.vir.clone().or_else(|| find_in_path(first, &search))
        } else {
            find_in_path(first, &search)
        };
        found.ok_or_else(|| {
            err(format!(
                "\"{first}\" was not found on your shell's PATH; install it or put its full path in the command"
            ))
        })?
    };
    let file_text = file.to_string_lossy();
    let args = rest.iter().map(|a| a.replace("{file}", &file_text)).collect();
    Ok((program, args))
}

// ---------- running ----------

struct Captured {
    stdout: String,
    stderr: String,
}

fn last_chars(s: &str, n: usize) -> String {
    let count = s.chars().count();
    s.chars().skip(count.saturating_sub(n)).collect()
}

/// The last 500 characters of stderr, else of stdout.
fn error_text(out: &Captured) -> String {
    let pick = if out.stderr.trim().is_empty() { &out.stdout } else { &out.stderr };
    last_chars(pick.trim(), ERROR_TEXT_CHARS)
}

fn drain(mut pipe: impl Read + std::marker::Send + 'static) -> mpsc::Receiver<String> {
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        let mut buf = Vec::new();
        let _ = pipe.read_to_end(&mut buf);
        let _ = tx.send(String::from_utf8_lossy(&buf).into_owned());
    });
    rx
}

struct Exited {
    code: Option<i32>,
    out: Captured,
}

/// Spawns without a shell, stdin null, output captured on reader threads (a full pipe cannot
/// stall the child), killed after `timeout`. A grandchild that keeps a pipe open cannot hold us
/// up: the readers are given 2 s after the exit and then abandoned.
#[cfg(unix)]
fn exec(
    program: &Path,
    args: &[String],
    path_env: Option<&str>,
    timeout: Duration,
) -> Result<Captured, String> {
    let exited = exec_status(program, args, path_env, timeout)?;
    Ok(exited.out)
}

fn exec_status(
    program: &Path,
    args: &[String],
    path_env: Option<&str>,
    timeout: Duration,
) -> Result<Exited, String> {
    let mut cmd = Command::new(program);
    cmd.args(args).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped());
    if let Some(p) = path_env {
        cmd.env("PATH", p);
    }
    let mut child = cmd
        .spawn()
        .map_err(|e| format!("could not start {}: {e}", program.display()))?;
    let stdout = child.stdout.take().map(drain);
    let stderr = child.stderr.take().map(drain);
    let deadline = Instant::now() + timeout;
    let status = loop {
        match child.try_wait() {
            Ok(Some(s)) => break s,
            Ok(None) if Instant::now() >= deadline => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(format!("timed out after {} s", timeout.as_secs().max(1)));
            }
            Ok(None) => std::thread::sleep(Duration::from_millis(20)),
            Err(e) => return Err(format!("could not wait for {}: {e}", program.display())),
        }
    };
    let grab = |rx: Option<mpsc::Receiver<String>>| {
        rx.and_then(|r| r.recv_timeout(Duration::from_secs(2)).ok()).unwrap_or_default()
    };
    Ok(Exited {
        code: status.code(),
        out: Captured { stdout: grab(stdout), stderr: grab(stderr) },
    })
}

/// Runs the template for one file and returns its stdout. A non-zero exit is an error carrying
/// the captured text.
fn run_captured(
    template: &str,
    file: &Path,
    detected: &Detected,
    timeout: Duration,
) -> Result<String, String> {
    let (program, args) = build_command(template, file, detected).map_err(|e| e.to_string())?;
    let exited = exec_status(&program, &args, detected.path.as_deref(), timeout)?;
    if exited.code == Some(0) {
        return Ok(exited.out.stdout);
    }
    let text = error_text(&exited.out);
    Err(match (exited.code, text.is_empty()) {
        (_, false) => text,
        (Some(code), true) => format!("exited with status {code}"),
        (None, true) => "was stopped by a signal".to_owned(),
    })
}

pub fn run(template: &str, file: &Path, detected: &Detected, timeout: Duration) -> Result<(), String> {
    run_captured(template, file, detected, timeout).map(|_| ())
}

// ---------- policy ----------

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Send {
    Yes,
    No,
    Ask,
}

/// Which notes go. Moments and unknown kinds never go in the two "only" modes.
pub fn should_send(kind: &str, mode: VirSend) -> Send {
    let known = matches!(kind, "meeting" | "idea" | "moment");
    match mode {
        VirSend::Everything if known => Send::Yes,
        VirSend::Everything => Send::No,
        VirSend::MeetingsOnly if kind == "meeting" => Send::Yes,
        VirSend::IdeasOnly if kind == "idea" => Send::Yes,
        VirSend::MeetingsOnly | VirSend::IdeasOnly => Send::No,
        VirSend::Ask => Send::Ask,
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NoteRef {
    pub path: String,
    pub kind: String,
    pub title: String,
}

#[derive(Debug, Clone, Copy)]
pub struct Policy {
    pub enabled: Option<bool>,
    pub send: VirSend,
    /// The command's program can be found (see `build_command`).
    pub resolvable: bool,
}

/// Disabled or unresolvable does nothing at all (not even a queue entry).
pub fn decide(policy: &Policy, kind: &str) -> Send {
    if policy.enabled != Some(true) || !policy.resolvable {
        return Send::No;
    }
    should_send(kind, policy.send)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HookOutcome {
    Skipped,
    Asked,
    Sent,
    Queued,
}

fn now_ts() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| i64::try_from(d.as_secs()).unwrap_or(i64::MAX))
}

/// A runner that panics is an error like any other, never an unwinding hook.
fn call_runner(run: &dyn Fn(&NoteRef) -> Result<(), String>, note: &NoteRef) -> Result<(), String> {
    catch_unwind(AssertUnwindSafe(|| run(note))).unwrap_or_else(|_| Err("the hand-over panicked".to_owned()))
}

fn log_store<T>(what: &str, r: Result<T, AppError>) {
    if let Err(e) = r {
        eprintln!("vir: {what}: {e}");
    }
}

/// Hands one note over now: success clears it from the queue and records the sync (then the
/// queue gets one pass), failure queues it with the error text. Store errors are only logged.
pub fn send_and_record(
    conn: &Connection,
    note: &NoteRef,
    now: i64,
    run: &dyn Fn(&NoteRef) -> Result<(), String>,
) -> HookOutcome {
    match call_runner(run, note) {
        Ok(()) => {
            log_store("remove from queue", vir_store::remove(conn, &note.path));
            log_store("record sync", vir_store::record_success(conn, &note.title, now));
            retry_queue(conn, now, run);
            HookOutcome::Sent
        }
        Err(e) => {
            eprintln!("vir: could not hand over {}: {e}", note.path);
            log_store("queue", vir_store::enqueue(conn, &note.path, &note.kind, &note.title, &e, now));
            HookOutcome::Queued
        }
    }
}

/// The hook for one new note. `run` and `ask` are injected: production passes the real command
/// and the prompt window, tests pass fakes.
pub fn after_note_with(
    policy: &Policy,
    note: &NoteRef,
    conn: &Connection,
    now: i64,
    run: &dyn Fn(&NoteRef) -> Result<(), String>,
    ask: &dyn Fn(&NoteRef),
) -> HookOutcome {
    match decide(policy, &note.kind) {
        Send::No => HookOutcome::Skipped,
        Send::Ask => {
            ask(note);
            HookOutcome::Asked
        }
        Send::Yes => send_and_record(conn, note, now, run),
    }
}

/// The hook for a note the user edited (project, title): the same rules as for a new note. After a
/// rename a retry that waits under the old path first moves to the new one, whatever the policy
/// says now: that hand-over was already allowed, and the old file is gone.
pub fn after_change_with(
    policy: &Policy,
    note: &NoteRef,
    moved_from: Option<&str>,
    conn: &Connection,
    now: i64,
    run: &dyn Fn(&NoteRef) -> Result<(), String>,
    ask: &dyn Fn(&NoteRef),
) -> HookOutcome {
    if let Some(old) = moved_from {
        log_store("move in queue", vir_store::move_path(conn, old, &note.path, &note.title));
    }
    after_note_with(policy, note, conn, now, run, ask)
}

/// Runs every queued item once, oldest first, in order. A successful one leaves the queue and
/// counts as a sync; a failed one stays with one more attempt; a file that is gone is dropped.
/// Returns `(sent, failed)`. Never recurses: one pass per trigger.
pub fn retry_queue(
    conn: &Connection,
    now: i64,
    run: &dyn Fn(&NoteRef) -> Result<(), String>,
) -> (u32, u32) {
    let items = match vir_store::list_due(conn) {
        Ok(items) => items,
        Err(e) => {
            eprintln!("vir: {e}");
            return (0, 0);
        }
    };
    let (mut sent, mut failed) = (0, 0);
    for item in items {
        if !Path::new(&item.path).exists() {
            eprintln!("vir: {} no longer exists; dropped from the queue", item.path);
            log_store("remove from queue", vir_store::remove(conn, &item.path));
            continue;
        }
        let note = NoteRef { path: item.path.clone(), kind: item.kind.clone(), title: item.title.clone() };
        match call_runner(run, &note) {
            Ok(()) => {
                sent += 1;
                log_store("remove from queue", vir_store::remove(conn, &item.path));
                log_store("record sync", vir_store::record_success(conn, &item.title, now));
            }
            Err(e) => {
                failed += 1;
                log_store(
                    "queue",
                    vir_store::enqueue(conn, &item.path, &item.kind, &item.title, &e, now),
                );
            }
        }
    }
    (sent, failed)
}

// ---------- app state, status and events ----------

#[derive(Default)]
pub struct VirState {
    detected: Mutex<Detected>,
    /// Hand-overs and retries that are queued up or running.
    in_flight: AtomicU32,
    /// One hand-over at a time: two `vir ingest` runs never overlap.
    gate: Mutex<()>,
}

impl VirState {
    fn detected(&self) -> Detected {
        self.detected.lock().unwrap_or_else(std::sync::PoisonError::into_inner).clone()
    }

    fn set_detected(&self, d: Detected) {
        *self.detected.lock().unwrap_or_else(std::sync::PoisonError::into_inner) = d;
    }

    fn is_busy(&self) -> bool {
        self.in_flight.load(Ordering::SeqCst) > 0
    }
}

/// Counts a hand-over as busy until dropped, and tells the Settings page both ways.
struct BusyGuard<'a> {
    app: &'a AppHandle,
    state: &'a VirState,
}

impl<'a> BusyGuard<'a> {
    fn new(app: &'a AppHandle, state: &'a VirState) -> Self {
        state.in_flight.fetch_add(1, Ordering::SeqCst);
        emit_changed(app);
        Self { app, state }
    }
}

impl Drop for BusyGuard<'_> {
    fn drop(&mut self) {
        self.state.in_flight.fetch_sub(1, Ordering::SeqCst);
        emit_changed(self.app);
    }
}

/// The Settings page refetches `vir_status` when this fires.
#[derive(Debug, Clone, Serialize, Deserialize, Type, Event)]
pub struct VirChanged {
    pub busy: bool,
}

fn emit_changed(app: &AppHandle) {
    let busy = app.try_state::<AppState>().is_some_and(|s| s.vir.is_busy());
    let _ = VirChanged { busy }.emit(app);
}

#[derive(Debug, Clone, Serialize, Type)]
pub struct VirStatus {
    /// `vir` was found through the login shell.
    pub detected: bool,
    pub vir_path: Option<String>,
    /// The user's switch (`vir_enabled == Some(true)`).
    pub enabled: bool,
    /// The saved command's program resolves, so a hand-over could start.
    pub command_resolves: bool,
    /// Unix seconds. `u32` (good until 2106) because specta refuses to export `i64`.
    pub last_sync_ts: Option<u32>,
    pub last_sync_title: Option<String>,
    pub queued: u32,
    pub last_error: Option<String>,
    pub busy: bool,
}

fn status_of(app: &AppHandle) -> VirStatus {
    let state = app.state::<AppState>();
    let settings = state.settings_snapshot();
    let detected = state.vir.detected();
    let stored = index::db_path(app)
        .and_then(|db| vir_store::open(&db))
        .and_then(|conn| vir_store::status(&conn))
        .unwrap_or_else(|e| {
            eprintln!("vir: {e}");
            vir_store::StoreStatus::default()
        });
    VirStatus {
        detected: detected.vir.is_some(),
        vir_path: detected.vir.as_ref().map(|p| p.to_string_lossy().into_owned()),
        enabled: settings.vir_enabled == Some(true),
        command_resolves: build_command(&settings.vir_command, Path::new("/x"), &detected).is_ok(),
        last_sync_ts: stored.last_ok_ts.and_then(|t| u32::try_from(t).ok()),
        last_sync_title: stored.last_ok_title,
        queued: stored.queued,
        last_error: stored.last_error,
        busy: state.vir.is_busy(),
    }
}

fn open_store(app: &AppHandle) -> Result<Connection, AppError> {
    vir_store::open(&index::db_path(app)?)
}

/// The runner for the current settings: the real command, 60 s.
fn real_runner(app: &AppHandle) -> impl Fn(&NoteRef) -> Result<(), String> {
    let state = app.state::<AppState>();
    let template = state.settings_snapshot().vir_command;
    let detected = state.vir.detected();
    move |note: &NoteRef| run(&template, Path::new(&note.path), &detected, RUN_TIMEOUT)
}

fn current_policy(app: &AppHandle, probe: &Path) -> Policy {
    let state = app.state::<AppState>();
    let settings = state.settings_snapshot();
    Policy {
        enabled: settings.vir_enabled,
        send: settings.vir_send,
        resolvable: build_command(&settings.vir_command, probe, &state.vir.detected()).is_ok(),
    }
}

/// Runs `f`, logging a panic instead of letting it escape the thread.
fn contained(what: &str, f: impl FnOnce()) {
    if catch_unwind(AssertUnwindSafe(f)).is_err() {
        eprintln!("vir: {what} panicked");
    }
}

fn spawn_named(name: &str, f: impl FnOnce() + std::marker::Send + 'static) {
    let inner = name.to_owned();
    if let Err(e) = std::thread::Builder::new().name(name.to_owned()).spawn(move || contained(&inner, f)) {
        eprintln!("vir: could not start the {name} thread: {e}");
    }
}

/// Called by the pipeline after `Done` is emitted. Returns at once; never fails, never panics.
pub fn after_note(app: &AppHandle, path: &Path, kind: &str, title: &str) {
    let app = app.clone();
    let note = NoteRef {
        path: path.to_string_lossy().into_owned(),
        kind: kind.to_owned(),
        title: title.to_owned(),
    };
    spawn_named("vir-hook", move || hook(&app, &note, None));
}

/// Called after the user edited a finished note; `moved_from` is its old path after a rename.
/// Returns at once; never fails, never panics.
pub fn after_change(app: &AppHandle, note: NoteRef, moved_from: Option<&Path>) {
    let app = app.clone();
    let moved_from = moved_from.map(|p| p.to_string_lossy().into_owned());
    spawn_named("vir-hook", move || hook(&app, &note, moved_from.as_deref()));
}

fn hook(app: &AppHandle, note: &NoteRef, moved_from: Option<&str>) {
    let policy = current_policy(app, Path::new(&note.path));
    // Decided before the database is touched: a disabled Vir leaves no trace. (A rename only
    // updates a row that is already queued.)
    if decide(&policy, &note.kind) == Send::No && moved_from.is_none() {
        return;
    }
    let state = app.state::<AppState>();
    let _busy = BusyGuard::new(app, &state.vir);
    let _gate = state.vir.gate.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    let conn = match open_store(app) {
        Ok(c) => c,
        Err(e) => {
            eprintln!("vir: {e}");
            return;
        }
    };
    after_change_with(&policy, note, moved_from, &conn, now_ts(), &real_runner(app), &|n| ask(app, n));
}

/// The question is a system notification, so on a shared screen anyone can read it: a title Huginn
/// made from what was said stays out of it. So does one whose note cannot be read.
fn ask_title(note: &NoteRef) -> String {
    let own_title = crate::notes::read_note(Path::new(&note.path)).is_ok_and(|n| n.meta.title_by.is_none());
    if own_title { format!("Send {} to Vir?", note.title) } else { "Send this note to Vir?".to_owned() }
}

fn ask(app: &AppHandle, note: &NoteRef) {
    prompt::show(
        app,
        PromptSpec {
            kind: PromptKind::VirAsk,
            title: ask_title(note),
            body: "The note is already saved in Muninn.".to_owned(),
            event_title: None,
            source: "vir".to_owned(),
            vir_note: Some(note.clone()),
        },
    );
}

/// The "Send" answer of the Vir prompt: hands the note over (and queues it on failure).
pub fn send_after_ask(app: &AppHandle, note: NoteRef) {
    let app = app.clone();
    spawn_named("vir-hook", move || deliver(&app, &note));
}

fn deliver(app: &AppHandle, note: &NoteRef) {
    let state = app.state::<AppState>();
    let _busy = BusyGuard::new(app, &state.vir);
    let _gate = state.vir.gate.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    let conn = match open_store(app) {
        Ok(c) => c,
        Err(e) => {
            eprintln!("vir: {e}");
            return;
        }
    };
    send_and_record(&conn, note, now_ts(), &real_runner(app));
}

/// One pass over the queue, serialized with other hand-overs.
fn retry_all(app: &AppHandle) {
    let state = app.state::<AppState>();
    let _busy = BusyGuard::new(app, &state.vir);
    let _gate = state.vir.gate.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    match open_store(app) {
        Ok(conn) => {
            retry_queue(&conn, now_ts(), &real_runner(app));
        }
        Err(e) => eprintln!("vir: {e}"),
    }
}

/// Startup: detect through the login shell, switch Vir on if the user has not decided and it was
/// found, then retry the queue once after a delay. All on one background thread.
pub fn start(app: &AppHandle) {
    let app = app.clone();
    spawn_named("vir-start", move || {
        refresh_detection(&app);
        std::thread::sleep(STARTUP_RETRY_DELAY);
        let state = app.state::<AppState>();
        let policy = current_policy(&app, Path::new("/x"));
        if policy.enabled == Some(true) && policy.resolvable && !state.vir.is_busy() {
            retry_all(&app);
        }
    });
}

/// Vir is switched on by itself only when the user has not decided AND summaries run on Claude.
/// Ollama mode promises that nothing leaves the machine, and what `vir ingest` does with a
/// transcript is unknown, so there the user has to turn Vir on in Settings.
fn should_auto_enable(vir_enabled: Option<bool>, summarizer: Summarizer) -> bool {
    vir_enabled.is_none() && summarizer == Summarizer::Claude
}

/// Re-runs the login-shell lookup, caches it, and auto-enables Vir when the user has not decided
/// (`None`) and `vir` was found. An explicit choice is never overridden.
fn refresh_detection(app: &AppHandle) {
    let state = app.state::<AppState>();
    let detected = detect_login_shell(DETECT_TIMEOUT);
    state.vir.set_detected(detected.clone());
    if detected.vir.is_some() {
        let mut settings = state.settings.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        if should_auto_enable(settings.vir_enabled, settings.summarizer) {
            let mut next = settings.clone();
            next.vir_enabled = Some(true);
            match next.save(app) {
                Ok(()) => *settings = next,
                Err(e) => eprintln!("vir: could not save the auto-enabled setting: {e}"),
            }
        }
    }
    emit_changed(app);
}

// ---------- commands ----------

#[tauri::command]
#[specta::specta]
pub fn vir_status(app: AppHandle) -> VirStatus {
    status_of(&app)
}

/// Re-runs the detection (a login shell, up to 10 s) and returns the new status.
#[tauri::command]
#[specta::specta]
pub async fn vir_detect(app: AppHandle) -> Result<VirStatus, AppError> {
    tauri::async_runtime::spawn_blocking(move || {
        refresh_detection(&app);
        status_of(&app)
    })
    .await
    .map_err(|e| AppError::Internal { message: format!("vir detect: {e}") })
}

/// Runs every queued item once, in the background. Does nothing while a hand-over is running.
#[tauri::command]
#[specta::specta]
pub fn vir_retry_now(app: AppHandle, state: State<'_, AppState>) {
    if state.vir.is_busy() {
        return;
    }
    spawn_named("vir-retry", move || retry_all(&app));
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::index::tests::temp_dir;

    #[test]
    fn vir_is_never_switched_on_by_itself_in_ollama_mode() {
        // E5
        assert!(should_auto_enable(None, Summarizer::Claude));
        assert!(!should_auto_enable(None, Summarizer::Ollama));
        // An explicit choice is never overridden, either way.
        assert!(!should_auto_enable(Some(false), Summarizer::Claude));
        assert!(!should_auto_enable(Some(true), Summarizer::Claude));
    }
    use std::cell::{Cell, RefCell};

    // ----- parse_login_shell_output -----

    #[test]
    fn parses_a_clean_output() {
        let d = parse_login_shell_output(
            "__MUNINN_VIR__/Users/me/.nvm/versions/node/v22/bin/vir\n__MUNINN_PATH__/a/bin:/b/bin\n",
        );
        assert_eq!(d.vir, Some(PathBuf::from("/Users/me/.nvm/versions/node/v22/bin/vir")));
        assert_eq!(d.path.as_deref(), Some("/a/bin:/b/bin"));
    }

    #[test]
    fn rc_file_noise_before_and_after_is_ignored() {
        let out = "Last login: today\nwelcome to zsh\n__MUNINN_VIR__/opt/homebrew/bin/vir\n\
                   __MUNINN_PATH__/opt/homebrew/bin:/usr/bin\nnvm: something\n";
        let d = parse_login_shell_output(out);
        assert_eq!(d.vir, Some(PathBuf::from("/opt/homebrew/bin/vir")));
        assert_eq!(d.path.as_deref(), Some("/opt/homebrew/bin:/usr/bin"));
    }

    #[test]
    fn noise_without_a_newline_does_not_hide_the_marker() {
        let d = parse_login_shell_output("prompt> __MUNINN_VIR__/x/vir\n__MUNINN_PATH__/x\n");
        assert_eq!(d.vir, Some(PathBuf::from("/x/vir")));
    }

    #[test]
    fn vir_missing_still_gives_the_path() {
        let d = parse_login_shell_output("__MUNINN_VIR__\n__MUNINN_PATH__/usr/bin:/bin\n");
        assert_eq!(d.vir, None);
        assert_eq!(d.path.as_deref(), Some("/usr/bin:/bin"));
    }

    #[test]
    fn an_alias_is_not_a_path() {
        let d = parse_login_shell_output("__MUNINN_VIR__alias vir=foo\n__MUNINN_PATH__/bin\n");
        assert_eq!(d.vir, None);
    }

    #[test]
    fn empty_output_finds_nothing() {
        assert_eq!(parse_login_shell_output(""), Detected::default());
        assert_eq!(parse_login_shell_output("only noise\n"), Detected::default());
    }

    #[test]
    fn a_path_with_spaces_is_kept_whole() {
        let d = parse_login_shell_output(
            "__MUNINN_VIR__/Users/me/My Tools/bin/vir\n__MUNINN_PATH__/Users/me/My Tools/bin:/usr/bin\n",
        );
        assert_eq!(d.vir, Some(PathBuf::from("/Users/me/My Tools/bin/vir")));
        assert_eq!(d.path.as_deref(), Some("/Users/me/My Tools/bin:/usr/bin"));
    }

    // ----- build_command -----

    fn detected() -> Detected {
        Detected { vir: Some(PathBuf::from("/opt/x/bin/vir")), path: Some("/usr/bin:/bin".to_owned()) }
    }

    #[test]
    fn bare_vir_becomes_the_detected_path() {
        let (prog, args) =
            build_command(DEFAULT_COMMAND, Path::new("/n/a.md"), &detected()).unwrap();
        assert_eq!(prog, PathBuf::from("/opt/x/bin/vir"));
        assert_eq!(args, ["ingest", "--source", "muninn", "/n/a.md"]);
    }

    #[cfg(unix)]
    #[test]
    fn another_bare_word_is_found_in_the_detected_path() {
        let (prog, args) = build_command("echo {file}", Path::new("/n/a.md"), &detected()).unwrap();
        assert!(prog == Path::new("/bin/echo") || prog == Path::new("/usr/bin/echo"), "{prog:?}");
        assert_eq!(args, ["/n/a.md"]);
    }

    #[test]
    fn an_absolute_path_is_used_as_is() {
        let (prog, _) = build_command("/nope/not/here {file}", Path::new("/n/a.md"), &detected()).unwrap();
        assert_eq!(prog, PathBuf::from("/nope/not/here"));
    }

    #[test]
    fn an_unresolvable_program_gives_a_clear_error() {
        let e = build_command("definitely-not-a-program-xyz {file}", Path::new("/n"), &detected())
            .unwrap_err()
            .to_string();
        assert!(e.contains("definitely-not-a-program-xyz") && e.contains("not found"), "{e}");
        let none = Detected { vir: None, path: Some("/usr/bin:/bin".to_owned()) };
        let e = build_command(DEFAULT_COMMAND, Path::new("/n"), &none).unwrap_err().to_string();
        assert!(e.contains("\"vir\" was not found"), "{e}");
        let e = build_command("bin/vir {file}", Path::new("/n"), &detected()).unwrap_err().to_string();
        assert!(e.contains("not an absolute path"), "{e}");
    }

    #[test]
    fn a_path_with_spaces_quotes_and_a_semicolon_stays_one_argument() {
        let file = Path::new("/n/My Notes/a; rm -rf \"x\" 'y'.md");
        let (_, args) = build_command("vir ingest {file}", file, &detected()).unwrap();
        assert_eq!(args, ["ingest", "/n/My Notes/a; rm -rf \"x\" 'y'.md"]);
    }

    #[test]
    fn two_file_occurrences_are_both_replaced() {
        let (_, args) = build_command("vir ingest {file} --name {file}", Path::new("/n/a b.md"), &detected())
            .unwrap();
        assert_eq!(args, ["ingest", "/n/a b.md", "--name", "/n/a b.md"]);
    }

    #[test]
    fn quotes_in_the_template_group_words() {
        assert_eq!(
            split_template(r#"vir ingest --tag "my notes" 'a b' {file}"#).unwrap(),
            ["vir", "ingest", "--tag", "my notes", "a b", "{file}"]
        );
        assert!(split_template("vir \"oops").is_err());
    }

    #[test]
    fn the_template_check_rejects_empty_and_no_file() {
        assert!(check_template("").is_err());
        assert!(check_template("   ").is_err());
        assert!(check_template("\"\" {file}").is_err());
        assert!(check_template("vir ingest").is_err());
        assert!(check_template(DEFAULT_COMMAND).is_ok());
    }

    // ----- should_send -----

    #[test]
    fn should_send_full_table() {
        use super::Send::{Ask, No, Yes};
        use VirSend::{Ask as AskMode, Everything, IdeasOnly, MeetingsOnly};
        let table = [
            (Everything, [Yes, Yes, Yes, No]),
            (MeetingsOnly, [Yes, No, No, No]),
            (IdeasOnly, [No, Yes, No, No]),
            (AskMode, [Ask, Ask, Ask, Ask]),
        ];
        for (mode, expected) in table {
            let got = ["meeting", "idea", "moment", "unknown"].map(|k| should_send(k, mode));
            assert_eq!(got, expected, "{mode:?}");
        }
    }

    // ----- run -----

    const SECS: Duration = Duration::from_secs(5);
    fn none() -> Detected {
        Detected::default()
    }

    #[cfg(unix)]
    #[test]
    fn run_ok_and_error() {
        assert_eq!(run("/usr/bin/true {file}", Path::new("/x"), &none(), SECS), Ok(()));
        let e = run("/usr/bin/false {file}", Path::new("/x"), &none(), SECS).unwrap_err();
        assert!(e.contains("status 1"), "{e}");
    }

    #[test]
    fn run_reports_a_spawn_error() {
        let e = run("/no/such/program {file}", Path::new("/x"), &none(), SECS).unwrap_err();
        assert!(e.contains("could not start /no/such/program"), "{e}");
    }

    #[cfg(unix)]
    #[test]
    fn run_kills_a_slow_child_on_timeout() {
        let start = Instant::now();
        let e = run("/bin/sleep 5", Path::new("/x"), &none(), Duration::from_secs(1)).unwrap_err();
        assert!(e.contains("timed out"), "{e}");
        assert!(start.elapsed() < Duration::from_secs(4), "the child was not killed");
    }

    #[cfg(unix)]
    #[test]
    fn run_passes_the_file_as_one_argument() {
        for name in ["/tmp/plain.md", "/tmp/with space; and 'quotes'.md"] {
            let out = run_captured("/bin/echo {file}", Path::new(name), &none(), SECS).unwrap();
            assert_eq!(out.trim_end(), name);
        }
    }

    #[cfg(unix)]
    #[test]
    fn a_failure_carries_the_stderr_text_cut_to_500_chars() {
        let long = "e".repeat(800);
        let template = format!("/bin/sh -c 'echo ignored; echo {long} 1>&2; exit 3'");
        let e = run(&template, Path::new("/x"), &none(), SECS).unwrap_err();
        assert_eq!(e.chars().count(), 500);
        assert!(e.chars().all(|c| c == 'e'));
        let e = run("/bin/sh -c 'echo only-stdout; exit 3'", Path::new("/x"), &none(), SECS).unwrap_err();
        assert_eq!(e, "only-stdout", "stdout is the fallback");
    }

    #[cfg(unix)]
    #[test]
    fn the_detected_path_reaches_the_child() {
        let d = Detected { vir: None, path: Some("/some/dir:/usr/bin".to_owned()) };
        let out = run_captured("/bin/sh -c 'echo $PATH'", Path::new("/x"), &d, SECS).unwrap();
        assert_eq!(out.trim_end(), "/some/dir:/usr/bin");
    }

    // ----- after_note_with -----

    fn policy(enabled: Option<bool>, send: VirSend) -> Policy {
        Policy { enabled, send, resolvable: true }
    }

    fn note(dir: &Path, name: &str, kind: &str) -> NoteRef {
        let path = dir.join(name);
        std::fs::write(&path, "x").unwrap();
        NoteRef { path: path.to_string_lossy().into_owned(), kind: kind.to_owned(), title: name.to_owned() }
    }

    fn store() -> Connection {
        let conn = index::open_in_memory().unwrap();
        vir_store::ensure_tables(&conn).unwrap();
        conn
    }

    #[test]
    fn disabled_or_unresolvable_does_nothing() {
        let dir = temp_dir("vir-off");
        let n = note(&dir, "a.md", "meeting");
        let conn = store();
        let calls = Cell::new(0);
        let run = |_: &NoteRef| {
            calls.set(calls.get() + 1);
            Err("x".to_owned())
        };
        let ask = |_: &NoteRef| calls.set(calls.get() + 10);
        for p in [
            policy(None, VirSend::Everything),
            policy(Some(false), VirSend::Everything),
            Policy { resolvable: false, ..policy(Some(true), VirSend::Everything) },
            policy(Some(true), VirSend::IdeasOnly),
        ] {
            assert_eq!(after_note_with(&p, &n, &conn, 1, &run, &ask), HookOutcome::Skipped);
        }
        assert_eq!(calls.get(), 0);
        assert_eq!(vir_store::count(&conn).unwrap(), 0, "nothing queued either");
        assert_eq!(vir_store::status(&conn).unwrap().last_ok_ts, None);
    }

    #[test]
    fn a_successful_send_leaves_the_queue_empty_and_records_the_sync() {
        let dir = temp_dir("vir-ok");
        let n = note(&dir, "a.md", "meeting");
        let conn = store();
        vir_store::enqueue(&conn, &n.path, "meeting", "a.md", "old failure", 1).unwrap();
        let sent = RefCell::new(Vec::new());
        let run = |x: &NoteRef| {
            sent.borrow_mut().push(x.path.clone());
            Ok(())
        };
        let out = after_note_with(&policy(Some(true), VirSend::Everything), &n, &conn, 42, &run, &|_| {});
        assert_eq!(out, HookOutcome::Sent);
        assert_eq!(sent.borrow().len(), 1, "sent once, and not again by the queue pass");
        let s = vir_store::status(&conn).unwrap();
        assert_eq!((s.queued, s.last_ok_ts, s.last_ok_title.as_deref()), (0, Some(42), Some("a.md")));
    }

    #[test]
    fn a_failure_queues_one_row_with_the_error() {
        let dir = temp_dir("vir-fail");
        let n = note(&dir, "a.md", "idea");
        let conn = store();
        let run = |_: &NoteRef| Err("vir: not logged in".to_owned());
        let p = policy(Some(true), VirSend::Everything);
        assert_eq!(after_note_with(&p, &n, &conn, 5, &run, &|_| {}), HookOutcome::Queued);
        let items = vir_store::list_due(&conn).unwrap();
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].last_error.as_deref(), Some("vir: not logged in"));
        assert_eq!((items[0].kind.as_str(), items[0].attempts), ("idea", 1));
        assert_eq!(vir_store::status(&conn).unwrap().last_ok_ts, None);
    }

    #[test]
    fn a_success_also_gives_the_queue_one_pass() {
        let dir = temp_dir("vir-pass");
        let (a, b) = (note(&dir, "a.md", "meeting"), note(&dir, "b.md", "meeting"));
        let conn = store();
        vir_store::enqueue(&conn, &a.path, "meeting", "a.md", "x", 1).unwrap();
        let seen = RefCell::new(Vec::new());
        let run = |x: &NoteRef| {
            seen.borrow_mut().push(x.title.clone());
            Ok(())
        };
        after_note_with(&policy(Some(true), VirSend::Everything), &b, &conn, 9, &run, &|_| {});
        assert_eq!(*seen.borrow(), ["b.md", "a.md"]);
        assert_eq!(vir_store::count(&conn).unwrap(), 0);
    }

    #[test]
    fn ask_does_not_run_the_command() {
        let dir = temp_dir("vir-ask");
        let n = note(&dir, "a.md", "moment");
        let conn = store();
        let ran = Cell::new(false);
        let asked = RefCell::new(Vec::new());
        let run = |_: &NoteRef| {
            ran.set(true);
            Ok(())
        };
        let ask = |x: &NoteRef| asked.borrow_mut().push(x.title.clone());
        let out = after_note_with(&policy(Some(true), VirSend::Ask), &n, &conn, 1, &run, &ask);
        assert_eq!(out, HookOutcome::Asked);
        assert!(!ran.get());
        assert_eq!(*asked.borrow(), ["a.md"]);
        assert_eq!(vir_store::count(&conn).unwrap(), 0, "a note that is not answered is not queued");
    }

    #[test]
    fn a_panicking_runner_does_not_propagate() {
        let dir = temp_dir("vir-panic");
        let n = note(&dir, "a.md", "meeting");
        let conn = store();
        let run = |_: &NoteRef| -> Result<(), String> { panic!("boom") };
        let out = after_note_with(&policy(Some(true), VirSend::Everything), &n, &conn, 1, &run, &|_| {});
        assert_eq!(out, HookOutcome::Queued);
        assert!(vir_store::status(&conn).unwrap().last_error.unwrap().contains("panicked"));
    }

    // ----- after_change_with -----

    #[test]
    fn a_changed_note_is_handed_over_again() {
        let dir = temp_dir("vir-change");
        let n = note(&dir, "a.md", "meeting");
        let conn = store();
        let sent = RefCell::new(0);
        let run = |_: &NoteRef| {
            *sent.borrow_mut() += 1;
            Ok(())
        };
        let p = policy(Some(true), VirSend::Everything);
        after_note_with(&p, &n, &conn, 1, &run, &|_| {});
        assert_eq!(after_change_with(&p, &n, None, &conn, 2, &run, &|_| {}), HookOutcome::Sent);
        assert_eq!(*sent.borrow(), 2);
    }

    #[test]
    fn a_change_follows_the_same_privacy_rules_as_a_new_note() {
        let dir = temp_dir("vir-change-rules");
        let n = note(&dir, "a.md", "moment");
        let conn = store();
        let run = |_: &NoteRef| -> Result<(), String> { panic!("must not run") };
        for p in [policy(Some(false), VirSend::Everything), policy(Some(true), VirSend::MeetingsOnly)] {
            assert_eq!(after_change_with(&p, &n, None, &conn, 1, &run, &|_| {}), HookOutcome::Skipped);
        }
        let asked = Cell::new(false);
        let p = policy(Some(true), VirSend::Ask);
        assert_eq!(after_change_with(&p, &n, None, &conn, 1, &run, &|_| asked.set(true)), HookOutcome::Asked);
        assert!(asked.get());
        assert_eq!(vir_store::count(&conn).unwrap(), 0);
    }

    #[test]
    fn a_rename_takes_its_waiting_retry_along() {
        let dir = temp_dir("vir-change-queue");
        let old = dir.join("old.md").to_string_lossy().into_owned();
        let n = note(&dir, "new.md", "meeting");
        let conn = store();
        let paths = || vir_store::list_due(&conn).unwrap().into_iter().map(|i| i.path).collect::<Vec<_>>();
        vir_store::enqueue(&conn, &old, "meeting", "Old", "vir is busy", 1).unwrap();
        // Vir switched off: nothing runs, but the approved retry is not lost.
        let never = |_: &NoteRef| -> Result<(), String> { panic!("must not run") };
        let off = policy(Some(false), VirSend::Everything);
        assert_eq!(after_change_with(&off, &n, Some(&old), &conn, 2, &never, &|_| {}), HookOutcome::Skipped);
        assert_eq!(paths(), [n.path.as_str()]);
        // Failing again keeps one row; a success clears it.
        let on = policy(Some(true), VirSend::Everything);
        let fail = |_: &NoteRef| Err("busy".to_owned());
        assert_eq!(after_change_with(&on, &n, Some(&old), &conn, 3, &fail, &|_| {}), HookOutcome::Queued);
        assert_eq!(paths(), [n.path.as_str()]);
        assert_eq!(after_change_with(&on, &n, None, &conn, 4, &|_| Ok(()), &|_| {}), HookOutcome::Sent);
        assert!(paths().is_empty());
    }

    // ----- retry_queue -----

    #[test]
    fn retry_runs_each_item_once_removes_successes_and_drops_missing_files() {
        let dir = temp_dir("vir-retry");
        let (a, b) = (note(&dir, "a.md", "meeting"), note(&dir, "b.md", "idea"));
        let gone = dir.join("gone.md").to_string_lossy().into_owned();
        let conn = store();
        vir_store::enqueue(&conn, &gone, "meeting", "gone", "x", 1).unwrap();
        vir_store::enqueue(&conn, &a.path, "meeting", "a.md", "x", 2).unwrap();
        vir_store::enqueue(&conn, &b.path, "idea", "b.md", "x", 3).unwrap();
        let calls = RefCell::new(Vec::new());
        let run = |x: &NoteRef| {
            calls.borrow_mut().push(x.title.clone());
            if x.title == "b.md" { Err("still down".to_owned()) } else { Ok(()) }
        };
        assert_eq!(retry_queue(&conn, 50, &run), (1, 1));
        assert_eq!(*calls.borrow(), ["a.md", "b.md"], "once each, in order, the missing file never runs");
        let left = vir_store::list_due(&conn).unwrap();
        assert_eq!(left.len(), 1);
        assert_eq!((left[0].title.as_str(), left[0].attempts), ("b.md", 2));
        assert_eq!(vir_store::status(&conn).unwrap().last_ok_ts, Some(50));
    }

    // ----- wiring -----

    /// `pipeline.rs` must call `after_note` only after it emitted `Done`.
    #[test]
    fn the_pipeline_calls_after_note_only_after_the_done_emit() {
        let src = include_str!("pipeline.rs");
        let prod = src.split("#[cfg(test)]").next().unwrap();
        let calls: Vec<usize> = prod.match_indices("vir_hook::after_note(").map(|(i, _)| i).collect();
        assert_eq!(calls.len(), 1, "exactly one call site in the pipeline");
        let done = prod.find("emit(Stage::Done {").expect("the Done emit");
        assert!(calls[0] > done, "after_note must come after the Stage::Done emit");
    }

    #[test]
    fn the_question_names_a_note_only_by_a_title_somebody_gave_it() {
        let dir = std::env::temp_dir().join(format!("muninn-vir-ask-{}", std::process::id()));
        let started = chrono::DateTime::parse_from_rfc3339("2026-12-20T10:00:00+01:00").unwrap();
        let mut meta = crate::notes::NoteMeta::meeting("Rok i cena", started, 5, "sr", Some("claude"), false);
        let mut ask = |by: Option<&str>| {
            meta.title_by = by.map(str::to_owned);
            let path = crate::notes::write_note(&dir, started, &meta, "## Sažetak\n\nx", "[00:00] Ja: a").unwrap();
            ask_title(&NoteRef { path: path.to_string_lossy().into_owned(), title: "Rok i cena".to_owned(), kind: "meeting".to_owned() })
        };
        assert_eq!(ask(None), "Send Rok i cena to Vir?");
        assert_eq!(ask(Some("huginn")), "Send this note to Vir?");
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
