# 2026-12-22: memory analysis, calendar read leak fixed

## Change
`src-tauri/src/calendar.rs`: `fetch_events` now runs inside an `autoreleasepool`. The detector and
brief threads read the calendar every 60 s and never exit, so EventKit objects were never freed.

## Measured (release build, `footprint` / `/usr/bin/time -l`)
| What | Result |
|---|---|
| 3000 calendar reads, no pool | 6.5 MB -> 13 MB (about 2.3 KB per read, empty result) |
| 3000 calendar reads, with pool | flat at 6.7 MB |
| 10000 microphone polls | flat |
| Whisper large-v3-turbo, 36 min track | peak 2.4 GB |
| Same, 21 min track, three times | peak 2.1 GB, 370-380 MB left after each, no growth |
| Voice split, 36 min track | peak 0.4 GB, 473 s |

The calendar probe repeated the EventKit calls without access, so it returned no events. The growth
with real events was not measured. The probes were temporary and are not in the repo.

## Not a leak, not changed
The large peak is the Whisper model (1.6 GB on disk). A quantized turbo model is the candidate to
lower it (not tried).

## Found, not fixed
Quitting during processing loses the note (2026-12-21 20:47 call, crash report
`muninn-2026-12-21-213631.ips`).

## Checks
`scripts/check.sh` OK, `cargo test --release` 838 passed, 15 ignored. Not tried in the installed app.

## Model comparison: large-v3-turbo vs large-v3-turbo-q5_0 (2026-12-22)
Model from `huggingface.co/ggerganov/whisper.cpp`, 574041195 bytes, sha256
`394221709cd5ad1f40c46e6031ca61bce88931e6e088c188294c6d5a55ffa7e2` (matches Hugging Face). Kept in
the session scratchpad, not in the app's models folder. "Them" track only, probe removed afterwards.

| Call | Model | Peak | Time (two runs) | Words | Word agreement |
|---|---|---|---|---|---|
| 2026-12-07 1457 (sr, 21 min) | full | 2.06 GB | 57 s, 49 s | 1244 | |
| | q5 | 0.94 GB | 86 s, 52 s | 1254 | 94.9% |
| 2026-12-15 1255 (en, 41 min) | full | 2.18 GB | 86 s, 81 s | 1594 | |
| | q5 | 1.01-1.05 GB | 73 s, 118 s | 1622 | 94.8% |

Differences seen are mostly fillers ("mhm", "yeah"). No ground truth, so neither is proven more
accurate. Timing is noisy (another session was running).

Seen with both models: some segments span minutes (up to 400 s), across silences.

## Switched to q5 (2026-12-22)
`models.rs` `TURBO` now points at `ggml-large-v3-turbo-q5_0.bin`; size texts updated (popover,
processing card, README, comments). The verified file was copied into
`~/Library/Application Support/com.growthqlab.muninn/models/`. The old `ggml-large-v3-turbo.bin`
(1.6 GB) is still there; the installed app uses it until a new build is installed. The Windows build
uses the same spec (not tried on Windows). `scripts/check.sh` OK, `cargo test --release` 838 passed.

## Installed (2026-12-22)
The installed app came from `claude/huginn-people` (26 commits ahead of `main`), so this worktree was
fast-forwarded to it and the changes reapplied, then built with
`APPLE_SIGNING_IDENTITY=<Apple Development cert> pnpm tauri build --bundles app`.
Old app moved to `~/Applications-backup/Muninn-20261222.app`; new one in `/Applications/Muninn.app`,
`codesign --verify --deep --strict` OK, started and stayed up (25 MB footprint, no crash report).
Not tried: a recording and transcription in the new build.

## Second install (2026-12-22, ~04:24)
Merged `claude/recursing-noether-aedb26` (PR #17, quit fix) into this branch; conflict only in
`tasks/lessons.md` (its lesson renumbered to L40). `scripts/check.sh` OK, `cargo test --release` 889
passed. Built, signed and installed; previous app at `~/Applications-backup/Muninn-20261222-2.app`.
Started, no crash report. Not tried: a recording, the new tray item, a quit during processing.

While building, the Mac was out of memory (swap 22 of 23.5 GB): `ollama` held 8.2 GB and a
virtual machine 6.9 GB; Muninn was not among the large processes.
