# Automatic language that can be left on (2026-12-26)

Auto existed already. The note after Stop used Whisper's guess on the first 30 s of speech; live guessed again on every 5 to 15 s window.

## What changed
- English only when the Serbian, Croatian and Bosnian share is under 0.1 (`SERBIAN_MIN_SHARE`). Before, it had to beat English.
- Live decides on all the speech so far, both tracks, and settles at 30 s for the rest of the call (`CallLanguage`). A Reprocess or a moment during the call does not reset it.
- Prompt echoes are checked per window, against the prompt that window used.
- The mic decides when nobody speaks on the others' track. The in-person consent check detects the same way.

## Measured
- Opening 30 s, 19 calls with a known language: 18 right before, 19 now.
- Live on Auto, first 8 min, words in the wrong language: 42% to 3% on the worst Serbian call (1% with the setting on Serbian), the other three Serbian calls 1-9% to 0-2%, two English calls unchanged (0% and 3%).
- Short speech, right with 0.1: Serbian 99% at 5 s and 100% at 10 s, English 93% and 95%.
- Tools: `real_folder_language` (shares per window) and `live_replay` with `MUNINN_LANG=auto`.

## Known limits
- The first few seconds live can be in the wrong language.
- A call that changes language keeps the first one, live and in the note.
- The Speechmatics cloud source still needs Serbian or English chosen in Settings.
