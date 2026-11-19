Budget: 6

# Job M6a: notepad data model, capture of lines, moments and tags, storage in the note

Goal: while recording, typed lines, marked moments and tags are captured by Rust with the recording timestamp of when each line was started, survive a crash, end up in the note under `## Moje beleške`, are parsed back, and (when present) become the outline of the summary. No document UI yet (M6b). Run AFTER M4c (needs the global-shortcut plugin, settings and windows) and M3 (summaries).

BRIEF2.md M6 is the spec; `_rules.md` decisions 1 and 2 apply (contract frontmatter, SYSTEM_PROMPT verbatim: everything new goes in the USER message).

Read first: `capture/session.rs` and `capture/clock.rs` (the session clock: use its elapsed time, do not invent a second clock), `state.rs`, `commands.rs`, `pipeline.rs`, `notes.rs`, `summarize.rs`, `transcribe.rs` (`fmt_ts`), the global-shortcut code from M4a.

## Do
- `notepad.rs`: `NoteLine { id: String, t_ms: u32, text: String, tag: Option<Tag>, kind: LineKind }`, `Tag::{Action, Decision, Question}`, `LineKind::{Text, Moment}`. `Notepad` is part of the recording's state in Rust (UI is a view). `t_ms` is set ONCE, the first time Rust sees a given `id` (so the stamp is when the line was started, not when it was last edited); later edits keep it.
- Commands (specta): `notepad_upsert_line(id, text, tag: Option<Tag>)` (empty text on an unseen id is ignored; an existing line whose text becomes empty is removed), `notepad_remove_line(id)`, `notepad_add_moment() -> NoteLine`, `notepad_lines() -> Vec<NoteLine>` (so a reopened window restores state), all returning `AppError::NotRecording` when not recording. Cap: 2000 lines, 2000 chars per line.
- Crash safety: after every change write the lines to a sidecar `<stamp>_notes.json` next to the WAVs (derive the name from the `_me.wav` path; atomic temp + rename; debounce nothing, it is tiny). The pipeline loads the sidecar when it starts a job. Keep the sidecar after the note is written (tiny, and it keeps exact milliseconds); log that decision.
- Marked moment shortcut: `CmdOrCtrl+M` is a GLOBAL shortcut registered when a recording starts and unregistered when it stops or is discarded (reuse the M4a shortcut plumbing; a registration failure is logged, never fails the recording). It calls the same code as `notepad_add_moment` and emits a typed event `NotepadChanged` so a window can refresh. Decision: this is not user-configurable yet.
- Note storage. Section order in the file: H1, summary sections, `## Moje beleške`, transcript callout. Format, one line per note line, timestamp `mm:ss` (or `h:mm:ss`, reuse `fmt_ts`) of `t_ms`, tags and moments as a lowercase brace marker:
  `- [03:12] probni zadatak pa tim`
  `- [07:40] {decision} sistemski dizajn!!`
  `- [12:05] {action} referal ove nedelje → ja CV`
  `- [16:48] {moment}`
  `- [18:30] {question} hibrid ili kancelarija?`
  Decision: braces are used because `#tag` would pollute Obsidian's tag index and `[ ]` collides with checkboxes. A note line with embedded newlines is stored with the newline replaced by a space. The section is omitted entirely when there are no lines.
- `notes.rs`: the writer takes the lines and writes the section; `read_note` also returns `my_notes: Vec<ParsedNoteLine { ts_s, tag, kind, text }>` (parse the format above; tolerate hand-edited lines, skip what does not parse, never fail the read). Round-trip test. `replace_summary` (M3) must keep working with the section present (add a test).
- Outline-aware summary: extend `summarize::build_user_message` with `notepad: &[ParsedNoteLine]`. When non-empty append, after the existing lines, a block in Serbian: `Moje beleške tokom sastanka (vreme, oznaka, tekst). Napravi sažetak oko ovih linija, ne umesto njih; svaku moju liniju pokrij.` followed by `[03:12] tekst` lines (tags as `{decision}`), then rules in the same block: `{action} linije idu u Akcije kao "- [ ] Ja: ..." ili "- [ ] Oni: ..." sa (rok: YYYY-MM-DD) ako je rok pomenut; {decision} u Odluke; {question} koje nije dobilo odgovor ide u Otvorena pitanja i u Follow-up mejl; {moment} zameni tačnim citatom iz transkripta u to vreme (u Sažetak, kao stavka koja počinje sa > ); na kraju svake stavke koja potiče iz moje linije dodaj komentar <!--L:n--> gde je n redni broj moje linije počevši od 1; ostalo što nisam zabeležio napiši bez komentara.` Keep these inside the five SYSTEM_PROMPT sections (the system prompt demands exactly those sections). Wire it into the pipeline and into `rerun_summary` (rerun reads `my_notes` back from the note). Decision: the `<!--L:n-->` markers are invisible in Obsidian and are what M6b uses to attach Muninn's additions to my lines; the M7a action parser must strip them. Without notepad lines the user message is byte-identical to M3's.
- Update the existing M2c pipeline test(s) that assert note bytes if they change; add new golden tests rather than loosening old ones.

## Tests
Notepad: first-seen timestamp sticks across edits, empty-text rules, caps, sidecar written atomically and reloadable, moment line, ids unique per line. Notes: golden file with `## Moje beleške` in the right place, parse round trip including tags, moments, hours format, hand-edited junk lines skipped, no section when empty. Summarize: user message with and without notepad (without = unchanged bytes). Pipeline: lines from a sidecar reach the note (use the existing fake transcriber/summarizer parameters).

## Done when
check.sh OK, cargo test passes, bindings regenerated. NOT verifiable unattended, list in the report and LOG.md: the global `Cmd+M` actually firing while another app has focus (and its clash with that app's own Cmd+M, which minimizes windows), a real summary built around real lines.
