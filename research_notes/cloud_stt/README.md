# Real-time transcript: what was measured (2026-11-25)

Decision (Djole, 2026-11-25): for a real-time transcript, use **Speechmatics** (cloud, Croatian `hr`, EU endpoint), opt-in. The note after Stop stays on the full local Whisper pass.

## Local streaming is ruled out on this Mac (M1 Pro 16 GB)
Harness: `src-tauri/src/live/stream_replay.rs` (spike, `#[ignore]`). 5 min of the 2026-11-23 19:57 call, both tracks, re-decode the unconfirmed tail every step, confirm on local agreement.

| model / setting | GPU load 1 s step | GPU load 2 s step | note |
|---|---|---|---|
| turbo, full encoder | 1.96 | 1.18 | ~1.3 s per Whisper call, whatever the audio length |
| turbo, audio_ctx 768 | 1.86 | 0.80 | worse text (repeats, fragments), still ~8 s to confirm |
| medium-q5_0 | 1.96 | 1.06 | same per-call cost as turbo |
| turbo, VAD off | slower still | - | stopped after 12 min; decodes silence |

Load > 1.0 means it falls behind the call. The live transcript that ships (pause-cut 5-15 s windows, ~7-12 s behind) is about as fast as local Whisper gets here.

## Cloud (vendor research)
- Soniox: Serbian listed, ~$0.12/h streaming (vendor pages). Not tested.
- Deepgram Nova-3: `language=sr` listed, ~$0.35-0.55/h. Not tested.
- Speechmatics: no Serbian; Croatian `hr`. Tested below.
- ElevenLabs Scribe realtime: Serbian not confirmed. Azure: `sr-RS` (Cyrillic) listed.

## Speechmatics, measured
`compare.py` in this folder, same 5 minutes, both tracks streamed at real speed, `enhanced`, `max_delay` 1.0.

| | value |
|---|---|
| partial words after speech | p50 0.58 s, p95 0.67 s |
| final text after speech | p50 1.09 s, p95 3.03 s |
| loops | 0 |
| ijekavian / Croatian forms | 6 in 5 min (lijepo, prije, riječi, kasnije...) plus Croatian spellings (čovjek, komplicirano) |

Quality is draft level, similar to local Whisper: better on some words ("matrijarhat"), worse on English slang and names ("Phil" for chill, "Dobra" for Isidora).
