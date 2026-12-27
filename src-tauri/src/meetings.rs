//! The notes folder as a list: scan, search, open one note. Notes written by the old meet.py
//! (no `muninn:` key, `tags: [meeting]`) are listed too. Search is a plain case-insensitive
//! substring over title, summary and transcript (fine for hundreds of notes; M7a adds FTS).

use std::path::{Path, PathBuf};
use std::time::SystemTime;

use chrono::{DateTime, FixedOffset, NaiveDateTime, TimeZone};
use chrono_tz::Europe::Belgrade;
use serde::{Deserialize, Serialize};
use specta::Type;
use tauri::{AppHandle, Manager, State};
use tauri_plugin_opener::OpenerExt;
use tauri_specta::Event;

use crate::error::AppError;
use crate::notes::{self, Note, ParsedNoteLine};
use crate::state::AppState;
use crate::huginn::note_inside;
use crate::vir_hook::NoteRef;
use crate::windows::{self, AppWindow};

/// The list never returns more than this many notes.
pub const MAX_LIST: usize = 500;

#[derive(Debug, Clone, PartialEq, Serialize, Type)]
pub struct NoteListItem {
    pub path: String,
    pub title: String,
    /// RFC 3339 with an offset (a date without one is read as Europe/Belgrade time).
    pub date_iso: String,
    pub duration_min: u32,
    pub action_count: u32,
    pub language: String,
    pub summary_engine: Option<String>,
    pub kind: String,
    pub audio_deleted: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Type)]
pub struct NoteList {
    pub items: Vec<NoteListItem>,
    /// The notes folder as a path, for the empty state.
    pub folder: String,
    pub folder_exists: bool,
    /// Files that could not be read or are not notes.
    pub skipped: u32,
    /// More than `MAX_LIST` notes matched; only the newest are returned.
    pub truncated: bool,
    /// Whether the notes folder sits inside a vault Obsidian knows about; `None` when Obsidian's
    /// vault list cannot be read (not installed, or never opened).
    pub in_obsidian_vault: Option<bool>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Type)]
pub struct TranscriptLine {
    /// `mm:ss` (or `h:mm:ss`), empty if the line had no timestamp.
    pub ts: String,
    pub speaker: String,
    pub text: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Type)]
pub struct NoteView {
    pub title: String,
    /// The title is Huginn's (`title_by: huginn`), not the user's or the calendar's.
    pub title_by_huginn: bool,
    pub date_iso: String,
    pub duration_min: u32,
    pub language: String,
    pub summary_engine: Option<String>,
    /// `online`, `in_person` or none (an idea, a moment, an old note).
    pub mode: Option<String>,
    /// The `people` frontmatter entries (the speaker labels of the transcript).
    pub people: Vec<String>,
    /// The `template` frontmatter value (M25), `None` for the general template.
    pub template: Option<String>,
    pub project: Option<String>,
    pub summary_md: String,
    /// The lines from `## Moje beleške` (empty for notes without the section).
    pub my_notes: Vec<ParsedNoteLine>,
    pub transcript: Vec<TranscriptLine>,
    pub raw_path: String,
}

/// Asks an open Meetings window to show a note (a window that is not open yet reads the pending
/// note when it starts).
#[derive(Debug, Clone, Serialize, Deserialize, Type, Event)]
pub struct NoteRequested {
    pub path: String,
}

/// A note got a new file name: every window swaps the path it holds.
#[derive(Debug, Clone, Serialize, Deserialize, Type, Event)]
pub struct NoteMoved {
    pub old: String,
    pub new: String,
}

/// Tells the windows, and the popover's "Open note", that a note has a new file name.
pub(crate) fn announce_move(app: &AppHandle, old: &Path, new: &Path) {
    app.state::<AppState>().pipeline.note_moved(old, new);
    let moved = NoteMoved { old: old.to_string_lossy().into_owned(), new: new.to_string_lossy().into_owned() };
    if let Err(e) = moved.emit(app) {
        eprintln!("note moved event: {e}");
    }
}

// ---------- parsing helpers ----------

/// Lines starting `- [ ]` or `- [x]` between `## Akcije` and the next `## ` heading.
pub fn count_actions(summary_md: &str) -> u32 {
    let mut in_section = false;
    let mut n = 0;
    for line in summary_md.lines() {
        if line.starts_with("## ") {
            in_section = crate::labels::section_of_line(line) == Some(crate::labels::Section::Actions);
        } else if in_section && (line.starts_with("- [ ]") || line.starts_with("- [x]") || line.starts_with("- [X]")) {
            n += 1;
        }
    }
    n
}

/// `[mm:ss] Speaker: text` lines; anything else is kept whole as text.
pub fn parse_transcript(transcript: &str) -> Vec<TranscriptLine> {
    transcript
        .lines()
        .filter(|l| !l.trim().is_empty())
        .map(|line| {
            let parsed = line.strip_prefix('[').and_then(|rest| {
                let (ts, after) = rest.split_once("] ")?;
                let (speaker, text) = after.split_once(": ")?;
                Some(TranscriptLine {
                    ts: ts.to_owned(),
                    speaker: speaker.to_owned(),
                    text: text.to_owned(),
                })
            });
            parsed.unwrap_or_else(|| TranscriptLine {
                ts: String::new(),
                speaker: String::new(),
                text: line.to_owned(),
            })
        })
        .collect()
}

/// The note's date as an instant. Accepts RFC 3339, or `YYYY-MM-DDTHH:MM[:SS]` (meet.py) as
/// Belgrade local time.
pub fn parse_date(date: &str) -> Option<DateTime<FixedOffset>> {
    if let Ok(d) = DateTime::parse_from_rfc3339(date) {
        return Some(d);
    }
    let naive = NaiveDateTime::parse_from_str(date, "%Y-%m-%dT%H:%M:%S")
        .or_else(|_| NaiveDateTime::parse_from_str(date, "%Y-%m-%dT%H:%M"))
        .ok()?;
    Some(Belgrade.from_local_datetime(&naive).earliest()?.fixed_offset())
}

