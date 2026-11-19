# Review D: independent second review and triage, against the user's rules

Date: 2026-11-19. Model: Opus 5.5 (not the model of reviews A to C). I changed no code. I re-traced every finding of reviews A, B and C in the current tree (HEAD `eb4cd3f`, which includes M8 to M12), then did my own pass against the user's rules. I could not run `./scripts/check.sh` or `cargo test`: this session was refused permission to run them (see "What I could not check").

## Verdict

The first three reviews hold up. 33 of their 36 findings still reproduce in the current code. One is fixed (B4: M9 added `check_shortcuts_differ`, which includes `Cmd+M`). Two only partly reproduce (B7, C6). I contest nothing of substance in them; I contest a few LOW items as not worth the change for a single-user app.

The one finding that can destroy the user's own work is **A2/C3**: "Rerun summary" and "Enhance notes" rewrite `## Akcije`, so every ticked action and every hand edit in the summary is lost, with no backup and no warning. Fix it first.

Next come the "the note never arrives" paths: Quit while recording (A4/B1), a writer error at Stop (A3) and a dead pipeline thread (A12/B2). In each, the audio stays on disk but nothing tells the user or queues a job. A5 (the note written in place, not atomically) and B3 (`csp: null` plus Markdown that loads remote images) are the remaining MED items.

**The biggest gap is coverage, not a bug.** Reviews A to C ran before M8 to M12 were built (commits `df428ba` to `59cda56` come before `9d678c2`). That leaves about 5,450 lines unreviewed by anyone: `detect.rs` and `calendar.rs` (with `unsafe` Core Audio and EventKit code), `consent.rs` (it deletes recordings), `watch.rs`, `moment.rs` (it deletes files and runs `osascript`/`screencapture`), `vir_hook.rs` and `vir_store.rs` (they run an external command after every note), `prompt.rs` and `mail.rs`. My rules pass looked at their deletion and command paths only.

**Rules: no hard violations.** I found:
- no `any`, no default exports and no barrel files;
- no secrets in tracked files and no `.env` file, ever;
- no unapproved dependency, and `block2` is NOT in `Cargo.toml`;
- `tsconfig` is strict, and `check.sh` still runs clippy with `-D warnings` plus tsc.

The soft violations are a few errors that only reach `eprintln!` or are swallowed in TS, and one process point. `_rules.md` decisions 4 and 5 and `CLAUDE.md` ("M8 to M12 only after two weeks of daily use") still say M8 to M12 are out of scope. The user's own plan2 commit (`3af58a3`) overrode that. The jobs therefore did not break scope, but the rule files are now stale.

## Status of the first reviews

| review | status | evidence |
|---|---|---|
| reviewa | completed | `tasks/reviews/reviewa.md`, 228 lines: verdict, findings table A1 to A14, "What I could not check" |
| reviewb | completed | `tasks/reviews/reviewb.md`, 95 lines: verdict, findings table B1 to B12, "What I could not check" |
| reviewc | completed | `tasks/reviews/reviewc.md`, 86 lines: verdict, findings table C1 to C10, "What I could not check" |

None of the three is truncated. All three cover only the code as it stood before M8.

## Triage

Duplicates are merged: A2+C3, A4+B1, A11+B6, A12+B2. Severity is mine. Line numbers are current.

