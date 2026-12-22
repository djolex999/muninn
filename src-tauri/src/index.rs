//! The SQLite index of the notes folder (derived data: the Markdown files are the truth).
//! `notes`, `actions` and an FTS5 table `fts`; rebuilt from the files on demand.
//!
//! FTS5 comes from `libsqlite3-sys`'s `bundled` build, which compiles SQLite with
//! `-DSQLITE_ENABLE_FTS5` (see the `fts5_is_compiled_in` test).

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::UNIX_EPOCH;

use rusqlite::{params, Connection};
use serde::Serialize;
use specta::Type;

use crate::actions;
use crate::error::AppError;
use crate::meetings::{date_of, title_of};
use crate::notes::{self, Note};

/// Bump when the schema changes: an older database is deleted and rebuilt.
pub const SCHEMA_VERSION: i32 = 3;

const SCHEMA: &str = "
CREATE TABLE notes(
    id TEXT NOT NULL,
    path TEXT NOT NULL UNIQUE,
    title TEXT NOT NULL,
    date_iso TEXT NOT NULL,
    date_ts INTEGER NOT NULL,
    kind TEXT NOT NULL,
    duration_min INTEGER NOT NULL,
    mode TEXT,
    project TEXT,
    language TEXT NOT NULL,
    summary_engine TEXT,
    mtime INTEGER NOT NULL,
    size INTEGER NOT NULL
);
CREATE INDEX notes_date ON notes(date_ts);
CREATE TABLE actions(
    id INTEGER PRIMARY KEY,
    note_path TEXT NOT NULL,
    line_no INTEGER NOT NULL,
    owner TEXT NOT NULL,
    owner_name TEXT,
    text TEXT NOT NULL,
    due TEXT,
    done INTEGER NOT NULL
);
CREATE INDEX actions_note ON actions(note_path);
CREATE TABLE note_people(
    note_path TEXT NOT NULL,
    name TEXT NOT NULL,
    key TEXT NOT NULL
);
CREATE INDEX note_people_key ON note_people(key);
CREATE INDEX note_people_note ON note_people(note_path);
CREATE VIRTUAL TABLE fts USING fts5(
    title, summary, my_notes, transcript, path UNINDEXED,
    tokenize = 'unicode61 remove_diacritics 2'
);
";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Type)]
pub struct IndexReport {
    /// Notes in the index after the run.
    pub notes: u32,
    /// Files that could not be read or are not notes.
    pub skipped: u32,
}

fn db_err(e: impl std::fmt::Display) -> AppError {
    AppError::Internal {
        message: format!("index: {e}"),
    }
}

fn create(conn: &Connection) -> Result<(), AppError> {
    conn.busy_timeout(std::time::Duration::from_secs(5)).map_err(db_err)?;
    conn.execute_batch(SCHEMA).map_err(db_err)?;
    conn.pragma_update(None, "user_version", SCHEMA_VERSION).map_err(db_err)
}

/// The file is a database that answers a query (not corrupt), whatever its version.
fn is_readable(conn: &Connection) -> bool {
    conn.busy_timeout(std::time::Duration::from_secs(5)).is_ok()
        && conn.query_row("SELECT count(*) FROM sqlite_master", [], |r| r.get::<_, i64>(0)).is_ok()
}

fn is_current(conn: &Connection) -> bool {
    conn.busy_timeout(std::time::Duration::from_secs(5)).is_ok()
        && conn
            .pragma_query_value(None, "user_version", |r| r.get::<_, i32>(0))
            .is_ok_and(|v| v == SCHEMA_VERSION)
        // A corrupt file can still report a version: touch the tables too.
        && conn.query_row("SELECT count(*) FROM notes", [], |r| r.get::<_, i64>(0)).is_ok()
}

/// A fresh database in memory (tests).
#[cfg(test)]
pub fn open_in_memory() -> Result<Connection, AppError> {
    let conn = Connection::open_in_memory().map_err(db_err)?;
    create(&conn)?;
    Ok(conn)
}

/// Opens (creating it if needed) the index file. A different `user_version` or an unreadable file
/// is set aside as `<name>.bad` and created again: notes are the source of truth, but the user's
/// map merges live only here, so the old file is kept for recovery by hand.
///
/// One `open` at a time per process: two first opens could otherwise race, one seeing the other's
/// half-created file as "not current" and deleting it under that connection. The same file also
/// holds the Vir retry queue (`vir_store`).
pub fn open(db_path: &Path) -> Result<Connection, AppError> {
    static OPEN_LOCK: Mutex<()> = Mutex::new(());
    // The guard protects no data, so a poisoned lock (a panic in another `open`) is safe to reuse.
    let _guard = OPEN_LOCK.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    if let Some(parent) = db_path.parent() {
        std::fs::create_dir_all(parent).map_err(AppError::io)?;
    }
    if db_path.exists() {
        if let Ok(conn) = Connection::open(db_path) {
            if is_current(&conn) {
                return Ok(conn);
            }
            // An older schema that still reads: drop only the versioned tables, so the tables kept
            // outside the schema (the map's paid Huginn reading, the Vir queue) survive the bump.
            if is_readable(&conn) && conn.execute_batch(DROP_VERSIONED).is_ok() && create(&conn).is_ok() {
                return Ok(conn);
            }
        }
        set_db_aside(db_path);
    }
    let conn = Connection::open(db_path).map_err(db_err)?;
    create(&conn)?;
    Ok(conn)
}