fn mtime(path: &Path) -> Option<DateTime<FixedOffset>> {
    let modified: SystemTime = std::fs::metadata(path).ok()?.modified().ok()?;
    Some(DateTime::<chrono::Utc>::from(modified).with_timezone(&Belgrade).fixed_offset())
}

/// Title from the note, else the file name without its `YYYY-MM-DD HHMM ` prefix.
pub fn title_of(note: &Note, path: &Path) -> String {
    if !note.meta.title.trim().is_empty() {
        return note.meta.title.clone();
    }
    let stem = path.file_stem().and_then(|s| s.to_str()).unwrap_or("Sastanak");
    stem.get(16..).filter(|s| !s.trim().is_empty()).unwrap_or(stem).to_owned()
}

pub fn date_of(note: &Note, path: &Path) -> DateTime<FixedOffset> {
    parse_date(&note.meta.date)
        .or_else(|| mtime(path))
        .unwrap_or_else(|| DateTime::<chrono::Utc>::UNIX_EPOCH.fixed_offset())
}

fn read_loose(path: &Path) -> Result<Note, AppError> {
    let text = std::fs::read_to_string(path)
        .map_err(|e| AppError::io(format!("{}: {e}", path.display())))?;
    notes::parse_note_loose(&text)
}

fn matches_query(note: &Note, title: &str, needle: &str) -> bool {
    title.to_lowercase().contains(needle)
        || note.summary_md.to_lowercase().contains(needle)
        || note.transcript.to_lowercase().contains(needle)
}

/// Lists the `*.md` notes in `dir` and in its `Ideas/` and `Moments/` subfolders (see
/// `notes::note_files`), newest first. A missing folder is an empty list
/// with `folder_exists: false`. Unreadable or malformed files are skipped and counted.
pub fn list_notes_in(dir: &Path, query: Option<&str>) -> NoteList {
    let mut out = NoteList {
        items: Vec::new(),
        folder: dir.to_string_lossy().into_owned(),
        folder_exists: dir.is_dir(),
        skipped: 0,
        truncated: false,
        in_obsidian_vault: None,
    };
    if !out.folder_exists {
        return out;
    }
    let needle = query.map(str::trim).filter(|q| !q.is_empty()).map(str::to_lowercase);

    let mut found: Vec<(DateTime<FixedOffset>, NoteListItem)> = Vec::new();
    for path in notes::note_files(dir) {
        let note = match read_loose(&path) {
            Ok(n) => n,
            Err(_) => {
                out.skipped += 1;
                continue;
            }
        };
        let title = title_of(&note, &path);
        if let Some(n) = &needle {
            if !matches_query(&note, &title, n) {
                continue;
            }
        }
        let date = date_of(&note, &path);
        found.push((
            date,
            NoteListItem {
                path: path.to_string_lossy().into_owned(),
                title,
                date_iso: date.to_rfc3339(),
                duration_min: note.meta.duration_min,
                action_count: count_actions(&note.summary_md),
                language: note.meta.language.clone(),
                summary_engine: note.meta.summary_engine.clone(),
                kind: note.meta.kind.clone(),
                audio_deleted: note.meta.audio_deleted,
            },
        ));
    }
    if out.skipped > 0 {
        eprintln!("meetings: skipped {} unreadable or malformed file(s) in {}", out.skipped, out.folder);
    }
    // Newest first; the path breaks ties so the order is stable.
    found.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.path.cmp(&b.1.path)));
    out.truncated = found.len() > MAX_LIST;
    out.items = found.into_iter().take(MAX_LIST).map(|(_, item)| item).collect();
    out
}

/// One note for the viewer. `path` must be a `.md` file inside `dir` (`..` escapes and
/// symlinks out of the folder are refused).
pub fn get_note_in(dir: &Path, path: &Path) -> Result<NoteView, AppError> {
    let path = note_inside(dir, path)?;
    let note = read_loose(&path)?;
    let title = title_of(&note, &path);
    Ok(NoteView {
        date_iso: date_of(&note, &path).to_rfc3339(),
        title,
        title_by_huginn: note.meta.title_by.as_deref() == Some(notes::TITLE_BY_HUGINN),
        duration_min: note.meta.duration_min,
        language: note.meta.language,
        summary_engine: note.meta.summary_engine,
        mode: note.meta.mode,
        people: note.meta.people,
        template: note.meta.template,
        project: note.meta.project,
        summary_md: note.summary_md,
        my_notes: note.my_notes,
        transcript: parse_transcript(&note.transcript),
        raw_path: path.to_string_lossy().into_owned(),
    })
}

/// Percent-encodes for a URL query value: letters, digits, `-._~` and `/` stay, every other byte
/// of the UTF-8 form becomes `%XX`.
pub fn percent_encode_path(path: &str) -> String {
    let mut out = String::with_capacity(path.len());
    for b in path.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'.' | b'_' | b'~' | b'/') {
            out.push(char::from(b));
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

pub fn obsidian_url(path: &Path) -> String {
    format!("obsidian://open?path={}", percent_encode_path(&path.to_string_lossy()))
}

/// Vault folders listed in Obsidian's `obsidian.json` (`{"vaults": {id: {"path": ...}}}`).
/// Malformed JSON gives `None`.
pub fn vaults_from_obsidian_json(json: &str) -> Option<Vec<PathBuf>> {
    let value: serde_json::Value = serde_json::from_str(json).ok()?;
    let vaults = value.get("vaults")?.as_object()?;
    Some(
        vaults
            .values()
            .filter_map(|v| v.get("path")?.as_str().map(PathBuf::from))
            .collect(),
    )
}

/// Obsidian's registered vaults, or `None` when its vault list cannot be read.
fn registered_vaults() -> Option<Vec<PathBuf>> {
    let file = crate::paths::obsidian_config_file()?;
    vaults_from_obsidian_json(&std::fs::read_to_string(file).ok()?)
}

/// True when `path` is a vault folder or inside one. Compares whole path components.
pub fn inside_any_vault(path: &Path, vaults: &[PathBuf]) -> bool {
    vaults.iter().any(|v| path.starts_with(v))
}

fn in_obsidian_vault(path: &Path) -> Option<bool> {
    registered_vaults().map(|v| inside_any_vault(path, &v))
}

// ---------- commands ----------

fn notes_dir(state: &AppState) -> Result<PathBuf, AppError> {
    state.settings_snapshot().notes_dir()
}

pub async fn blocking<T: Send + 'static>(
    f: impl FnOnce() -> Result<T, AppError> + Send + 'static,
) -> Result<T, AppError> {
    tauri::async_runtime::spawn_blocking(f)
        .await
        .map_err(|e| AppError::Internal {
            message: e.to_string(),
        })?
}

