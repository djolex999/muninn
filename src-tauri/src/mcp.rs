//! A read-only MCP server over stdio (`src/bin/muninn-mcp.rs`), so Claude Code or Claude Desktop
//! can ask the notes. JSON-RPC 2.0, one JSON message per line, nothing but protocol on stdout.
//!
//! It reads the SQLite index (opened `SQLITE_OPEN_READ_ONLY`) and the note files, and never writes
//! either. The index is kept current by the Muninn app (startup and after every note write); this
//! process does not reindex, so notes written while the app is closed show up after it next starts.

use std::io::{BufRead, Write};
use std::path::{Path, PathBuf};

use chrono::Utc;
use rusqlite::{params, Connection, OpenFlags};
use serde_json::{json, Value};

use crate::error::AppError;
use crate::index::SCHEMA_VERSION;
use crate::notes;
use crate::queries::{belgrade_today, search_in};
use crate::settings::{absolute_folder, Settings};

const PROTOCOL_VERSION: &str = "2025-06-18";
const BUNDLE_ID: &str = "com.growthqlab.muninn";
const SEARCH_MAX: u32 = 20;
const COMMITMENTS_MAX: u32 = 100;
const RECENT_MAX_DAYS: i64 = 90;
const RECENT_LIMIT: u32 = 200;

/// Where the data is: the index file and the notes folder.
#[derive(Debug, Clone)]
pub struct Ctx {
    pub db: PathBuf,
    pub notes_dir: PathBuf,
}

impl Ctx {
    /// The app's data directory and the notes folder from its `settings.json` (read only: unlike
    /// `Settings::load_from`, a bad file is never renamed aside).
    pub fn from_home() -> Result<Self, String> {
        let support = crate::paths::app_support_dir().ok_or("HOME is not set")?;
        let dir = support.join(BUNDLE_ID);
        let folder = std::fs::read_to_string(dir.join("settings.json"))
            .ok()
            .and_then(|t| serde_json::from_str::<Value>(&t).ok())
            .and_then(|v| v.get("notes_folder").and_then(Value::as_str).map(str::to_owned))
            .unwrap_or_else(|| Settings::default().notes_folder);
        let notes_dir = absolute_folder(&folder).map_err(|e| e.to_string())?;
        Ok(Self { db: dir.join("index.sqlite"), notes_dir })
    }
}

/// Reads stdin line by line until it closes, answering on stdout.
pub fn run() -> Result<(), AppError> {
    let stdin = std::io::stdin();
    let mut out = std::io::stdout().lock();
    for line in stdin.lock().lines() {
        let line = line.map_err(AppError::io)?;
        if line.trim().is_empty() {
            continue;
        }
        if let Some(reply) = handle_line(&Ctx::from_home, &line) {
            writeln!(out, "{reply}").map_err(AppError::io)?;
            out.flush().map_err(AppError::io)?;
        }
    }
    Ok(())
}

fn reply_ok(id: &Value, result: Value) -> Value {
    json!({"jsonrpc": "2.0", "id": id, "result": result})
}

fn reply_err(id: &Value, code: i64, message: &str) -> Value {
    json!({"jsonrpc": "2.0", "id": id, "error": {"code": code, "message": message}})
}

