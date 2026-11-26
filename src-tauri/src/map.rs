//! The meeting map (spec 2026-11-26): a person (or a hand-set project) with their newest meetings
//! and what is still open with them, read from the index only. No AI, nothing written.

use std::collections::HashMap;

use chrono::NaiveDate;
use rusqlite::{params, Connection};
use serde::{Deserialize, Serialize};
use specta::Type;

use crate::actions::Owner;
use crate::error::AppError;
use crate::people::{mentions, person_key};
use crate::queries::{load_rows, open_order};

/// Meetings drawn around the center; the rest is counted.
pub const MAP_MEETINGS: usize = 6;
/// Open items drawn; the rest is counted.
pub const MAP_OPEN: usize = 8;
/// Open questions come from this many of the center's newest notes.
const QUESTION_NOTES: usize = 2;

fn db_err(e: impl std::fmt::Display) -> AppError {
    AppError::Internal { message: format!("map: {e}") }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Type)]
pub enum MapCenterKind {
    Person,
    Project,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct MapCenter {
    pub kind: MapCenterKind,
    pub name: String,
    pub meetings: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Type)]
pub struct MapMeeting {
    pub path: String,
    pub title: String,
    pub date_iso: String,
    /// The meeting's other people (the center left out), for the chips.
    pub people: Vec<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Type)]
pub enum MapOpenKind {
    Action,
    Question,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Type)]
pub struct MapOpenItem {
    pub kind: MapOpenKind,
    /// "Ja: …" / "Oni: …" for actions, the question as written otherwise.
    pub text: String,
    pub note_path: String,
    pub note_title: String,
    /// Set for actions: what `tick_commitment` needs (line and the text as written in the note).
    pub line_no: Option<u32>,
    pub action_text: Option<String>,
    pub due_iso: Option<String>,
    pub overdue_days: Option<u32>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Type)]
pub struct MapView {
    pub center: MapCenter,
    /// Above a person: their most frequent hand-set project, if any.
    pub project: Option<String>,
    pub meetings: Vec<MapMeeting>,
    pub open: Vec<MapOpenItem>,
    pub more_meetings: u32,
    pub more_open: u32,
}

struct NoteRef {
    path: String,
    title: String,
    date_iso: String,
    date_ts: i64,
    project: Option<String>,
}

fn count(n: usize) -> u32 {
    u32::try_from(n).unwrap_or(u32::MAX)
}

/// Every (key, name, path, date) row of `note_people`, newest note first.
fn people_rows(conn: &Connection) -> Result<Vec<(String, String, String, i64)>, AppError> {
    let mut st = conn
        .prepare("SELECT p.key, p.name, p.note_path, n.date_ts FROM note_people p JOIN notes n ON n.path = p.note_path ORDER BY n.date_ts DESC")
        .map_err(db_err)?;
    let rows = st
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))
        .map_err(db_err)?
        .collect::<Result<Vec<_>, _>>()
        .map_err(db_err)?;
    Ok(rows)
}

/// People and hand-set projects whose name contains `query` (case and diacritics ignored), the
/// most recently met first. An empty query lists everyone.
pub fn map_centers_in(conn: &Connection, query: &str, limit: u32) -> Result<Vec<MapCenter>, AppError> {
    let q = person_key(query);
    // key -> (display name from the newest note, notes, newest date)
    let mut people: HashMap<String, (String, Vec<String>, i64)> = HashMap::new();
    for (key, name, path, ts) in people_rows(conn)? {
        let e = people.entry(key).or_insert_with(|| (name, Vec::new(), ts));
        if !e.1.contains(&path) {
            e.1.push(path);
        }
    }
    let mut out: Vec<(i64, MapCenter)> = people
        .into_values()
        .filter(|(name, _, _)| person_key(name).contains(&q))
        .map(|(name, notes, ts)| (ts, MapCenter { kind: MapCenterKind::Person, name, meetings: count(notes.len()) }))
        .collect();
    let mut st = conn
        .prepare("SELECT project, count(*), max(date_ts) FROM notes WHERE project IS NOT NULL AND trim(project) != '' GROUP BY project")
        .map_err(db_err)?;
    let projects = st
        .query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, u32>(1)?, r.get::<_, i64>(2)?)))
        .map_err(db_err)?
        .collect::<Result<Vec<_>, _>>()
        .map_err(db_err)?;
    for (name, meetings, ts) in projects {
        if person_key(&name).contains(&q) {
            out.push((ts, MapCenter { kind: MapCenterKind::Project, name, meetings }));
        }
    }
    out.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.name.cmp(&b.1.name)));
    Ok(out.into_iter().take(limit as usize).map(|(_, c)| c).collect())
}