| id | source | verified | sev | call | one-line reason |
|---|---|---|---|---|---|
| A2+C3 | A, C | CONFIRMED | HIGH | PROPOSE_FIX | `replace_summary_text` (`notes.rs:717-785`) replaces everything between `# Title` and `## Moje beleške` or the callout, `## Akcije` included. `NoteDoc.tsx:192` and `NoteViewPane.tsx:137` call it with no confirmation, so ticks and edits are lost for good. |
| A4+B1 | A, B | CONFIRMED | MED | PROPOSE_FIX | `tray.rs:68` is `app.exit(0)`, and the repo has no `RunEvent`/`ExitRequested` handler. Quit during a recording or a job leaves WAVs and no note, and nothing tells the user. |
| A12+B2 | A, B | CONFIRMED (no guard); panic path GUESS | MED | PROPOSE_FIX | The `pipeline.rs:407-410` loop has no `catch_unwind`. After any panic, `enqueue` fails for the rest of the session, and `controller.rs:257` returns `Err`, which hides the `RecordingResult` paths. `vir_hook.rs:573` already uses this pattern. |
| A3 | A | CONFIRMED | MED | PROPOSE_FIX | `session.rs:436` (`me?`) runs after both writers finish. One failed track discards the result, and the error has no paths, so the healthy track and the sidecar are stranded. |
| A5 | A | CONFIRMED | MED | PROPOSE_FIX | `notes.rs:511-515` does `create_new` and then `write_all` under the final name. A failed write leaves a truncated note in the vault, and a reprocess then writes `X 2.md`. |
| B3 | B | CONFIRMED | MED | PROPOSE_FIX | `tauri.conf.json:29` has `"csp": null`, and `<Markdown>` has no `components` (`NoteViewPane.tsx:37`, `NoteDoc.tsx:110`). An LLM-written `![](https://…)` loads when the note is shown, even in Ollama mode. The stakes are higher since M12: the webview can set `vir_command`, which runs after every note. |
| C1 | C | CONFIRMED | MED | PROPOSE_FIX | `summarize.rs:92-95` sends unnumbered lines but asks for `<!--L:n-->` ordinals. A miscount puts items under the wrong note line with no sign. Numbering the lines touches only the user message. |
| C2 | C | CONFIRMED | MED | PROPOSE_FIX | `queries.rs:132-133` shows only `Me` or `Oni`, while `queries.rs:315` counts every open action. Also, the "Ja:/Oni:" instruction is in the user message only when notepad lines exist (`summarize.rs:90-98`), so plain meetings never get it. |
| A1 | A | CONFIRMED (no safeguard); cause LIKELY | MED | PROPOSE_FIX | The `input.rs:128-141` average-all-channels downmix is untested, and nothing warns when "Ja" is near silent. Propose the detection now (a quiet-track warning in the result and the Done notification). The root-cause downmix change waits for the Mic2 diagnostics on a real mic. A guessed fix would be a band-aid. |
| A6 | A | CONFIRMED | MED | PROPOSE_FIX | The text, and with it `id`, is rendered before the free-name loop (`notes.rs:503-509`), so `X 2.md` keeps `X`'s id. The contract calls `id` stable and unique. The fix is cheap. |
| D1 | mine | CONFIRMED | MED | PROPOSE_FIX | `pipeline.rs:451` always reprocesses as `JobKind::Meeting`. An idea, an in-person recording or a moment that is reprocessed comes back as a meeting note (`consent: n/a`, wrong folder). The m9 and m10 LOG entries name this hole, and it is still open. |
| A7 | A | CONFIRMED | LOW | PROPOSE_FIX | `summarize.rs` never reads `stop_reason`, with a 4000-token cap. Append "(Sažetak je skraćen.)" when it is `max_tokens`. The cost is small. |
| A8 | A | CONFIRMED | LOW | PROPOSE_FIX | `input.rs:160`: a fatal mic stream error goes only to `eprintln!`, and the track then pads silence. This is also a rules violation (below). |
| A9 | A | CONFIRMED | LOW | PROPOSE_FIX | `open_system` (`session.rs:297-299`) spawns the writer before `tap.start`. `Rig::open:353-357` removes only `_me.wav`, and `open_mic` removes nothing on failure, so 44-byte stubs are left. |
| C7 | C | CONFIRMED | LOW | PROPOSE_FIX | `session.rs:343-345` checks only the two WAV names, not the sidecar. This is a one-line fix in the same place as A9. |
| A10 | A | CONFIRMED | LOW | PROPOSE_FIX | `expand_home` (`settings.rs:110-119`) passes a relative path through, and the bundle's cwd is `/`. Reject non-absolute paths in `normalize`. |
| A11+B6 | A, B | CONFIRMED | LOW | PROPOSE_FIX | `normalize` (`settings.rs:128-162`) never looks at `ollama_url`. Require an `http(s)` URL and show a Settings warning when the host is not loopback. Do not block it: the user may run Ollama on another of their own machines. |
| B8 | B | CONFIRMED | LOW | PROPOSE_FIX | `actions.rs:233` and `notes.rs:803` share `.{name}.muninn-tmp` and take no lock. A tick racing a rerun can publish the wrong text. Use a unique temp name and one mutex. |
| C4 | C | CONFIRMED | LOW | PROPOSE_FIX | `actions.rs:184-196` matches on `text` only, without owner or due date. Twins with a shifted line tick the wrong box. Compare the whole line. |
| C5 | C | CONFIRMED | LOW | PROPOSE_FIX | The check moved to `notes::note_files` (`notes.rs:946`) and still ignores the `read_dir` error. An unmounted folder empties the index, and Commitments then says "Nothing owed." |
| C9 | C | CONFIRMED | LOW | PROPOSE_FIX | `index.rs:177` indexes the raw `summary_md` with its `<!--L:n-->` markers. Strip them with the existing `actions.rs:92` helper. |
| C8 | C | CONFIRMED | LOW | PROPOSE_FIX | The SYSTEM_PROMPT tests (`summarize.rs:629-631`, `684-686`) check fragments only. Pin a hash of the constant. Do not read `meet.py` from the test: it is reference-only and may go. |
| B9 | B | CONFIRMED | LOW | PROPOSE_FIX | `Notepad.tsx:89-90` checks `notePath` before `rec?.active`. Clear the path when a recording starts (one line). |
| B10 | B | CONFIRMED | LOW | PROPOSE_FIX | `index.rs:95-110`: two first opens can race, and `remove_db_files` can delete the file under the other connection. Since M12 that file also holds the Vir retry queue. A process-wide mutex around `open` is enough. |
| B-minor | B | CONFIRMED | LOW | PROPOSE_FIX | `Processing.tsx:194` still says "Summary (stub until M3)". |
| C6 | C | PARTLY | LOW | PROPOSE_FIX (folded into A5) | Confirmed: no `sync_all` before the rename (`notes.rs:804`, `actions.rs`, `notepad.rs`). The power-cut consequence on APFS is unverified. One shared `write_atomic` helper with `sync_all` covers it at no extra cost. |
| A14 / B12 / C10 | A, B, C | CONFIRMED | LOW | PROPOSE_FIX (Rust only) | Not covered: the `input.rs` downmix (0 tests in that file), stop error paths, the apply_settings rollback, owner variants and a tick next to `## Moje beleške`. Add these tests inside the fix batches. A frontend test runner would need a new package (vitest is not approved), so that part is CONTEST. |
| B4 | B | NOT REPRODUCED | none | CONTEST | Fixed by M9: `check_shortcuts_differ` (`settings.rs:166-187`) rejects a shortcut equal to `shortcut::MOMENT_SHORTCUT`. The "deny Cmd+Q/Cmd+C" part is the user's own choice in a single-user app. |
| B7 | B | PARTLY | LOW | CONTEST (for now) | `reprocess` (`commands.rs:146`, `pipeline.rs:444`) still trusts webview paths, but nothing deletes job audio yet. `delete_audio_after_note` is read only for the consent sentence (`consent.rs:123`). Revisit when audio deletion is built, which spec decision 6 holds back. |
| A13 | A | CONFIRMED | LOW | CONTEST | A second corrupt `settings.json` overwrites `.bad` (`settings.rs:208`). That needs two corruptions, and the values are a minute to re-enter. |
| B5 | B | CONFIRMED | LOW | CONTEST | `update_settings` (`commands.rs:277-293`) has no lock across read, apply and store. Losing an edit needs two windows saving within the same milliseconds. |
| B11 | B | CONFIRMED | LOW | CONTEST | `list_notes_in` reads every file and follows symlinks. That is fine at hundreds of notes. Revisit after real use, as the brief says (no premature optimisation). |

