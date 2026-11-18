# Todo

## M1 (capture)
- Replace src-tauri/src/probe.rs and the two probe buttons in src/popover/Popover.tsx with the real recorder (cpal 0.18.2 already added for the probe).
- Timestamp tap frames from cpal's capture instant and pad gaps with zeros (L1). Spike: play, pause 10 s, play again, inspect gaps.
- Test switching the output to AirPods mid-call. The tap is bound to the default output device; fallback is a global tap via objc2-core-audio.
- Meters must show a silent track clearly: a track with no callbacks is idle or denied.

## M2
- `brew install cmake` (whisper-rs-sys needs it); approved in principle, not run.

## Unverified from M0
- `tauri dev` prompt attribution (needs Terminal permission changes); test from the bundle instead.
- Permission persistence across rebuilds is indirect only: ask whether any prompt appeared after rebuilds 2 to 4 and whether Muninn is listed under Screen & System Audio Recording.