/// One incoming line to the reply line; `None` for notifications and for client responses.
pub fn handle_line(ctx: &dyn Fn() -> Result<Ctx, String>, line: &str) -> Option<String> {
    let Ok(msg) = serde_json::from_str::<Value>(line) else {
        return Some(reply_err(&Value::Null, -32700, "parse error").to_string());
    };
    let Some(obj) = msg.as_object() else {
        return Some(reply_err(&Value::Null, -32600, "expected one JSON-RPC object per line").to_string());
    };
    let id = obj.get("id").cloned();
    let Some(method) = obj.get("method").and_then(Value::as_str) else {
        // A response to something we never sent, or junk: only a request gets an error back.
        return id.map(|id| reply_err(&id, -32600, "missing method").to_string());
    };
    // No id: a notification (`notifications/initialized`, `notifications/cancelled`): no reply.
    let id = id?;
    if !(id.is_string() || id.is_number()) {
        return Some(reply_err(&Value::Null, -32600, "id must be a string or a number").to_string());
    }
    let params = obj.get("params").cloned().unwrap_or(Value::Null);
    let reply = match method {
        "initialize" => reply_ok(
            &id,
            json!({
                "protocolVersion": PROTOCOL_VERSION,
                "capabilities": {"tools": {}},
                "serverInfo": {"name": "muninn", "version": env!("CARGO_PKG_VERSION")},
            }),
        ),
        "ping" => reply_ok(&id, json!({})),
        "tools/list" => reply_ok(&id, json!({"tools": tool_definitions()})),
        "tools/call" => {
            let Some(name) = params.get("name").and_then(Value::as_str) else {
                return Some(reply_err(&id, -32602, "tools/call needs a tool name").to_string());
            };
            let args = params.get("arguments").cloned().unwrap_or_else(|| json!({}));
            if !tool_names().contains(&name) {
                return Some(reply_err(&id, -32602, &format!("unknown tool `{name}`")).to_string());
            }
            let outcome = ctx().and_then(|c| call_tool(&c, name, &args));
            let (text, is_error) = match outcome {
                Ok(text) => (text, false),
                Err(message) => (message, true),
            };
            reply_ok(&id, json!({"content": [{"type": "text", "text": text}], "isError": is_error}))
        }
        other => reply_err(&id, -32601, &format!("method not found: {other}")),
    };
    Some(reply.to_string())
}

// ---------- tools ----------

fn tool_names() -> [&'static str; 4] {
    ["search_notes", "get_note", "list_commitments", "recent_notes"]
}

fn tool_definitions() -> Value {
    json!([
        {
            "name": "search_notes",
            "description": "Full-text search over Muninn meeting notes (title, summary, own notes, transcript). Returns title, date, kind, path and a short snippet; matched words are in **bold**.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "query": {"type": "string", "description": "Words to look for; the last word matches as a prefix."},
                    "limit": {"type": "integer", "minimum": 1, "maximum": SEARCH_MAX, "description": "Default 10."}
                },
                "required": ["query"]
            },
            "annotations": {"readOnlyHint": true}
        },
        {
            "name": "get_note",
            "description": "One note as Markdown: its frontmatter fields, summary sections and own notes. The transcript is left out unless include_transcript is true.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "path": {"type": "string", "description": "A path from the other tools (absolute, or relative to the notes folder). Must be inside the notes folder."},
                    "include_transcript": {"type": "boolean", "description": "Default false."}
                },
                "required": ["path"]
            },
            "annotations": {"readOnlyHint": true}
        },
        {
            "name": "list_commitments",
            "description": "Action items from all notes. owner is `me` (the user's own, `Ja:`), `oni` (`Oni:`), `person` (a named owner, see owner_name) or `other`; any other text matches an owner_name, or a name inside an `other` line.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "status": {"type": "string", "enum": ["open", "done", "all"], "description": "Default open."},
                    "owner": {"type": "string"},
                    "limit": {"type": "integer", "minimum": 1, "maximum": COMMITMENTS_MAX, "description": "Default 50."}
                }
            },
            "annotations": {"readOnlyHint": true}
        },
        {
            "name": "recent_notes",
            "description": "Notes from the last N days, newest first: title, date, kind, duration, path and the first summary sentence.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "days": {"type": "integer", "minimum": 1, "maximum": RECENT_MAX_DAYS, "description": "Default 7."}
                }
            },
            "annotations": {"readOnlyHint": true}
        }
    ])
}

fn call_tool(ctx: &Ctx, name: &str, args: &Value) -> Result<String, String> {
    match name {
        "search_notes" => search_notes(ctx, args),
        "get_note" => get_note(ctx, args),
        "list_commitments" => list_commitments(ctx, args),
        "recent_notes" => recent_notes(ctx, args, Utc::now().timestamp()),
        other => Err(format!("unknown tool `{other}`")),
    }
}