## Rules violations (my own pass)

| file:line | rule | evidence |
|---|---|---|
| `src-tauri/src/capture/input.rs:160` | `eprintln!` as error handling | A fatal mic stream error is only printed, and the recording continues with silence (A8). |
| `src-tauri/src/pipeline.rs:330-333` | `eprintln!` as error handling | An unreadable notepad sidecar: the note is written without the user's typed lines, and only stderr knows. The sidecar stays on disk, but nothing tells the user. |
| `src-tauri/src/moment.rs:384` | `eprintln!` as error handling | A `JoinError` (panic) in "save moment" from the shortcut gives no notification, unlike the `Ok(Err)` branch just above it. |
| `src/popover/InPerson.tsx:58` | swallowed error | `.catch(() => setMail(!on))` rolls the toggle back with no message, while every other catch in `src/` shows `describeError(e)`. |
| `tasks/jobs/_rules.md` decisions 4 and 5; `CLAUDE.md` Rules | stale rule, scope | Both still say M8 to M12, and Integrations, are not built. `plan2.md` (the user's commit `3af58a3`) ordered them. Jobs m8 to m12 followed plan2, so this is not a job violation. Update the rule files so the next job does not refuse or "fix" it. |
| `src-tauri/src/vir_hook.rs` (1088 lines) + `vir_store.rs` (268) | over-engineering smell (CLAUDE.md asks to flag it) | The spec says "fire-and-forget `vir ingest`". The build adds a SQLite retry queue, a gate mutex, a busy counter, a login-shell PATH probe (`zsh -lic`), a prompt-slot kind and auto-enable. All of it targets a CLI whose command line was never checked (LOG m12: the default template is a guess). |

Checked and clean:
- **TypeScript:** no `any`, no `@ts-ignore`, no `console.*`, no `export default`, no `index.ts` under `src/`. `tsconfig.json` has `strict` and `noUncheckedIndexedAccess`.
- **Secrets:** no `sk-ant-…` key or other secret in tracked files. The only hits are the masked placeholder and design mock text.
- **`.env`:** no `.env*` file is tracked or ever was (`git log --all`).
- **Dependencies:** `Cargo.toml` and `package.json` contain only approved names (`tauri-build` is part of tauri). `block2` is absent. The JS tauri plugin packages are not installed at all, which is consistent with the `core:default` capability.
- **`scripts/check.sh`:** runs `cargo clippy --all-targets -- -D warnings` and then `pnpm tsc --noEmit`.
- **Commit scope:** each `feat(mN)` commit's files match its spec. M9's `index.rs` change routes through `note_files` for `Ideas/` and `Moments/`, as M9 requires. The entitlements and Info.plist additions (calendars, apple-events) match M8 and M9. Capabilities stay `core:default` (M8 adds the `prompt` window only).
- **Job reports:** every m2b to m12 report claims `check.sh` OK and passing tests with counts, and each has a "Not verified" section that is specific. M8 honestly reports the blocked `request_access`. I found no claim that a real call, model or UI was run.
- **New deletion paths:** `delete_moment` (`moment.rs:412-457`) canonicalises paths and limits deletion to `<notes>/Moments/*.md`, a sibling PNG and `raw/*_moment.wav`. The consent discard deletes only recorder-made paths. `vir_hook` runs the command without a shell, and `{file}` is substituted per argument (`vir_hook.rs:183-184`, `240`), so a note title cannot inject.

## Fix plan (nothing is edited until the user approves)

Each batch fits one headless job. Batches 1 to 3 are HIGH or MED with a certain trace.

1. **Batch 1: rerun must not destroy edits (A2+C3).**
   - When rerunning, carry the `[x]` state over to new action lines whose text matches, and write `<note>.md.bak` (hidden, next to the note) before the replace.
   - "Enhance notes" asks for confirmation when the note has any `- [x]`.
   - Golden tests: ticks survive, and hand edits are in the `.bak`.
   - Files: `src-tauri/src/notes.rs`, `src-tauri/src/summarize.rs` (rerun path), `src/notepad/NoteDoc.tsx`, `src/meetings/NoteViewPane.tsx`.
2. **Batch 2: never lose a finished recording (A4+B1, A12+B2, A3, D1).**
   - On `RunEvent::ExitRequested`, `prevent_exit` while recording, `controller::stop(Keep)`, then exit.
   - `catch_unwind` around each `process`, publishing `Failed`.
   - `controller::stop` returns the `RecordingResult` even when `enqueue` fails.
   - `Rig::finish` puts both paths in its error, and still returns the healthy track.
   - `reprocess` carries the job kind.
   - Files: `lib.rs`, `tray.rs`, `pipeline.rs`, `controller.rs`, `capture/session.rs`, `commands.rs`, `src/bindings.ts` (regenerated), `src/popover/useRecorder.ts`.
3. **Batch 3: atomic, unique note files (A5, C6, A6, B8, C4).**
   - One `write_atomic` helper with a unique temp name and `sync_all`. New notes get temp, then `hard_link` (no clobber), then remove the temp. The id gets the ` 2` suffix.
   - One process-wide note-write mutex for tick and replace.
   - The tick compares the whole line.
   - Files: `notes.rs`, `actions.rs`, `notepad.rs`.
4. **Batch 4: webview hardening (B3).**
   - A real CSP plus `devCsp`.
   - Markdown `components` that drop `img` and render `a` as text (or open it via opener with an allowlist).
   - Files: `src-tauri/tauri.conf.json`, `src/meetings/NoteViewPane.tsx`, `src/notepad/NoteDoc.tsx`. Verify in the signed bundle (lesson L2/L3) that the UI still loads.
5. **Batch 5: model output the index can trust (C1, C2, C9, A7, C8).**
   - Number the notepad lines in the user message.
   - Put the "write `Ja:` or `Oni:`, never a name" hint in every meeting user message.
   - Show `Other` owners under "They owe".
   - Count only the shown owners.
   - Strip markers before indexing.
   - Mark a `max_tokens` summary as cut off.
   - Hash-pin `SYSTEM_PROMPT`.
   - `SYSTEM_PROMPT` itself stays verbatim.
   - Files: `summarize.rs`, `queries.rs`, `index.rs`, `src/commitments/Commitments.tsx`.
6. **Batch 6: quiet failures surface (A1 detection, A8, A9, C7, pipeline:331, moment:384, InPerson:58, C5, A10, A11+B6, B9, B10, B-minor).**
   - Count fatal mic errors and warn on a near-silent "Ja" track.
   - Clean up stub WAVs.
   - Include the sidecar in the stamp check.
   - Add a "notepad lines could not be read" line to the Done notification.
   - Notify on a moment panic and show an error on the mail toggle.
   - On an unreadable folder, return an error and keep the index rows.
   - Make the notes folder absolute and check the Ollama URL.
   - Notepad window: a recording wins.
   - Put a mutex around `index::open`.
   - Fix the stub label.
   - Files: `capture/input.rs`, `capture/session.rs`, `pipeline.rs`, `moment.rs`, `notes.rs`, `index.rs`, `settings.rs`, `src/popover/InPerson.tsx`, `src/notepad/Notepad.tsx`, `src/popover/Processing.tsx`, `src/settings/Settings.tsx`.
7. **Batch 7 (review, not a fix): Review E over M8 to M12.**
   - Read-only, same method as `_review.md`.
   - Area: `detect.rs`, `calendar.rs` (`unsafe`), `consent.rs`, `watch.rs`, `moment.rs`, `vir_hook.rs`, `vir_store.rs`, `prompt.rs`, `mail.rs` and their UI. Budget about 5.
   - Run it before the user's two weeks of daily use. Its findings count as part of this review cycle (one re-review, as the user's rules allow).
