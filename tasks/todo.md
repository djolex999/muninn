# Todo

## Now: first real test (signed release app built 2026-11-21, /Applications/Muninn.app)
- [ ] Run the 6-step test: install + launch (blank popover = suspect fix4 CSP), API key in Keychain, model download incl. one Cancel, real Meet call (time Stop to "Note ready"), check the note, tick a commitment (only that line changes), Rerun summary (tick survives, .bak written)
- [ ] Quit the old debug Muninn first (pid 57831 was still running on 2026-11-21)
- [ ] Quiet "Ja" bug (Tap4: 20-25 dB too quiet): record Mic2 (Meet open, built-in mic), read the `Mic:` per-channel peaks, then fix the 3-channel downmix (only a warning ships now)

## After the test
- [ ] Narrow /klin:verify (Opus) on what broke + notes write-back (fix1-3), capture/tap.rs unsafe, calendar.rs block2 unsafe; classify PROPOSE_FIX/CONTEST; fix via API jobs
- [ ] Merge build/m2-m7 into main once the test passes (main is still the M1 baseline ee8b029)
- [ ] CLAUDE.md + tasks/jobs/_rules.md decisions 4-5 still say M8-M12 wait two weeks (they were built 2026-11-19)
- [ ] Decide whether Vir stays auto-enabled before the real `vir ingest` CLI is checked by hand
- [ ] Rotate the API key pasted in chat; use a scoped, spend-limited key for future jobs

## Optional / deferred
- [ ] M10 voice matching (sherpa-onnx speaker embedding): skipped on purpose, needs approval
- [ ] Frontend test runner (needs a package approval)
- [ ] Job hardening left from security reviews: integrity checks before AND after the checks, GIT_CONFIG_GLOBAL=/dev/null + empty HOME for chain git, write-deny everything outside the repo, separate macOS user for jobs
- [ ] `.klin/task.md` is still the M1 task from 2026-11-18: close it with /klin:done

## Done
- [x] M0-M12 built and committed on build/m2-m7 (M0-M1 here, M2-M12 by headless API jobs, $39.04 total), check.sh OK, 399 tests
- [x] Reviews A-E (Sonnet + Opus) and fix jobs 1-8; M8b calendar access button (block2 approved 2026-11-21)