fn str_arg<'a>(args: &'a Value, key: &str) -> Result<Option<&'a str>, String> {
    match args.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(s)) => Ok(Some(s)),
        Some(_) => Err(format!("`{key}` must be a string")),
    }
}

fn int_arg(args: &Value, key: &str) -> Result<Option<i64>, String> {
    match args.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(v) => v.as_i64().map(Some).ok_or_else(|| format!("`{key}` must be an integer")),
    }
}

/// An optional count, defaulted and clamped to `1..=max`.
fn limit_arg(args: &Value, key: &str, default: u32, max: u32) -> Result<u32, String> {
    let n = int_arg(args, key)?.unwrap_or_else(|| i64::from(default));
    Ok(u32::try_from(n.clamp(1, i64::from(max))).unwrap_or(max))
}

/// Opens the index read-only. A file that is missing or from another schema is a message for the
/// user, not a reason to create or rebuild anything.
pub fn open_read_only(db: &Path) -> Result<Connection, String> {
    if !db.exists() {
        return Err("the Muninn index does not exist yet: open the Muninn app once so it can index the notes".to_owned());
    }
    let conn = Connection::open_with_flags(db, OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX)
        .map_err(|e| format!("could not open the index: {e}"))?;
    conn.busy_timeout(std::time::Duration::from_secs(5)).map_err(|e| format!("index: {e}"))?;
    let version = conn
        .pragma_query_value(None, "user_version", |r| r.get::<_, i32>(0))
        .map_err(|e| format!("index: {e}"))?;
    if version != SCHEMA_VERSION {
        return Err("the Muninn index is from another version: open the Muninn app so it can rebuild it".to_owned());
    }
    Ok(conn)
}

fn db_err(e: impl std::fmt::Display) -> String {
    format!("index: {e}")
}

fn pretty(v: &Value) -> Result<String, String> {
    serde_json::to_string_pretty(v).map_err(|e| e.to_string())
}

fn search_notes(ctx: &Ctx, args: &Value) -> Result<String, String> {
    let query = str_arg(args, "query")?.ok_or("`query` is required")?;
    let limit = limit_arg(args, "limit", 10, SEARCH_MAX)?;
    let conn = open_read_only(&ctx.db)?;
    let hits = search_in(&conn, query, limit).map_err(|e| e.to_string())?;
    let mut kind = conn.prepare("SELECT kind FROM notes WHERE path = ?1").map_err(db_err)?;
    let mut out = Vec::new();
    for h in hits {
        let k: Option<String> = kind.query_row(params![h.path], |r| r.get(0)).ok();
        out.push(json!({
            "title": h.title,
            "date": h.date_iso,
            "kind": k,
            "path": h.path,
            "snippet": h.snippet.replace(['\u{1}', '\u{2}'], "**"),
        }));
    }
    pretty(&Value::Array(out))
}

/// The canonical path of a note inside the notes folder. One message for "does not exist" and
/// "outside the folder" so the tool cannot be used to probe the rest of the disk.
fn resolve_note_path(notes_dir: &Path, requested: &str) -> Result<PathBuf, String> {
    const REFUSED: &str = "no such note in the notes folder";
    let root = notes_dir.canonicalize().map_err(|_| "the notes folder cannot be read".to_owned())?;
    let wanted = Path::new(requested);
    let joined = if wanted.is_absolute() { wanted.to_path_buf() } else { root.join(wanted) };
    let real = joined.canonicalize().map_err(|_| REFUSED.to_owned())?;
    let is_md = real.extension().is_some_and(|e| e.eq_ignore_ascii_case("md"));
    if !real.starts_with(&root) || !real.is_file() || !is_md {
        return Err(REFUSED.to_owned());
    }
    Ok(real)
}

