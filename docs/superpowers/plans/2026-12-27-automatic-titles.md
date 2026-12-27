# Automatic titles: plan

**Goal:** a call nobody named gets a title from its content; a real title is never changed.
**Spec:** `docs/superpowers/specs/2026-12-27-automatic-titles-design.md`. Built in this session, one independent review at the end.

**Constraints:** `SYSTEM_PROMPT` stays byte for byte (its hash is pinned). The message for a call with a title stays byte for byte. No new crate, no index schema change. No real call content in the repo.

**Review focus**
- Reprocess of a note Huginn already named must keep `title_by`, or the note loses its live-call guard.
- The user renames the note while a rerun is running: the user's title wins.
- Two notes in one minute that get the same title: neither is overwritten.
- A reply with `Naslov:` before `Vrsta:`, with markup, or in English (`Title:`).
- A title with a voice label, a date only, or "nema".

## Task 1: ask and read (`huginn.rs`, `notes.rs`)
- `notes::is_unnamed(title: &str) -> bool`
- `Summary.title: Option<String>`; `title_block()` goes before the length rule only when `is_unnamed(title)`, also in the in-person message.
- `take_title_line(reply: &str) -> (Option<String>, String)` looks at the first two non-empty lines; `usable_title(raw: &str) -> Option<String>`.
- Tests: unnamed list; message unchanged with a title; line in either order, missing, unusable; end to end against the fake server.

## Task 2: the mark and the guard (`notes.rs`, `brief.rs`, `meetings.rs`)
- `NoteMeta.title_by: Option<String>`, optional key after `labels`.
- `retitle_text(text, title, by_huginn)` sets or removes it; a rename by the user removes it.
- `BriefNote.own_title: bool`; `build_live_brief` matches by title only when it is true. An unreadable note is false.
- Tests: round trip, rename removes it, live brief skips an equal title from Huginn and keeps a typed one.

## Task 3: file names (`pipeline.rs`, `notes.rs`, `huginn.rs`, `meetings.rs`, `commands.rs`)
- New calls: `run_meeting` and `run_in_person` write the note with the new title.
- `replace_note`: a note that was unnamed takes the new file name; otherwise the old name, and `title_by` is carried when the title is the same.
- Rerun: after the summary, `retitle_in` when the title on disk is still unnamed; a failure only logs. `RerunResult.note_path`.
- One helper updates the index and Vir after any move.

## Task 4: windows (`NoteViewPane.tsx`, `NoteDoc.tsx`)
- Follow `note_path` after a rerun and after a Reprocess; tooltip "Named by Huginn. Click to rename."

## Task 5: checks
- `cargo test`, clippy, tsc, the reviewer; then a rerun against real Claude on a copy of a real note in a scratch folder.