/// Renames the file and its companions, replacing an earlier `.bad`. A companion left behind would
/// be replayed into the new database, so whatever cannot be renamed is removed.
fn set_db_aside(db_path: &Path) {
    let name = db_path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    for suffix in ["", "-wal", "-shm", "-journal"] {
        let from = db_path.with_file_name(format!("{name}{suffix}"));
        if from.exists() && std::fs::rename(&from, db_path.with_file_name(format!("{name}.bad{suffix}"))).is_err() {
            let _ = std::fs::remove_file(&from);
        }
    }
}

fn mtime_nanos(meta: &std::fs::Metadata) -> i64 {
    meta.modified()
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map_or(0, |d| i64::try_from(d.as_nanos()).unwrap_or(i64::MAX))
}

/// The id of a note without one (meet.py notes): its file name, lowercase ASCII with hyphens
/// (`2026-11-17 1405 Title.md` becomes `2026-11-17-1405-title`).
fn id_of(note: &Note, path: &Path) -> String {
    if !note.meta.id.trim().is_empty() {
        return note.meta.id.clone();
    }
    let stem = path.file_stem().and_then(|s| s.to_str()).unwrap_or("note");
    let slug = notes::slug(stem);
    if slug.is_empty() { "note".to_owned() } else { slug }
}