fn get_note(ctx: &Ctx, args: &Value) -> Result<String, String> {
    let requested = str_arg(args, "path")?.ok_or("`path` is required")?;
    let with_transcript = match args.get("include_transcript") {
        None | Some(Value::Null) => false,
        Some(Value::Bool(b)) => *b,
        Some(_) => return Err("`include_transcript` must be a boolean".to_owned()),
    };
    let path = resolve_note_path(&ctx.notes_dir, requested)?;
    let text = std::fs::read_to_string(&path).map_err(|e| format!("could not read the note: {e}"))?;
    let note = notes::parse_note_loose(&text).map_err(|e| e.to_string())?;
    let m = &note.meta;
    let opt = |v: &Option<String>| v.clone().unwrap_or_else(|| "null".to_owned());

    let mut out = format!(
        "---\ntitle: {}\nkind: {}\ndate: {}\nduration_min: {}\nmode: {}\npeople: {}\nproject: {}\nlanguage: {}\nurl: {}\npath: {}\n---\n\n# {}\n\n{}\n",
        m.title,
        m.kind,
        m.date,
        m.duration_min,
        opt(&m.mode),
        m.people.join(", "),
        opt(&m.project),
        m.language,
        opt(&m.url),
        path.display(),
        m.title,
        note.summary_md,
    );
    if !note.my_notes.is_empty() {
        out.push_str(&format!("\n{}\n", crate::labels::detect(&note.summary_md).heading_line(crate::labels::Section::MyNotes)));
        for line in &note.my_notes {
            out.push_str(&format!("- {}\n", line.display()));
        }
    }
    if with_transcript {
        let heading = if crate::labels::detect(&note.summary_md) == crate::labels::Labels::En { "Transcript" } else { "Transkript" };
        out.push_str(&format!("\n## {heading}\n\n{}\n", note.transcript));
    }
    Ok(out)
}

fn list_commitments(ctx: &Ctx, args: &Value) -> Result<String, String> {
    let status = str_arg(args, "status")?.unwrap_or("open");
    if !matches!(status, "open" | "done" | "all") {
        return Err("`status` must be open, done or all".to_owned());
    }
    let owner = str_arg(args, "owner")?.map(str::trim).filter(|o| !o.is_empty());
    let limit = limit_arg(args, "limit", 50, COMMITMENTS_MAX)? as usize;
    let conn = open_read_only(&ctx.db)?;
    let today = belgrade_today();

    let mut stmt = conn
        .prepare(
            "SELECT a.owner, a.owner_name, a.text, a.due, a.done, n.title, n.date_iso, n.path \
             FROM actions a JOIN notes n ON n.path = a.note_path \
             ORDER BY a.done, a.due IS NULL, a.due, n.date_ts DESC, n.path, a.line_no",
        )
        .map_err(db_err)?;
    let rows = stmt
        .query_map([], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, Option<String>>(1)?,
                r.get::<_, String>(2)?,
                r.get::<_, Option<String>>(3)?,
                r.get::<_, bool>(4)?,
                r.get::<_, String>(5)?,
                r.get::<_, String>(6)?,
                r.get::<_, String>(7)?,
            ))
        })
        .map_err(db_err)?;

    // `me`/`ja`, `oni`, `other` pick the column; anything else is a name (the action's owner name,
    // or inside an `other` line).
    let by_column = owner.map(|o| match o.to_lowercase().as_str() {
        "me" | "ja" => Ok("me"),
        "oni" | "they" => Ok("oni"),
        "other" => Ok("other"),
        _ => Err(o.to_lowercase()),
    });

    let mut out = Vec::new();
    for row in rows {
        let (row_owner, owner_name, text, due, done, title, date, path) = row.map_err(db_err)?;
        let wanted = match status {
            "open" => !done,
            "done" => done,
            _ => true,
        };
        let owner_ok = match &by_column {
            None => true,
            Some(Ok(col)) => row_owner == *col,
            Some(Err(name)) => match owner_name.as_deref() {
                Some(owner_name) => owner_name.to_lowercase().contains(name.as_str()),
                None => row_owner == "other" && text.to_lowercase().contains(name.as_str()),
            },
        };
        if !(wanted && owner_ok) {
            continue;
        }
        let overdue = !done
            && due
                .as_deref()
                .and_then(|d| chrono::NaiveDate::parse_from_str(d, "%Y-%m-%d").ok())
                .is_some_and(|d| d < today);
        out.push(json!({
            "owner": row_owner, "owner_name": owner_name, "text": text, "due": due, "done": done, "overdue": overdue,
            "note_title": title, "note_date": date, "path": path,
        }));
        if out.len() == limit {
            break;
        }
    }
    pretty(&Value::Array(out))
}

