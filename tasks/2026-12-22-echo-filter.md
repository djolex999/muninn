# Echo filter by sound (2026-12-22)

Without headphones the mic records the others from the speakers, and their words showed up as "Ja" too. The text filter (`drop_bleed`) missed short lines and echoes Whisper heard differently. The pause cutting from PR #11 is not the cause: the filter missed the same number of lines without it.

`echo.rs` compares the loudness of both tracks per mic line. An echo follows the others' track (correlation 0.7 or more, up to 0.3 s later) and is at least 6 dB quieter. A line stays when the mic gets louder than the echo can (you talking over it), and nothing is judged in a call where the mic does not follow at all (headphones). The text filter still runs after it.

Measured on all recorded calls: speakers 80 to 99% following, headphones 0%.

Limits: an echo less than 6 dB quieter than the other track is left to the text filter; a quiet word of yours inside a long echo goes with it. Live transcript and existing notes are unchanged (Reprocess a note to clean it).

Check on a real call: `real_call_echo` (ignored test in `echo.rs`).
