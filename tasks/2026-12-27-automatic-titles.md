# Automatic titles (2026-12-27)

8 of 22 notes were called "Sastanak" or "Meeting". Design: `docs/superpowers/specs/2026-12-27-automatic-titles-design.md`.

## What changed
- A meeting whose title says nothing (`notes::is_unnamed`) gets one from Huginn, on a `Naslov:` line in the same reply as the summary. New calls are saved under it; Rerun summary and Reprocess name an old note and move its file.
- Such a note has `title_by: huginn`. A title the user types takes the mark off.
- `NoteMoved` tells every window, and the popover's "Open note", when a note has a new file name.

## Gotchas
- The mark decides privacy: live calls match past notes by title, and two clients can both have "Rok i cena". It travels with the job (`Job::title_made_up`), not only from note to note, or a cancelled Reprocess loses it.
- A Reprocess finds the note it replaces by file name, so nothing may rename that note meanwhile (`Pipeline::is_replacing`).
- System notifications never show a made-up title: they can appear on a shared screen.
- `SYSTEM_PROMPT` is pinned by a hash. The request for a title goes in the user message, only for a meeting without one.