/// The first sentence of a summary: skips headings and bullet marks, cut at the first full stop.
fn first_sentence(summary: &str) -> String {
    let line = summary
        .lines()
        .map(|l| l.trim().trim_start_matches(['-', '*', ' ']).trim())
        .find(|l| !l.is_empty() && !l.starts_with('#'))
        .unwrap_or("");
    let cut = line
        .char_indices()
        .find(|&(i, c)| c == '.' && line[i + 1..].starts_with(' '))
        .map_or(line.len(), |(i, _)| i + 1);
    let sentence = &line[..cut];
    if sentence.chars().count() > 200 {
        let short: String = sentence.chars().take(200).collect();
        format!("{short}…")
    } else {
        sentence.to_owned()
    }
}

fn recent_notes(ctx: &Ctx, args: &Value, now: i64) -> Result<String, String> {
    let days = int_arg(args, "days")?.unwrap_or(7).clamp(1, RECENT_MAX_DAYS);
    let conn = open_read_only(&ctx.db)?;
    let mut stmt = conn
        .prepare(
            "SELECT n.title, n.date_iso, n.kind, n.duration_min, n.path, \
             ifnull((SELECT f.summary FROM fts f WHERE f.rowid = n.rowid), '') \
             FROM notes n WHERE n.date_ts >= ?1 AND n.date_ts <= ?2 \
             ORDER BY n.date_ts DESC, n.path LIMIT ?3",
        )
        .map_err(db_err)?;
    let rows = stmt
        .query_map(params![now - days * 86_400, now + 86_400, RECENT_LIMIT], |r| {
            Ok(json!({
                "title": r.get::<_, String>(0)?,
                "date": r.get::<_, String>(1)?,
                "kind": r.get::<_, String>(2)?,
                "duration_min": r.get::<_, u32>(3)?,
                "path": r.get::<_, String>(4)?,
                "first_summary_sentence": first_sentence(&r.get::<_, String>(5)?),
            }))
        })
        .map_err(db_err)?;
    let out = rows.collect::<Result<Vec<_>, _>>().map_err(db_err)?;
    pretty(&Value::Array(out))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::index::tests::{note_text, temp_dir, write};
    use crate::index::{open, reindex};

    /// A temp notes folder with three notes (one an hour old), indexed into a temp database.
    fn fixture() -> Ctx {
        let dir = temp_dir("mcp");
        let notes_dir = dir.join("notes");
        std::fs::create_dir_all(&notes_dir).unwrap();
        let recent = (Utc::now() - chrono::Duration::hours(1)).format("%Y-%m-%dT%H:%M:%S+00:00").to_string();
        write(
            &notes_dir,
            "2026-11-17 1405 Alpha.md",
            &note_text(
                "2026-11-17T14:05:00+01:00",
                "Alpha",
                "meeting",
                "## Sažetak\nAbout pricing and the quote. More detail.\n\n## Akcije\n- [ ] Ja: Send quote (rok: 2026-11-20)\n- [x] Oni: Sign the contract\n- [ ] Marko: Prepare the demo\n",
                "[00:01] Ja: zdravo pricing",
            ),
        );
        write(
            &notes_dir,
            "Recent.md",
            &note_text(&recent, "Recent", "idea", "## Ideja\nA fresh thought. Second.\n", "[00:01] Ja: nešto"),
        );
        let outside = dir.join("secret.md");
        std::fs::write(&outside, "top secret").unwrap();
        let db = dir.join("index.sqlite");
        let conn = open(&db).unwrap();
        reindex(&conn, &notes_dir).unwrap();
        Ctx { db, notes_dir }
    }

    fn rpc(ctx: &Ctx, line: &str) -> Option<Value> {
        let c = ctx.clone();
        handle_line(&move || Ok(c.clone()), line).map(|s| serde_json::from_str(&s).unwrap())
    }

    fn call(ctx: &Ctx, name: &str, args: &Value) -> Value {
        let req = json!({"jsonrpc": "2.0", "id": 1, "method": "tools/call", "params": {"name": name, "arguments": args}});
        rpc(ctx, &req.to_string()).unwrap()["result"].clone()
    }

    fn text_of(result: &Value) -> String {
        result["content"][0]["text"].as_str().unwrap().to_owned()
    }

    #[test]
    fn initialize_reports_protocol_server_and_tools_capability() {
        let ctx = fixture();
        let r = rpc(&ctx, r#"{"jsonrpc":"2.0","id":0,"method":"initialize","params":{}}"#).unwrap();
        assert_eq!(r["id"], 0);
        assert_eq!(r["result"]["protocolVersion"], "2025-06-18");
        assert_eq!(r["result"]["serverInfo"]["name"], "muninn");
        assert!(r["result"]["capabilities"]["tools"].is_object());
    }

    #[test]
    fn notifications_get_no_reply_and_ping_is_empty() {
        let ctx = fixture();
        assert!(rpc(&ctx, r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#).is_none());
        assert!(rpc(&ctx, r#"{"jsonrpc":"2.0","method":"notifications/whatever"}"#).is_none());
        let r = rpc(&ctx, r#"{"jsonrpc":"2.0","id":"p","method":"ping"}"#).unwrap();
        assert_eq!(r["id"], "p");
        assert_eq!(r["result"], json!({}));
    }

    #[test]
    fn tools_list_has_four_read_only_tools_with_schemas() {
        let ctx = fixture();
        let r = rpc(&ctx, r#"{"jsonrpc":"2.0","id":2,"method":"tools/list"}"#).unwrap();
        let tools = r["result"]["tools"].as_array().unwrap();
        let names: Vec<&str> = tools.iter().map(|t| t["name"].as_str().unwrap()).collect();
        assert_eq!(names, ["search_notes", "get_note", "list_commitments", "recent_notes"]);
        for t in tools {
            assert_eq!(t["inputSchema"]["type"], "object");
            assert!(t["description"].as_str().is_some_and(|d| !d.is_empty()));
            assert_eq!(t["annotations"]["readOnlyHint"], true);
        }
    }

    #[test]
    fn unknown_method_and_bad_input_are_json_rpc_errors() {
        let ctx = fixture();
        let r = rpc(&ctx, r#"{"jsonrpc":"2.0","id":3,"method":"resources/list"}"#).unwrap();
        assert_eq!(r["error"]["code"], -32601);
        assert_eq!(r["id"], 3);
        let r = rpc(&ctx, "{not json").unwrap();
        assert_eq!(r["error"]["code"], -32700);
        assert!(r["id"].is_null());
        let r = rpc(&ctx, r#"[{"jsonrpc":"2.0","id":1,"method":"ping"}]"#).unwrap();
        assert_eq!(r["error"]["code"], -32600);
        let r = rpc(&ctx, r#"{"jsonrpc":"2.0","id":4,"method":"tools/call","params":{"name":"nope"}}"#).unwrap();
        assert_eq!(r["error"]["code"], -32602);
    }

    #[test]
    fn search_finds_a_note_with_kind_and_marked_snippet() {
        let ctx = fixture();
        let result = call(&ctx, "search_notes", &json!({"query": "pricing"}));
        assert_eq!(result["isError"], false);
        let hits: Value = serde_json::from_str(&text_of(&result)).unwrap();
        let hits = hits.as_array().unwrap();
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0]["title"], "Alpha");
        assert_eq!(hits[0]["kind"], "meeting");
        assert!(hits[0]["path"].as_str().unwrap().ends_with("Alpha.md"));
        let snippet = hits[0]["snippet"].as_str().unwrap();
        assert!(snippet.contains("**pricing**") || snippet.contains("**Pricing**"), "{snippet}");
        assert!(!snippet.contains('\u{1}'));
        // Punctuation-only and missing queries.
        let none = call(&ctx, "search_notes", &json!({"query": "?!"}));
        assert_eq!(text_of(&none), "[]");
        assert_eq!(call(&ctx, "search_notes", &json!({}))["isError"], true);
        assert_eq!(call(&ctx, "search_notes", &json!({"query": 5}))["isError"], true);
    }

    #[test]
    fn get_note_returns_summary_and_only_includes_the_transcript_on_request() {
        let ctx = fixture();
        let path = ctx.notes_dir.join("2026-11-17 1405 Alpha.md");
        let plain = call(&ctx, "get_note", &json!({"path": path.to_str().unwrap()}));
        assert_eq!(plain["isError"], false);
        let t = text_of(&plain);
        assert!(t.contains("title: Alpha") && t.contains("kind: meeting") && t.contains("## Akcije"), "{t}");
        assert!(!t.contains("zdravo pricing"));
        // A relative path is taken from the notes folder.
        let rel = call(&ctx, "get_note", &json!({"path": "2026-11-17 1405 Alpha.md", "include_transcript": true}));
        let t = text_of(&rel);
        assert!(t.contains("## Transkript") && t.contains("zdravo pricing"), "{t}");
    }

    #[test]
    fn get_note_refuses_paths_outside_the_notes_folder() {
        let ctx = fixture();
        let outside = ctx.notes_dir.parent().unwrap().join("secret.md");
        let attempts = [
            "../secret.md".to_owned(),
            "./../secret.md".to_owned(),
            outside.to_string_lossy().into_owned(),
            "/etc/passwd".to_owned(),
            "../../../../../../etc/hosts".to_owned(),
            "does-not-exist.md".to_owned(),
        ];
        for p in attempts {
            let r = call(&ctx, "get_note", &json!({"path": p}));
            assert_eq!(r["isError"], true, "{p}");
            assert!(!text_of(&r).contains("top secret"), "{p}");
        }
        // A symlink inside the folder that points outside is refused as well.
        #[cfg(unix)]
        {
            let link = ctx.notes_dir.join("link.md");
            std::os::unix::fs::symlink(&outside, &link).unwrap();
            let r = call(&ctx, "get_note", &json!({"path": "link.md"}));
            assert_eq!(r["isError"], true);
            assert!(!text_of(&r).contains("top secret"));
        }
        // Not a Markdown file.
        std::fs::write(ctx.notes_dir.join("x.txt"), "plain").unwrap();
        assert_eq!(call(&ctx, "get_note", &json!({"path": "x.txt"}))["isError"], true);
    }

    #[test]
    fn list_commitments_filters_by_status_and_owner() {
        let ctx = fixture();
        let items = |args: Value| -> Vec<Value> {
            let r = call(&ctx, "list_commitments", &args);
            assert_eq!(r["isError"], false, "{r}");
            serde_json::from_str::<Value>(&text_of(&r)).unwrap().as_array().unwrap().clone()
        };
        let open = items(json!({}));
        let texts: Vec<&str> = open.iter().map(|c| c["text"].as_str().unwrap()).collect();
        assert_eq!(texts.len(), 2, "{texts:?}");
        assert!(texts.iter().any(|t| t.contains("Send quote")));
        let quote = open.iter().find(|c| c["text"].as_str().unwrap().contains("Send quote")).unwrap();
        assert_eq!(quote["due"], "2026-11-20");
        assert_eq!(quote["owner"], "me");
        assert_eq!(quote["note_title"], "Alpha");
        assert!(quote["path"].as_str().unwrap().ends_with("Alpha.md"));
        assert_eq!(items(json!({"status": "done"})).len(), 1);
        assert_eq!(items(json!({"status": "all"})).len(), 3);
        assert_eq!(items(json!({"status": "all", "owner": "oni"})).len(), 1);
        assert_eq!(items(json!({"owner": "me"})).len(), 1);
        let marko = items(json!({"owner": "marko"}));
        assert_eq!(marko.len(), 1);
        assert_eq!((marko[0]["owner"].as_str(), marko[0]["owner_name"].as_str()), (Some("person"), Some("Marko")));
        assert_eq!(marko[0]["text"], "Prepare the demo");
        assert_eq!(items(json!({"owner": "demo"})).len(), 0, "the text of a person's action is not an owner");
        assert_eq!(items(json!({"status": "all", "limit": 1})).len(), 1);
        assert_eq!(call(&ctx, "list_commitments", &json!({"status": "weird"}))["isError"], true);
    }

    #[test]
    fn recent_notes_lists_only_the_window_with_the_first_sentence() {
        let ctx = fixture();
        let r = call(&ctx, "recent_notes", &json!({"days": 1}));
        assert_eq!(r["isError"], false);
        let v: Value = serde_json::from_str(&text_of(&r)).unwrap();
        let v = v.as_array().unwrap();
        assert_eq!(v.len(), 1);
        assert_eq!(v[0]["title"], "Recent");
        assert_eq!(v[0]["kind"], "idea");
        assert_eq!(v[0]["first_summary_sentence"], "A fresh thought.");
        // 90 days is the ceiling: a huge value still works and does not reach 2026-11-17 from "now".
        assert_eq!(call(&ctx, "recent_notes", &json!({"days": 100_000}))["isError"], false);
        // A fixed clock reaches the older note.
        let at = chrono::DateTime::parse_from_rfc3339("2026-11-18T12:00:00+01:00").unwrap().timestamp();
        let v: Value = serde_json::from_str(&recent_notes(&ctx, &json!({"days": 7}), at).unwrap()).unwrap();
        assert_eq!(v.as_array().unwrap()[0]["first_summary_sentence"], "About pricing and the quote.");
    }

    #[test]
    fn the_index_is_opened_read_only() {
        let ctx = fixture();
        let conn = open_read_only(&ctx.db).unwrap();
        assert!(conn.execute("DELETE FROM notes", []).is_err());
        assert!(conn.execute("CREATE TABLE x(a)", []).is_err());
        assert!(conn.execute("INSERT INTO actions(note_path, line_no, owner, text, done) VALUES ('p',1,'me','t',0)", []).is_err());
        let n: i64 = conn.query_row("SELECT count(*) FROM notes", [], |r| r.get(0)).unwrap();
        assert_eq!(n, 2);
    }

    #[test]
    fn a_missing_index_is_a_message_and_creates_nothing() {
        let dir = temp_dir("mcp-missing");
        let ctx = Ctx { db: dir.join("index.sqlite"), notes_dir: dir.clone() };
        let r = call(&ctx, "search_notes", &json!({"query": "x"}));
        assert_eq!(r["isError"], true);
        assert!(text_of(&r).contains("open the Muninn app"));
        assert!(!ctx.db.exists());
    }

    #[test]
    fn first_sentence_skips_headings_and_bullets() {
        assert_eq!(first_sentence("## Sažetak\n- Dogovor oko cene. Drugo.\n"), "Dogovor oko cene.");
        assert_eq!(first_sentence(""), "");
        assert_eq!(first_sentence("Version 1.2 shipped"), "Version 1.2 shipped");
    }
}
