# Todo

## M1 (capture): code done, closing blocked on the quiet mic
- [x] Recorder in capture/: mic via cpal, own global system tap (tap.rs), timestamp-aligned writers, levels; popover Start/Stop/Discard; probe removed
- [x] System tap follows an output switch to AirPods and works when starting on AirPods (cpal loopback replaced: it is device-bound and treats headsets as a mic)
- [x] kill -9 leaves readable WAVs (about 2 s lost); RSS flat over a real 351 s call (41.2 MB at 1 min, 40.8 MB at 5 min)
- [ ] Diagnose the quiet "Me" in the real Meet call (Tap4: peak 794, voice ~20-25 dB too low): record Mic2 with Meet open, built-in mic, talk 20 s; read the `Mic:` line (per-channel peaks); if channels cancel, change the mono downmix
- [ ] Confirm both meters moved live on a real call (never reported)
- [ ] Commit the M1 work (uncommitted), then /klin:done (files L5+ from .klin/task.md) and report M1

## M2
- Approvals needed: `brew install cmake`, whisper-rs (metal), reqwest, sha2, chrono + chrono-tz
- Rename raw files to YYYY-MM-DD_HHMM_{me,them}.wav in Europe/Belgrade (now unix seconds)
- Compare turbo vs q5/q8 on a Serbian clip; measure the 3-minute target on the M1 Pro

## Later / unverified
- `tauri dev` prompt attribution; permission persistence across rebuilds is indirect only
- Mic picker and red-dot tray icon while recording (M4)
- If it ever matters: log per-gap start and length in the writer
