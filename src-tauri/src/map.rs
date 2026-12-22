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
use crate::labels::Section;
use crate::queries::{load_rows, open_order, Row};

/// Meetings drawn around the center; the rest is counted.
pub const MAP_MEETINGS: usize = 6;
/// Open items drawn; the rest is counted.
pub const MAP_OPEN: usize = 8;
/// Open questions come from this many of the center's newest notes.
const QUESTION_NOTES: usize = 2;
/// Places on the map kept for questions, so many actions cannot hide them all.
const QUESTION_SLOTS: usize = 2;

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

/// One row of `note_people`: (key, name, note path, note date), newest note first.
type PeopleRow = (String, String, String, i64);

fn people_rows(conn: &Connection) -> Result<Vec<PeopleRow>, AppError> {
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

/// Everyone the index knows, one entry per person: a lone first name ("Nevena", a renamed voice)
/// belongs to the one full name with that first name ("Nevena Petrović", from the invite) when
/// there is exactly one; otherwise it stays on its own (review I1).
struct People {
    /// key -> the person's canonical key
    canon: HashMap<String, String>,
    /// canonical key -> display name (the full name if there is one, newest spelling)
    display: HashMap<String, String>,
}

impl People {
    fn new(rows: &[PeopleRow]) -> Self {
        let full: Vec<&str> = rows.iter().map(|r| r.0.as_str()).filter(|k| k.contains(' ')).collect();
        let mut canon = HashMap::new();
        for (key, _, _, _) in rows {
            let to = if key.contains(' ') {
                key.clone()
            } else {
                let mut owners: Vec<&str> = full.iter().copied().filter(|f| f.split(' ').next() == Some(key.as_str())).collect();
                owners.sort_unstable();
                owners.dedup();
                if owners.len() == 1 { owners[0].to_owned() } else { key.clone() }
            };
            canon.insert(key.clone(), to);
        }
        let mut display: HashMap<String, String> = HashMap::new();
        for (key, name, _, _) in rows {
            let c = canon[key].clone();
            // Rows are newest first: keep the first name seen under the canonical key itself.
            if key == &c {
                display.entry(c).or_insert_with(|| name.clone());
            }
        }
        Self { canon, display }
    }

    fn canon_of(&self, key: &str) -> String {
        self.canon.get(key).cloned().unwrap_or_else(|| key.to_owned())
    }

    fn name_of(&self, canon: &str) -> String {
        self.display.get(canon).cloned().unwrap_or_else(|| canon.to_owned())
    }

    /// One display name per person, for `people::mentions`.
    fn known(&self) -> Vec<String> {
        self.display.values().cloned().collect()
    }
}

fn all_notes(conn: &Connection) -> Result<Vec<NoteRef>, AppError> {
    let mut st = conn
        .prepare("SELECT path, title, date_iso, date_ts, project FROM notes ORDER BY date_ts DESC")
        .map_err(db_err)?;
    let rows = st
        .query_map([], |r| {
            Ok(NoteRef { path: r.get(0)?, title: r.get(1)?, date_iso: r.get(2)?, date_ts: r.get(3)?, project: r.get(4)? })
        })
        .map_err(db_err)?
        .collect::<Result<Vec<_>, _>>()
        .map_err(db_err)?;
    Ok(rows)
}

/// The hand-set project of a note, trimmed; `None` when unset or blank.
fn project_of(n: &NoteRef) -> Option<&str> {
    n.project.as_deref().map(str::trim).filter(|p| !p.is_empty() && *p != "null")
}

/// People and hand-set projects whose name contains `query` (case and diacritics ignored), the
/// most recently met first. An empty query lists everyone.
pub fn map_centers_in(conn: &Connection, query: &str, limit: u32) -> Result<Vec<MapCenter>, AppError> {
    let q = person_key(query);
    let rows = people_rows(conn)?;
    let people = People::new(&rows);
    // canonical key -> (notes, newest date)
    let mut by_person: HashMap<String, (Vec<String>, i64)> = HashMap::new();
    for (key, _, path, ts) in &rows {
        let e = by_person.entry(people.canon_of(key)).or_insert_with(|| (Vec::new(), *ts));
        if !e.0.contains(path) {
            e.0.push(path.clone());
        }
    }
    let mut out: Vec<(i64, MapCenter)> = by_person
        .into_iter()
        .map(|(c, (notes, ts))| (ts, MapCenter { kind: MapCenterKind::Person, name: people.name_of(&c), meetings: count(notes.len()) }))
        .filter(|(_, c)| person_key(&c.name).contains(&q))
        .collect();
    // Projects grouped case-insensitively; the newest spelling is shown (review M11).
    let mut by_project: HashMap<String, (String, u32, i64)> = HashMap::new();
    for n in all_notes(conn)? {
        if let Some(p) = project_of(&n) {
            let e = by_project.entry(person_key(p)).or_insert_with(|| (p.to_owned(), 0, n.date_ts));
            e.1 += 1;
        }
    }
    for (key, (name, meetings, ts)) in by_project {
        if key.contains(&q) {
            out.push((ts, MapCenter { kind: MapCenterKind::Project, name, meetings }));
        }
    }
    out.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.name.cmp(&b.1.name)));
    Ok(out.into_iter().take(limit as usize).map(|(_, c)| c).collect())
}

