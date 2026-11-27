# Handoff (2026-11-27, night, paused by the user)

## Where we left off
Main = M0-M25 (192084a). This worktree's branch `claude/muninn-completion-status-69017c` adds the specs for M26-M29 (8b08886) and M26 itself (2e4eda1): name a voice in a note ("Osoba 3" -> "Nevena"), a fingerprint per voice per call in `<app data>/voices/<id>.json`, and remembered voices in `<app data>/voices.json` with a Settings list. M26 cost $4.49 (ledger total $58.40 of $90). One fix by hand: an inflected name in the middle of a line stays ("ugovor Neveni"). check.sh OK, 581 tests. Not installed in /Applications, and the UI has not been looked at.

## In flight
- Nothing running. The threshold tuning run was stopped before it printed anything.

## Next session: start here
1. Tune M27's `MATCH_THRESHOLD` (lesson L16). It takes a few minutes per call:
   `MUNINN_VOICES_A=~/Meetings/raw/2026-11-23_1810_them.wav MUNINN_VOICES_B=~/Meetings/raw/2026-11-23_1957_them.wav cargo test --release --manifest-path src-tauri/Cargo.toml --lib real_wav_fingerprints -- --ignored --nocapture`
   Then run the same with A=1957 and B=2026-11-26_0927 (Adapty: different people, so a negative pair). Pick a value between the same-person and different-person scores, and add `pub const MATCH_THRESHOLD` with the measured table to voices.rs.
2. Run the jobs one at a time with `tasks/jobs/run.sh m27`, then m28 (people page and named owners), then m29 (Reminders). chain.sh does not work from a worktree, because it switches to build/m2-m7. So after each job, run `./scripts/check.sh` and `cargo test` by hand and commit.
3. Install the signed build. Look at the People chips, Settings > Remembered voices, the Person page and the Reminders button.
