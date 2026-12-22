//! The Vir retry queue and the last-sync record. They live in `index.sqlite` (the brief says so)
//! but OUTSIDE its schema: the tables are created with `IF NOT EXISTS` on every open, are not
//! part of `index::SCHEMA` and not tied to `SCHEMA_VERSION`, so `index::rebuild` never drops them.
//! Accepted risk: `index::open` deletes the whole file when the file is corrupt or its
//! `user_version` differs, and the queue goes with it. The note files are the source of truth, so
//! only a pending hand-over is lost.

use std::path::Path;

use rusqlite::{params, Connection, OptionalExtension};

use crate::error::AppError;
use crate::index;

const TABLES: &str = "
CREATE TABLE IF NOT EXISTS vir_queue(
    path TEXT PRIMARY KEY,
    kind TEXT NOT NULL,
    title TEXT NOT NULL,
    attempts INTEGER NOT NULL,
    last_error TEXT,
    queued_at INTEGER NOT NULL
);
CREATE TABLE IF NOT EXISTS vir_state(
    key TEXT PRIMARY KEY,
    value TEXT NOT NULL
);
";

const LAST_OK_TS: &str = "last_ok_ts";
const LAST_OK_TITLE: &str = "last_ok_title";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct QueueItem {
    pub path: String,
    pub kind: String,
    pub title: String,
    pub attempts: u32,
    pub last_error: Option<String>,
    pub queued_at: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct StoreStatus {
    pub queued: u32,
    pub last_ok_ts: Option<i64>,
    pub last_ok_title: Option<String>,
    /// The error of the most recently queued item that has one; empty queue means none.
    pub last_error: Option<String>,
}

fn db_err(e: impl std::fmt::Display) -> AppError {
    AppError::Internal {
        message: format!("vir queue: {e}"),
    }
}

/// Creates the two tables if they are missing.
pub fn ensure_tables(conn: &Connection) -> Result<(), AppError> {
    conn.execute_batch(TABLES).map_err(db_err)
}

/// Opens the index file with `index::open` semantics, then makes sure the queue tables exist.
pub fn open(db_path: &Path) -> Result<Connection, AppError> {
    let conn = index::open(db_path)?;
    ensure_tables(&conn)?;
    Ok(conn)
}

/// Adds a failed hand-over, or bumps the attempts of one already queued (`queued_at` stays).
pub fn enqueue(
    conn: &Connection,
    path: &str,
    kind: &str,
    title: &str,
    error: &str,
    now: i64,
) -> Result<(), AppError> {
    conn.execute(
        "INSERT INTO vir_queue(path, kind, title, attempts, last_error, queued_at)
         VALUES(?1, ?2, ?3, 1, ?4, ?5)
         ON CONFLICT(path) DO UPDATE SET
             attempts = attempts + 1,
             last_error = excluded.last_error,
             kind = excluded.kind,
             title = excluded.title",
        params![path, kind, title, error, now],
    )
    .map_err(db_err)?;
    Ok(())
}

pub fn remove(conn: &Connection, path: &str) -> Result<(), AppError> {
    conn.execute("DELETE FROM vir_queue WHERE path = ?1", params![path])
        .map_err(db_err)?;
    Ok(())
}

/// A queued note was renamed: its row follows (attempts and age stay). Nothing when it is not queued.
pub fn move_path(conn: &Connection, old: &str, new: &str, title: &str) -> Result<(), AppError> {
    conn.execute(
        "UPDATE OR REPLACE vir_queue SET path = ?2, title = ?3 WHERE path = ?1",
        params![old, new, title],
    )
    .map_err(db_err)?;
    Ok(())
}

/// Every queued item, oldest first. Retries only run on a trigger, so all of them are due.
pub fn list_due(conn: &Connection) -> Result<Vec<QueueItem>, AppError> {
    let mut stmt = conn
        .prepare(
            "SELECT path, kind, title, attempts, last_error, queued_at
             FROM vir_queue ORDER BY queued_at, path",
        )
        .map_err(db_err)?;
    let rows = stmt
        .query_map([], |r| {
            Ok(QueueItem {
                path: r.get(0)?,
                kind: r.get(1)?,
                title: r.get(2)?,
                attempts: r.get(3)?,
                last_error: r.get(4)?,
                queued_at: r.get(5)?,
            })
        })
        .map_err(db_err)?;
    rows.collect::<Result<Vec<_>, _>>().map_err(db_err)
}

pub fn count(conn: &Connection) -> Result<u32, AppError> {
    conn.query_row("SELECT count(*) FROM vir_queue", [], |r| r.get::<_, u32>(0))
        .map_err(db_err)
}

fn set_state(conn: &Connection, key: &str, value: &str) -> Result<(), AppError> {
    conn.execute(
        "INSERT INTO vir_state(key, value) VALUES(?1, ?2)
         ON CONFLICT(key) DO UPDATE SET value = excluded.value",
        params![key, value],
    )
    .map_err(db_err)?;
    Ok(())
}

fn get_state(conn: &Connection, key: &str) -> Result<Option<String>, AppError> {
    conn.query_row("SELECT value FROM vir_state WHERE key = ?1", params![key], |r| r.get(0))
        .optional()
        .map_err(db_err)
}

pub fn record_success(conn: &Connection, title: &str, ts: i64) -> Result<(), AppError> {
    set_state(conn, LAST_OK_TS, &ts.to_string())?;
    set_state(conn, LAST_OK_TITLE, title)
}

pub fn status(conn: &Connection) -> Result<StoreStatus, AppError> {
    let last_error = conn
        .query_row(
            "SELECT last_error FROM vir_queue WHERE last_error IS NOT NULL
             ORDER BY queued_at DESC, path LIMIT 1",
            [],
            |r| r.get::<_, String>(0),
        )
        .optional()
        .map_err(db_err)?;
    Ok(StoreStatus {
        queued: count(conn)?,
        last_ok_ts: get_state(conn, LAST_OK_TS)?.and_then(|v| v.parse().ok()),
        last_ok_title: get_state(conn, LAST_OK_TITLE)?,
        last_error,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::index::tests::temp_dir;

    fn mem() -> Connection {
        let conn = index::open_in_memory().unwrap();
        ensure_tables(&conn).unwrap();
        conn
    }

    #[test]
    fn enqueue_twice_dedupes_and_bumps_attempts() {
        let conn = mem();
        enqueue(&conn, "/n/a.md", "meeting", "A", "boom", 100).unwrap();
        enqueue(&conn, "/n/a.md", "meeting", "A", "boom again", 200).unwrap();
        let items = list_due(&conn).unwrap();
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].attempts, 2);
        assert_eq!(items[0].queued_at, 100, "queued_at is kept");
        assert_eq!(items[0].last_error.as_deref(), Some("boom again"));
        assert_eq!(count(&conn).unwrap(), 1);
    }

    #[test]
    fn remove_and_count() {
        let conn = mem();
        enqueue(&conn, "/n/a.md", "meeting", "A", "x", 1).unwrap();
        enqueue(&conn, "/n/b.md", "idea", "B", "y", 2).unwrap();
        assert_eq!(count(&conn).unwrap(), 2);
        remove(&conn, "/n/a.md").unwrap();
        assert_eq!(count(&conn).unwrap(), 1);
        remove(&conn, "/n/missing.md").unwrap();
        assert_eq!(list_due(&conn).unwrap()[0].path, "/n/b.md");
    }

    #[test]
    fn move_path_keeps_the_row_under_the_new_path() {
        let conn = mem();
        enqueue(&conn, "/n/a.md", "meeting", "A", "x", 1).unwrap();
        move_path(&conn, "/n/missing.md", "/n/z.md", "Z").unwrap();
        move_path(&conn, "/n/a.md", "/n/b.md", "B").unwrap();
        let items = list_due(&conn).unwrap();
        assert_eq!(items.len(), 1);
        assert_eq!((items[0].path.as_str(), items[0].title.as_str()), ("/n/b.md", "B"));
        assert_eq!((items[0].attempts, items[0].queued_at), (1, 1));
        // A row already waiting under the new path is replaced, not an error.
        enqueue(&conn, "/n/c.md", "meeting", "C", "y", 2).unwrap();
        move_path(&conn, "/n/b.md", "/n/c.md", "C").unwrap();
        assert_eq!(count(&conn).unwrap(), 1);
    }

    #[test]
    fn list_due_is_oldest_first() {
        let conn = mem();
        enqueue(&conn, "/n/b.md", "idea", "B", "y", 20).unwrap();
        enqueue(&conn, "/n/a.md", "meeting", "A", "x", 10).unwrap();
        let paths: Vec<_> = list_due(&conn).unwrap().into_iter().map(|i| i.path).collect();
        assert_eq!(paths, ["/n/a.md", "/n/b.md"]);
    }

    #[test]
    fn record_success_and_status() {
        let conn = mem();
        assert_eq!(status(&conn).unwrap(), StoreStatus::default());
        record_success(&conn, "Standup", 1_000).unwrap();
        record_success(&conn, "Planning", 2_000).unwrap();
        enqueue(&conn, "/n/a.md", "meeting", "A", "vir: not logged in", 5).unwrap();
        let s = status(&conn).unwrap();
        assert_eq!(s.queued, 1);
        assert_eq!(s.last_ok_ts, Some(2_000));
        assert_eq!(s.last_ok_title.as_deref(), Some("Planning"));
        assert_eq!(s.last_error.as_deref(), Some("vir: not logged in"));
        remove(&conn, "/n/a.md").unwrap();
        assert_eq!(status(&conn).unwrap().last_error, None);
    }

    #[test]
    fn the_queue_survives_closing_and_reopening_the_file() {
        let dir = temp_dir("virq-reopen");
        let db = dir.join("index.sqlite");
        {
            let conn = open(&db).unwrap();
            enqueue(&conn, "/n/a.md", "meeting", "A", "x", 1).unwrap();
            record_success(&conn, "Old", 9).unwrap();
        }
        let conn = open(&db).unwrap();
        assert_eq!(count(&conn).unwrap(), 1);
        assert_eq!(status(&conn).unwrap().last_ok_title.as_deref(), Some("Old"));
    }

    #[test]
    fn an_index_rebuild_does_not_clear_the_queue() {
        let dir = temp_dir("virq-rebuild");
        let notes = dir.join("notes");
        std::fs::create_dir_all(&notes).unwrap();
        let conn = open(&dir.join("index.sqlite")).unwrap();
        enqueue(&conn, "/n/a.md", "meeting", "A", "x", 1).unwrap();
        record_success(&conn, "Kept", 7).unwrap();
        index::rebuild(&conn, &notes).unwrap();
        assert_eq!(count(&conn).unwrap(), 1);
        assert_eq!(status(&conn).unwrap().last_ok_ts, Some(7));
    }

    /// A changed `user_version` drops only the index's own tables (2026-11-27, was an accepted
    /// risk that deleted the whole file): the queue survives a schema bump.
    #[test]
    fn a_changed_index_version_keeps_the_queue() {
        let dir = temp_dir("virq-version");
        let db = dir.join("index.sqlite");
        {
            let conn = open(&db).unwrap();
            enqueue(&conn, "/n/a.md", "meeting", "A", "x", 1).unwrap();
            conn.pragma_update(None, "user_version", 99).unwrap();
        }
        let conn = open(&db).unwrap();
        assert_eq!(count(&conn).unwrap(), 1, "the queue survived the schema bump");
    }
}