/// Notes in the notes folder, newest first, optionally filtered by `query`.
#[tauri::command]
#[specta::specta]
pub async fn list_notes(state: State<'_, AppState>, query: Option<String>) -> Result<NoteList, AppError> {
    let dir = notes_dir(&state)?;
    blocking(move || {
        let mut list = list_notes_in(&dir, query.as_deref());
        list.in_obsidian_vault = in_obsidian_vault(&dir);
        Ok(list)
    })
    .await
}

#[tauri::command]
#[specta::specta]
pub async fn get_note(state: State<'_, AppState>, path: String) -> Result<NoteView, AppError> {
    let dir = notes_dir(&state)?;
    blocking(move || get_note_in(&dir, Path::new(&path))).await
}

#[tauri::command]
#[specta::specta]
pub async fn open_in_obsidian(app: AppHandle, state: State<'_, AppState>, path: String) -> Result<(), AppError> {
    let dir = notes_dir(&state)?;
    let checked = blocking(move || {
        let checked = note_inside(&dir, Path::new(&path))?;
        // Obsidian only opens files inside a vault it knows; otherwise it shows "Vault not found".
        if in_obsidian_vault(&checked) == Some(false) {
            return Err(AppError::Note {
                message: format!(
                    "{} is not inside an Obsidian vault. In Obsidian choose \"Open folder as vault\" and pick this folder or one above it",
                    dir.display()
                ),
            });
        }
        Ok(checked)
    })
    .await?;
    app.opener()
        .open_url(obsidian_url(&checked), None::<&str>)
        .map_err(|e| AppError::io(format!("could not open Obsidian: {e}")))
}

#[tauri::command]
#[specta::specta]
pub async fn reveal_in_finder(app: AppHandle, state: State<'_, AppState>, path: String) -> Result<(), AppError> {
    let dir = notes_dir(&state)?;
    let checked = blocking(move || note_inside(&dir, Path::new(&path))).await?;
    app.opener()
        .reveal_item_in_dir(checked)
        .map_err(|e| AppError::io(format!("could not reveal the note: {e}")))
}

/// Moves a note and its hidden `.bak` copy to the macOS Trash, so Finder's "Put Back" undoes it.
/// Raw audio in `~/Meetings/raw` stays: the note does not record which WAVs it came from.
pub fn trash_note_in(dir: &Path, path: &Path) -> Result<(), AppError> {
    let checked = note_inside(dir, path)?;
    let backup = notes::backup_path(&checked)?;
    move_to_trash(&checked)?;
    if backup.exists() {
        move_to_trash(&backup)?;
    }
    Ok(())
}

#[cfg(target_os = "macos")]
fn move_to_trash(path: &Path) -> Result<(), AppError> {
    use objc2_foundation::{NSFileManager, NSString, NSURL};
    let url = NSURL::fileURLWithPath(&NSString::from_str(&path.to_string_lossy()));
    NSFileManager::defaultManager()
        .trashItemAtURL_resultingItemURL_error(&url, None)
        .map_err(|e| AppError::io(format!("could not move {} to the Trash: {}", path.display(), e.localizedDescription())))
}

/// The fixed PowerShell script of `move_to_trash` on Windows. The path comes in through the
/// `MUNINN_TRASH_PATH` environment variable of the child and is never part of the script text, so
/// no file name can inject a command.
#[cfg(windows)]
const RECYCLE_SCRIPT: &str = "Add-Type -AssemblyName Microsoft.VisualBasic; \
    [Microsoft.VisualBasic.FileIO.FileSystem]::DeleteFile($env:MUNINN_TRASH_PATH, 'OnlyErrorDialogs', 'SendToRecycleBin')";

/// Sends the file to the Recycle Bin through the VisualBasic file API (`SendToRecycleBin`). A
/// failure, a timeout or a file that is still there is an error; it never falls back to a
/// permanent delete.
#[cfg(windows)]
fn move_to_trash(path: &Path) -> Result<(), AppError> {
    use std::ffi::OsString;
    use std::time::Duration;

    let fail = |why: String| AppError::io(format!("could not move {} to the Recycle Bin: {why}", path.display()));
    let args: Vec<OsString> = ["-NoProfile", "-NonInteractive", "-Command", RECYCLE_SCRIPT].map(OsString::from).to_vec();
    let target = path.as_os_str().to_owned();
    // From the system folder, never a PATH lookup (same rule as clip.exe in notice.rs).
    let root = std::env::var_os("SystemRoot").unwrap_or_else(|| "C:\\Windows".into());
    let powershell = std::path::PathBuf::from(root).join("System32\\WindowsPowerShell\\v1.0\\powershell.exe");
    crate::moment::run_with_env(
        &powershell.to_string_lossy(),
        &args,
        &[("MUNINN_TRASH_PATH", &target)],
        Duration::from_secs(30),
    )
    .map_err(|e| fail(e.to_string()))?;
    if path.exists() {
        return Err(fail("the file is still there after the Recycle Bin call".to_owned()));
    }
    Ok(())
}

/// No Recycle Bin support on this platform. Never falls back to deleting the file.
#[cfg(not(any(target_os = "macos", windows)))]
fn move_to_trash(path: &Path) -> Result<(), AppError> {
    Err(AppError::io(format!(
        "could not move {} to the Trash: moving to the Recycle Bin is not available on this platform yet",
        path.display()
    )))
}

