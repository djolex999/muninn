# Todo

## Now (2026-12-22, PRs #18 to #21 merged and installed)
- [ ] Reprocess 2026-12-16 20:49 and 2026-12-09 19:25: broken letters in the transcripts (fixed in PR #19), echo in the second one
- [ ] Rotate the Claude API key (scoped, spend-limited) and the Speechmatics key, both pasted in chat; save the new ones in Settings, delete the Keychain item `muninn-speechmatics`
- [ ] One real call on the installed build, with a calendar event:
  - Answers and Asks on: a question gets an answer in ~20 s, "can you send me X" gives one Ask line, an Interview title behaves as before
  - Cmd+Alt+Shift+K answers what they said last; Auto: count useful and noise, then tune the 90 s / 30 words
  - after Stop: note written, "Huginn suggests" offers what he caught during the call
  - read the `live Huginn timing:` lines (question said, line landed, call sent, answer shown) and check the prompt cache is hit
- [ ] Quit Muninn while it makes a note, and during an in-person recording without a yes: the note is made at the next launch, the unconsented audio is gone
- [ ] Click through the project picker in the installed app; check that a changed project reaches vir
- [ ] Echo filter: the live transcript does not use it (`echo.rs` runs after Stop only)
- [ ] Known limit: in a live call two clients' notes with exactly the same title still match (`brief.rs`, `same_title`)

## First real test (signed release app built 2026-11-21, /Applications/Muninn.app)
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
- [x] build/m2-m7 work is on main (main carried M25 by 2026-11-30)
- [x] CLAUDE.md + tasks/jobs/_rules.md decisions 4-5 still say M8-M12 wait two weeks (they were built 2026-11-19) (stale: CLAUDE.md no longer says it, tasks/jobs left the repo; checked 2026-12-22)
- [x] Decide whether Vir stays auto-enabled before the real `vir ingest` CLI is checked by hand (the real `vir ingest` has taken notes, last sync 2026-12-22)
- [x] Rotate the API key pasted in chat; use a scoped, spend-limited key for future jobs (moved to Now)

## Logo + dark mode (built 2026-11-22, not checked by eye)
- [ ] Look at the popover, Settings, Meetings, notepad and prompt in Dark and Light; fix any token that reads badly (see L11)
- [x] Native title bars (Meetings, Settings) ignore the theme switch: add `core:window:allow-set-theme` and call `getCurrentWindow().setTheme()` from theme.ts (PR #18; not yet checked by eye)
- [x] Logo switched to 02 Sound wave (edbd322): app icon, tray template, popover header
- [ ] Check the 02 tray icon in the menu bar by eye (bars blur to grey at 22 pt)
- [ ] Optional: vector redraw of the 02 Sound wave mark for crisper 16-32 px icons; the charcoal header tile blends into the dark popover a little

## Huginn (thinking layer, renamed 2026-11-23)
- [x] `summarize.rs` renamed to `huginn.rs` (cfe685f), CLAUDE.md naming line (5f127c3)
- [x] Notes & Enhance button in the Meetings note view opens the notepad document (b81ddd9)
- [x] M13 "Huginn suggests" (fd8a0ea) + auto-scroll and count link (01edce1); tried on the Meeting note: 2 grounded questions, Add wrote only that section with (predlog)
- [x] Huginn visible in the app: Settings "Muninn & Huginn" backstory, "Summary by Huginn · Claude" (d4c2659)
- [x] Huginn suggests on Game Jam (M14, 814fc48): 3 hints + 3 suggestions, all added with (predlog); 2 of 3 hints were wrong (items already in Odluke)
- [x] Whisper junk filtered (bd7a79f, fc4cc73): "Hvala što pratite kanal", "Reklame", "Thank you for watching", date-only segments ("19. 11. 25" every 30 s), laughter/stretched sounds ("Hehehe", "uuuu"). Check the next note.
- [x] Speaker bleed: `drop_bleed` drops Ja lines that duplicate overlapping Oni text (2f88ea1, merged 2026-11-26); check on a call without headphones
- [x] Ijekavian leftovers: `ekavianize` in `ekavian.rs`, curated whole-word table run at the end of `transcribe_track` (not En). Opus review fixes in: "dio" dropped (Spanish/Italian collision), vidio/takodjer/sljedeci added. Check on the next real call
- [ ] ekavianize limits: base forms only (mjesta, djece, riječi stay ijekavian), live and cloud transcripts skip it
- [x] Whisper loops fixed at the cause (41d1602): mic track gated 25 dB below its own speech level (speaker bleed at -48..-74 dBFS passed VAD, "Taka igrađa" x374); plus in-segment / split-over-segments loop filters and Romanian-letter drop (f31a31b, a00c08f), "Hvala što pratite" (b835c40)
- [ ] Auto-scroll after Huginn suggests and the "N predlog(a) ispod" link did not move the view when the window was in the background; check once in front

## Built 2026-11-23 evening (all installed, signed release)
- [x] M15 voice split (sherpa-onnx =2.0.3, 06e8900): Osoba 1..N on the Oni track; threshold tuned to 0.55 (b835c40): 5 voices on the 19:57 call (was 9); 6 threads (3567783)
- [x] M16 rename after the meeting (6af23d2): works in the app (title, file, list)
- [x] M17 English recording notice on the clipboard at Record (1cea3c0, LANG fix f65e63d); not yet tried on a call
- [x] M18 Reprocess a finished note + Export PDF (26addae); PDF fixes 839d6d3 (whole note, title as file name), d73ae82 (summary first, no Odluke/Akcije); 19:57 reprocessed: 5 people, Nevena + Strahinja named
- [x] Voice models download: popover card when Whisper+VAD are present and the two speaker models are missing, only if `separate_voices` is on; `ALL` now downloads Whisper before the optional speaker models. Not tried in the running app
- [ ] Voice split speed: ~4 min on a 41-min call with 6 threads; Reprocess of 19:57 took ~11 min end to end. Tried 2026-12-06 (branch claude/voice-split-speed-1cf2ee, 113676d): diarization on its own thread overlapping Whisper. NOT merged: Opus review found a detached thread on cancel/error/silent track, 10 threads on CPU-only Windows Whisper, +0.5 GB peak memory on long calls, misleading diarize_s log. Retry only after adding per-stage timing logs and timing one real Reprocess
- [x] Reprocess keeps hand-added lines: already built in M19 (a1d5b03) via `replace_note` -> `carry_ticks` + `merge_user_lines`, the item was stale
- [x] Commitments: "Osoba N" / "Ime (Osoba N)" owners (done in M28, 5f4ead3: owner person, name in owner_name, text after the colon; tests actions::owner_forms and the index osoba test)
- [ ] Cloud transcription option (opt-in): first compare 1-2 services on the 19:57 WAVs (Serbian quality, 5 voices, ijekavian) before building

## Live colleague + cloud transcript (built 2026-11-24..26, installed, signed release)
- [x] P0 replay: turbo, pause-cut 5-15 s windows, prompt-echo filter (table in live/mod.rs)
- [x] P1 live transcript drawer (local Whisper, RAM only, pauses while a note is made)
- [x] P2 Huginn on demand: ⌘⇧J / buttons, brief row, Add to notes, per-call cost; review fixes I1-I5
- [x] Local streaming ruled out (GPU load 1.2-2.0); Speechmatics chosen (research_notes/cloud_stt/README.md)
- [x] Opt-in cloud live transcript (Speechmatics hr, EU), one fallback to local, review fixes C1/I1-I4; replay p50 1.32 s
- [ ] First real call with cloud on (interview 2026-11-27 morning): lag ~1 s, ⌘⇧J usefulness (count useful/wrong), Wi-Fi off 20 s → notice + local, note time after Stop
- [x] Rotate the Speechmatics key (pasted in chat 2026-11-25); save the new one in Settings; delete Keychain item `muninn-speechmatics` (moved to Now)
- [ ] Confirm Speechmatics real-time price from the account; replace the unconfirmed $0.80/h in live/mod.rs
- [x] Event-triggered Huginn (card after each finished sentence), only if ⌘⇧J cards prove useful; needs its own spec (built as the Answers/Asks lanes, PR #14)
- [ ] Optional: compare Soniox / Deepgram on the same clip (`research_notes/cloud_stt/compare.py` is ready)
- [ ] Delete unused ggml-medium-q5_0.bin (540 MB) from the models folder if not needed
- [ ] Deferred minors: cost of the cloud part lost after a fallback; "Live paused" rows not restored on reopen; failed-but-billed Huginn presses not counted

## Meeting map + Meetings window (built 2026-11-26, installed)
- [x] Meetings → Map: person/project center, newest meetings + chips, open actions/questions; people from `people` + `invited` (index schema v2); review fixes I1-I3 + minors
- [x] Settings moved into the left nav (visible in every section)
- [ ] Look at the Map by eye on real notes (after a call with a calendar invite); dark and light
- [ ] Add the Google account in macOS Internet Accounts (Calendars) so invites reach notes and the map
- [x] Notepad stays on top (and on every Space) while a Meeting/In-person records (846fe7b); check on the next call
- [x] Merged reverent-swanson, template-alignment, peaceful-cori (b89dc8d); built and installed 2026-11-26 13:54 (backup Muninn-20261126-1354.app), 673 tests
- [ ] Reprocess the 2026-11-26 09:27 note (VAD + quiet-mic boost + bleed removal now in); watch the next call for changed timing/line splits
- [ ] Deferred: the name matcher re-keys known names per action (fine at this scale). Keyboard navigation in the map: done, PR #18

## Huginn window + whole map (built 2026-11-26 afternoon, installed 14:22)
- [x] Huginn chat window (2fbe7c4): running conversation, last 10 min of transcript + notes + brief, popover "Ask Huginn" / notepad "Chat", on top while recording
- [x] Small live transcript panel in the Huginn window (7c3e024)
- [x] Auto: Huginn speaks up on his own every 90 s if >= 30 new words, else "NIŠTA" (c68a080)
- [x] Map = explorable force graph of meetings, people, companies, projects, topics (a161c20); Huginn extraction cached by content hash, job every 10 min (6 notes/run); user left out (0035e1b). First real run: 6 notes, 91 things
- [x] Try the Huginn chat + Auto on a real call: count useful vs noise suggestions; tune the 90 s / 30 words / prompt from that (moved to Now)
- [x] Look at the graph by eye (light/dark, 9 notes); check label clutter and the panel (same as the Map item above)
- [x] Set Settings > Language to Serbian (Auto made Whisper write Japanese/Portuguese on music) (set 2026-12-22)
- [x] Extraction keeps Serbian case forms ("Elijeva"); consider asking for the nominative in the prompt (needs EXTRACT_VERSION bump = re-read, ~$0.01/note) (prompt asks for the nominative since PR #18, new and edited notes only: no EXTRACT_VERSION bump)
- [x] Live: drop windows Whisper detects as a non-sr/en language (music hallucinations) (with language Auto such a window is decoded again as Serbian instead, PR #11)
- [ ] Hook Vir / company brain into Huginn later: `live/ask.rs` gather() and `entities.rs` graph_in()
- [ ] Minor: reopened Huginn window loses the "Thinking…" bubble of a message still being answered

## Windows port (beta, merged to main 2026-11-30, 90d3418)
- [x] win1-win9 built (Sonnet; Opus for win4 WASAPI audio and win5 detection), Windows CI green (clippy + all tests), installer on the `windows-beta` prerelease
- [ ] Run tasks/windows-test-plan.md on a real Windows PC; send failures (error text, WAVs, `read_mic_users_smoke` output) for fixes
- [ ] Confirm the guessed exe names: ms-teams_modulehost.exe, ciscocollabhost.exe, atmgr.exe, arc.exe (detect.rs EXE_TABLE)
- Note: Windows CI runs only on claude/windows-** pushes; for a new installer from main use Actions > windows-check > Run workflow
- [ ] Not ported: Whisper GPU on Windows (CPU only), browser tab URLs in moments (UI Automation), vir hook, code signing (SmartScreen warns)
- [ ] Stored `Cmd+...` shortcuts show as "Win+..." on Windows (no migration)
- [ ] angler repo: add a short `retention-days` to its workflow artifacts (they filled the account quota; deleted 2026-11-30)

## Optional / deferred
- [ ] M10 voice matching (sherpa-onnx speaker embedding): skipped on purpose, needs approval
- [ ] Frontend test runner (needs a package approval)
- [ ] Job hardening left from security reviews: integrity checks before AND after the checks, GIT_CONFIG_GLOBAL=/dev/null + empty HOME for chain git, write-deny everything outside the repo, separate macOS user for jobs

## Done
- [x] M0-M12 built and committed on build/m2-m7 (M0-M1 here, M2-M12 by headless API jobs, $39.04 total), check.sh OK, 399 tests
- [x] Reviews A-E (Sonnet + Opus) and fix jobs 1-8; M8b calendar access button (block2 approved 2026-11-21)

## Huginn nudges as suggestion leads (2026-12-06, PR djolex999/muninn#1)
- [x] Save general-mode nudges per note id (`huginn-nudges/<id>.json`), feed them to M13 suggest as leads; tests + clippy + tsc pass (6b58eac)
- [x] Walk it on a real call: nudge during call -> Stop -> note written -> file exists -> Huginn suggests shows the dropped commitment; check the model really proposes it (moved to Now)
- [x] Delete a note's nudge file when the note is trashed (files are tiny, low priority) (goes to the Trash with the note, PR #18)
- [x] Merge PR #1 into main (main is far behind: ~70 commits / 85 files) (merged)

## Open source (2026-12-07, PR djolex999/muninn#2, merged d09f795)
- [x] Apache-2.0 (LICENSE, NOTICE, CONTRIBUTING), contact email, internal files removed from the repo (handoff.md, tasks/jobs, .klin/, meet.py, old plans/research). Checked before merge: scripts/check.sh OK, cargo test 826 passed, 15 ignored
- Note: The repo no longer tracks handoff.md or .klin/log.csv (CLAUDE.md klin section removed too): /done has nothing to write there; keep session state out of the public repo
- [ ] Credibility plan after the license: tap crate + posts (see memory: muninn-open-source-goal)

## Huginn answers in any call + catch asks (2026-12-17, PR djolex999/muninn#13)
- [x] Answers and Asks toggles (per call, off by default, next to Auto): lanes in live/ask.rs, prompts in huginn.rs, commands huginn_toggles / set_huginn_toggles, UI in HuginnChat.tsx; Opus review fixes applied; 855 tests, clippy, tsc pass
- [x] Walk it on a real call from the signed bundle (toggles off = today; question -> answer in ~20 s; "can you send me X" -> one Ask line -> after-call suggestions; Interview title unchanged) (moved to Now)
- [ ] Tune ASK_PHRASES and the two prompts on real calls (the curly apostrophe in "I’ll" is fixed, PR #18)
- [x] Merge PR #13 (merged with PR #18)
- [ ] Later: fast/slow model split (Haiku or Sonnet fast, Opus slow) and a "read on the person" lane (spec non-goal)

## Huginn knowledge, speed and hotkey (2026-12-17, PR djolex999/muninn#14, stacked on #13)
- [x] Facts setting + box, brief note summaries, past-notes search limited to the brief's notes and the invited people's meetings (nothing without a calendar event), event trigger on each new line from them, streamed answers, cached system prompt, cost weighting, Cmd+Alt+Shift+K "Answer that"; Opus review fixes applied; 869 tests, clippy, tsc pass
- [x] Real call from the signed bundle for #13 and #14 (checklist in handoff.md); log timings: question said, line landed, call sent, answer shown (moved to Now)
- [x] Merge #13, then retarget #14 to main and merge it (merged with PR #18)
- [x] Remember the Answers/Asks toggles across calls (claude/huginn-polish)
- [x] Wrap-up ~5 min before the calendar event ends, once per call, kept as leads (claude/huginn-polish, Opus-reviewed, fixes in)
- [ ] one_on_one is `invited.len() == 1`: with no calendar event every ask is marked "Maybe for you"
- [x] Per-person memory: one line per invited person in the live context (PR #16, Opus-reviewed, fixes in)
- [x] Real-call test from the signed bundle built from claude/huginn-people (src-tauri/target/debug/bundle/macos/Muninn.app, not installed); read `live Huginn timing:` lines, check prompt-cache hit (moved to Now)
- [x] Merge order: #13, retarget #14 to main, #15, #16 (each retargeted to main as the one below merges) (merged with PR #18)
- [ ] Next upgrades after the real-call test: fast model lane (after the model eval), talk-share whisper (needs a toggle), after-call one click to Reminders
- [ ] Eval which Claude model Huginn and summaries should use (Sonnet default; Opus/Haiku via the new Settings picker), later, on real calls; no model change before that
- [ ] Windows only: `gather` can wait up to 30 s on an ICS feed download about every 5 minutes (calendar_windows fetch_events inside the live context); use the stale copy and refresh in the background, or keep the brief per recording
- [ ] Verify the Teams (raise hand) and Firefox (web console) clash with Cmd/Ctrl+Shift+K that made me move the hotkey to Cmd+Alt+Shift+K; make it configurable like live_shortcut if it still clashes
- [x] Before the Windows release: `without_self` needs the full name to match; `user_name` is often one word ("Djole"), so an Outlook ICS feed still keeps you among the invited (a one-word name now drops your full name too, PR #18)
- [x] Opus 5.6 re-review of #13 to #16: interview questions lost in the gap, "Answer that" could stay silent, failed people lookup cached, wrap-up blocked answers, typed question wiped, double answer after a failed ask (all fixed on claude/huginn-people)

## Memory, q5 model, quit fix (2026-12-22, branch claude/elastic-mccarthy-5a0a06)
- [x] Calendar reads drain their EventKit objects (small leak); large-v3-turbo switched to q5 (peak 2.1-2.2 GB to 0.9-1.1 GB); quit during processing keeps the note (PR #17); signed build installed
- [x] Recover the 2026-12-21 20:47 call: set language to Serbian, tray "Make a note from a recording…", `~/Meetings/raw/2026-12-21_2047_me.wav` (done 2026-12-22, again after the echo filter)
- [x] First real call on this build: note written, Serbian text holds up with q5; also try the tray item and a Quit during processing (the tray item and Serbian text with q5 worked on the 2026-12-21 note; the rest moved to Now)
- [x] Merge PR #17 (no CI checks ran on it); claude/elastic-mccarthy-5a0a06 is pushed without a PR and sits on claude/huginn-people (merged with PR #18)
- [x] Some transcript segments span minutes across silences (up to 400 s, both models): check whether the Me/Them order in notes suffers (lines end at pauses of 1 s or more since PR #11 and #19; on the 2026-12-21 note no time goes backwards)
- [ ] Empty ~/.Trash copy of ggml-large-v3-turbo.bin once the new build has proven itself
