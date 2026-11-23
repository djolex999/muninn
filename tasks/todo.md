# Todo

## Now: first real test (signed release app built 2026-11-21, /Applications/Muninn.app)
- [x] 6-step test done 2026-11-22: all steps pass, solo recording only (see tasks/test-report-2026-11-22.md)
- [x] Real Meet calls 2026-11-23: 18:04 (2 min) and 18:10 (18 min, Game Jam). Notes ready ~1 min after Stop; decisions, 4 actions, open questions and mail all usable
- [ ] Quiet "Ja" bug NOT reproduced on 2026-11-23 (Ja peak ~29,600 on both calls); keep watching. Original note: (Tap4: 20-25 dB too quiet): record Mic2 (Meet open, built-in mic), read the `Mic:` per-channel peaks, then fix the 3-channel downmix (only a warning ships now)

## After the test
- [x] Move to Trash for notes (Meetings header, confirm; note + .bak to macOS Trash, raw WAVs stay): built and tried by hand 2026-11-22
- [x] 0-min auto note: its 1 s recording was digital silence on both tracks; the silence gate now gives "no speech" and no note
- [x] 14:19 1 s recording: it came from the ⌘⇧M shortcut (title "Sastanak"), not detection (only a click on Record can start from detect/prompt). Exact double-fire cause unknown; guarded 2026-11-23 with a 1.5 s debounce on the shortcut toggle
- [x] Whisper fixes 2026-11-22: silent tracks (peak < -50 dBFS) are skipped, repeated sentences/segments dropped, ekavian prompt. Unit-tested; check on the next real call that the loop and ijekavian forms are gone
- [x] Discard: not reproduced 2026-11-22 (Discard in the app deleted both WAVs, no note); the earlier note was most likely a missed click
- [ ] Narrow /klin:verify (Opus) on what broke + notes write-back (fix1-3), capture/tap.rs unsafe, calendar.rs block2 unsafe; classify PROPOSE_FIX/CONTEST; fix via API jobs
- [ ] Merge build/m2-m7 into main once the test passes (main is still the M1 baseline ee8b029)
- [ ] CLAUDE.md + tasks/jobs/_rules.md decisions 4-5 still say M8-M12 wait two weeks (they were built 2026-11-19)
- [ ] Decide whether Vir stays auto-enabled before the real `vir ingest` CLI is checked by hand
- [ ] Rotate the API key pasted in chat; use a scoped, spend-limited key for future jobs

## Logo + dark mode (built 2026-11-22, not checked by eye)
- [ ] Look at the popover, Settings, Meetings, notepad and prompt in Dark and Light; fix any token that reads badly (see L11)
- [ ] Native title bars (Meetings, Settings) ignore the theme switch: add `core:window:allow-set-theme` and call `getCurrentWindow().setTheme()` from theme.ts
- [x] Logo switched to 02 Sound wave (edbd322): app icon, tray template, popover header
- [ ] Check the 02 tray icon in the menu bar by eye (bars blur to grey at 22 pt)
- [ ] Optional: vector redraw of the 02 Sound wave mark for crisper 16-32 px icons; the charcoal header tile blends into the dark popover a little

## Huginn (thinking layer, renamed 2026-11-23)
- [x] `summarize.rs` renamed to `huginn.rs` (cfe685f), CLAUDE.md naming line (5f127c3)
- [x] Notes & Enhance button in the Meetings note view opens the notepad document (b81ddd9)
- [x] M13 "Huginn suggests" (fd8a0ea) + auto-scroll and count link (01edce1); tried on the Meeting note: 2 grounded questions, Add wrote only that section with (predlog)
- [x] Huginn visible in the app: Settings "Muninn & Huginn" backstory, "Summary by Huginn · Claude" (d4c2659)
- [ ] Try Huginn suggests on a real call note (18:10 Game Jam)
- [x] Whisper junk filtered (bd7a79f, fc4cc73): "Hvala što pratite kanal", "Reklame", "Thank you for watching", date-only segments ("19. 11. 25" every 30 s), laughter/stretched sounds ("Hehehe", "uuuu"). Check the next note.
- [ ] Speaker bleed: without headphones "Ja" repeats "Oni" lines (seen again at 18:10). Workaround: headphones. A real fix (drop Ja segments that duplicate overlapping Oni text) is open
- [ ] Few ijekavian words still slip through ("vidjeli", "podjele")

## Requests 2026-11-23 (evening)
- [ ] Rename a meeting after it ends: today the title can only be typed in the popover BEFORE Record (else it stays "Sastanak"/"Meeting"). Editable title in the Meetings note view (and on the "notes ready" step) that updates the note's title/H1, the index and the Meetings list; decide whether the file is renamed too (Obsidian links)
- [ ] Download button for the M15 voice models: the popover only offers a download when Whisper is missing, so existing installs never get them (copied by hand 2026-11-23)
- [ ] M15 speed: 1 thread took 7.5 min on the 18-min Game Jam track (3 voices found); 6 threads shipped in 3567783, measure on the 20:00 call

## Optional / deferred
- [ ] M10 voice matching (sherpa-onnx speaker embedding): skipped on purpose, needs approval
- [ ] Frontend test runner (needs a package approval)
- [ ] Job hardening left from security reviews: integrity checks before AND after the checks, GIT_CONFIG_GLOBAL=/dev/null + empty HOME for chain git, write-deny everything outside the repo, separate macOS user for jobs

## Done
- [x] M0-M12 built and committed on build/m2-m7 (M0-M1 here, M2-M12 by headless API jobs, $39.04 total), check.sh OK, 399 tests
- [x] Reviews A-E (Sonnet + Opus) and fix jobs 1-8; M8b calendar access button (block2 approved 2026-11-21)