/// Moves a note to the Trash and refreshes the index (search, commitments).
#[tauri::command]
#[specta::specta]
pub async fn trash_note(app: AppHandle, state: State<'_, AppState>, path: String) -> Result<(), AppError> {
    let dir = notes_dir(&state)?;
    let nudges = crate::huginn::nudge_dir(&app)?;
    blocking(move || {
        // Read the id first: the note is gone afterwards.
        let leads = std::fs::read_to_string(&path)
            .ok()
            .and_then(|text| notes::parse_note_loose(&text).ok())
            .and_then(|note| crate::huginn::nudge_file(&nudges, &note.meta.id));
        trash_note_in(&dir, Path::new(&path))?;
        // The call's saved Huginn leads go to the Trash with it, so "Put Back" can restore both.
        // A failure here must not report the trashed note as still there.
        if let Some(file) = leads.filter(|f| f.exists()) {
            if let Err(e) = move_to_trash(&file) {
                eprintln!("huginn nudges not trashed: {e}");
            }
        }
        Ok(())
    })
    .await?;
    crate::index::reindex_in_background(&app);
    Ok(())
}

/// What `rename_note_in` did: the canonical path before and after (equal when nothing moved).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Renamed {
    pub old: PathBuf,
    pub new: PathBuf,
    /// False when nothing was written (the title is unchanged).
    pub written: bool,
}

/// Gives the note a new title: the frontmatter `title:`, the `# ` heading and the file name
/// change, nothing else (the `id` stays). The new name is `note_file_name(title, the note's own
/// date)` in the same folder; an existing file is never overwritten. The hidden `.bak` follows the
/// note when its new name is free. All under the note-write lock.
///
/// A note still being produced does not exist yet, so there is nothing to rename. A rerun that is
/// summarizing this note while it is renamed fails when it tries to write (the old path is gone)
/// and leaves everything as it is.
pub fn rename_note_in(dir: &Path, path: &Path, new_title: &str) -> Result<Renamed, AppError> {
    retitle_in(dir, path, new_title, false)
}

/// `rename_note_in` with Huginn's title, for a note that still has none of its own: a title the
/// user gave it in the meantime stays.
pub fn name_note_in(dir: &Path, path: &Path, title: &str) -> Result<Renamed, AppError> {
    retitle_in(dir, path, title, true)
}

fn retitle_in(dir: &Path, path: &Path, new_title: &str, by_huginn: bool) -> Result<Renamed, AppError> {
    if new_title.trim().is_empty() {
        return Err(AppError::Note { message: "the title is empty".to_owned() });
    }
    let title = notes::clean_title(new_title);
    let checked = note_inside(dir, path)?;
    let _guard = notes::lock_note_writes();
    let text = std::fs::read_to_string(&checked)
        .map_err(|e| AppError::io(format!("{}: {e}", checked.display())))?;
    let note = notes::parse_note_loose(&text)?;
    let unchanged = Renamed { old: checked.clone(), new: checked.clone(), written: false };
    let current_title = title_of(&note, &checked);
    if title == current_title || (by_huginn && !notes::is_unnamed(&current_title)) {
        return Ok(unchanged);
    }
    let updated = notes::retitle_text(&text, &title, by_huginn)?;
    let name = notes::note_file_name(&title, date_of(&note, &checked));
    let current = checked.file_name().map(|n| n.to_string_lossy().into_owned());
    let target = checked.with_file_name(&name);
    // On a case-insensitive disk the "other" name can be this very file (Kafa to kafa): write in
    // place then, the file keeps its name.
    let same_file = current.as_deref() == Some(name.as_str())
        || target.canonicalize().is_ok_and(|t| t == checked);
    if same_file {
        notes::write_atomic(&checked, &updated)?;
        return Ok(Renamed { written: true, ..unchanged });
    }
    if !notes::write_new(&target, &updated)? {
        return Err(AppError::Note { message: "A note with that name already exists".to_owned() });
    }
    if let Err(e) = std::fs::remove_file(&checked) {
        // Two files with one id must not stay behind.
        let _ = std::fs::remove_file(&target);
        return Err(AppError::io(format!("{}: {e}", checked.display())));
    }
    // The hidden copy from the last rerun follows (best effort: it only matters for Put Back).
    if let (Ok(old_bak), Ok(new_bak)) = (notes::backup_path(&checked), notes::backup_path(&target)) {
        if old_bak.exists() && !new_bak.exists() {
            let _ = std::fs::rename(old_bak, new_bak);
        }
    }
    Ok(Renamed { old: checked, new: target, written: true })
}

/// What Vir needs to know about the note at `path`. `None` for a note in the old meet.py format:
/// `vir ingest` refuses those, so one would sit in the retry queue for ever.
fn vir_ref(path: &Path) -> Result<Option<NoteRef>, AppError> {
    let note = read_loose(path)?;
    if note.meta.muninn != notes::CONTRACT_VERSION || note.meta.id.is_empty() {
        return Ok(None);
    }
    Ok(Some(NoteRef {
        path: path.to_string_lossy().into_owned(),
        title: title_of(&note, path),
        kind: note.meta.kind,
    }))
}

/// Hands an edited note to Vir again. The edit is already saved, so a problem here is only logged.
pub(crate) fn tell_vir(app: &AppHandle, path: &Path, moved_from: Option<&Path>) {
    match vir_ref(path) {
        Ok(Some(note)) => crate::vir_hook::after_change(app, note, moved_from),
        Ok(None) => {}
        Err(e) => eprintln!("vir: could not read the changed note: {e}"),
    }
}

/// Sets the note's project, or clears it (`None` or blank): only the `project:` line changes, under
/// the note-write lock. Returns the canonical path and whether anything was written.
pub fn set_project_in(dir: &Path, path: &Path, project: Option<&str>) -> Result<(PathBuf, bool), AppError> {
    let project = project.and_then(notes::clean_project);
    let checked = note_inside(dir, path)?;
    let _guard = notes::lock_note_writes();
    let text = std::fs::read_to_string(&checked)
        .map_err(|e| AppError::io(format!("{}: {e}", checked.display())))?;
    if notes::parse_note_loose(&text)?.meta.project == project {
        return Ok((checked, false));
    }
    notes::write_atomic(&checked, &notes::set_project_text(&text, project.as_deref())?)?;
    Ok((checked, true))
}