fn center_notes(conn: &Connection, center: &MapCenter) -> Result<Vec<NoteRef>, AppError> {
    let (sql, arg) = match center.kind {
        MapCenterKind::Person => (
            "SELECT DISTINCT n.path, n.title, n.date_iso, n.date_ts, n.project FROM notes n \
             JOIN note_people p ON p.note_path = n.path WHERE p.key = ?1 ORDER BY n.date_ts DESC",
            person_key(&center.name),
        ),
        MapCenterKind::Project => (
            "SELECT path, title, date_iso, date_ts, project FROM notes WHERE project = ?1 ORDER BY date_ts DESC",
            center.name.clone(),
        ),
    };
    let mut st = conn.prepare(sql).map_err(db_err)?;
    let rows = st
        .query_map(params![arg], |r| {
            Ok(NoteRef { path: r.get(0)?, title: r.get(1)?, date_iso: r.get(2)?, date_ts: r.get(3)?, project: r.get(4)? })
        })
        .map_err(db_err)?
        .collect::<Result<Vec<_>, _>>()
        .map_err(db_err)?;
    Ok(rows)
}

fn summary_of(conn: &Connection, path: &str) -> Result<String, AppError> {
    conn.query_row("SELECT summary FROM fts WHERE path = ?1", params![path], |r| r.get(0)).map_err(db_err)
}

/// People and projects for the Map search (`limit` 20). Read-only.
#[tauri::command]
#[specta::specta]
pub async fn map_centers(app: tauri::AppHandle, query: String) -> Result<Vec<MapCenter>, AppError> {
    tauri::async_runtime::spawn_blocking(move || map_centers_in(&crate::queries::open_index(&app)?, &query, 20))
        .await
        .map_err(|e| AppError::Internal { message: e.to_string() })?
}

/// The map around one person or project. Read-only.
#[tauri::command]
#[specta::specta]
pub async fn map_for(app: tauri::AppHandle, center: MapCenter) -> Result<MapView, AppError> {
    tauri::async_runtime::spawn_blocking(move || {
        map_for_in(&crate::queries::open_index(&app)?, &center, crate::queries::belgrade_today())
    })
    .await
    .map_err(|e| AppError::Internal { message: e.to_string() })?
}