/// The summary as the search should see it: without the trailing `<!--L:n-->` notepad links, which
/// are not words the user wrote or the model said (a search for `L:2` or `--` would hit them, and
/// the snippet would show them).
fn without_line_markers(summary: &str) -> String {
    summary
        .lines()
        .map(|line| {
            let mut line = line;
            loop {
                let stripped = actions::strip_line_comment(line);
                if stripped.len() == line.len() {
                    break line;
                }
                line = stripped;
            }
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// Replaces everything stored about one note file.
fn index_file(conn: &Connection, path: &Path, mtime: i64, size: i64) -> Result<(), AppError> {
    let text = std::fs::read_to_string(path)
        .map_err(|e| AppError::io(format!("{}: {e}", path.display())))?;
    let note = notes::parse_note_loose(&text)?;
    let path_s = path.to_string_lossy().into_owned();
    let date = date_of(&note, path);
    let title = title_of(&note, path);

    delete_file(conn, &path_s)?;
    conn.execute(
        "INSERT INTO notes(id, path, title, date_iso, date_ts, kind, duration_min, mode, project, \
         language, summary_engine, mtime, size) VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13)",
        params![
            id_of(&note, path),
            path_s,
            title,
            date.to_rfc3339(),
            date.timestamp(),
            note.meta.kind,
            note.meta.duration_min,
            note.meta.mode,
            note.meta.project,
            note.meta.language,
            note.meta.summary_engine,
            mtime,
            size,
        ],
    )
    .map_err(db_err)?;
    let row_id = conn.last_insert_rowid();

    let my_notes = note
        .my_notes
        .iter()
        .map(notes::ParsedNoteLine::display)
        .collect::<Vec<_>>()
        .join("\n");
    conn.execute(
        "INSERT INTO fts(rowid, title, summary, my_notes, transcript, path) VALUES (?1,?2,?3,?4,?5,?6)",
        params![row_id, title, without_line_markers(&note.summary_md), my_notes, note.transcript, path_s],
    )
    .map_err(db_err)?;

    // The meeting map's people (spec 2026-11-26): frontmatter `people` and `invited`, track labels
    // and unnamed voices dropped, each person once.
    let mut seen: Vec<String> = Vec::new();
    for name in note.meta.people.iter().chain(&note.meta.invited).filter_map(|l| crate::people::clean_person(l)) {
        let key = crate::people::person_key(&name);
        if seen.contains(&key) {
            continue;
        }
        conn.execute(
            "INSERT INTO note_people(note_path, name, key) VALUES (?1,?2,?3)",
            params![path_s, name, key],
        )
        .map_err(db_err)?;
        seen.push(key);
    }

    let mut insert = conn
        .prepare(
            "INSERT INTO actions(note_path, line_no, owner, owner_name, text, due, done) \
             VALUES (?1,?2,?3,?4,?5,?6,?7)",
        )
        .map_err(db_err)?;
    for a in actions::parse_actions(&text) {
        insert
            .execute(params![
                path_s,
                a.line_no,
                a.owner.as_str(),
                a.owner.name(),
                a.text,
                a.due.map(|d| d.format("%Y-%m-%d").to_string()),
                a.done,
            ])
            .map_err(db_err)?;
    }

    Ok(())
}

/// The key two spellings of a name share: lowercase, no diacritics, `đ` as `dj`, so `Nevena` =
/// `nevena` and `Đorđe` = `Djordje`. This is the M22 folding (`queries::fold`) plus `dj`, because
/// the plain fold alone makes `Đorđe` into `dorde`. Nothing fuzzier than this.
pub fn person_key(name: &str) -> String {
    crate::people::person_key(name)
}

fn delete_file(conn: &Connection, path: &str) -> Result<(), AppError> {
    conn.execute(
        "DELETE FROM fts WHERE rowid IN (SELECT rowid FROM notes WHERE path = ?1)",
        params![path],
    )
    .map_err(db_err)?;
    conn.execute("DELETE FROM actions WHERE note_path = ?1", params![path]).map_err(db_err)?;
    conn.execute("DELETE FROM note_people WHERE note_path = ?1", params![path]).map_err(db_err)?;
    conn.execute("DELETE FROM notes WHERE path = ?1", params![path]).map_err(db_err)?;
    Ok(())
}

/// Brings the index in line with the `*.md` files in `folder` and its `Ideas/` and `Moments/`
/// subfolders (`notes::note_files`): new and changed files
/// (by modification time and size) are read again, rows of deleted files are removed. Unreadable
/// or malformed files are skipped and counted. A folder that cannot be read (missing, unmounted)
/// is an error and leaves the index as it was: it must not look like a vault with no notes.
pub fn reindex(conn: &Connection, folder: &Path) -> Result<IndexReport, AppError> {
    let folder = folder.canonicalize().unwrap_or_else(|_| folder.to_path_buf());
    let mut known: HashMap<String, (i64, i64)> = HashMap::new();
    {
        let mut stmt = conn.prepare("SELECT path, mtime, size FROM notes").map_err(db_err)?;
        let rows = stmt
            .query_map([], |r| Ok((r.get::<_, String>(0)?, (r.get::<_, i64>(1)?, r.get::<_, i64>(2)?))))
            .map_err(db_err)?;
        for row in rows {
            let (path, sig) = row.map_err(db_err)?;
            known.insert(path, sig);
        }
    }

    // Before anything is touched: an unreadable folder is an error and the rows stay.
    let files = notes::try_note_files(&folder)?;
    let tx = conn.unchecked_transaction().map_err(db_err)?;
    let mut skipped = 0u32;
    let mut seen: Vec<String> = Vec::new();
    for path in files {
        let Ok(meta) = std::fs::metadata(&path) else { continue };
        if !meta.is_file() {
            continue;
        }
        let path_s = path.to_string_lossy().into_owned();
        let sig = (mtime_nanos(&meta), i64::try_from(meta.len()).unwrap_or(i64::MAX));
        if known.get(&path_s) == Some(&sig) {
            seen.push(path_s);
            continue;
        }
        match index_file(&tx, &path, sig.0, sig.1) {
            Ok(()) => seen.push(path_s),
            Err(_) => {
                // A file that no longer parses must not keep its old rows.
                delete_file(&tx, &path_s)?;
                skipped += 1;
            }
        }
    }
    let seen_set: std::collections::HashSet<&String> = seen.iter().collect();
    for path in known.keys().filter(|p| !seen_set.contains(p)) {
        delete_file(&tx, path)?;
    }
    tx.commit().map_err(db_err)?;
    Ok(IndexReport {
        notes: u32::try_from(seen.len()).unwrap_or(u32::MAX),
        skipped,
    })
}

/// The tables `SCHEMA` creates (and their indexes go with them). Everything else in the file is
/// kept on a rebuild or a schema bump.
const DROP_VERSIONED: &str =
    "DROP TABLE IF EXISTS fts; DROP TABLE IF EXISTS actions; DROP TABLE IF EXISTS note_people; DROP TABLE IF EXISTS people; DROP TABLE IF EXISTS notes;";

/// Drops everything and indexes the folder again.
pub fn rebuild(conn: &Connection, folder: &Path) -> Result<IndexReport, AppError> {
    conn.execute_batch(
        DROP_VERSIONED,
    )
    .map_err(db_err)?;
    conn.execute_batch(SCHEMA).map_err(db_err)?;
    reindex(conn, folder)
}

/// Reads one note file into the index again, whatever its stored signature.
pub fn reindex_file(conn: &Connection, path: &Path) -> Result<(), AppError> {
    let meta = std::fs::metadata(path).map_err(|e| AppError::io(format!("{}: {e}", path.display())))?;
    let tx = conn.unchecked_transaction().map_err(db_err)?;
    index_file(&tx, path, mtime_nanos(&meta), i64::try_from(meta.len()).unwrap_or(i64::MAX))?;
    tx.commit().map_err(db_err)
}

/// A note moved from `old` to `new` (a rename): the rows of `old` go, `new` is read in, in one
/// transaction. Done states of actions come from the note text, so they carry over.
pub fn move_file(conn: &Connection, old: &Path, new: &Path) -> Result<(), AppError> {
    let meta = std::fs::metadata(new).map_err(|e| AppError::io(format!("{}: {e}", new.display())))?;
    let tx = conn.unchecked_transaction().map_err(db_err)?;
    delete_file(&tx, &old.to_string_lossy())?;
    index_file(&tx, new, mtime_nanos(&meta), i64::try_from(meta.len()).unwrap_or(i64::MAX))?;
    tx.commit().map_err(db_err)
}

/// Every project used in the notes, most used first, then by name.
pub fn projects(conn: &Connection) -> Result<Vec<String>, AppError> {
    let mut stmt = conn
        .prepare(
            "SELECT project FROM notes WHERE project IS NOT NULL AND trim(project) <> ''
             GROUP BY project ORDER BY count(*) DESC, project COLLATE NOCASE, project",
        )
        .map_err(db_err)?;
    let rows = stmt.query_map([], |r| r.get(0)).map_err(db_err)?;
    rows.collect::<Result<_, _>>().map_err(db_err)
}

/// Where the index lives: `index.sqlite` in the app data directory.
pub fn db_path(app: &tauri::AppHandle) -> Result<PathBuf, AppError> {
    use tauri::Manager;
    Ok(app.path().app_data_dir().map_err(AppError::io)?.join("index.sqlite"))
}

/// Reindexes in the background (startup, after a note is written). Never blocks the caller; the
/// report is only logged when files were skipped.
pub fn reindex_in_background(app: &tauri::AppHandle) {
    use tauri::Manager;
    let Some(state) = app.try_state::<crate::state::AppState>() else {
        return;
    };
    let (Ok(folder), Ok(db)) = (state.settings_snapshot().notes_dir(), db_path(app)) else {
        return;
    };
    std::thread::spawn(move || {
        match open(&db).and_then(|conn| reindex(&conn, &folder)) {
            Ok(report) if report.skipped > 0 => {
                eprintln!("index: skipped {} unreadable or malformed file(s)", report.skipped);
            }
            Ok(_) => {}
            Err(e) => eprintln!("index: {e}"),
        }
    });
}

#[cfg(test)]
pub mod tests {
    use super::*;

    pub fn temp_dir(tag: &str) -> PathBuf {
        let nanos = std::time::SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        // The clock alone is not unique: two parallel tests with one tag got the same folder.
        static SEQ: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
        let seq = SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!("muninn-idx-{tag}-{}-{nanos}-{seq}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    /// A contract note.
    pub fn note_text(date: &str, title: &str, kind: &str, summary: &str, transcript: &str) -> String {
        let quoted: String = transcript.lines().map(|l| format!("> {l}\n")).collect();
        format!(
            "---\nmuninn: 1\nsource: muninn\nkind: {kind}\nid: x\ndate: {date}\ntitle: \"{title}\"\n\
duration_min: 30\nmode: online\npeople: []\nproject: null\nlanguage: sr\nsummary_engine: claude\n\
consent: none\nconsent_at: null\naudio_deleted: false\nurl: null\n---\n\n# {title}\n\n{summary}\n\n\
> [!note]- Transkript\n{quoted}"
        )
    }

    pub fn write(dir: &Path, name: &str, text: &str) -> PathBuf {
        let p = dir.join(name);
        std::fs::write(&p, text).unwrap();
        p
    }

    fn count(conn: &Connection, table: &str) -> i64 {
        conn.query_row(&format!("SELECT count(*) FROM {table}"), [], |r| r.get(0)).unwrap()
    }

    #[test]
    fn fts5_is_compiled_in() {
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch("CREATE VIRTUAL TABLE t USING fts5(x); INSERT INTO t(x) VALUES ('hello brave world');")
            .unwrap();
        let hit: String = conn
            .query_row("SELECT x FROM t WHERE t MATCH 'brave'", [], |r| r.get(0))
            .unwrap();
        assert_eq!(hit, "hello brave world");
        let none: Result<String, _> = conn.query_row("SELECT x FROM t WHERE t MATCH 'absent'", [], |r| r.get(0));
        assert!(none.is_err());
    }

    #[test]
    fn projects_are_listed_once_most_used_first_without_blanks() {
        let dir = temp_dir("projects");
        for (i, p) in ["job", "null", "game-jam", "\"game-jam\"", "\"\"", "Alfa"].iter().enumerate() {
            let text = note_text("2026-11-17T14:05:00+01:00", "T", "meeting", "X", "a");
            assert!(text.contains("project: null\n"));
            write(&dir, &format!("{i}.md"), &text.replacen("project: null", &format!("project: {p}"), 1));
        }
        let conn = open_in_memory().unwrap();
        reindex(&conn, &dir).unwrap();
        assert_eq!(projects(&conn).unwrap(), ["game-jam", "Alfa", "job"]);
    }

    fn sample(dir: &Path) {
        write(
            dir,
            "2026-11-17 1405 Alpha.md",
            &note_text(
                "2026-11-17T14:05:00+01:00",
                "Alpha",
                "meeting",
                "## Sažetak\nAbout pricing.\n\n## Akcije\n- [ ] Ja: Send quote (rok: 2026-11-20)\n- [x] Oni: Sign\n",
                "[00:01] Ja: zdravo",
            ),
        );
        write(
            dir,
            "2026-11-18 0900 Beta.md",
            &note_text("2026-11-18T09:00:00+01:00", "Beta", "meeting", "## Akcije\nNema.\n", "[00:01] Oni: hello"),
        );
        write(dir, "broken.md", "no frontmatter here");
        write(dir, "ignored.txt", "x");
    }

    fn with_people(text: &str, people: &str, invited: &str) -> String {
        let t = text.replacen("people: []", &format!("people: {people}"), 1);
        if invited.is_empty() {
            t
        } else {
            t.replacen("project: null", &format!("project: null\ninvited: {invited}"), 1)
        }
    }

    /// By file name: the index stores the resolved path (/private/var/... for a temp dir, `\` separators
    /// on Windows; SQLite LIKE has no default escape, so `\` is literal).
    fn people_of(conn: &Connection, path: &Path) -> Vec<String> {
        let name = path.file_name().unwrap().to_string_lossy().into_owned();
        let mut st = conn
            .prepare("SELECT name FROM note_people WHERE (note_path LIKE '%/' || ?1 OR note_path LIKE '%\\' || ?1) ORDER BY name")
            .unwrap();
        st.query_map(params![name], |r| r.get(0)).unwrap().map(Result::unwrap).collect()
    }

    #[test]
    fn people_and_invited_are_indexed_once_each() {
        let dir = temp_dir("people");
        let base = note_text("2026-11-23T19:57:00+01:00", "Game Jam", "meeting", "## Sažetak\n\nNema.", "x");
        let text = with_people(&base, r#"["Ja", "Oni", "Nevena (Osoba 2)", "Osoba 3"]"#, r#"["Nevena", "Marko Ilić"]"#);
        let p = write(&dir, "2026-11-23 1957 Game Jam.md", &text);
        let conn = open_in_memory().unwrap();
        reindex(&conn, &dir).unwrap();
        assert_eq!(people_of(&conn, &p), ["Marko Ilić", "Nevena"]);
        let key: String = conn
            .query_row("SELECT key FROM note_people WHERE name = 'Marko Ilić'", [], |r| r.get(0))
            .unwrap();
        assert_eq!(key, "marko ilic");
    }

    #[test]
    fn reindexing_a_note_replaces_its_people() {
        let dir = temp_dir("people-re");
        let base = note_text("2026-11-23T19:57:00+01:00", "Sync", "meeting", "## Sažetak\n\nNema.", "x");
        let p = write(&dir, "2026-11-23 1957 Sync.md", &with_people(&base, r#"["Ja", "Nevena"]"#, ""));
        let conn = open_in_memory().unwrap();
        reindex(&conn, &dir).unwrap();
        assert_eq!(people_of(&conn, &p), ["Nevena"]);
        std::fs::write(&p, with_people(&base, r#"["Ja", "Marko"]"#, "")).unwrap();
        // The app passes the same (resolved) path the index stores.
        reindex_file(&conn, &p.canonicalize().unwrap()).unwrap();
        assert_eq!(people_of(&conn, &p), ["Marko"]);
    }

    #[test]
    fn schema_version_is_3() {
        assert_eq!(SCHEMA_VERSION, 3);
    }

    #[test]
    fn reindex_counts_notes_and_skips() {
        let dir = temp_dir("basic");
        sample(&dir);
        let conn = open_in_memory().unwrap();
        let r = reindex(&conn, &dir).unwrap();
        assert_eq!(r, IndexReport { notes: 2, skipped: 1 });
        assert_eq!(count(&conn, "notes"), 2);
        assert_eq!(count(&conn, "fts"), 2);
        assert_eq!(count(&conn, "actions"), 2);
    }

    /// M28: `Osoba 2: ...` and `Isidora (Osoba 2): ...` index as owner `person` with the name in
    /// `owner_name` and the text after the colon, and a tick changes exactly one byte.
    #[test]
    fn osoba_action_lines_index_as_free_text_and_tick_without_other_changes() {
        let dir = temp_dir("osoba");
        let summary = "## Akcije\n- [ ] Ja: Pošalji ponudu\n- [ ] Osoba 2: Pošalje račun (rok: 2026-11-25)\n- [ ] Isidora (Osoba 2): Javi se klijentu\n";
        let path = write(
            &dir,
            "2026-11-23 1800 Osobe.md",
            &note_text("2026-11-23T18:00:00+01:00", "Osobe", "meeting", summary, "[00:01] Osoba 2: zdravo"),
        );
        let conn = open_in_memory().unwrap();
        reindex(&conn, &dir).unwrap();
        let rows: Vec<String> = conn
            .prepare("SELECT owner||'|'||ifnull(owner_name,'-')||'|'||text||'|'||ifnull(due,'-')||'|'||done FROM actions ORDER BY line_no")
            .unwrap()
            .query_map([], |r| r.get(0))
            .unwrap()
            .map(Result::unwrap)
            .collect();
        assert_eq!(
            rows,
            vec![
                "me|-|Pošalji ponudu|-|0",
                "person|Osoba 2|Pošalje račun|2026-11-25|0",
                "person|Isidora|Javi se klijentu|-|0",
            ]
        );

        let before = std::fs::read_to_string(&path).unwrap();
        let lines: Vec<(u32, String)> = actions::parse_actions(&before)
            .into_iter()
            .filter(|a| a.owner.name().is_some())
            .map(|a| (a.line_no, a.text))
            .collect();
        assert_eq!(lines.len(), 2);
        for (line_no, text) in lines {
            let ticked = actions::with_action_done(&before, line_no, &text, true).unwrap();
            assert_eq!(ticked.len(), before.len());
            let diff = before.bytes().zip(ticked.bytes()).filter(|(a, b)| a != b).count();
            assert_eq!(diff, 1, "only the checkbox byte changes: {text}");
            assert_eq!(actions::with_action_done(&ticked, line_no, &text, false).unwrap(), before);
        }
    }

    /// A contract note with a `people` list and optional `invited` names.
    pub fn note_with_people(title: &str, date: &str, people: &str, invited: &str, summary: &str) -> String {
        let base = note_text(date, title, "meeting", summary, "[00:01] Ja: x");
        let extra = if invited.is_empty() { String::new() } else { format!("invited: [{invited}]\n") };
        base.replacen("people: []\n", &format!("people: [{people}]\n{extra}"), 1)
    }

    fn people_rows(conn: &Connection) -> Vec<String> {
        conn.prepare("SELECT n.title||'|'||p.name FROM note_people p JOIN notes n ON n.path = p.note_path ORDER BY n.title, p.rowid")
            .unwrap()
            .query_map([], |r| r.get(0))
            .unwrap()
            .map(Result::unwrap)
            .collect()
    }

    #[test]
    fn people_come_from_people_and_invited_without_ja_oni_osoba_and_duplicates() {
        let dir = temp_dir("people");
        write(
            &dir,
            "2026-11-20 1000 A.md",
            &note_with_people(
                "A",
                "2026-11-20T10:00:00+01:00",
                "\"Ja\", \"Oni\", \"Osoba 2\", \"osoba 10\", \"Nevena\", \"nevena\"",
                "\"NEVENA\", \"Đorđe  Marković\", \"Djordje Marković\", \"Mila (Adapty)\"",
                "## Akcije\nNema.\n",
            ),
        );
        let conn = open_in_memory().unwrap();
        reindex(&conn, &dir).unwrap();
        assert_eq!(people_rows(&conn), vec!["A|Nevena", "A|Đorđe Marković", "A|Mila (Adapty)"]);
        // The same file indexed again does not double the rows.
        // (`reindex` stores canonical paths, so the file is named the same way.)
        let canonical = dir.canonicalize().unwrap().join("2026-11-20 1000 A.md");
        reindex_file(&conn, &canonical).unwrap();
        assert_eq!(people_rows(&conn).len(), 3);
        // A note that is gone takes its people with it.
        std::fs::remove_file(dir.join("2026-11-20 1000 A.md")).unwrap();
        reindex(&conn, &dir).unwrap();
        assert!(people_rows(&conn).is_empty());
    }

    #[test]
    fn person_keys_fold_case_and_diacritics_only() {
        assert_eq!(person_key("Nevena"), person_key("nevena"));
        assert_eq!(person_key("Đorđe"), person_key("Djordje"));
        assert_eq!(person_key("Šošić"), person_key("sosic"));
        assert_ne!(person_key("Nevena"), person_key("Neven"));
        assert_ne!(person_key("Nevena"), person_key("Nevena Petrović"));
    }

    // M28: the installed realtime build wrote version 2 (note_people, no `owner_name`); opening it
    // with version 3 rebuilds, so the owner names and the People page work.
    #[test]
    fn a_schema_bump_keeps_the_tables_outside_the_schema() {
        let dir = temp_dir("bump-keeps");
        let db = dir.join("index.sqlite");
        {
            let conn = Connection::open(&db).unwrap();
            conn.execute_batch("CREATE TABLE notes(path TEXT); PRAGMA user_version = 2;").unwrap();
            crate::entities::ensure_tables(&conn).unwrap();
            conn.execute("INSERT INTO entities(hash, kind, name, key) VALUES ('h','person','Nevena','nevena')", [])
                .unwrap();
        }
        let conn = open(&db).unwrap();
        assert_eq!(count(&conn, "entities"), 1, "the paid map reading survived the bump");
        assert_eq!(count(&conn, "notes"), 0);
        let v: i32 = conn.pragma_query_value(None, "user_version", |r| r.get(0)).unwrap();
        assert_eq!(v, SCHEMA_VERSION);
    }

    #[test]
    fn an_older_database_is_rebuilt_with_note_people_and_owner_names() {
        let dir = temp_dir("v1");
        let db = dir.join("index.sqlite");
        {
            let conn = Connection::open(&db).unwrap();
            conn.execute_batch(
                "CREATE TABLE notes(path TEXT); CREATE TABLE actions(owner TEXT, text TEXT); \
                 CREATE TABLE note_people(note_path TEXT, name TEXT, key TEXT); PRAGMA user_version = 2;",
            )
            .unwrap();
        }
        let conn = open(&db).unwrap();
        assert_eq!(count(&conn, "note_people"), 0);
        conn.execute("INSERT INTO actions(note_path, line_no, owner, owner_name, text, done) VALUES ('p',1,'person','N','t',0)", [])
            .unwrap();
    }

    #[test]
    fn incremental_reindex_handles_modified_deleted_and_unchanged() {
        let dir = temp_dir("incr");
        sample(&dir);
        let conn = open_in_memory().unwrap();
        reindex(&conn, &dir).unwrap();

        // Make "unchanged" detectable: a sentinel row edit that a re-read would overwrite.
        conn.execute("UPDATE notes SET title = 'SENTINEL' WHERE title = 'Beta'", []).unwrap();

        // Modified (size changes), deleted, and a new file.
        write(
            &dir,
            "2026-11-17 1405 Alpha.md",
            &note_text("2026-11-17T14:05:00+01:00", "Alpha two", "meeting", "## Akcije\n- [ ] Ja: Only one\n", "x"),
        );
        std::fs::remove_file(dir.join("broken.md")).unwrap();
        write(
            &dir,
            "2026-11-19 1000 Gamma.md",
            &note_text("2026-11-19T10:00:00+01:00", "Gamma", "meeting", "## Akcije\nNema.\n", "y"),
        );
        let r = reindex(&conn, &dir).unwrap();
        assert_eq!(r, IndexReport { notes: 3, skipped: 0 });
        let titles: Vec<String> = conn
            .prepare("SELECT title FROM notes ORDER BY date_ts")
            .unwrap()
            .query_map([], |r| r.get(0))
            .unwrap()
            .map(Result::unwrap)
            .collect();
        assert_eq!(titles, vec!["Alpha two", "SENTINEL", "Gamma"]);
        assert_eq!(count(&conn, "actions"), 1);
        assert_eq!(count(&conn, "fts"), 3);

        std::fs::remove_file(dir.join("2026-11-18 0900 Beta.md")).unwrap();
        let r = reindex(&conn, &dir).unwrap();
        assert_eq!(r.notes, 2);
        assert_eq!(count(&conn, "notes"), 2);
        assert_eq!(count(&conn, "fts"), 2);
    }

    fn dump(conn: &Connection) -> Vec<String> {
        let mut out: Vec<String> = conn
            .prepare("SELECT id||'|'||path||'|'||title||'|'||date_ts||'|'||kind FROM notes")
            .unwrap()
            .query_map([], |r| r.get(0))
            .unwrap()
            .map(Result::unwrap)
            .collect();
        out.extend(
            conn.prepare("SELECT note_path||'|'||line_no||'|'||owner||'|'||text||'|'||ifnull(due,'-')||'|'||done FROM actions")
                .unwrap()
                .query_map([], |r| r.get(0))
                .unwrap()
                .map(Result::unwrap),
        );
        out.sort();
        out
    }

    #[test]
    fn rebuild_equals_incremental_result() {
        let dir = temp_dir("rebuild");
        sample(&dir);
        let a = open_in_memory().unwrap();
        reindex(&a, &dir).unwrap();
        write(
            &dir,
            "2026-11-19 1000 Gamma.md",
            &note_text("2026-11-19T10:00:00+01:00", "Gamma", "idea", "## Akcije\n- [ ] Oni: Call\n", "y"),
        );
        reindex(&a, &dir).unwrap();
        let b = open_in_memory().unwrap();
        rebuild(&b, &dir).unwrap();
        assert_eq!(dump(&a), dump(&b));
        // Rebuilding an already-filled index gives the same again.
        rebuild(&a, &dir).unwrap();
        assert_eq!(dump(&a), dump(&b));
    }

    #[test]
    fn old_notes_without_the_muninn_key_index_as_meetings() {
        let dir = temp_dir("old");
        write(
            &dir,
            "2026-10-01 0930 Stari sastanak.md",
            "---\ndate: 2026-10-01T09:30\ntitle: Stari sastanak\ntags: [meeting]\nduration_min: 12\n---\n\n# Stari sastanak\n\n## Akcije\n- [ ] Ja: Stara stvar\n",
        );
        let conn = open_in_memory().unwrap();
        let r = reindex(&conn, &dir).unwrap();
        assert_eq!(r.notes, 1);
        let (id, kind): (String, String) = conn
            .query_row("SELECT id, kind FROM notes", [], |r| Ok((r.get(0)?, r.get(1)?)))
            .unwrap();
        assert_eq!(kind, "meeting");
        assert_eq!(id, "2026-10-01-0930-stari-sastanak");
        assert_eq!(count(&conn, "actions"), 1);
    }

    #[test]
    fn a_file_that_stops_parsing_loses_its_rows() {
        let dir = temp_dir("rot");
        sample(&dir);
        let conn = open_in_memory().unwrap();
        reindex(&conn, &dir).unwrap();
        write(&dir, "2026-11-18 0900 Beta.md", "garbage now");
        let r = reindex(&conn, &dir).unwrap();
        assert_eq!(r, IndexReport { notes: 1, skipped: 2 });
        assert_eq!(count(&conn, "fts"), 1);
    }

    // B10: without the lock, a second first-open sees the first one's half-made file as "not
    // current", deletes it and creates it again under the first connection's feet.
    #[test]
    fn concurrent_first_opens_all_succeed_and_keep_one_database() {
        for round in 0..5 {
            let dir = temp_dir(&format!("race{round}"));
            let db = dir.join("index.sqlite");
            let handles: Vec<_> = (0..8)
                .map(|_| {
                    let db = db.clone();
                    std::thread::spawn(move || open(&db).map(|c| c.query_row("SELECT count(*) FROM notes", [], |r| r.get::<_, i64>(0))))
                })
                .collect();
            for h in handles {
                let counted = h.join().expect("no panic").expect("every open succeeds");
                assert_eq!(counted.expect("the tables exist"), 0);
            }
            std::fs::remove_dir_all(&dir).unwrap();
        }
    }

    #[test]
    fn an_unreadable_folder_is_an_error_and_keeps_the_rows() {
        let dir = temp_dir("gone");
        sample(&dir);
        let conn = open_in_memory().unwrap();
        reindex(&conn, &dir).unwrap();
        let before = count(&conn, "notes");
        assert!(before > 0);
        assert!(reindex(&conn, &dir.join("nope")).is_err());
        assert_eq!(count(&conn, "notes"), before, "an unmounted folder must not empty the index");
        assert!(count(&conn, "actions") > 0);
        // An empty but readable folder does empty it: those notes really are gone.
        let empty = temp_dir("empty");
        let r = reindex(&conn, &empty).unwrap();
        assert_eq!(r, IndexReport { notes: 0, skipped: 0 });
        assert_eq!(count(&conn, "notes"), 0);
    }

    #[test]
    fn old_or_unreadable_database_files_are_replaced() {
        let dir = temp_dir("db");
        let db = dir.join("index.sqlite");
        // Garbage file.
        std::fs::write(&db, b"this is not a database at all").unwrap();
        let conn = open(&db).unwrap();
        assert_eq!(count(&conn, "notes"), 0);
        drop(conn);
        // An older schema version.
        {
            let conn = Connection::open(&db).unwrap();
            conn.pragma_update(None, "user_version", 0).unwrap();
        }
        let conn = open(&db).unwrap();
        let v: i32 = conn.pragma_query_value(None, "user_version", |r| r.get(0)).unwrap();
        assert_eq!(v, SCHEMA_VERSION);
        // The current version is kept.
        conn.execute("INSERT INTO notes VALUES ('i','/p','t','d',0,'meeting',0,NULL,NULL,'sr',NULL,0,0)", [])
            .unwrap();
        drop(conn);
        assert_eq!(count(&open(&db).unwrap(), "notes"), 1);
    }

    #[test]
    fn notepad_link_markers_are_not_indexed() {
        // C9: the summary the model wrote carries `<!--L:n-->`; the search must not.
        let dir = temp_dir("markers");
        write(
            &dir,
            "m.md",
            &note_text(
                "2026-11-18T09:00:00+01:00",
                "M",
                "meeting",
                "## Odluke\n- Idemo sa Zebrom <!--L:2-->\n- Dve veze <!--L:1--> <!--L:3-->\n\n## Akcije\n- [ ] Ja: poslati <!--L:4-->\n",
                "[00:01] Ja: x",
            ),
        );
        let conn = open_in_memory().unwrap();
        reindex(&conn, &dir).unwrap();
        let summary: String = conn.query_row("SELECT summary FROM fts", [], |r| r.get(0)).unwrap();
        assert!(!summary.contains("<!--"), "{summary}");
        assert!(!summary.contains("L:"), "{summary}");
        assert!(summary.contains("- Idemo sa Zebrom\n- Dve veze\n"), "{summary}");
        assert!(summary.contains("- [ ] Ja: poslati"), "{summary}");
        // The words are still found.
        assert_eq!(crate::queries::search_in(&conn, "zebrom", 10).unwrap().len(), 1);
    }
}
