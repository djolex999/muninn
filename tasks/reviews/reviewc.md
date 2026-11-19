# Review C: notepad, SQLite index, commitments, digest

Read-only review (2026-11-19). Nothing was built or run; every finding comes from tracing the code. Area: `notepad.rs`, `actions.rs`, `index.rs`, `queries.rs`, the notepad and summary parts of `notes.rs`, `summarize.rs`, `pipeline.rs`, `controller.rs`, `capture/session.rs` (notepad clock), and in `src/`: `notepad/*`, `commitments/*`, `digest/*`, `shared/useIndex.ts`. Findings already in `reviewa.md` and `reviewb.md` are cross-referenced, not repeated.

## Verdict

The two things the brief singled out are in good shape. **The tick write-back changes exactly one byte.** `with_action_done` (`actions.rs:178-208`) finds the box position while scanning the original text, copies the bytes, flips one ASCII byte and rebuilds the string, so CRLF, a missing trailing newline, multibyte text and transcript look-alike lines (skipped by the `>` rule, `actions.rs:144`) are all untouched. Non-UTF-8 files are refused before any write (`actions.rs:222`). The golden tests assert byte-level equality and fail on regression. **Identical lines are safe when the index is fresh:** the line number is checked first and the text must match, so two identical `Ja: same` lines tick the one that was clicked (`golden_identical_texts_only_the_addressed_line_changes`). FTS5 query injection is not possible: every token becomes a quoted phrase (`queries.rs:168-178`), and the parameters are bound. The files really are the truth: `rebuild` equals incremental, and a bad or old database is deleted and recreated. `SYSTEM_PROMPT` matches meet.py line by line (I compared them by eye; the Rust test does not, see C8), and the notepad lines go in the user message only.

The problems are in what the index and the prompt assume about the model's output. A model that writes a name instead of `Oni:` makes an open commitment invisible (C2). The enhance prompt asks the model to count unnumbered lines, and a miscount shows items under the wrong line of the user's notes without any sign (C1). The "Enhance notes" button runs the destructive rerun with no warning (C3, same root as A2). I found no HIGH finding and no path that corrupts the user's bytes outside the already-reported A2, A5 and B8.

## Findings (most severe first)

| id | sev | where | confidence |
|----|-----|-------|------------|
| C1 | MED | `summarize.rs:92-106`, `groupByLine.ts:176-181` | LIKELY |
| C2 | MED | `actions.rs:125-131`, `queries.rs:131-135,314-316` | CERTAIN (trace), LIKELY (model behaviour) |
| C3 | MED | `NoteDoc.tsx:169-193` | CERTAIN |
| C4 | LOW | `actions.rs:185-197` | LIKELY |
| C5 | LOW | `index.rs:230-262` | CERTAIN |
| C6 | LOW | `actions.rs:229-238`, `notes.rs:711`, `notepad.rs:171` | GUESS |
| C7 | LOW | `capture/session.rs:278-280`, `pipeline.rs:120` | GUESS |
| C8 | LOW | `summarize.rs:454-456,507-511` | CERTAIN |
| C9 | LOW | `index.rs:169-178`, `Digest.tsx:108` | CERTAIN |
| C10 | LOW | tests (see list) | CERTAIN |

### C1 MED: the enhance prompt asks the model to count unnumbered lines; a miscount is invisible
`build_user_message` lists the notepad lines one per row with no number (`summarize.rs:94-97`: `line.display()` gives `[03:12] {action} text`) and tells the model to end each derived item with `<!--L:n-->`, "n is the ordinal number of my line starting from 1" (`NOTEPAD_RULES`, line 106). The UI trusts the number: `groupByLine` puts the item under `myNotes[n-1]` (`groupByLine.ts:176-181`), where `myNotes` is the list read back from the file (`notes.rs:208`, junk lines skipped).
Scenario: a recording with 14 notepad lines, three of them `{moment}` rows. The model counts from the timestamps, skips or doubles one, and from line 9 on every item is attached to a neighbouring line. The Enhanced view then shows "Dogovor oko cene" under the user's line "[12:05] referal ove nedelje". Nothing flags it: the marker is in range, so it is not "unmarked". The same happens when the user hand-edits the section and removes a line (the prompt then has fewer lines than the model saw in an earlier run, but a rerun reads the file again, so only the count is at risk). m6.txt lists this as "check one real note"; it has never run against a real model.
Fix: number the lines in the prompt (`1. [03:12] ...`) and say "n is the number in front of the line". The UI side needs no change, because the index is the same `my_notes` order.