/// The map around `center`: newest meetings (with their other people), open actions in those
/// notes or naming the person elsewhere, and the open questions of the newest notes.
pub fn map_for_in(conn: &Connection, center: &MapCenter, today: NaiveDate) -> Result<MapView, AppError> {
    let notes = center_notes(conn, center)?;
    let rows = people_rows(conn)?;
    let center_key = person_key(&center.name);

    let mut meetings = Vec::new();
    for n in notes.iter().take(MAP_MEETINGS) {
        let mut people: Vec<String> = rows
            .iter()
            .filter(|(key, _, path, _)| path == &n.path && !(center.kind == MapCenterKind::Person && key == &center_key))
            .map(|(_, name, _, _)| name.clone())
            .collect();
        people.sort();
        people.dedup();
        meetings.push(MapMeeting { path: n.path.clone(), title: n.title.clone(), date_iso: n.date_iso.clone(), people });
    }

    let mut known: Vec<String> = Vec::new();
    for (key, name, _, _) in &rows {
        if !known.iter().any(|k| &person_key(k) == key) {
            known.push(name.clone());
        }
    }
    let paths: Vec<&str> = notes.iter().map(|n| n.path.as_str()).collect();
    let mut actions: Vec<_> = load_rows(conn, today)?
        .into_iter()
        .filter(|r| !r.c.done)
        .filter(|r| {
            paths.contains(&r.c.note_path.as_str())
                || (center.kind == MapCenterKind::Person && mentions(&r.c.text, &center.name, &known))
        })
        .collect();
    actions.sort_by_key(open_order);
    let mut open: Vec<MapOpenItem> = actions
        .into_iter()
        .map(|r| {
            let text = match r.owner {
                Owner::Me => format!("Ja: {}", r.c.text),
                Owner::Oni => format!("Oni: {}", r.c.text),
                Owner::Other => r.c.text.clone(),
            };
            MapOpenItem {
                kind: MapOpenKind::Action,
                text,
                note_path: r.c.note_path,
                note_title: r.c.note_title,
                line_no: Some(r.c.line_no),
                action_text: Some(r.c.text.clone()),
                due_iso: r.c.due_iso,
                overdue_days: r.c.overdue_days,
            }
        })
        .collect();
    for n in notes.iter().take(QUESTION_NOTES) {
        for q in crate::brief::open_questions(&summary_of(conn, &n.path)?) {
            open.push(MapOpenItem {
                kind: MapOpenKind::Question,
                text: q,
                note_path: n.path.clone(),
                note_title: n.title.clone(),
                line_no: None,
                action_text: None,
                due_iso: None,
                overdue_days: None,
            });
        }
    }
    let more_open = count(open.len().saturating_sub(MAP_OPEN));
    open.truncate(MAP_OPEN);

    let project = match center.kind {
        MapCenterKind::Project => None,
        MapCenterKind::Person => {
            let mut freq: HashMap<&str, (u32, i64)> = HashMap::new();
            for n in &notes {
                if let Some(p) = n.project.as_deref().filter(|p| !p.trim().is_empty()) {
                    let e = freq.entry(p).or_insert((0, n.date_ts));
                    e.0 += 1;
                }
            }
            freq.into_iter().max_by_key(|(_, (c, ts))| (*c, *ts)).map(|(p, _)| p.to_owned())
        }
    };

    Ok(MapView {
        center: MapCenter { meetings: count(notes.len()), ..center.clone() },
        project,
        meetings,
        open,
        more_meetings: count(notes.len().saturating_sub(MAP_MEETINGS)),
        more_open,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::index::tests::{note_text, temp_dir, write};
    use crate::index::{open_in_memory, reindex};

    fn note(date: &str, title: &str, people: &str, invited: &str, project: &str, summary: &str) -> String {
        let t = note_text(date, title, "meeting", summary, "[00:01] Ja: zdravo")
            .replacen("people: []", &format!("people: {people}"), 1)
            .replacen("project: null", &format!("project: {project}"), 1);
        if invited.is_empty() {
            t
        } else {
            t.replacen(&format!("project: {project}"), &format!("project: {project}\ninvited: {invited}"), 1)
        }
    }

    fn today() -> NaiveDate {
        NaiveDate::from_ymd_opt(2026, 11, 26).unwrap()
    }

    fn person(name: &str) -> MapCenter {
        MapCenter { kind: MapCenterKind::Person, name: name.to_owned(), meetings: 0 }
    }

    /// Game Jam (20 Nov, Nevena + invited Marko), Sync (22 Nov, Marko, names Nevena in an action),
    /// Intervju (24 Nov, nobody named).
    fn fixture() -> Connection {
        let dir = temp_dir("map");
        write(
            &dir,
            "2026-11-20 1800 Game Jam.md",
            &note(
                "2026-11-20T18:00:00+01:00",
                "Game Jam",
                r#"["Ja", "Nevena Petrović (Osoba 2)"]"#,
                r#"["Marko Ilić"]"#,
                "null",
                "## Sažetak\nO igri.\n\n## Akcije\n- [ ] Ja: Pošalji cenovnik\n- [x] Oni: Potpiši\n\n## Otvorena pitanja\n- Ko vodi demo?\n",
            ),
        );
        write(
            &dir,
            "2026-11-22 1000 Sync.md",
            &note(
                "2026-11-22T10:00:00+01:00",
                "Sync",
                r#"["Ja", "Marko Ilić"]"#,
                "",
                "null",
                "## Akcije\n- [ ] Ja: Javi se Neveni do petka\n",
            ),
        );
        write(
            &dir,
            "2026-11-24 0900 Intervju.md",
            &note("2026-11-24T09:00:00+01:00", "Intervju", r#"["Ja", "Oni"]"#, "", "null", "## Akcije\nNema.\n"),
        );
        let conn = open_in_memory().unwrap();
        reindex(&conn, &dir).unwrap();
        conn
    }

    #[test]
    fn centers_list_people_newest_first_and_skip_notes_without_people() {
        let names: Vec<String> = map_centers_in(&fixture(), "", 20).unwrap().into_iter().map(|c| c.name).collect();
        assert_eq!(names, ["Marko Ilić", "Nevena Petrović"]);
    }

    #[test]
    fn centers_search_ignores_diacritics_and_counts_meetings() {
        let found = map_centers_in(&fixture(), "petrovic", 20).unwrap();
        assert_eq!(found.len(), 1);
        assert_eq!((found[0].name.as_str(), found[0].meetings), ("Nevena Petrović", 1));
        assert_eq!(map_centers_in(&fixture(), "ilic", 20).unwrap()[0].meetings, 2);
    }

    #[test]
    fn map_for_a_person_has_their_meetings_and_open_items() {
        let view = map_for_in(&fixture(), &person("Nevena Petrović"), today()).unwrap();
        assert_eq!(view.meetings.len(), 1);
        assert_eq!(view.meetings[0].title, "Game Jam");
        assert_eq!(view.meetings[0].people, ["Marko Ilić"], "the other people, center left out");
        let texts: Vec<&str> = view.open.iter().map(|o| o.text.as_str()).collect();
        assert!(texts.contains(&"Ja: Pošalji cenovnik"), "{texts:?}");
        assert!(texts.contains(&"Ja: Javi se Neveni do petka"), "an action in another note that names her: {texts:?}");
        assert!(texts.contains(&"Ko vodi demo?"), "{texts:?}");
        assert!(!texts.iter().any(|t| t.contains("Potpiši")), "ticked actions are not open");
        let action = view.open.iter().find(|o| o.text == "Ja: Pošalji cenovnik").unwrap();
        assert!(action.line_no.is_some(), "actions carry a line for ticking");
        assert_eq!(action.action_text.as_deref(), Some("Pošalji cenovnik"), "the text tick_commitment checks");
        assert_eq!((view.more_meetings, view.more_open), (0, 0));
    }

    #[test]
    fn shared_first_name_action_is_not_on_either_map() {
        let dir = temp_dir("map-two");
        write(&dir, "a.md", &note("2026-11-20T18:00:00+01:00", "A", r#"["Nevena Petrović"]"#, "", "null", "## Akcije\nNema.\n"));
        write(&dir, "b.md", &note("2026-11-21T18:00:00+01:00", "B", r#"["Nevena Ilić"]"#, "", "null", "## Akcije\nNema.\n"));
        write(&dir, "c.md", &note("2026-11-22T18:00:00+01:00", "C", r#"["Ja"]"#, "", "null", "## Akcije\n- [ ] Ja: Javi se Neveni\n"));
        let conn = open_in_memory().unwrap();
        reindex(&conn, &dir).unwrap();
        for name in ["Nevena Petrović", "Nevena Ilić"] {
            let view = map_for_in(&conn, &person(name), today()).unwrap();
            assert!(view.open.iter().all(|o| !o.text.contains("Neveni")), "{name}: {:?}", view.open);
        }
    }

    #[test]
    fn caps_count_the_rest() {
        let dir = temp_dir("map-cap");
        for day in 10..18 {
            write(
                &dir,
                &format!("2026-11-{day} 1000 M{day}.md"),
                &note(&format!("2026-11-{day}T10:00:00+01:00"), &format!("M{day}"), r#"["Ana"]"#, "", "null", "## Akcije\nNema.\n"),
            );
        }
        let conn = open_in_memory().unwrap();
        reindex(&conn, &dir).unwrap();
        let view = map_for_in(&conn, &person("Ana"), today()).unwrap();
        assert_eq!(view.meetings.len(), MAP_MEETINGS);
        assert_eq!(view.more_meetings, 2);
        assert_eq!(view.meetings[0].title, "M17", "newest first");
    }

    #[test]
    fn empty_index_gives_no_centers() {
        let conn = open_in_memory().unwrap();
        assert!(map_centers_in(&conn, "", 20).unwrap().is_empty());
    }

    #[test]
    fn project_center_only_when_set_by_hand() {
        assert!(map_centers_in(&fixture(), "", 20).unwrap().iter().all(|c| c.kind == MapCenterKind::Person));
        let dir = temp_dir("map-project");
        write(&dir, "p.md", &note("2026-11-20T18:00:00+01:00", "P", r#"["Ana"]"#, "", "\"Game Jam\"", "## Akcije\n- [ ] Oni: Pošalji deck\n"));
        let conn = open_in_memory().unwrap();
        reindex(&conn, &dir).unwrap();
        let centers = map_centers_in(&conn, "game", 20).unwrap();
        assert_eq!(centers.len(), 1);
        assert_eq!(centers[0].kind, MapCenterKind::Project);
        let view = map_for_in(&conn, &centers[0], today()).unwrap();
        assert_eq!(view.meetings.len(), 1);
        assert_eq!(view.open[0].text, "Oni: Pošalji deck");
        let ana = map_for_in(&conn, &person("Ana"), today()).unwrap();
        assert_eq!(ana.project.as_deref(), Some("Game Jam"));
    }
}
