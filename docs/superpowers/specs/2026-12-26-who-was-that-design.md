# "Who was that?" card: naming the voices of a call

Status: approved 2026-12-26. Size: a small change on top of the voice code from M26 and M27.

## Why

Voices stay `Osoba 1`, `Osoba 2` after a call. In 24 notes, 52 voices are unnamed and 1 has a name; no voice was ever remembered. People, the Map, commitment owners, the brief and what live Huginn may read all run on names, so they have almost nothing to work with.

The parts exist: click a chip to rename a voice, "Remember this voice", and a suggestion when a remembered voice comes back. Nobody uses them because nothing asks, and because "Osoba 4" cannot be recognized without hearing it.

## Goal

After a call you name everyone who mattered in under a minute, by ear. **Success:** over the next 5 calls, 8 of 10 voices the card asks about get a name.

## What you see

At the top of a finished note, one voice at a time, the one who talked most first:

```text
┌──────────────────────────────────────────────────────────┐
│ Who was that?                                   1 of 3  ×│
│ ▶ Play   Another clip      Osoba 2 · about 12 min        │
│ "Ponudu šaljem sutra, pa se čujemo u petak..."           │
│ [ First and last name            ]   Marko Ilić?         │
│ ☑ Remember this voice       Skip              Save       │
└──────────────────────────────────────────────────────────┘
```

- **Play** gives up to 6 seconds of that voice; **Another clip** goes through its best three.
- **Save** (or Enter) renames the voice in the whole note and moves to the next one.
- **Skip** leaves `Osoba N` and does not ask again for that voice. **×** skips the rest of this note. The chips under the title stay, so a skipped voice can still be named.
- The popover's "Note ready" screen says "3 voices to name" next to Open note.
- Older notes show the card too, when their recording is still on disk.

## Rules

- **Who is asked about:** voices with a fingerprint and at least 40 words. Checked on the 8 notes with voices: 44 fingerprints, 36 pass, all 36 have a clip of 3 s or more and their audio.
- **Suggested names** are buttons, never filled in for you. In order: a remembered voice that matches (M27); a name Huginn already wrote in the summary as `Ime (Osoba N)`; the guest, when the invite has one guest and the card has one voice. Guests, remembered people and people from other notes complete the field as you type.
- **Full names:** the field asks for first and last name, because only full names let Huginn use past notes with that person in a live call.
- **No clip while something listens.** A recording or Watch mode would pick it up. Play is disabled with the reason, and a clip that is playing stops when a recording starts (its first fraction of a second can still get in).
- **No recording on disk:** the card still works, with the quote and no Play.

## Problems this has to fix

Found in the code while writing this:

1. **English notes cannot remember a voice.** They say `Person 3`, while `voice_rename_info` answers with `Osoba 3`, so "Remember this voice" and the suggestions never show (2 of the 8 notes). Fix: compare through `labels::stored_voice_label`, also in `dismiss_voice_suggestion`.
2. **One person split into two voices cannot be fixed.** Giving the second voice a name already in the note is an error. New: it asks "Merge Osoba 5 into Marko Ilić?" and joins them. The way back from a wrong merge is Reprocess: it asks about the merged voice again (also after a right one).
3. **Reprocess drops the names.** The new note starts again at `Osoba N`, and its own samples are left out of the suggestions on purpose. New: names are put back where the new fingerprint matches the old one of the same note, one to one. The threshold is 0.97, measured on two real calls (`SAME_CALL_MIN_COSINE`); below it the voice is asked about again.

## Approaches considered

1. **Clip from the note's own transcript times and the raw WAV (chosen).** Works for old notes, stores nothing new. Line times are whole seconds, so a clip can start with a moment of someone else.
2. Save the exact voice spans with each note. Cleaner clips, but only for new calls. Do it if approach 1 sounds bad.
3. A separate Huginn call that guesses every name with a quote. Costs a call per note, and summaries so far name only 4 voices in 3 notes, so the transcript rarely says who is who. Hearing the voice is faster and surer.
4. Rename automatically when a voice matches. Rejected: different people measured up to 0.852, over the 0.85 threshold. A match stays a hint.

## How it is built

- **Rust**
  - `voice_cards(note_path)`: the voices to ask about (label, minutes, quote, suggestions, number of clips).
  - `voice_clip(note_path, label, n)`: a 16 kHz WAV of at most 6 s as base64. Lines of that voice with 5 or more words and 3 s or more before the next line, longest first. Finds the audio with `pipeline::find_raw_wavs`; refuses while recording.
  - `skip_voices(note_path, labels)`: a `skipped` flag in the voice sidecar, `#[serde(default)]`, so old files load.
  - `rename_voice` learns to merge; the pipeline puts names back after a Reprocess.
- **UI:** a `VoiceCard` in the note view, reusing the chip's rename and remember calls. Keyboard: Space plays, Enter saves, Escape leaves the field.
- **Playing:** the card decodes the bytes with Web Audio, so the CSP stays as it is (changed while planning). Check it in the signed bundle.

## Privacy

A remembered voice is a voiceprint of another person. It stays in the app's data folder on this computer, is never sent anywhere, and Settings can forget it. "Remember this voice" is on by default today and stays so in this design.

## Not in this change

Naming people from in-person recordings (one mic, no voice split), renaming without a click, asking during the call, and sending new names to vir.

## Tests

- Which voices are asked about; clip picking (short lines, last line, overlapping lines, the note's second against the WAV's end).
- `Person N` and `Osoba N` give the same card, remember and dismiss.
- Merge joins transcript lines, `people` and action owners, and leaves "Moje beleške" alone.
- Names survive a Reprocess with renumbered voices; an uncertain match does not get a name.
- No clip while recording; a skipped voice is not asked about again.
- By hand, in the signed app: name the voices of one old note, then check People, the Map and the next call's suggestion.