/// The note's summary, through the notes rowid (the FTS `path` column is not indexed, review M1).
pub(crate) fn summary_of(conn: &Connection, path: &str) -> Result<String, AppError> {
    use rusqlite::OptionalExtension;
    conn.query_row("SELECT summary FROM fts WHERE rowid = (SELECT rowid FROM notes WHERE path = ?1)", params![path], |r| r.get(0))
        .optional()
        .map(Option::unwrap_or_default)
        .map_err(db_err)
}

/// The map around `center`: newest meetings (with their other people), open actions in those
/// notes or naming the person elsewhere, and the open questions of the newest notes (two slots
/// kept for them, review M5).
pub fn map_for_in(conn: &Connection, center: &MapCenter, today: NaiveDate) -> Result<MapView, AppError> {
    let rows = people_rows(conn)?;
    let people = People::new(&rows);
    let center_canon = people.canon_of(&person_key(&center.name));
    let center_name = match center.kind {
        MapCenterKind::Person => people.name_of(&center_canon),
        MapCenterKind::Project => center.name.clone(),
    };
    let notes: Vec<NoteRef> = match center.kind {
        MapCenterKind::Person => {
            let paths: Vec<&str> = rows
                .iter()
                .filter(|(key, _, _, _)| people.canon_of(key) == center_canon)
                .map(|(_, _, path, _)| path.as_str())
                .collect();
            all_notes(conn)?.into_iter().filter(|n| paths.contains(&n.path.as_str())).collect()
        }
        MapCenterKind::Project => {
            let want = person_key(&center.name);
            all_notes(conn)?.into_iter().filter(|n| project_of(n).is_some_and(|p| person_key(p) == want)).collect()
        }
    };

    let mut meetings = Vec::new();
    for n in notes.iter().take(MAP_MEETINGS) {
        let mut chips: Vec<String> = rows
            .iter()
            .filter(|(_, _, path, _)| path == &n.path)
            .map(|(key, _, _, _)| people.canon_of(key))
            .filter(|c| !(center.kind == MapCenterKind::Person && c == &center_canon))
            .map(|c| people.name_of(&c))
            .collect();
        chips.sort();
        chips.dedup();
        meetings.push(MapMeeting { path: n.path.clone(), title: n.title.clone(), date_iso: n.date_iso.clone(), people: chips });
    }

    let known = people.known();
    let paths: Vec<&str> = notes.iter().map(|n| n.path.as_str()).collect();
    let mut actions: Vec<_> = load_rows(conn, today)?
        .into_iter()
        .filter(|r| !r.c.done)
        .filter(|r| {
            paths.contains(&r.c.note_path.as_str())
                || (center.kind == MapCenterKind::Person && mentions(&r.c.text, &center_name, &known))
        })
        .collect();
    actions.sort_by_key(open_order);
    let action_items: Vec<MapOpenItem> = actions
        .into_iter()
        .map(action_item)
        .collect();
    let mut questions = Vec::new();
    for n in notes.iter().take(QUESTION_NOTES) {
        for q in crate::brief::open_questions(&summary_of(conn, &n.path)?) {
            questions.push(question_item(q, &n.path, &n.title));
        }
    }
    let total = action_items.len() + questions.len();
    let shown_actions = action_items.len().min(MAP_OPEN - questions.len().min(QUESTION_SLOTS));
    let shown_questions = questions.len().min(MAP_OPEN - shown_actions);
    let mut open: Vec<MapOpenItem> = action_items.into_iter().take(shown_actions).collect();
    open.extend(questions.into_iter().take(shown_questions));
    let more_open = count(total - open.len());

    let project = match center.kind {
        MapCenterKind::Project => None,
        MapCenterKind::Person => {
            let mut freq: HashMap<String, (u32, i64, String)> = HashMap::new();
            for n in &notes {
                if let Some(p) = project_of(n) {
                    let e = freq.entry(person_key(p)).or_insert((0, n.date_ts, p.to_owned()));
                    e.0 += 1;
                }
            }
            freq.into_values().max_by_key(|(c, ts, _)| (*c, *ts)).map(|(_, _, p)| p)
        }
    };

    Ok(MapView {
        center: MapCenter { kind: center.kind, name: center_name, meetings: count(notes.len()) },
        project,
        meetings,
        open,
        more_meetings: count(notes.len().saturating_sub(MAP_MEETINGS)),
        more_open,
    })
}

