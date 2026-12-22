# 2026-12-22: a quit during processing no longer loses the note

**What happened:** the 2026-12-21 20:47 call got no note. An Apple-event Quit during voice split ran
`exit()` under ONNX Runtime and the app aborted. The job was only in memory.

**Changed:** unfinished jobs are kept in `<app data>/pending/` and run at the next launch
(`pending.rs`), written already while recording (in-person: once consent is heard); `RunEvent::Exit` closes a running recording and leaves with `_exit`; the tray menu has
"Make a note from a recording…" (meetings only:
it needs the `_them.wav`, so an in-person recording cannot skip consent). chrono got its `serde` feature.

**Verified:** `scripts/check.sh`, `cargo test` (844 passed). Signed test bundle
(`com.growthqlab.muninn.quittest`, first 8 min of the real call): the old exit path reproduced the
abort; the new one quit cleanly, and the next launch wrote the note. Test app data and audio copies
removed afterwards. The crash report `muninn-2026-12-22-033232.ips` is from that reproduction.

**Accepted:** a quit in the instant between writing a note and dropping its pending job makes the note
twice; the give-up message (after three crashes) names the tray item even where it cannot help.

**Not verified:** clicking the new tray item, and an Apple-event Quit while recording.

**Recovering the 2026-12-21 call** (after installing a build with this fix): set Settings → language
to Serbian (it is En, the call is Serbian), then tray → Make a note from a recording… →
`~/Meetings/raw/2026-12-21_2047_me.wav`.
