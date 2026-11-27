# Meeting Map Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** A "Map" section in the Meetings window: a person (or a hand-set project) in the center, their newest meetings on one side, what is still open with them on the other, all from the local index.

**Architecture:** A new `people.rs` holds name cleaning and the map's strict name matcher. The index gets a `note_people` table (schema v2, rebuilt from the notes). `queries.rs` gains `map_centers_in` / `map_for_in`, exposed as commands. A new `MapPane.tsx` draws a fixed SVG layout and reuses `tick_commitment` and `onOpenNote`.

**Tech Stack:** Rust (rusqlite, tauri-specta), React + TS strict. No new dependencies.

**Spec:** `docs/superpowers/specs/2026-11-26-meeting-map-design.md` (read it first, including "Settled after the builder check").

## Global Constraints

- No AI call, nothing leaves the Mac, no change to the note format (no `[[links]]`, no new frontmatter keys).
- People come only from frontmatter `people` and `invited`; never guessed from transcripts. Dropped labels: `Ja`, `Oni`, `Me`, `Others`, and bare `Osoba N` / `Person N`; `Nevena (Osoba 2)` counts as `Nevena`.
- Name match: normalized (lowercase, no diacritics); full name always; a lone first name (Serbian endings allowed, as in `brief::is_name_word`) only when exactly one known person has that first name; otherwise left out. `brief.rs` keeps its own matcher unchanged.
- Projects only where `notes.project` is set by hand; no title-word guessing.
- Caps: 6 meetings, 8 open items; the rest counted as "+N more". Questions from the newest 2 notes of the center.
- The only write is ticking an action, through the existing `tick_commitment` command.
- `SCHEMA_VERSION` 1 → 2 (old index deleted and rebuilt; no migration).
- No new dependencies; plain SVG in React; tokens only (L11), light and dark.
- Checks: `./scripts/check.sh`, `cd src-tauri && cargo test --lib`, `cargo test export_bindings` after command changes.

## Review Focus

1. **Two people with the same first name** ("Nevena Petrović" and "Nevena Ilić"): an action that says only "Nevena" appears under neither. Test in Task 1.
2. **A note with no people and no invite** (most older notes): it never appears as a center or a chip, and the map does not error. Test in Task 3.
3. **A renamed voice label** like `Nevena (Osoba 2)` and plain `Osoba 3` in `people`: the first becomes Nevena, the second is dropped. Test in Task 1.
4. **Diacritics differ between sources** (`Petrovic` in the invite, `Petrović` after a rename): one person, not two. Test in Task 1.
5. **An empty index** (fresh install, or right after the schema rebuild): the Map shows the empty-state line, not an error. Test in Task 3 (`map_centers_in` returns empty) and Task 5 (UI empty state).

---

### Task 1: Names (`people.rs`)

**Files:** Create `src-tauri/src/people.rs`; modify `src-tauri/src/lib.rs` (`mod people;`).

**Interfaces:**
- Produces:
  - `pub fn clean_person(label: &str) -> Option<String>`: trims; strips a trailing ` (Osoba N)` / ` (Person N)`; returns `None` for `Ja`, `Oni`, `Me`, `Others`, `Osoba N`, `Person N` and empty.
  - `pub fn person_key(name: &str) -> String`: lowercase, diacritics removed (č ć → c, š → s, ž → z, đ → dj), inner whitespace collapsed.
  - `pub fn mentions(text: &str, name: &str, known: &[String]) -> bool`: true when `text` contains the full name (by key), or the first name of `name` (Serbian endings allowed: same stem rule as `brief::is_name_word`) and no other entry of `known` shares that first name.

- [ ] **Step 1: Failing tests:** `voice_labels_are_dropped_and_renamed_voices_kept` (`clean_person("Osoba 3") == None`, `clean_person("Ja") == None`, `clean_person("Nevena (Osoba 2)") == Some("Nevena")`, `clean_person("  Marko  ") == Some("Marko")`); `keys_ignore_case_and_diacritics` (`person_key("Nevena Petrović") == person_key("nevena  petrovic")`, `person_key("Đorđe") == "djordje"`); `full_name_always_matches` (`mentions("Pošalji ponudu Neveni Petrović", "Nevena Petrović", &[..two Nevenas..])`); `unique_first_name_matches_with_endings` (`mentions("javi se Neveni", "Nevena Petrović", &["Nevena Petrović", "Marko Ilić"])`); `shared_first_name_is_left_out` (`!mentions("javi se Neveni", "Nevena Petrović", &["Nevena Petrović", "Nevena Ilić"])`); `short_names_do_not_match_longer_words` (`!mentions("Nevenka", "Ana", &["Ana"])`).
- [ ] **Step 2:** `cargo test --lib people` → FAIL (not defined).
- [ ] **Step 3:** Implement. Copy the stem rule from `brief::is_name_word` into `people.rs` (do not change `brief.rs`).
- [ ] **Step 4:** PASS. Commit `feat(map): name cleaning and a strict matcher for the meeting map`.

### Task 2: People in the index

**Files:** Modify `src-tauri/src/index.rs` (schema, `index_file`, `delete_file`).