### C2 MED: an action whose owner is not exactly `Ja:` or `Oni:` is in no open tab, but is counted as open in the digest
`parse_line` gives `Owner::Other` to anything that does not start with `Ja:` or `Oni:` (`actions.rs:125-131`; case-sensitive, so `ja:` and `**Ja:**` are Other too). `list_commitments_in` shows only `Owner::Me` under "I owe" and `Owner::Oni` under "They owe" (`queries.rs:131-135`); an Other item appears only in "Done" after it is ticked, and it cannot be ticked from the UI before that. `weekly_digest_in` counts `done = 0` for every owner (`queries.rs:314-316`).
Scenario: the system prompt's template is `- [ ] Ko: šta` ("Ko" = who), and "Oni" may be several people. The model writes `- [ ] Marko: pošalje ponudu (rok: 2026-11-21)`. Index: owner `other`. Commitments: nowhere, so it never goes overdue on screen. Digest: "open commitments: 1" with nothing to click. The test fixture even asserts this exclusion (`Someone: other owner`), so it is a decision, but not one that is visible to the user.
Fix: show Other items under "They owe" (anything that is not mine is owed by someone else), or add a fourth "Other" tab; at least count only Me and Oni in `open_commitments`. Add the `Ko:` hint to the user message ("write `Ja:` or `Oni:`, never a name").

### C3 MED: "Enhance notes" is a one-click rerun that rewrites the summary and every ticked action
`NoteDoc.tsx:189-193`: when the note has no markers the toggle button calls `rerun.mutate()` straight away, with no confirmation. That includes every note written before M6, every plain note, and any note whose model skipped the markers. `rerun_summary` replaces the whole summary region (`notes.rs:630-698`), so `## Akcije` goes back to `- [ ]`, and ticks made in Commitments or in Obsidian are lost, along with hand edits of the summary. This is the same root as A2 (Rerun summary), reached from a second, friendlier button: the label says "Enhance notes", not "replace the summary".
Scenario: the user ticks three actions of a six-week-old note, opens it in the notepad window, sees "Enhance notes" and clicks it. The three ticks vanish on the next index refresh and the "Done" tab loses them.
Fix: as A2 (carry over the `[x]` state by text, or ask first). Until then the button should say what it does and ask for a click to confirm when the note has any ticked action.

### C4 LOW: the tick matches by text only, so a stale line number can tick the wrong twin
`with_action_done` takes the line at `line_no` if its text equals `expected_text` (`actions.rs:185-187`). The text excludes the owner prefix, the `(rok: ...)` part and the box, so `Ja: Pošalji ponudu (rok: 2026-11-20)` and `Oni: Pošalji ponudu` (or the same text with another due date) have the same `text`. The fallback for a moved line also ignores the owner (`actions.rs:191-196`; the doc in m7.txt says such a pair gives `StaleAction`, which is true only for the fallback).
Scenario: the index has these two twins at lines 9 and 10. The user inserts one line above them in Obsidian, switches to Muninn and ticks the second twin in the same moment the focus-triggered reindex is still running. The request is `(line 10, text)`; line 10 is now the first twin's line, its text matches, and the wrong person's commitment is marked done. Without the shift the result is right. The window is small (the list is refreshed on focus, `useIndex.ts:20-33`), and the effect is one wrong box.
Fix: pass owner and due with the request and require all of them to match; or have the UI send the whole line text and compare the line bytes.

### C5 LOW: an unreadable notes folder empties the index and the UI says "Nothing owed."
`reindex` ignores a failing `read_dir` (`if let Ok(entries) = ...`, `index.rs:230`), so `seen` is empty, every known row is deleted (`index.rs:258-261`) and the call returns `Ok` with 0 notes. The test `a_missing_folder_empties_the_index` pins this. `Commitments.tsx:103-105` then shows "Nothing owed." and the digest shows an empty week.
Scenario: the notes folder is on an external drive or a cloud folder that is not mounted or not downloaded yet, and the user opens Commitments. It looks as if every commitment was done. The index repairs itself on the next reindex, and no note is touched.
Fix: return an error when the folder cannot be read (the UI already shows `indexError`); keep the rows.