/// Sets or clears a note's project (see `set_project_in`), refreshes its index row and hands the
/// note to Vir again.
#[tauri::command]
#[specta::specta]
pub async fn set_note_project(
    app: AppHandle,
    state: State<'_, AppState>,
    path: String,
    project: Option<String>,
) -> Result<(), AppError> {
    let dir = notes_dir(&state)?;
    let db = crate::index::db_path(&app)?;
    blocking(move || {
        let (checked, written) = set_project_in(&dir, Path::new(&path), project.as_deref())?;
        if written {
            // The note is already saved: a failed index update is repaired by a full reindex.
            if let Err(e) = crate::index::open(&db).and_then(|c| crate::index::reindex_file(&c, &checked)) {
                eprintln!("index: project not indexed, reindexing: {e}");
                crate::index::reindex_in_background(&app);
            }
            tell_vir(&app, &checked, None);
        }
        Ok(())
    })
    .await
}

/// The projects used in the user's notes, most used first.
#[tauri::command]
#[specta::specta]
pub async fn list_projects(app: AppHandle) -> Result<Vec<String>, AppError> {
    let db = crate::index::db_path(&app)?;
    blocking(move || crate::index::projects(&crate::index::open(&db)?)).await
}

/// After a note got a new title: its index row moves with the file and Vir hears about it.
pub(crate) async fn follow_rename(app: &AppHandle, renamed: Renamed) -> Result<(), AppError> {
    let db = crate::index::db_path(app)?;
    let app = app.clone();
    blocking(move || {
        let moved = crate::index::open(&db).and_then(|conn| {
            if renamed.old == renamed.new {
                crate::index::reindex_file(&conn, &renamed.new)
            } else {
                crate::index::move_file(&conn, &renamed.old, &renamed.new)
            }
        });
        // The note is already renamed: a failed index update is repaired by a full reindex.
        if let Err(e) = moved {
            eprintln!("index: rename not indexed, reindexing: {e}");
            crate::index::reindex_in_background(&app);
        }
        if renamed.old != renamed.new {
            announce_move(&app, &renamed.old, &renamed.new);
        }
        tell_vir(&app, &renamed.new, (renamed.old != renamed.new).then_some(renamed.old.as_path()));
        Ok(())
    })
    .await
}

/// Renames a note (see `rename_note_in`), refreshes the index for the old and new path right
/// away, hands the note to Vir again, and returns the new path.
#[tauri::command]
#[specta::specta]
pub async fn rename_note(
    app: AppHandle,
    state: State<'_, AppState>,
    path: String,
    new_title: String,
) -> Result<String, AppError> {
    let dir = notes_dir(&state)?;
    let given = PathBuf::from(&path);
    let renamed = blocking(move || rename_note_in(&dir, Path::new(&path), &new_title)).await?;
    if renamed.written {
        follow_rename(&app, renamed.clone()).await?;
    }
    // Spelled like the path the list uses (not the canonical one), so the list finds it again.
    let new_name = renamed.new.file_name().ok_or_else(|| AppError::Internal {
        message: "the renamed note has no file name".to_owned(),
    })?;
    Ok(given.with_file_name(new_name).to_string_lossy().into_owned())
}

/// Renames a speaker in an in-person note (`Govornik` to a name): the transcript lines and the
/// `people` entry. Action owners (`Ja:` / `Oni:`) are not touched.
#[tauri::command]
#[specta::specta]
pub async fn rename_speaker(
    state: State<'_, AppState>,
    note_path: String,
    from: String,
    to: String,
) -> Result<(), AppError> {
    let dir = notes_dir(&state)?;
    blocking(move || {
        let checked = note_inside(&dir, Path::new(&note_path))?;
        notes::rename_speaker(&checked, &from, &to)
    })
    .await
}

/// Opens a mail draft with the note's follow-up mail (or its summary). Never sends: the user
/// picks the recipients in the mail app.
#[tauri::command]
#[specta::specta]
pub async fn draft_summary_mail(
    app: AppHandle,
    state: State<'_, AppState>,
    note_path: String,
) -> Result<(), AppError> {
    let dir = notes_dir(&state)?;
    blocking(move || {
        let checked = note_inside(&dir, Path::new(&note_path))?;
        crate::mail::draft_summary_mail(&app, &checked)
    })
    .await
}

/// Opens (or focuses) the Meetings window, on `path` when given.
#[tauri::command]
#[specta::specta]
pub fn open_meetings(app: AppHandle, state: State<'_, AppState>, path: Option<String>) -> Result<(), AppError> {
    if let Some(p) = &path {
        *state
            .pending_note
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(p.clone());
    }
    windows::open(&app, AppWindow::Meetings)?;
    if let Some(path) = path {
        // An already-open window listens for this; a new one reads the pending note at start.
        let _ = NoteRequested { path }.emit(&app);
    }
    Ok(())
}

