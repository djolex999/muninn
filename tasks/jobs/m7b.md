Budget: 5

# Job M7b: Commitments and Digest views

Goal: the Meetings window gets a left navigation with Meetings, Commitments and Digest. Commitments shows what I owe, what they owe and what is done, with ticking that rewrites the note; Digest shows the week with counts, meetings and a search over all notes. Run AFTER M7a.

Design (visual spec, plain CSS, `-apple-system`, tokens from `src/shared/tokens.css`): `design/Ledger.dc.html` (Commitments), `design/Digest.dc.html` (weekly digest). Match copy and layout where the data exists.

Read first: the M7a commands in `index.rs` and `commands.rs` (and the generated `src/bindings.ts`), `src/meetings/` (layout, react-query setup from M4b), `windows.rs`, `main.tsx`.

## Do
- No new crates or packages, no new window. In the meetings window add a slim left nav (Meetings, Commitments, Digest) as local React state, Meetings stays the default. Opening a meeting from Commitments or Digest switches to Meetings with that note selected (reuse the selection mechanism from M4b). The popover's "All meetings" link keeps working.
- Commitments (`src/commitments/`): title `Commitments` and the subtitle from the design (`Every action item from every note. Ticking here updates the note.`); tabs `I owe · n`, `They owe · n`, `Done` with counts from `list_commitments`; columns Commitment, From meeting (link), Due, Status. Status text: `Overdue N days` (red `#D92D20` text is allowed here only for overdue), `In N days`, `Today`, `Open` (no date). Due shown as `Mon 16 Nov`, or `No date`. Row order is the order the backend returns (do not re-sort in the UI). The checkbox calls `tick_commitment` with the row's `note_path`, `line_no` and `text`; optimistic update with rollback and the Rust error text on failure; on `StaleAction` refetch and show a one-line notice. After a successful tick invalidate the queries. Call `reindex_notes` when the view opens and on window focus so edits made in Obsidian show up. Empty states per tab (`Nothing owed.`). Do NOT build `Send "I owe" to Linear` or the "open items before your next call with the same people" panel (Decision: integrations and meeting detection are out of scope; do not render disabled placeholders).
- Digest (`src/digest/`): header `Muninn, weekly digest` is a design-canvas label, not UI; the UI shows the week range as in the design (`Mon 9 to Sun 15 Nov 2026`) with previous/next week buttons (next disabled for the current week) driving `weekly_digest(week_start)`, the title `Your week, remembered`, the search box `Search everything` (debounced 250 ms, results from `search`, snippet with the match, click opens the note), the stat tiles `meetings`, `ideas`, `moments` and `open commitments →` (click switches to Commitments), then the Meetings list (title, `Tue · 38 min · 4 actions`, `in person` when `mode` says so). The Ideas and Moments grids render only when their lists are non-empty (they are empty until M9; no placeholder text), tiles for ideas and moments are hidden while both counts are 0 and the lists are empty. Dates formatted in Europe/Belgrade: do the formatting from the ISO strings the backend returns with `Intl.DateTimeFormat` and `timeZone: "Europe/Belgrade"`.
- Keep components small and typed (no `any`, f32 is `number | null`, named exports). Put the date/label helpers in one `src/shared/format.ts` and reuse any helper M4b already has instead of duplicating it.

## Tests
No TypeScript runner exists and none may be added. Keep helpers pure and small; the check is `pnpm tsc --noEmit` strict. If you add a Rust helper (for example one that formats `overdue_days`), test it. Say plainly that the UI was only type-checked and never opened.

## Done when
check.sh OK, cargo test passes, bindings unchanged or regenerated. NOT verifiable unattended, list in the report and LOG.md: everything visual, ticking from the UI against real notes (and while the same note is open in Obsidian), search quality on real notes, the week boundaries on real data.
