# Read.ai vs Muninn transcript compare (2026-12-08 Valueships call), 2026-12-09

Cause of the gap: settings language was `Sr` on an English call, so Whisper was forced to Serbian.

Done (uncommitted): `Language::Auto` now resolves to En/Sr once per job (`transcribe::detect_language`, called in `pipeline::process`); the post-Stop pass splits a Whisper segment at real VAD pauses >= 1 s (`split_at_gaps`, token timestamps on, live path untouched).

Not done: phantom voice floor. Measured at CLUSTER_THRESHOLD 0.55: 12-08 call voice 2 = 69.5 s of 2288 s (3.0%, the phantom); 11-23 19:57 call voice 2 = 17.0 s of 1812 s (0.9%, a real person). No seconds/share floor separates them. Next idea: cosine of the small voice's fingerprint to the nearest centroid (needs a measured table, L16).

Unverified: the split on a real full call (diff dropped lines through drop_split_loops/drop_repeats); token timestamps cost on Metal.
Left over: empty branch/worktree `dsworker-lang-auto` under `.claude/worktrees/.worktrees/` from the failed dsworker run (not deleted).

## Update: split regression fixed (same day)
Split-on had "What is the price related to that product" x6 (split off: x3, old note x1) because splitting before the repeat filters moved loop copies into different lines. Fix (Opus review): filters run on whole Whisper segments first (`transcribe_track`), then `cut_at_pauses` swaps in the pieces of segments the filters left unchanged and runs `drop_repeats` once more. Full real pass (them track, En): phrase x3, 5991 words (split off 5968). Harness: `real_track_full_pass_writes_transcript`, `real_wav_language_is_detected` (ignored tests).
Still open: "just kidding" x4 stutter is not from the split (same with split off); split not yet seen on a full Reprocess with voices; cut count on real call not measured.

## Final state (committed on claude/readai-compare-on-new-session, based on claude/new-session-4b8bd6)
Real chain on the 12-08 call (`pipeline::real_chain_writes_transcript`, ignored): language En detected, 157 lines, turns alternate like read.ai, loops down. Phantom "Person 2" NOT fixed (20 lines, all Damian). Installed /Applications build = this branch (old app: ~/Applications-backup/Muninn-20261209-prereadai.app). App language setting still `Sr`: set Auto before Reprocess.
Next: merge the small phantom voice into its nearest voice by fingerprint cosine (measure per L16 on 12-08 and 11-23 19:57).

## PAUSED 2026-12-09 night: phantom-voice merge (uncommitted, in .claude/worktrees/readai-on-new-session)
Done: `voices::merge_small_voices` + `merge_phantom_voices` (share < 10% and fingerprint cosine >= 0.85 folds a voice into its nearest, ids renumbered), wired into `pipeline::process`; 3 unit tests; clippy clean, 844 tests pass. Measured (CLUSTER_THRESHOLD 0.55, `real_wav_within_call_cosines`): 12-08 phantom 3.0% at 0.884; 19:57 real 17 s person 0.9% at 0.807 (max pair there). Check 1: 12-08 call -> "after merge: 1 voices [1]" (good).
To do tomorrow: (1) read /private/tmp/claude-501/s/113537174020/scratchpad/merge-check.txt for the 19:57 line: it must say 5 voices; if the scratchpad was cleared, rerun `MUNINN_DIARIZE_WAV=~/Meetings/raw/2026-11-23_1957_them.wav cargo test --release real_wav_within_call -- --ignored --nocapture` in src-tauri (~5 min). (2) run the `reviewer` agent on the diff (voices.rs is on its list). (3) commit and push to claude/readai-compare-on-new-session (PR #11, Auto-fix on). Optional: rerun the full chain on 12-08 (`real_chain_writes_transcript`, ~12 min) to see Person 2 gone.
