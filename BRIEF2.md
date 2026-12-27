# Muninn v2 additions (read after muninn-prompt.md)

Context: `muninn-prompt.md` covers the core (M0 to M5: capture, transcription, summary, menu bar, settings). This file adds everything designed since. Same rules apply: macOS only, single user, no bot ever joins a call, TS strict, clippy clean, stop and report after every milestone.

New screens are in `design/` (see `design/README.md`). Treat them as the visual spec, rebuild in React, don't ship the .dc.html files.

## 0. Do this before M2: the note format contract

Every note Muninn writes is one Markdown file with this frontmatter. Other tools (Vir) depend on it, so treat it as a public API and version it.

```yaml
---
muninn: 1                      # contract version
source: muninn
kind: meeting | idea | moment
id: 2026-11-17-1405-rivian-prep   # stable, used for links and Vir ingest
date: 2026-11-17T14:05:00+01:00   # Europe/Belgrade
title: "Rivian prep"
duration_min: 38
mode: online | in_person        # meetings only
people: ["Me", "Oni"]           # or named speakers after renaming
project: null                   # optional, set by me later
language: sr
summary_engine: claude | ollama
consent: verbal | n/a           # in_person: verbal + consent_at
consent_at: "00:07"
audio_deleted: true
url: null                       # moments: source URL
title_by: huginn                # optional, last: Huginn made the title up, nobody typed it
---
```

Body sections stay as in meet.py (Sažetak, Odluke, Akcije as `- [ ]` lines, Otvorena pitanja, Follow-up mejl), plus `## Moje beleške` when the notepad was used, plus the collapsed transcript. Action lines use `- [ ] Ja: ...` / `- [ ] Oni: ...` and an optional `(rok: YYYY-MM-DD)` so they can be parsed.

## M6: Notepad, document style (design: NotepadDoc, Notepad, Enhanced)

- During recording the meetings window can open the current meeting as a document: big title, chips (date, people, app), free text area. A floating pill at the bottom shows "Listening · mm:ss", Transcript, Ask.
- Every line I type is stored with the recording timestamp when the line was started (not shown while typing).
- ⌘M anywhere (global shortcut while recording) inserts a "marked moment" line at the current time.
- Optional quick tags while typing: ⌘1 Action, ⌘2 Decision, ⌘3 Question (from Notepad A). Tags change how the line is enhanced.
- On stop, "Enhance notes" rewrites the document in place: my lines stay in primary text (as headings or inline), everything Muninn adds from the transcript renders in secondary grey, each block links to its transcript timestamp. Tagged Action lines become checkboxes, unanswered Questions go to Otvorena pitanja and the follow-up email, marked moments become the exact quote. End with "Also discussed (you didn't note it)".
- "Show my notes only" toggles back. My raw lines are always kept in the file under `## Moje beleške`.
- Summary prompt change: when notepad lines exist, they are the outline. Pass them with timestamps and tell the model to build around them, not replace them.

## M7: Commitments + weekly digest, local (design: Ledger, Digest)

- Index every note into SQLite with FTS5 (`notes`, `actions`, `fts`). Rebuild from files on demand; files are the source of truth.
- Commitments view: tabs I owe / They owe / Done, overdue first, each row links to its meeting. Ticking a box rewrites that line in the Markdown file (preserve everything else byte for byte).
- Weekly digest (Mon to Sun, Europe/Belgrade): counts, ideas, moments grid, meetings, plus a search box over FTS. No LLM call needed except an optional one-paragraph week summary.

## M8: Meeting detection (design: Prompt)

- Detect mic in use by Zoom, Google Meet (browser), Teams, FaceTime (Core Audio process list) plus the next calendar event (EventKit, read-only).
- Online match: notification "Snimam? <event title>" with Record / Not now.
- Calendar event with a physical location and no video link: same prompt at start time, "Ask and record" opens the in-person flow (M10).
- Never start recording without a click. Setting: "Ask when a meeting is detected" (default on).

## M9: Idea mode and watch mode (design: Idea, Moment)

- Idea, ⌘⇧I: mic only, toggle. Transcribe, then Claude shapes it into: What, Who pays, How they find it, Fits which product, Next step. Write `kind: idea` to `Ideas/`.
- Watch mode toggle in the popover: ring buffer of the last N seconds of system audio (60 / 90 / 180 s, setting), RAM only, never written to disk unless saved.
- Save moment, ⌘⇧S: dump the buffer, transcribe, screenshot the frontmost window (ScreenCaptureKit), read window title and the browser's current URL (AppleScript for Safari/Chrome/Arc), write `kind: moment` with screenshot next to the note. Offer "Add a voice comment" (10 s mic clip appended).

## M10: In person with consent (design: Consent, Settings > Your voice and words)

- Voice profile: 30 s enrollment in Settings, store a speaker embedding locally (small on-device model, e.g. via sherpa-onnx; no pyannote).
- In-person recording is single-track (mic). Start screen shows the consent sentence to say. Detect a "yes" in the first 20 s (simple keyword check on the transcript: da, važi, može, ok, naravno, yes). Store `consent: verbal` + `consent_at`, keep that clip. No yes or a "ne" stops and discards.
- Label segments matching my embedding as "Me", cluster the rest into Person 1, 2...; rename after the meeting.
- Show "Keep the lid open" (the Mac mic turns off with the lid closed). Button "Send summary to attendees after" (opens a mail draft, never sends on its own).

## M11: Vocabulary (design: Settings)

- Settings list of names and terms. Feed into the Whisper initial prompt and into the summary prompt as "correct spellings". Cheap, do it early if Serbian transcripts are messy.

## M12: Vir integration, optional (design: Settings > Integrations)

- Auto-detect `vir` on PATH; toggle on by default only if found.
- After each note is written: fire-and-forget `vir ingest --source muninn <file>` (adjust to Vir's real CLI; check `vir --help`). Respect the "Send" filter (everything / meetings / ideas / ask).
- Failures go to a retry queue in SQLite; show last sync + queued count + Retry now in Settings.
- Hard rule: Vir is never in the critical path. No Vir code inside Muninn, only the CLI call and the frontmatter contract.

## Order and gates

- Contract (section 0) now, before M2.
- M6 and M7 right after M5.
- M8 to M12 only after two weeks of daily use of the core. Re-check whether each is still wanted before starting it.