**Interfaces:**
- Consumes: `people::{clean_person, person_key}`.
- Produces: table `note_people(note_path TEXT NOT NULL, name TEXT NOT NULL, key TEXT NOT NULL)` with `CREATE INDEX note_people_key ON note_people(key)`; one row per distinct cleaned name from `note.meta.people` ∪ `note.meta.invited`; `SCHEMA_VERSION = 2`; `delete_file` deletes the note's rows.
- [ ] **Step 1: Failing tests:** `people_and_invited_are_indexed_once_each` (note with `people: ["Ja", "Oni", "Nevena (Osoba 2)"]`, `invited: ["Nevena", "Marko Ilić"]` → rows for `Nevena` and `Marko Ilić` only); `reindexing_a_note_replaces_its_people` (edit the file, reindex, old names gone); `schema_version_is_2`.
- [ ] **Step 2:** FAIL. **Step 3:** Implement. **Step 4:** `cargo test --lib index` PASS (existing index tests still pass; the test at `index.rs:647` inserting a notes row stays valid). Commit `feat(map): index the people of each note (schema v2)`.

### Task 3: Map queries

**Files:** Modify `src-tauri/src/queries.rs`.

**Interfaces:**
- Consumes: Task 2 table; `brief::open_questions(summary_md: &str) -> Vec<String>`; existing commitment row types.
- Produces (all `Serialize, Type`):
  - `pub enum MapCenterKind { Person, Project }`; `pub struct MapCenter { kind: MapCenterKind, name: String, meetings: u32 }`.
  - `pub struct MapMeeting { path: String, title: String, date_iso: String, people: Vec<String> }` (people = the meeting's other people, center excluded).
  - `pub struct MapOpenItem { kind: MapOpenKind /* Action | Question */, text: String, note_path: String, note_title: String, line_no: Option<u32>, due_iso: Option<String>, overdue_days: Option<u32> }` (`line_no` set for actions so `tick_commitment` can be called).
  - `pub struct MapView { center: MapCenter, project: Option<String>, meetings: Vec<MapMeeting>, open: Vec<MapOpenItem>, more_meetings: u32, more_open: u32 }`.
  - `pub fn map_centers_in(conn: &Connection, query: &str, limit: u32) -> Result<Vec<MapCenter>, AppError>`: people (by key, display name = most recent spelling) and hand-set projects whose name contains the query (case/diacritics-insensitive); empty query = ordered by most recent meeting; `limit` 20.
  - `pub fn map_for_in(conn: &Connection, center: &MapCenter, today: NaiveDate) -> Result<MapView, AppError>`.
- Rules (from the spec): meetings newest first, cap `MAP_MEETINGS = 6`; open actions = `done = 0` in the center's notes ∪ open actions anywhere where `people::mentions(text, center.name, &all_known_names)` (Person only); open questions = `brief::open_questions` of the newest 2 center notes' summaries, excluding "Nema."; order overdue first, then newest note; cap `MAP_OPEN = 8`; `project` above a Person = its most frequent non-null project among its notes.
- [ ] **Step 1: Failing tests** (temp index with 4 small notes, the existing `index.rs` test helpers): `centers_list_people_newest_first_and_skip_notes_without_people`; `centers_search_ignores_diacritics` (`"petrovic"` finds `Petrović`); `map_for_a_person_has_their_meetings_and_open_items` (meetings newest first, other people as chips, an open action from their note, one from another note that names them, ticked ones absent); `shared_first_name_action_is_not_on_either_map`; `caps_count_the_rest` (8 meetings → 6 shown, `more_meetings == 2`); `empty_index_gives_no_centers`; `project_center_only_when_set_by_hand`.
- [ ] **Step 2:** FAIL. **Step 3:** Implement. **Step 4:** PASS. Commit `feat(map): map queries over the index`.

### Task 4: Commands

**Files:** Modify `src-tauri/src/queries.rs` (commands next to `search` / `tick_commitment`), `src-tauri/src/lib.rs`, `src/bindings.ts`.

**Interfaces:**
- Produces: `map_centers(app, query: String) -> Vec<MapCenter>` and `map_for(app, center: MapCenter) -> MapView`, both opening the index the way `search` does (`open_index(&app)`, off the UI thread).
- [ ] **Step 1:** Implement both, register them, `cargo test --lib export_bindings`. **Step 2:** `cargo test --lib` PASS, `./scripts/check.sh` OK. Commit `feat(map): map commands`.

### Task 5: Map pane

**Files:** Create `src/meetings/MapPane.tsx`, `src/meetings/map.css` (or extend `meetings.css`); modify `src/meetings/Meetings.tsx` (section `"map"`, nav label "Map").

**Interfaces:**
- Consumes: `commands.mapCenters`, `commands.mapFor`, `commands.tickCommitment` (same arguments the Commitments view passes), `onOpenNote(path)` from `Meetings.tsx`, and the Meetings search setter for "+N more".
- Behaviour (spec "UI" and "Settled"): search box on top (debounced like the Meetings search); opens on `mapCenters("")[0]`; SVG 680 wide: center node in the middle, project node above when present, meetings column left (title · date, chips of other people below each), open items right (amber; `Ja: …` / `Oni: …` / `? …`); click meeting → `onOpenNote`; click chip or project → re-center; click an action → tick via `tickCommitment`, then refetch; click a question → open its note; "+N more" meetings → switch to Meetings with the search set to the center's name (tooltip "Text match"); "+N more" open → Commitments section. Empty state: "Names come from calendar invites and voices you renamed after a call. None yet." Tokens only, light and dark.
- [ ] **Step 1:** Implement. **Step 2:** `pnpm tsc --noEmit` and `./scripts/check.sh` OK. Commit `feat(map): Map section in the Meetings window`.

### Milestone (by eye, no code)

- [ ] Build the signed app, open Meetings → Map with the real notes (after the interview note exists): the interview's invited people appear, chips re-center, ticking an action updates the note in Obsidian, dark and light look right. Stop and report.
