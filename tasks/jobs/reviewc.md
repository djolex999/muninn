Budget: 5

# Review C: notepad, SQLite index, commitments, digest
Follow tasks/jobs/_review.md. Report: tasks/reviews/reviewc.md.
Area: the M6 notepad and M7 commitments/digest code wherever it lives (use Grep for notepad, enhance, ledger, commitments, digest, fts, rusqlite, `Moje beleške`) in `src-tauri/src` and `src`. Pay special attention to: ticking a checkbox rewrites ONLY that line and every other byte stays identical (find the exact write path and the tests; can it hit the wrong line when two lines are identical? CRLF? non-UTF8?), atomic write and what happens if Obsidian has the file open, rebuilding the index from files (files are the truth), FTS5 query injection, the "Enhance notes" prompt (SYSTEM_PROMPT verbatim, notepad lines in the user message), and timestamps stored per line.