/// The note the popover asked for before the Meetings window existed (cleared on read).
#[tauri::command]
#[specta::specta]
pub fn take_pending_note(state: State<'_, AppState>) -> Option<String> {
    state
        .pending_note
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .take()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir(tag: &str) -> PathBuf {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!("muninn-meet-{tag}-{}-{nanos}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    /// A note exactly as meet.py wrote it.
    fn old_note(title: &str, date: &str, summary: &str, transcript: &str) -> String {
        format!(
            "---\ndate: {date}\ntitle: \"{title}\"\nduration_min: 12\naudio: [\"/x/a.wav\"]\ntags: [meeting]\n---\n\n# {title}\n\n{summary}\n\n> [!note]- Transkript\n{}\n",
            transcript.lines().map(|l| format!("> {l}")).collect::<Vec<_>>().join("\n")
        )
    }

    fn contract_note(title: &str, date: &str, summary: &str, transcript: &str) -> String {
        let started = DateTime::parse_from_rfc3339(date).unwrap();
        let meta = notes::NoteMeta::meeting(title, started, 38, "sr", Some("claude"), false);
        notes::render_note(&meta, summary, transcript)
    }

    const SUMMARY: &str = "## Sažetak\n\nTekst.\n\n## Akcije\n\n- [ ] Ja: pošaljem CV\n- [x] Oni: pošalju zadatak\n- obična stavka\n\n## Otvorena pitanja\n\n- [ ] ne računa se";

    const RIVIAN: &str = "2026-11-17 1405 Rivian prep.md";

    fn rivian_in(dir: &Path) -> (PathBuf, String) {
        let text = contract_note("Rivian prep", "2026-11-17T14:05:00+01:00", SUMMARY, "[00:12] Oni: Hajde");
        let path = dir.join(RIVIAN);
        std::fs::write(&path, &text).unwrap();
        (path, text)
    }

    #[test]
    fn rename_changes_only_the_title_line_the_heading_and_the_file_name() {
        let dir = temp_dir("rename");
        let (path, text) = rivian_in(&dir);
        let bak = notes::backup_path(&path).unwrap();
        std::fs::write(&bak, "older").unwrap();

        let out = rename_note_in(&dir, &path, "  Rivian   dogovor ").unwrap();
        assert!(out.written);
        let new = dir.join("2026-11-17 1405 Rivian dogovor.md");
        assert_eq!(out.new, new.canonicalize().unwrap());
        assert!(!path.exists(), "the old file is gone");

        let expected = text
            .replace("title: \"Rivian prep\"", "title: \"Rivian dogovor\"")
            .replace("\n# Rivian prep\n", "\n# Rivian dogovor\n");
        assert_ne!(expected, text);
        assert_eq!(std::fs::read_to_string(&new).unwrap(), expected, "every other byte stays");
        assert!(expected.contains("id: 2026-11-17-1405-rivian-prep\n"), "the id stays the same");

        assert!(!bak.exists());
        assert_eq!(std::fs::read_to_string(notes::backup_path(&new).unwrap()).unwrap(), "older");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn set_project_writes_only_when_it_changes_and_stays_in_the_folder() {
        let dir = temp_dir("project");
        let (path, text) = rivian_in(&dir);
        let read = || std::fs::read_to_string(&path).unwrap();

        let (at, written) = set_project_in(&dir, &path, Some(" game-jam\n")).unwrap();
        assert!(written);
        assert_eq!(at, path.canonicalize().unwrap());
        assert_eq!(read(), text.replacen("project: null", "project: \"game-jam\"", 1));
        assert_eq!(get_note_in(&dir, &path).unwrap().project.as_deref(), Some("game-jam"));

        assert!(!set_project_in(&dir, &path, Some("game-jam")).unwrap().1, "same project: nothing to do");
        assert!(set_project_in(&dir, &path, Some("  ")).unwrap().1, "blank clears");
        assert_eq!(read(), text);
        assert!(!set_project_in(&dir, &path, None).unwrap().1);

        let outside = temp_dir("project-outside");
        let (other, other_text) = rivian_in(&outside);
        assert!(set_project_in(&dir, &other, Some("x")).is_err());
        assert_eq!(std::fs::read_to_string(&other).unwrap(), other_text);
        std::fs::remove_dir_all(&dir).unwrap();
        std::fs::remove_dir_all(&outside).unwrap();
    }

    #[test]
    fn a_changed_note_is_described_for_vir_but_an_old_format_note_is_not() {
        let dir = temp_dir("vir-ref");
        let (path, _) = rivian_in(&dir);
        let note = vir_ref(&path).unwrap().unwrap();
        assert_eq!((note.kind.as_str(), note.title.as_str()), ("meeting", "Rivian prep"));
        assert_eq!(note.path, path.to_string_lossy());
        // `vir ingest` refuses a note without `muninn: 1`: it would sit in the queue for ever.
        let old = dir.join("2026-01-01 1000 Staro.md");
        std::fs::write(&old, old_note("Staro", "2026-01-01 10:00", "X", "a")).unwrap();
        assert_eq!(vir_ref(&old).unwrap(), None);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn rename_onto_an_existing_note_is_an_error_and_changes_nothing() {
        let dir = temp_dir("rename-exists");
        let (path, text) = rivian_in(&dir);
        let other = dir.join("2026-11-17 1405 Drugi.md");
        std::fs::write(&other, "other note").unwrap();

        let err = rename_note_in(&dir, &path, "Drugi").unwrap_err();
        assert!(err.to_string().contains("A note with that name already exists"), "got {err}");
        assert_eq!(std::fs::read_to_string(&path).unwrap(), text);
        assert_eq!(std::fs::read_to_string(&other).unwrap(), "other note");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn rename_to_the_same_title_writes_nothing_and_an_empty_title_is_an_error() {
        let dir = temp_dir("rename-noop");
        let (path, text) = rivian_in(&dir);
        let before = std::fs::metadata(&path).unwrap().modified().unwrap();

        let out = rename_note_in(&dir, &path, " Rivian  prep ").unwrap();
        assert!(!out.written);
        assert_eq!(out.old, out.new);
        assert_eq!(std::fs::metadata(&path).unwrap().modified().unwrap(), before);

        assert!(rename_note_in(&dir, &path, "   ").is_err());
        assert!(rename_note_in(&dir, &path, "").is_err());
        assert_eq!(std::fs::read_to_string(&path).unwrap(), text);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_title_that_only_differs_in_dropped_characters_is_rewritten_in_place() {
        let dir = temp_dir("rename-inplace");
        let (path, _) = rivian_in(&dir);
        // `?` is not kept in file names, so the name stays and the file is written in place.
        let out = rename_note_in(&dir, &path, "Rivian prep?").unwrap();
        assert!(out.written);
        assert_eq!(out.old, out.new);
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(text.contains("title: \"Rivian prep?\"\n") && text.contains("\n# Rivian prep?\n"));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_title_with_slashes_quotes_and_serbian_letters_round_trips_and_gives_a_safe_name() {
        let dir = temp_dir("rename-special");
        let (path, _) = rivian_in(&dir);
        let title = "Šef/Đorđe: \"čaj\" ćevapi \\ ž";
        let out = rename_note_in(&dir, &path, title).unwrap();

        let name = out.new.file_name().unwrap().to_string_lossy().into_owned();
        assert!(name.starts_with("2026-11-17 1405 ") && name.ends_with(".md"), "got {name}");
        assert!(!name.contains(['/', ':', '"', '\\']), "got {name}");
        assert!(name.contains("Šef") && name.contains("čaj") && name.contains("ćevapi"), "got {name}");
        assert_eq!(out.new.parent().unwrap(), dir.canonicalize().unwrap());

        let back = notes::parse_note(&std::fs::read_to_string(&out.new).unwrap()).unwrap();
        assert_eq!(back.meta.title, notes::clean_title(title));
        assert_eq!(back.meta.id, "2026-11-17-1405-rivian-prep");
        assert_eq!(list_notes_in(&dir, None).items[0].title, notes::clean_title(title));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn rename_moves_the_index_rows_and_actions_keep_their_done_state() {
        let dir = temp_dir("rename-index");
        let (path, _) = rivian_in(&dir);
        let conn = crate::index::open(&dir.join("index.sqlite")).unwrap();
        crate::index::reindex(&conn, &dir).unwrap();
        let count = |sql: &str| conn.query_row(sql, [], |r| r.get::<_, i64>(0)).unwrap();
        assert_eq!(count("SELECT COUNT(*) FROM notes"), 1);
        let old_path = path.canonicalize().unwrap().to_string_lossy().into_owned();

        let out = rename_note_in(&dir, &path, "Rivian dogovor").unwrap();
        crate::index::move_file(&conn, &out.old, &out.new).unwrap();
        // A later full reindex (what the app does after other writes) must not duplicate anything.
        crate::index::reindex(&conn, &dir).unwrap();

        let new_path = out.new.to_string_lossy().into_owned();
        assert_eq!(count("SELECT COUNT(*) FROM notes"), 1);
        assert_eq!(count(&format!("SELECT COUNT(*) FROM notes WHERE path = '{old_path}'")), 0);
        assert_eq!(count(&format!("SELECT COUNT(*) FROM notes WHERE path = '{new_path}' AND title = 'Rivian dogovor'")), 1);
        assert_eq!(count(&format!("SELECT COUNT(*) FROM actions WHERE note_path = '{old_path}'")), 0);
        assert_eq!(count(&format!("SELECT COUNT(*) FROM actions WHERE note_path = '{new_path}'")), 2);
        assert_eq!(count(&format!("SELECT COUNT(*) FROM actions WHERE note_path = '{new_path}' AND done = 1")), 1);
        assert_eq!(count("SELECT COUNT(*) FROM fts WHERE fts MATCH 'dogovor'"), 1);
        assert_eq!(count("SELECT COUNT(*) FROM fts"), 1);
        // Windows cannot delete a folder while the index file inside it is still open.
        drop(conn);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn an_old_meet_py_note_and_a_contract_note_both_list_newest_first() {
        let dir = temp_dir("both");
        std::fs::write(
            dir.join("2026-11-16 0900 Staro.md"),
            old_note("Staro", "2026-11-16T09:00", "## Sažetak\n\nStari.", "[00:01] Ja: zdravo"),
        )
        .unwrap();
        std::fs::write(
            dir.join("2026-11-17 1405 Rivian prep.md"),
            contract_note("Rivian prep", "2026-11-17T14:05:00+01:00", SUMMARY, "[00:12] Oni: Hajde"),
        )
        .unwrap();
        let list = list_notes_in(&dir, None);
        assert!(list.folder_exists);
        assert_eq!(list.skipped, 0);
        let titles: Vec<_> = list.items.iter().map(|i| i.title.as_str()).collect();
        assert_eq!(titles, ["Rivian prep", "Staro"]);

        let rivian = &list.items[0];
        assert_eq!(rivian.kind, "meeting");
        assert_eq!(rivian.duration_min, 38);
        assert_eq!(rivian.action_count, 2);
        assert_eq!(rivian.summary_engine.as_deref(), Some("claude"));
        assert_eq!(rivian.date_iso, "2026-11-17T14:05:00+01:00");

        let old = &list.items[1];
        assert_eq!(old.kind, "meeting", "no kind key defaults to meeting");
        assert_eq!(old.duration_min, 12);
        assert_eq!(old.summary_engine, None);
        // No offset in the file: Belgrade local time (UTC+1 in November).
        assert_eq!(old.date_iso, "2026-11-16T09:00:00+01:00");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_malformed_file_is_skipped_and_counted_not_fatal() {
        let dir = temp_dir("bad");
        std::fs::write(dir.join("a.md"), "no frontmatter at all").unwrap();
        std::fs::write(dir.join("b.md"), "---\ndate: x\n").unwrap();
        std::fs::write(dir.join("notes.txt"), "ignored, not .md").unwrap();
        std::fs::write(dir.join("2026-11-17 1405 Ok.md"), old_note("Ok", "2026-11-17T14:05", "## Sažetak\n\nx", "")).unwrap();
        let list = list_notes_in(&dir, None);
        assert_eq!(list.items.len(), 1);
        assert_eq!(list.skipped, 2);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_missing_folder_is_reported_not_an_error() {
        let dir = temp_dir("missing").join("nope");
        let list = list_notes_in(&dir, None);
        assert!(!list.folder_exists);
        assert!(list.items.is_empty());
    }

    #[test]
    fn a_note_without_a_date_falls_back_to_the_file_time() {
        let dir = temp_dir("mtime");
        std::fs::write(dir.join("x.md"), "---\ntitle: \"Bez datuma\"\n---\n\n# Bez datuma\n\nTekst\n").unwrap();
        let list = list_notes_in(&dir, None);
        assert_eq!(list.items.len(), 1);
        assert!(list.items[0].date_iso.starts_with("20"), "got {}", list.items[0].date_iso);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn search_hits_title_summary_and_transcript_case_insensitively() {
        let dir = temp_dir("search");
        std::fs::write(
            dir.join("2026-11-17 1000 Alfa.md"),
            contract_note("Alfa", "2026-11-17T10:00:00+01:00", "## Sažetak\n\nGovorili o BUDŽETU.", "[00:01] Ja: x"),
        )
        .unwrap();
        std::fs::write(
            dir.join("2026-11-17 1100 Beta.md"),
            contract_note("Beta", "2026-11-17T11:00:00+01:00", "## Sažetak\n\nNista.", "[00:01] Oni: pominjemo Rivian"),
        )
        .unwrap();
        std::fs::write(
            dir.join("2026-11-17 1200 Gama.md"),
            contract_note("Gama", "2026-11-17T12:00:00+01:00", "## Sažetak\n\nNista.", "[00:01] Ja: x"),
        )
        .unwrap();
        let titles = |q: &str| -> Vec<String> {
            list_notes_in(&dir, Some(q)).items.into_iter().map(|i| i.title).collect()
        };
        assert_eq!(titles("alfa"), ["Alfa"], "title");
        assert_eq!(titles("budžet"), ["Alfa"], "summary, case-insensitive");
        assert_eq!(titles("RIVIAN"), ["Beta"], "transcript");
        assert!(titles("nema ga").is_empty());
        assert_eq!(titles("  ").len(), 3, "a blank query lists everything");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn actions_are_counted_only_in_the_akcije_section() {
        assert_eq!(count_actions(SUMMARY), 2);
        assert_eq!(count_actions("## Odluke\n\n- [ ] nije akcija"), 0);
        assert_eq!(count_actions("## Akcije\n\n- [ ] a\n## Drugo\n- [ ] b"), 1);
        assert_eq!(count_actions(""), 0);
    }

    #[test]
    fn transcript_lines_split_into_time_speaker_and_text() {
        let lines = parse_transcript("[00:12] Oni: Hajde: krenimo\n\n[1:02:03] Ja: ok\nbez oznake");
        assert_eq!(
            lines,
            vec![
                TranscriptLine { ts: "00:12".into(), speaker: "Oni".into(), text: "Hajde: krenimo".into() },
                TranscriptLine { ts: "1:02:03".into(), speaker: "Ja".into(), text: "ok".into() },
                TranscriptLine { ts: String::new(), speaker: String::new(), text: "bez oznake".into() },
            ]
        );
    }

    #[test]
    fn get_note_returns_the_parts_and_refuses_paths_outside_the_folder() {
        let dir = temp_dir("get");
        let outside = temp_dir("outside");
        let file = dir.join("2026-11-17 1405 Rivian prep.md");
        std::fs::write(&file, contract_note("Rivian prep", "2026-11-17T14:05:00+01:00", SUMMARY, "[00:12] Oni: Hajde")).unwrap();
        let view = get_note_in(&dir, &file).unwrap();
        assert_eq!(view.title, "Rivian prep");
        assert_eq!(view.transcript.len(), 1);
        assert!(view.summary_md.starts_with("## Sažetak"));

        // Outside the folder, a `..` escape, and a non-.md file inside the folder.
        let stray = outside.join("x.md");
        std::fs::write(&stray, "---\nmuninn: 1\n---\n").unwrap();
        assert!(get_note_in(&dir, &stray).is_err());
        let escape = dir.join("..").join(outside.file_name().unwrap()).join("x.md");
        assert!(get_note_in(&dir, &escape).is_err());
        let txt = dir.join("a.txt");
        std::fs::write(&txt, "x").unwrap();
        assert!(get_note_in(&dir, &txt).is_err());
        std::fs::remove_dir_all(&dir).unwrap();
        std::fs::remove_dir_all(&outside).unwrap();
    }

    #[test]
    fn obsidian_vault_list_and_containment() {
        let json = r#"{"vaults":{"a":{"path":"/Users/d/Obsidian","ts":1},"b":{"path":"/Users/d/Vir/vir","open":true}},"cli":true}"#;
        let vaults = vaults_from_obsidian_json(json).expect("parses");
        assert_eq!(vaults.len(), 2);
        assert!(inside_any_vault(Path::new("/Users/d/Obsidian/Meetings/x.md"), &vaults));
        assert!(inside_any_vault(Path::new("/Users/d/Obsidian"), &vaults));
        assert!(!inside_any_vault(Path::new("/Users/d/ObsidianOld/x.md"), &vaults));
        assert!(!inside_any_vault(Path::new("/Users/d/Notes/x.md"), &vaults));
        assert!(vaults_from_obsidian_json("not json").is_none());
        assert!(vaults_from_obsidian_json("{}").is_none());
    }

    #[test]
    fn trash_refuses_paths_outside_the_folder_and_leaves_them() {
        let dir = temp_dir("trash");
        let outside = temp_dir("trash-outside");
        let stray = outside.join("x.md");
        std::fs::write(&stray, "---\nmuninn: 1\n---\n").unwrap();
        assert!(trash_note_in(&dir, &stray).is_err());
        let escape = dir.join("..").join(outside.file_name().unwrap()).join("x.md");
        assert!(trash_note_in(&dir, &escape).is_err());
        assert!(stray.exists());
        std::fs::remove_dir_all(&dir).unwrap();
        std::fs::remove_dir_all(&outside).unwrap();
    }

    #[test]
    fn percent_encoding_covers_spaces_diacritics_and_reserved_characters() {
        assert_eq!(percent_encode_path("/a b/c"), "/a%20b/c");
        assert_eq!(percent_encode_path("ä"), "%C3%A4");
        assert_eq!(percent_encode_path("š"), "%C5%A1");
        assert_eq!(percent_encode_path("a&b"), "a%26b");
        assert_eq!(percent_encode_path("a#b"), "a%23b");
        assert_eq!(percent_encode_path("100%"), "100%25");
        assert_eq!(percent_encode_path("/Users/x/N-1_a.b~c"), "/Users/x/N-1_a.b~c");
        assert_eq!(
            obsidian_url(Path::new("/Users/d/Obsidian/2026-11-17 1405 Sastanak č.md")),
            "obsidian://open?path=/Users/d/Obsidian/2026-11-17%201405%20Sastanak%20%C4%8D.md"
        );
    }
}
