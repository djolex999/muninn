# "Who was that?" card (2026-12-26)

Why: 52 voices in the notes were still `Osoba N` and 1 had a name. Design: `docs/superpowers/specs/2026-12-26-who-was-that-design.md`.

## What changed
- A finished note asks about its unnamed voices one at a time: a clip of up to 6 s, a quote, suggested names, Skip, and "Remember this voice" (on by default).
- A name that is already in the note asks before it joins the two voices as one person. The way back is Reprocess, which asks about the joined voice again.
- Names, skips and remembered samples survive a Reprocess when the voice matches at 0.97 or more (`SAME_CALL_MIN_COSINE`, measured on two real calls; another voice of the same call reached 0.954).
- Notes with English labels (`Person N`) can remember a voice.
- A name given while a summary is being rewritten ends up in that summary.

## Gotchas
- Anything in Muninn that plays sound must refuse while a recording or Watch mode listens, and stop when a recording starts: the system audio tap excludes no process.
- An open `AudioContext` holds the speaker and keeps the Mac awake. Suspend it when nothing plays. Check with `pmset -g assertions`, "Created for PID" = the app's WebKit GPU process.
- Do not key UI state by `Osoba N` alone: a Reprocess can give that number to someone else.
- Enter in a field that swaps itself for a focused button also presses that button: `preventDefault`.

## Known gap
- A clip playing when a recording starts can leave its first fraction of a second in the call: the event comes after the tap is open.
