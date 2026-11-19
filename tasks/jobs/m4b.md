Budget: 6
Allow: Bash(cargo add --manifest-path src-tauri/Cargo.toml tauri-plugin-opener:*)
Allow: Bash(pnpm add @tanstack/react-query:*)
Allow: Bash(pnpm add react-markdown:*)
Allow: Bash(pnpm add remark-gfm:*)

# Job M4b: meetings window (list, search, note view) and the popover's recent list

Goal: a Meetings window that lists the notes in the notes folder newest first, searches them, shows a note as rendered Markdown with Rerun summary, Reveal in Finder and Open in Obsidian; the popover shows the three most recent meetings and an "All meetings" link, and the tray gets a right-click menu. Run AFTER M4a.

Design (visual spec, rebuild in React, plain CSS, tokens from `src/shared/tokens.css`): `design/Meetings.dc.html` (list + note), `design/Main.dc.html` (the "Recent" block and "All meetings" link at the bottom of the popover). Match copy and layout; Inter is a stand-in, use `-apple-system`. Read `src/popover/popover.css` and reuse its conventions.

Read first: `notes.rs` (`read_note`, frontmatter keys), `settings.rs`, `commands.rs`, `lib.rs`, `tray.rs`, `main.tsx` (windows are routed by label), `tauri.conf.json`, `capabilities/default.json`.

## Do
- Crates: Rust `cargo add --manifest-path src-tauri/Cargo.toml tauri-plugin-opener` (Rust side only, no JS package). JS (approved): `pnpm add @tanstack/react-query`, `pnpm add react-markdown`, `pnpm add remark-gfm`. Read the opener plugin source for `OpenerExt` (`open_url`, `reveal_item_in_dir`).
- `meetings.rs`: `list_notes(query: Option<String>) -> Vec<NoteListItem { path, title, date_iso, duration_min, action_count, language, summary_engine, kind, audio_deleted }>` scanning `*.md` (non-recursive) in the notes folder. Frontmatter parse is tolerant: notes written by the old `meet.py` (no `muninn:` key, `tags: [meeting]`) still list, kind defaults to `meeting`, unknown keys ignored, an unreadable or malformed file is skipped (count them and log one line, do not fail the list). `action_count` = lines starting `- [ ]` or `- [x]` between `## Akcije` and the next `## ` heading. Newest first by `date` (fall back to file mtime). Search = case-insensitive substring over title, summary and transcript (simple and good enough for hundreds of notes; M7a adds FTS). Return at most 500 items.
- `get_note(path) -> NoteView { title, date_iso, duration_min, language, summary_engine, summary_md, transcript: Vec<TranscriptLine { ts, speaker, text }> , raw_path }`. Path must be a `.md` inside the notes folder (canonicalize both and compare; reject `..` escapes).
- `open_in_obsidian(path)`: `obsidian://open?path=<percent-encoded absolute path>` through the opener plugin (write the small percent-encoder yourself, with tests for spaces, `ä`/`š`, `&`, `#`, `%`, `/` kept). `reveal_in_finder(path)`. Both validate the path like `get_note`.
- Windows: `windows.rs` with `open_window(label: "meetings" | "settings")` that creates the window on first use (decorated, resizable, titled `Muninn`, 980x680 for meetings) or shows and focuses it. Declare nothing new in tauri.conf.json (create from code); add the labels `meetings` and `settings` to the `windows` array of `capabilities/default.json`. The tray left click still opens the popover; add a right-click menu: `Meetings`, `Settings…`, separator, `Quit Muninn`. `settings` is an empty placeholder window until M4c (render a plain "Settings" heading).
- Popover: a `Recent` block under the form (three newest, title plus `Today, 11:30 · 42 min`), clicking one opens the Meetings window on that note (pass the path through a typed event or a command that stores a pending selection, your choice, keep it small), and an `All meetings →` link. Refresh the recent list when the pipeline emits `Done`.
- Meetings window (`src/meetings/`): left list grouped Today / Yesterday / Earlier with the search box, right note view (title, date, duration, language, `Summary by Claude` or `Local summary` chip, then `Rerun summary`, `Reveal in Finder`, `Open in Obsidian`), summary rendered with `react-markdown` + `remark-gfm` (task-list checkboxes render read-only here; ticking arrives in M7), the follow-up email section gets a `Copy` button, the transcript in a collapsed section with `[mm:ss] Speaker:` lines. `Rerun summary` calls the M3 command, shows a spinner and the error text on failure and refreshes the note on success. Use `@tanstack/react-query` (QueryClientProvider in `main.tsx` for the meetings window). Empty state when the folder has no notes or does not exist (say which). Keyboard: Cmd+F focuses search.
- `main.tsx`: route `label === "meetings"` to the new component; the other labels as before. No `any`; f32 fields are `number | null` in TS.

## Tests
Rust: list parsing with an old meet.py note and a contract note, newest-first order, malformed file skipped, search hits in each of title/summary/transcript, action counting limited to the Akcije section, path validation (outside folder, `..`, not `.md`), the Obsidian percent-encoder. All in temp dirs.

## Done when
check.sh OK, cargo test passes, bindings regenerated. NOT verifiable unattended, list in the report and LOG.md: how the windows look and behave, Open in Obsidian actually opening Obsidian, Reveal in Finder, the right-click menu, Cmd+F, a real Rerun summary.