### C6 LOW (GUESS): the write-backs do not sync before the rename
`set_action_done` (`actions.rs:234-238`), `replace_summary` (`notes.rs:712`) and the sidecar save (`notepad.rs:171-172`) write a temp file and rename it over the original without `sync_all`. After a power cut or kernel panic shortly after a tick, the rename can be on disk while the data is not (a zero-length note). Atomic against a process crash, not against a machine crash. I did not verify how APFS orders this, hence GUESS. Also: the temp file in the notes folder is rename-over, so extended attributes on the note (Finder tags, iCloud state) are dropped; permissions are kept in `actions.rs` but not in `replace_summary`.
Fix: `File::create` + `write_all` + `sync_all`, then rename.

### C7 LOW (GUESS): a leftover notepad sidecar can be loaded by a later recording
The stamp is made unique by looking only for `*_me.wav` / `*_them.wav` (`session.rs:278-280`); the sidecar is never deleted after a note is written (kept on purpose, `notepad.rs:4`) and a new `Notepad` does not look at an existing one. If the raw WAVs are gone (the user cleared `~/Meetings/raw`, or `delete_audio_after_note` was turned on) and a new recording starts in the same minute as the old one, it gets the same stamp. If the user types nothing, `pipeline.rs:120` loads the old sidecar and the new note gets the old `## Moje beleške`. Needs the same minute, so unlikely.
Fix: include the sidecar in the `taken` check, or delete a stale sidecar when a session starts.

### C8 LOW: the "SYSTEM_PROMPT is verbatim" tests would not catch a changed word
`summarize.rs:454-456` checks two fragments and `ends_with`; `507-511` checks that the notepad text is absent and counts `\n## ` (five). A reworded instruction passes. I compared the constant with `meet.py:50-70` and it is identical today.
Fix: a test that reads `meet.py` (it is in the repo) and compares the string between the triple quotes, or a hash of the constant.

### C9 LOW: the FTS index and its snippets contain the model's `<!--L:n-->` markers
`index_file` indexes `note.summary_md` as written (`index.rs:177`), including `<!--L:3-->` comments, and the notepad lines as `[03:12] {action} ...`. Search snippets are shown raw (`Digest.tsx:108`, `snippetParts`; only `NoteDoc` calls `stripMarkers`). A hit in a summary can show `Dogovor o ceni <!--L:3-->`, and the tokens `L` and the numbers match many notes.
Fix: strip the markers from `summary_md` before indexing (the TS `stripMarkers` regex has a Rust twin in `actions.rs:92`).

### C10 LOW: test gaps in the paths that matter
- No test of a tick on a note that has a `## Moje beleške` section (the notepad lines are `- [03:12] ...`; the scan never enters them, but nothing proves it).
- No test of owner variants (`ja:`, `Ja (Djole):`, a name), which is how C2 stayed hidden.
- `Commitments.tsx` rollback after `StaleAction`, `groupByLine.ts` (about 200 lines of parsing, never executed; also B12) and the C1 miscount case have no test.
- `with_notepad` stamps with the real clock; the tests pass `now_ms` by hand, so the link between the session clock and `t_ms` is covered only by reading `session.rs:98-107`.
The existing Rust tests I read are real (they compare bytes and rows), not vacuous.

## What I checked and found fine
- Per-line timestamps: the stamp is set when Rust first sees the id and never changed by edits (`notepad.rs:96-129`, tested). `t_ms` comes from the session clock that the tracks use (`session.rs:82,102`). The first keystroke is sent at once (`LivePad.tsx:154-157`), so the stamp is the start of the line. Retyping after clearing a line restamps it (by design, tested).
- Atomic write and Obsidian: tick uses temp file plus rename in the same folder, with the original's permissions; an open Obsidian editor with unsaved changes could still overwrite the tick on its next save (the same race family as B8). I could not test what Obsidian does.
- Rebuild from files: `rebuild` and `reindex` are covered by tests, including a note that stops parsing and a corrupt database file. Concurrent opens are B10.
- Panics from user input: slicing in `take_due`, `strip_line_comment`, `parse_line` and `scan` uses indexes of ASCII bytes only. No `unsafe` in this area.
- API key: not touched by this area. In Ollama mode the notepad lines go to the configured URL together with the transcript (A11).

## What I could not check
- Any real model output: whether Claude puts `<!--L:n-->` after items, counts correctly (C1), or writes `Ja:` / `Oni:` (C2).
- The UI: I read the React code only. Layout, the optimistic tick with rollback, and the window-focus refresh were not seen running.
- How Obsidian behaves when a note it has open is replaced by rename.
- Performance on a real folder, and whether APFS needs the fsync of C6.
- Whether the frontend's `Intl` date output matches what `format.ts` assumes (m7.txt lists the same doubt).
