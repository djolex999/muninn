# Meeting map: people and projects with their meetings and open items

Status: draft for approval (2026-11-26). Djole floated a "node mind map" and asked Claude to pick and sketch something that makes sense; this is that pick (sketch shown in the session).

## Intent
Answer "what's going on with Nevena?" (or with a project like Game Jam) at a glance: the meetings with that person or about that project, and what is still open with them, promises in both directions and unanswered questions, each one click from its note. It is memory (Muninn), not thinking (Huginn): built only from what the notes already say.

Success: before or after a call, Djole opens the map on a person, sees the last few meetings and the open items in under a second, ticks one off or opens a note, and re-centers on someone else.

## Goals
- A "Map" section in the Meetings window, next to Meetings, Commitments, Digest, Ask.
- A center node (a person or a project) with up to 6 meeting nodes on one side (newest first) and up to 8 open items on the other: open actions ("Ja: …" / "Oni: …") and open questions.
- Click a meeting: open that note (existing `onOpenNote`). Click a person or project: re-center. Click an open action: tick it, through the same path as the Commitments view (`actions::set_action_done`). Click a question: open its note.
- A search box to pick any person or project the index knows; the map opens on the person or project of the most recent meeting.

## Non-goals
- No AI call. No Huginn. Nothing leaves the Mac.
- No live, in-call topic map (that is the "auto mode" idea, waiting on ⌘⇧J results).
- No change to the note format (Vir depends on it): no `[[links]]` written into notes, no new frontmatter keys.
- No free-form graph of everything (Obsidian's graph view already does that badly for this purpose).
- No editing names here (rename stays where it is, M16).

## Anti-goals
- A pretty graph that is slow or wrong: if a name match is uncertain, it is left out, not guessed.
- Any write other than ticking an action, and that one only through the existing, byte-preserving write path.

## Constraints
- Files are the source of truth; the SQLite index is rebuilt from them (M7). Adding people to the index means a schema bump (`SCHEMA_VERSION` 1 → 2), which deletes and rebuilds the index on next start; no migration code.
- No new dependencies. The map is drawn as plain SVG in React with a fixed layout (center, left column, right column, optional project node above); no force-layout or graph library.
- TS strict, clippy `-D warnings`, `scripts/check.sh`, tests first.
- Names come from untrusted sources (calendar invites, transcripts); they are already cleaned for the note (M24, `clean_invited_name`) and are displayed as text, never as HTML.

## Approaches considered
1. **Map view in Muninn built from the index (picked).** Local, instant, free; shows what is still open, which no generic graph does.
2. **Write `[[links]]` into notes and use Obsidian's graph view.** Cheapest, but every note is an equal dot with no notion of "open", and it changes the note contract Vir depends on.
3. **Live AI topic map during a call.** Costs an AI call every few minutes; it is the auto mode deferred until ⌘⇧J proves useful.

## Design

### Who is in a meeting
- From each note's frontmatter: `people` and `invited` (M24). Dropped: "Ja", "Oni", "Me", and bare "Osoba N" / "Person N" voice labels; "Nevena (Osoba 2)" counts as "Nevena".
- Names are matched case- and diacritics-insensitively ("Petrović" = "Petrovic") on the full name; a lone first name matches a full name only when exactly one known full name has that first name.
- Projects: the existing `notes.project` column. (Title-word matching, as the brief does, is not used for the map: too loose for a graph.)

### Index change
- New table `note_people(note_path TEXT NOT NULL, name TEXT NOT NULL, key TEXT NOT NULL)` where `key` is the normalized match form; index on `key`. Filled where notes are indexed today. `SCHEMA_VERSION` = 2.

### Open items for a center
- Person: open actions (`actions.done = 0`) in that person's meetings, plus open actions anywhere whose text mentions the person's name (same rule as the brief's attendee match); open questions = the `Otvorena pitanja` lines of the newest 2 of that person's notes (`brief::open_questions`), excluding "Nema.".
- Project: open actions and open questions of that project's notes.
- Order: overdue first, then newest; cap 8. Meetings: newest first; cap 6. The remainder is counted ("+3 more") and opens the Commitments view or the Meetings list filtered, not drawn.

### Commands
- `map_centers(query: String) -> Vec<MapCenter>` (people and projects matching a search, with meeting counts; empty query = most recent first, max 20).
- `map_for(center: MapCenter) -> MapView { center, project: Option<String>, meetings: Vec<MapMeeting>, open: Vec<MapOpenItem>, more_meetings: u32, more_open: u32 }`.
- Ticking uses the existing Commitments command.

### UI
- Section "Map" in `src/meetings/Meetings.tsx`; component `src/meetings/MapPane.tsx`. Layout as sketched: center node, meetings column left, open items right, the center's project (for a person: their most frequent project, if any) above. Colours: purple for people and projects, neutral for meetings, amber for open items; tokens only (L11), light and dark.
- Empty state when the index has no people yet: one line explaining that names come from calendar invites and renamed voices.

## Settled after the builder check
- **v1 is people-first.** Nothing in the app sets `notes.project` (it is `null` unless Djole types it in Obsidian), so the project half would be empty. Projects appear only where a note has `project:` set by hand: they show in search and as the node above a person when one exists; otherwise that node is simply absent. No title-word guessing.
- **One name matcher, new and shared by the map only** (`src-tauri/src/people.rs`): normalize (lowercase, no diacritics), full-name match always; a first name alone (Serbian case endings allowed, as the brief's `is_name_word` does) counts only when exactly one known person has that first name; otherwise the item is left out. The brief keeps its own matcher unchanged.
- **Other people are shown as small chips under each meeting node**, clickable to re-center the map on them. `map_for` returns each meeting's people. This is the main way to move around the map besides search.
- **"+N more"** for meetings fills the Meetings list search with the name (a text match, said so in a tooltip); for open items it opens the Commitments view unfiltered. No new filters in those views.
- Djole's own name never appears: the calendar import already skips the current user (`isCurrentUser`, `calendar.rs`).
- People only reach the map from calendar invites (Google Calendar works once the account is added in macOS Internet Accounts) and voices renamed after a call; a meeting with neither has no people and is only reachable through search.

## Builder's calls
- Exact struct fields, SQL, SVG geometry and CSS.
- Whether `note_people` is filled in `index.rs` directly or via a helper in `notes.rs`.

## Calls made by Claude (check these)
- People from `people` + `invited` frontmatter only; no transcript name-guessing.
- Fixed SVG layout, no graph library.
- Caps 6 meetings / 8 open items, overflow counted.
- Questions from the newest 2 notes only.
- Map opens on the most recent meeting's person or project.
- People-first v1; projects only where set by hand.
- New map-only name matcher (unique first name, else full name, else left out).
- Other people as clickable chips under each meeting.
- "+N more" reuses Meetings search / unfiltered Commitments.