8. **Housekeeping (the user, not a job):**
   - Update `_rules.md` decisions 4 and 5 and the CLAUDE.md M8 to M12 line.
   - Decide on `block2` (BLOCKED.md).
   - Decide whether Vir should stay auto-enabled before the real `vir ingest` CLI has been checked once by hand.

## Accepted trade-offs (what I would leave alone)

- **A13, B5, B11:** rare or performance-only, single user. Revisit only if real use shows them.
- **B4 denylist:** the user picks their own shortcuts.
- **B7:** harmless until audio deletion exists. Confine `reprocess` paths in the same job that builds deletion.
- **A1 root cause:** the downmix change waits for a real-mic diagnostic (the handoff's Mic2 work). Only the warning ships now.
- **A frontend test runner (B12):** it needs an unapproved package. Ask the user first.
- **`people: ["Ja","Oni"]` vs BRIEF2's `["Me","Oni"]`** (noted by A): a logged decision. The user can veto it.
- **The Vir queue sharing `index.sqlite`** (lost when the index schema changes): logged as an accepted risk in m12. The notes stay the truth.
- **The `eprintln!` lines for best-effort side effects** (tray icon, window open, shortcut re-register, vir logs): logging is the right layer there, because the user is either told another way or nothing is lost.
- **The size of `vir_hook.rs`:** flagged above, but rewriting it is a refactor outside any fix. Shrink it only if the real `vir` CLI turns out simpler than assumed.

## What I could not check

- **The checks themselves.** `./scripts/check.sh` and `cargo test` were refused permission in this run, so I cannot confirm the jobs' "OK, 347 passed" claims. The last claim is from m12. Run both before approving any batch.
- **M8 to M12 in depth** (about 5,450 lines). I read only the deletion paths, the command execution path and the error sites. The `unsafe` blocks in `detect.rs` (4) and `calendar.rs` (4), watch mode's RAM-only promise, the consent keyword logic and the prompt timing are unreviewed (batch 7).
- **Runtime behaviour of everything:** real Whisper output, Claude's marker and owner behaviour (C1, C2), Obsidian with a renamed note open, APFS ordering (C6), Tauri navigation on a link click (B3), and the real `vir` CLI.
- **Whether a pipeline panic is reachable in practice** (A12+B2): unproven, so the guard is defensive.
