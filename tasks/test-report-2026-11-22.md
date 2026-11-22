# Hand test, signed release build (2026-11-21/22)

Run by Claude via computer use, Djole speaking. Release bundle in /Applications/Muninn.app, M1 Pro.

| Step | Result | Evidence |
|---|---|---|
| 0 Install + launch | PASS | Popover renders (no fix4 CSP problem); old debug pid 57831 killed |
| 1 Settings | PASS | Keychain item com.growthqlab.muninn / anthropic-api-key exists, no prompt; notes folder ~/Obsidian/Meetings (created on first note); Serbian default |
| 2 Model download + Cancel | PASS | Cancel at 190/1625 MB removed the `.part`; re-download 1,624,555,275 B, SHA-256 matches, ~9 min |
| 3 Recording, Stop to note | PASS (solo) | 157.5 s, WAV lengths differ by 6 ms, both meters moved, Stop to note ~56 s. No real Meet call with another person |
| 4 Note check | PASS with issues | Latin, 0 Cyrillic, Ja/Oni lines, 5 sections, `muninn: 1`; see "What broke" |
| 5 Tick a commitment | PASS | Ticked "proveriti budžet" in Commitments; `diff` shows only `- [ ]` -> `- [x]` on that line |
| 6 Rerun summary | PASS | Confirm shown ("Rerun anyway"); both Akcije lines unchanged, tick kept; `.<note>.md.bak` byte-equal to the pre-rerun note |
| Extra: Move to Trash | PASS | Note left the folder, list moved to the next note |

## What broke (input for a narrow /klin:verify)
1. Whisper repetition loop on Ja: one sentence repeated ~50x from 01:34 (Test prosveta note).
2. Silence hallucinations on an empty Oni track: "Sampai jumpa", "Hvala što pratite kanal" (Test akcije). Needs VAD gating or a no-speech threshold per track.
3. Speaker bleed without headphones: Ja duplicates Oni lines.
4. Language drift: "zainteresowana" (Polish w), ijekavian "provjeravam".
5. Auto-detect wrote a 0-min note "2026-11-22 1419 Sastanak" (only "Thank you").
6. Discard during a recording may not discard: the click on Discard in "Test akcije" was followed by "Making your notes" and a finished note. Reproduce once before fixing.
7. `vir: unknown command 'ingest'` on every note (known).
8. Small: follow-up mail label differs between runs ("Predmet:" vs "Naslov:"); a third person named in speech (Marko) becomes owner "Oni".

## Not covered
- Real Meet call with another person, so the quiet "Ja" / 3-channel mic bug is still untested.
- Trash -> Put Back in Finder not checked by eye.