fn action_item(r: Row) -> MapOpenItem {
    let text = match r.owner {
        Owner::Me => format!("Ja: {}", r.c.text),
        Owner::Oni => format!("Oni: {}", r.c.text),
        Owner::Other => r.c.text.clone(),
        Owner::Person(name) => format!("{name}: {}", r.c.text),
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
}

fn question_item(text: String, path: &str, title: &str) -> MapOpenItem {
    MapOpenItem {
        kind: MapOpenKind::Question,
        text,
        note_path: path.to_owned(),
        note_title: title.to_owned(),
        line_no: None,
        action_text: None,
        due_iso: None,
        overdue_days: None,
    }
}

/// Decisions and open items listed for one node of the whole map.
const DETAIL_ITEMS: usize = 8;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Type)]
pub struct MapDecision {
    pub text: String,
    pub note_path: String,
    pub note_title: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Type)]
pub struct NodeDetail {
    pub decisions: Vec<MapDecision>,
    pub open: Vec<MapOpenItem>,
    pub more_decisions: u32,
    pub more_open: u32,
}

/// What was decided and what is still open in the meetings a node of the whole map came up in,
/// newest first. `paths` only filters index rows; nothing outside the index is read.
pub fn node_detail_in(conn: &Connection, paths: &[String], today: NaiveDate) -> Result<NodeDetail, AppError> {
    let notes: Vec<NoteRef> = all_notes(conn)?.into_iter().filter(|n| paths.contains(&n.path)).collect();
    let mut decisions = Vec::new();
    let mut questions = Vec::new();
    for n in &notes {
        let summary = summary_of(conn, &n.path)?;
        for text in crate::brief::section_lines(&summary, Section::Decisions) {
            decisions.push(MapDecision { text, note_path: n.path.clone(), note_title: n.title.clone() });
        }
        for q in crate::brief::open_questions(&summary) {
            questions.push(question_item(q, &n.path, &n.title));
        }
    }
    let mut actions: Vec<Row> = load_rows(conn, today)?.into_iter().filter(|r| !r.c.done && paths.contains(&r.c.note_path)).collect();
    actions.sort_by_key(open_order);
    let mut open: Vec<MapOpenItem> = actions.into_iter().map(action_item).collect();
    open.extend(questions);
    let more_open = count(open.len().saturating_sub(DETAIL_ITEMS));
    let more_decisions = count(decisions.len().saturating_sub(DETAIL_ITEMS));
    open.truncate(DETAIL_ITEMS);
    decisions.truncate(DETAIL_ITEMS);
    Ok(NodeDetail { decisions, open, more_decisions, more_open })
}

/// Decisions and open items of one node of the whole map. Read-only.
#[tauri::command]
#[specta::specta]
pub async fn map_node_detail(app: tauri::AppHandle, paths: Vec<String>) -> Result<NodeDetail, AppError> {
    tauri::async_runtime::spawn_blocking(move || {
        node_detail_in(&crate::queries::open_index(&app)?, &paths, crate::queries::belgrade_today())
    })
    .await
    .map_err(|e| AppError::Internal { message: e.to_string() })?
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
    fn a_first_name_voice_and_a_full_name_invite_are_one_person() {
        let dir = temp_dir("map-alias");
        write(&dir, "a.md", &note("2026-11-20T18:00:00+01:00", "A", r#"["Ja", "Nevena (Osoba 2)"]"#, r#"["Nevena Petrović"]"#, "null", "## Akcije\nNema.\n"));
        write(&dir, "b.md", &note("2026-11-21T18:00:00+01:00", "B", r#"["Ja", "Nevena"]"#, "", "null", "## Akcije\nNema.\n"));
        write(&dir, "c.md", &note("2026-11-22T18:00:00+01:00", "C", r#"["Ja", "Marko"]"#, "", "null", "## Akcije\n- [ ] Ja: Javi se Neveni\n"));
        let conn = open_in_memory().unwrap();
        reindex(&conn, &dir).unwrap();
        let centers = map_centers_in(&conn, "nevena", 20).unwrap();
        assert_eq!(centers.len(), 1, "{centers:?}");
        assert_eq!((centers[0].name.as_str(), centers[0].meetings), ("Nevena Petrović", 2));
        let view = map_for_in(&conn, &centers[0], today()).unwrap();
        assert!(view.meetings.iter().all(|m| m.people.is_empty()), "she is not her own chip: {:?}", view.meetings);
        assert!(view.open.iter().any(|o| o.text == "Ja: Javi se Neveni"), "{:?}", view.open);
    }

    #[test]
    fn questions_keep_two_slots_when_there_are_many_actions() {
        let dir = temp_dir("map-slots");
        let actions: String = (1..=10).map(|i| format!("- [ ] Ja: Zadatak {i}\n")).collect();
        write(
            &dir,
            "a.md",
            &note("2026-11-20T18:00:00+01:00", "A", r#"["Ana"]"#, "", "null", &format!("## Akcije\n{actions}\n## Otvorena pitanja\n- Ko plaća?\n- Kada?\n")),
        );
        let conn = open_in_memory().unwrap();
        reindex(&conn, &dir).unwrap();
        let view = map_for_in(&conn, &person("Ana"), today()).unwrap();
        assert_eq!(view.open.len(), MAP_OPEN);
        assert_eq!(view.open.iter().filter(|o| o.kind == MapOpenKind::Question).count(), 2);
        assert_eq!(view.more_open, 4, "10 actions + 2 questions, 8 shown");
    }

    #[test]
    fn projects_group_case_insensitively() {
        let dir = temp_dir("map-proj-case");
        write(&dir, "a.md", &note("2026-11-20T18:00:00+01:00", "A", r#"["Ana"]"#, "", "\"Game Jam\"", "## Akcije\nNema.\n"));
        write(&dir, "b.md", &note("2026-11-21T18:00:00+01:00", "B", r#"["Ana"]"#, "", "\"game jam\"", "## Akcije\nNema.\n"));
        let conn = open_in_memory().unwrap();
        reindex(&conn, &dir).unwrap();
        let projects: Vec<MapCenter> =
            map_centers_in(&conn, "game", 20).unwrap().into_iter().filter(|c| c.kind == MapCenterKind::Project).collect();
        assert_eq!(projects.len(), 1);
        assert_eq!(projects[0].meetings, 2);
        assert_eq!(map_for_in(&conn, &projects[0], today()).unwrap().meetings.len(), 2);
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

    #[test]
    fn node_detail_gathers_decisions_and_open_items_of_its_meetings() {
        let dir = temp_dir("map-detail");
        write(
            &dir,
            "a.md",
            &note(
                "2026-11-20T18:00:00+01:00",
                "A",
                "[]",
                "",
                "null",
                "## Odluke\n- Idemo na Paddle\n\n## Akcije\n- [ ] Ja: Pošalji cenovnik\n- [x] Oni: Potpiši\n\n## Otvorena pitanja\n- Ko vodi demo?\n",
            ),
        );
        write(&dir, "b.md", &note("2026-11-21T18:00:00+01:00", "B", "[]", "", "null", "## Odluke\nNema.\n"));
        let conn = open_in_memory().unwrap();
        reindex(&conn, &dir).unwrap();
        let paths: Vec<String> = all_notes(&conn).unwrap().into_iter().map(|n| n.path).collect();
        let d = node_detail_in(&conn, &paths, today()).unwrap();
        assert_eq!(d.decisions.len(), 1);
        assert_eq!(d.decisions[0].text, "Idemo na Paddle");
        assert_eq!(d.open.iter().map(|o| o.text.as_str()).collect::<Vec<_>>(), ["Ja: Pošalji cenovnik", "Ko vodi demo?"]);
        assert!(node_detail_in(&conn, &[], today()).unwrap().open.is_empty());
    }
}
