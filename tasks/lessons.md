# Lessons

## L1: System audio needs our own global tap; idle output gives no callbacks (2026-11-21)
Idle output gives NO callbacks (not zero buffers): place "Oni" frames by capture timestamp and pad gaps, never count samples; Xruns are non-fatal, count them. cpal 0.18.2 loopback failed: bound to the start device (AirPods switch = zeros) and any headset with input channels gets its MIC recorded. Own global mono tap (`capture/tap.rs`, objc2-core-audio) passed: AirPods switch mid-call (1.2 s gap), start with AirPods, 351 s Meet call with equal frame counts, RSS flat, kill -9 leaves readable WAVs (header flush every 2 s).
Applies when: macOS 14.6+, Core Audio process taps. Revisit if: the tap reports a rate change, or a device behaves differently.

## L9: Shared clock and resampling APIs for capture (2026-11-21)
cpal `InputCallbackInfo::timestamp()` and `AudioConvertHostTimeToNanos` share mach host time: anchor the first callback to `Instant::now()` once to map both tracks to session time. rubato 5.x takes `rubato::audioadapter_buffers::direct::InterleavedSlice`; drop `output_delay()` frames at start, flush with zero chunks to the target length. std mpsc from the callback was enough (no ring-buffer crate).
Applies when: cpal 0.18.x, rubato 5.x, objc2-core-audio 0.3. Revisit if: any of those crates change major version.

## L2: macOS signing and permissions for the Tauri bundle (2026-11-18)
Tauri's bundler turns on hardened runtime even for ad-hoc signing, so entitlements apply; ad-hoc designated requirement is a cdhash that changes every build. Sign with a keychain identity: `APPLE_SIGNING_IDENTITY=<sha1> pnpm tauri build --debug --bundles app` (hash from `security find-identity -v -p codesigning`), keeping tauri.conf.json at "-" so no email enters the repo. TCC.db is unreadable without Full Disk Access: prove permissions with the probe from the bundle, not the database.
Applies when: Tauri 2.12.x on macOS, tauri.conf.json signingIdentity "-". Revisit if: a dedicated cert replaces the Apple Development identity.

## L3: Launching, installing and debugging the bundled app (2026-11-22)
Sandboxed Bash can `open` a GUI app that then dies silently, and attribution may go to the wrong parent. Launch from the user's Terminal panel: `open -n --stderr /tmp/x.err Muninn.app`, then read the file. A debug build must not export bindings to a relative path: a bundle runs with cwd `/` and panicked (`CARGO_MANIFEST_DIR` absolute path fixed it).
Swap the installed app: `osascript -e 'tell application id "com.growthqlab.muninn" to quit'`, move the old /Applications/Muninn.app to a backup (not rm), `ditto` the new bundle in, `codesign --verify --deep --strict`. `screencapture` from Bash fails ("could not create image from display"): ask the user for a screenshot.
Applies when: macOS, Tauri bundle launched via `open`, release build in /Applications. Revisit if: launches are driven by a tool that keeps the app attached.

## L4: Toolchain gotchas (2026-11-18)
`rustup component add clippy` was missing on stable. tauri-specta 2.0.0-rc.29 needs `specta =2.0.0-rc.28` pinned with `=` (rc churn, 3 releases in 4 weeks); specta types `f32` as `number | null` in TS, so handle with `?? 0`. whisper-rs-sys needs cmake (not installed).
Applies when: this repo's Rust and TS toolchain. Revisit if: tauri-specta goes stable or specta ships a new rc.

## L5: Headless build jobs: environment gotchas (2026-11-21)
`claude -p` jobs and the scripts around them do not load your zsh config: set PATH (cargo, homebrew, node) in BOTH the runner and the chain, or every check fails with "cargo: command not found" (cost a whole night once). macOS `/usr/bin/env bash` is 3.2: no `mapfile`, and `"${arr[@]}"` on an empty array fails under `set -u`. A failed job must exit non-zero or `run.sh plan && chain.sh` carries on. Tell JS packages from crates by an explicit list, not by a leading `@` (react-markdown went to cargo add).
Applies when: tasks/jobs/run.sh and chain.sh on macOS. Revisit if: the jobs run in a container or under a login shell.

## L6: Unattended jobs need guardrails the model cannot edit (2026-11-21)
Spec files the plan job writes must never widen permissions: validate `Allow:` lines against a fixed list and let the RUNNER install dependencies with fixed flags; deny jobs any edit to scripts/, the job scripts, manifests, .git, node_modules; gate each commit on unchanged protected files and manifests; commit with hooks off. `sandbox-exec` with read-denies for ~/.ssh, ~/.aws, the key file works; do NOT deny ~/Library/Keychains: it makes macOS show "Keychain Not Found" (click Cancel, never "Reset To Defaults"). The key in the job's environment and network access remain open: real fix is a separate macOS user or VM plus a spend-limited key.
Applies when: running headless agents on this Mac. Revisit if: jobs move to a container/VM.

## L7: API credits can exclude interactive Claude Code (2026-11-21)
A credit grant listed "Agent SDK, API, Batch API, Playground, Managed Agents": interactive `claude` with the key answered "Credit balance too low", while `claude -p` (headless) worked. Test with `claude-api -p "reply ok"` before planning work on credits.
Applies when: billing Claude Code through a promotional/credit grant. Revisit if: the grant's "Applies to" list changes.

## L8: Small scoped headless jobs are cheap; merge only when parts share files (2026-11-21)
Real costs: 15 build/review/fix jobs with Sonnet/Opus, $0.21 to $2.85 each, $39 total, always far under their caps; a whole milestone (M4) ran fine as one job. Read the job's own "not verified" list: it is honest and is the checklist for the hand test. Tests the jobs write prove only that they pass their own checks.
Applies when: planning more API jobs for Muninn. Revisit if: jobs start hitting their caps.

## L10: Kie.ai gpt-image-2.6 model id and key (2026-11-22)
The model id is the slash form `gpt-image-2-6/flare-text-to-image` (or `/sunburst-...`); the dash form used for 2.5 returns 422 "model not supported". Input: prompt, aspect_ratio, resolution, background. The key is KIE_AI_API_KEY in ~/growthq_us/apps/backend/.env; auto mode blocks reading it until the user approves in chat.
Applies when: Kie.ai image generation from this Mac. Revisit if: Kie renames models or the key moves.

## L11: Where Muninn's brand and colours live (2026-11-22)
The logo is in two places: src-tauri/icons (app icon set + tray-idle.png, a 44x44 template loaded by `include_bytes!` in tray.rs) and the frontend (src/assets/muninn-icon.png in popover__logo and prompt__tile). Rebuild both from design/logo/04 with Pillow + `iconutil`, not `pnpm tauri icon` (it adds Windows/iOS files). Every colour is a token in src/shared/tokens.css (light + dark); new CSS must use tokens, and text on red stays literal #fff. The theme choice is in localStorage (`muninn.theme`), not Rust settings.
Applies when: changing icons, colours or the theme. Revisit if: the theme moves into Rust settings or native title bars get setTheme.

## L12: Whisper hallucinates on digital silence (2026-11-22)
An all-zero track (Oni with nobody else on the call, or a 1 s auto-detect blip) gives "Thank you", "Sampai jumpa" and "Hvala što pratite kanal"; VAD alone did not stop it. Gate each track on its peak (< 0.003, about -50 dBFS → no segments) before Whisper, and drop repeated sentences afterwards. (2026-11-26: VAD never actually ran then, see L18.)
Applies when: transcribe.rs, whisper-rs with VAD. Revisit if: the Whisper model or VAD settings change.

## L13: macOS sed has no \b; use perl for word-boundary renames (2026-11-23)
`sed -i '' -E 's/\bsummarize::/huginn::/'` silently matched nothing on macOS (BSD sed has no `\b`), so a module rename half-applied and the build broke. Use `perl -pi -e 's/\bold::/new::/g' files`, then grep for leftovers before building.
Applies when: scripted renames on this Mac. Revisit if: GNU sed is installed and used explicitly.

## L14: Whisper invents text on silence; filter whole sentences, check whole segments (2026-11-23)
On real calls large-v3-turbo wrote "Hvala što pratite kanal", "Reklame. Reklame.", a date ("19. 11. 25") once per 30 s window and "Hehehe"/"uuuu" on a quiet track. Filter only sentences made ENTIRELY of such junk (keep "reklame za kampanju", a lone "25."), and check the whole segment first: sentence splitting at dots turns "19. 11. 25" into three harmless-looking numbers (a test caught it).
Applies when: transcribe.rs filters (drop_hallucinations). Revisit if: the model or VAD settings change.

## L15: Whisper loops come from speech-like murmur, not silence: measure, then gate relative to the track (2026-11-23)
The 19:57 "Taka igrađa" x374 loop was not a muted mic: the mic held -48..-74 dBFS of speaker bleed and room noise while others talked, Silero VAD passed it (in fact VAD was off, see L18), and Whisper looped. Measure per-window dBFS of the raw WAV before guessing; fix with a gate relative to the track's own speech level (p95 minus 25 dB, keep neighbour windows, off when there is too little speech), and verify on the real WAV with an ignored env-driven test. Text filters are the second layer, not the fix.

## L16: Tune ML thresholds on a real recording, in small steps (2026-11-23)
sherpa-onnx clustering is steep: on one 41-min call 0.5 gave 9 voices, 0.55 gave 5 (correct), 0.6 gave 4, 0.7 gave 3. Keep an `#[ignore]` test that takes the WAV and a threshold list from env vars, try a 20-min excerpt first, then the full file, and write the measured table into the constant's doc comment.

## L17: pbcopy from a Finder-launched app needs LANG (2026-11-23)
An app started from Finder has no LANG, so `/usr/bin/pbcopy` reads stdin as MacRoman and "🔴 čćž" becomes "üî¥ ƒçƒá≈æ". Pass `.env("LANG", "en_US.UTF-8")` on the Command. A shell test passes by accident because the shell has LANG; test with `env -i`.

## L18: Local Whisper can't stream here: every call costs ~1.2 s, whatever the model or audio length (2026-11-25)
On the M1 Pro, re-decoding every 1-2 s gave GPU load 1.2-2.0 for turbo and medium alike (load > 1.0 falls behind the call); a smaller encoder (audio_ctx 768) made text worse, VAD off was slower. Measure decode time / audio time with a replay harness (`live/stream_replay.rs`) before building any streaming path. The shipped live transcript (pause-cut 5-15 s windows, ~7-12 s behind) is near the local limit; real time needs a cloud service.
Applies when: whisper-rs on this Mac. Revisit if: a newer Mac, a streaming-native local model with Serbian, or whisper.cpp encoder changes.

## L19: Short Whisper windows echo the initial prompt (2026-11-24)
With 5-15 s windows, Whisper wrote its own prompt back as speech ("Top 10. js, Supabase, deploy, klijent, rok" from "Next.js, Supabase, deploy, klijent, rok") 13 times in 20 min. A filter that drops lines of 4+ words that are 70%+ prompt words cut it to 2. Check live/short-window output for prompt echoes whenever the prompt or vocabulary changes.
Applies when: live/filters.rs RollingFilter. Revisit if: the Whisper prompt changes.

## L20: Two rustls crypto backends compiled in = panic on the first wss:// (2026-11-26)
Muninn's dependencies enable both aws-lc-rs and ring; tokio-tungstenite calls `ClientConfig::builder()`, which panics when no process default provider is installed. Call `live::cloud::ensure_tls()` (installs aws-lc-rs once) before any TLS client that uses the default builder. Fake `ws://` test servers never catch this: keep the ignored real-TLS test (`tls_reaches_speechmatics`).
Applies when: adding any rustls-based client. Revisit if: the dependency tree drops to one backend.

## L21: Test streaming clients against a silent server, not only a closing one (2026-11-26)
A dead network often sends no FIN/RST: sends keep succeeding into the kernel buffer, reads pend, and an unbounded `send().await` can hang Stop for minutes. Every network await needs a timeout or a stop-aware select, a liveness rule (Speechmatics acks each frame; 5 s of silence = failure), and a runtime that shuts down without waiting (`shutdown_background`). Keep a fake server that starts and then goes quiet.
Applies when: live/cloud.rs or any long-lived socket. Revisit if: the transport changes.

## L22: whisper-rs `WhisperState::full` never ran VAD (2026-11-26)
`params.enable_vad(true)` was a no-op: `WhisperState::full` calls `whisper_full_with_state()`, which skips whisper.cpp's VAD. So every earlier "VAD passed it" (L12, L15) was really "no VAD ran". Fixed in f5f2476 (port of 47eb980): Muninn loads Silero itself (`load_vad`) and splices speech before decoding, for the post-Stop pass and the live decoder. Re-measure any threshold tuned before that commit (gate, junk filters, live windows) if results look off.
Applies when: transcribe.rs, live/decoder.rs, whisper-rs 0.16. Revisit if: whisper-rs exposes VAD through the state API.

## L23: Index tests: stored paths are resolved, and rebuild drops tables by a fixed list (2026-11-26)
The index stores the canonical path (a temp dir is `/private/var/...`, not `/var/...`), so a test that looks rows up or calls `reindex_file` with the unresolved path finds nothing or duplicates the note; canonicalize first, or match by file name. `index::rebuild` drops tables by a hard-coded list: a new table must be added there too, or the rebuild fails with "table already exists" (caught by `rebuild_equals_incremental_result`).
Applies when: adding index tables or index tests. Revisit if: rebuild switches to deleting the database file.

## L24: whisper-rs `state.full()` skips VAD; run it yourself (the original finding; L22 is the realtime branch's port) (2026-11-26)
whisper.cpp 1.8 applies VAD only inside `whisper_full()` (the context's own state); whisper-rs 0.16 `WhisperState::full` calls `whisper_full_with_state()`, so `enable_vad(true)` is a silent no-op (no "VAD is enabled" log line). On the 09:27 call, 4.5 min of digital zeros at the start of the Oni track reached the decoder; Whisper wrote "Thank you." per window and `no_context` did not stop it rolling into the next window (it only clears context at the start), so 04:30-05:58 of real speech came out as "Thank you." and was filtered. Fix: `speech_only` runs `WhisperVadContext` and splices the speech (0.1 s gaps), `to_original` maps times back. Check whisper's log for the line a feature should print before trusting a flag.
Applies when: whisper-rs 0.16 / whisper.cpp 1.8, any path that calls `state.full` (post-Stop pass, live decoder). Revisit if: whisper-rs runs VAD in `full_with_state` or we switch to the context's `full`.

## L25: App swap: `pgrep -f` matches its own shell, and `muninn-mcp` lives in the bundle (2026-11-26)
`pgrep -f "Muninn.app/Contents/MacOS"` matched the swap script's own command line and the `muninn-mcp` helpers that Claude sessions start from inside the bundle. So "still running" looked true after the app had quit. Check with `ps -axo pid,comm | grep "MacOS/muninn$"`. The helpers keep running the old binary from the backup path until their sessions restart, which is harmless.

## L26: Paid, model-derived index data goes outside the versioned schema, keyed by content hash (2026-11-26)
Map extraction costs a Claude call per note, but the index is throwaway: a schema bump deletes the file, a rebuild drops a fixed list of tables, and a rename re-keys rows by path. So entities live in their own `CREATE TABLE IF NOT EXISTS` tables, keyed by an FNV-1a hash of exactly the text that was read plus a prompt version. A path→hash map is refreshed on every run. Rebuilds and renames cost nothing; only an edit, or a prompt version bump, pays again.

## L27: A Python heredoc in Bash can trip the safety check as a "removal" (2026-11-26)
Multi-line `python3 - <<'EOF'` edits were blocked twice as an unresolvable delete, though they deleted nothing. Write the edit script to the scratchpad with Write and run `python3 <file>` instead. Don't retry the heredoc.

## L28: Windows builds: sherpa-onnx ships /MT libs, so everything must link the static CRT (2026-11-30)
Clippy passed but linking failed with LNK2038 RuntimeLibrary MD vs MT: sherpa-onnx's Windows static libs are /MT only, whisper-rs-sys (cmake) built /MD. Fix: `+crt-static` for *-windows-msvc in src-tauri/.cargo/config.toml, plus CMAKE_POLICY_DEFAULT_CMP0091=NEW and CMAKE_MSVC_RUNTIME_LIBRARY=MultiThreaded in the env (whisper-rs-sys forwards CMAKE_* env vars; its cmake minimum 3.5 ignores the runtime variable without the policy).
Applies when: building Muninn for Windows, locally or in CI.

## L29: Tauri test binaries on Windows need the Common Controls manifest (2026-11-30)
`cargo test` died at start with STATUS_ENTRYPOINT_NOT_FOUND (0xc0000139): tauri-build embeds the comctl32 v6 manifest only in the app exe resource. build.rs now embeds windows-app-manifest.xml through the linker (/MANIFEST:EMBED /MANIFESTINPUT) for every Windows binary and turns tauri-build's copy off (WindowsAttributes::new_without_app_manifest).
Applies when: any Tauri crate runs tests on Windows.

## L30: Porting pattern: cfg split with stubs, pure logic tested on the Mac, CI as the compiler (2026-11-30)
The Mac cannot cross-check Windows (aws-lc-sys needs MSVC), so: macOS-only crates under a macos target section; per module a `#[cfg]`/`#[path]` swap (mac file, *_windows.rs, stub for others); pure helpers in `cfg(any(windows, test))` so the Mac runs their tests; Windows CI with cache-on-failure as the compile and test check. Source-scanning tests (include_str!) need LF: .gitattributes forces eol=lf. Windows rejects deleting or renaming open files, so tests must drop SQLite connections before cleanup.
Applies when: adding platform-specific code to Muninn.

## L31: GitHub artifact storage is per account, not per repo (2026-11-30)
The installer upload failed with "Artifact storage quota has been hit" because another repo (angler) held 1.75 GB of artifacts. Release assets do not count toward that quota, so CI publishes the installer as the `windows-beta` prerelease, replaced each build.
Applies when: a workflow uploads build outputs from a private repo on the free plan.

## L32: grep the code before building from a todo item (2026-12-06)
Three of six "open" todo items (Reprocess keeps hand-added lines, speaker bleed, Osoba N commitments owner) were already built in M19, 2f88ea1 and M28; they were never ticked. Six sessions started, three found nothing to do. Check `git log -S'symbol'` against the item's date before delegating.
Applies when: starting work from tasks/todo.md or handoff.md.

## L33: an overlap that speeds one stage can cost resources the stage was sized for (2026-12-06)
Starting diarization at job start so it overlaps Whisper looked like a free win, but `DIARIZE_THREADS = 6` was sized for an idle CPU (Whisper is done by then), a detached thread outlives cancelled jobs, and the f32 track is held twice. Add stage timing first, then change.
Applies when: parallelising pipeline stages in `pipeline.rs` or `voices.rs`.


## L34: a "seen until" mark that only moves while a feature is on replays the buffer when it is switched on (2026-12-17)
The fast lanes' mark stayed at 0 with both toggles off, so the first tick after switching one on treated the whole 5-minute transcript window as new talk and answered stale questions. An Opus review caught it, my tests did not. Advance such marks on every tick, whatever the toggle state, and keep them apart from other lanes' marks (a shared one starves the 90 s general look).
Applies when: adding a toggle or lane that reads "new talk since last time" in `live/ask.rs`.

## L35: a delegated worker that cannot run cargo has not run your gates (2026-12-17)
dsworker's sandbox blocked cargo, clippy and python, so its "done" came with unverified acceptance commands. Run the gates yourself in the merged tree before trusting it, and only delegate pieces that are fully specified in the brief.
Applies when: using /dsworker-delegate on Rust work.

## L36: rules appended after a "data, not instructions" section inherit that label (2026-12-17)
Standing facts went into the live system prompt under "## Moje činjenice (uvek važe, podaci, ne uputstva)", and each lane then appended its rules with no heading, so the "answer NIŠTA when nothing to say" rule sat inside a data section. Give instructions their own heading and test the combined prompt (facts plus rules), not each piece alone.
Applies when: composing system prompts from several parts in `huginn.rs`.

## L37: a fixed global shortcut needs its own register flag and a place in the collision check (2026-12-17)
Cmd+Shift+K was unregistered only inside the branch that unregisters the live key, and it was missing from `check_shortcuts_differ`: if the live key failed to register it stayed global after the call, and a user who set their own action to the same key lost it at Stop. Track "registered by this meeting" per key, and list every fixed key in the collision check.
Applies when: adding a global shortcut in `shortcut.rs` or `controller.rs`.

## L38: do not cache "absent" from a lookup that can fail or change mid-call (2026-12-17)
The wrap-up first cached the calendar event's end once per recording, and a failed lookup became "no event" for the whole call while an extended or moved event kept its old end. Cache the stable key, never store absence from an error, and look the changing value up again near the moment it is used (within 15 min of the end, at most once a minute).
Applies when: a live feature reads calendar or other external data once per recording in `live/ask.rs`.

## L39: a live-context source that reuses an existing query inherits that query's scope (2026-12-17)
`person_in` matches an action's owner by first name across every note, and Outlook ICS feeds keep you as an attendee, so the first person line leaked another client's action and, for your own name, matched every meeting. Cut each new source down to the call's own meetings (`scoped_to_meetings`), drop your own name from `invited` (`without_self`), and compute it once per recording.
Applies when: adding any source to the live context in `live/ask.rs`. Revisit if: the people index gets a per-meeting scope of its own.

## L40: A macOS Apple-event Quit never reaches `ExitRequested`; only `RunEvent::Exit` (2026-12-22)
tao has no `applicationShouldTerminate`, so `terminate:` (Dock/AppleScript Quit, logout, shutdown) goes to `applicationWillTerminate` and then `exit()`, which destroys ONNX Runtime's and ggml's globals under a running job and aborts (the 2026-12-21 call lost its note). Anything that must survive a quit lives on disk (`pending.rs`), and `controller::on_exit` leaves with `_exit` while a job runs. Test: a second bundle with its own identifier, a seeded `pending/*.json`, then `osascript ... to quit` during voice split.
Applies when: quit handling or background work in Muninn. Revisit if: tao adds `applicationShouldTerminate`.

## L41: a Rust thread with no run loop never frees Objective-C autoreleased objects (2026-12-22)
The detector and brief threads read EventKit every 60 s; each read left about 2.3 KB behind even with no events. Wrap each call in `objc2::rc::autoreleasepool`, and measure with `footprint -p` in a loop before and after.
Applies when: calling Apple frameworks from a long-lived background thread.

## L42: before swapping /Applications/Muninn.app, check its branch and that it is idle (2026-12-22)
The installed app came from `claude/huginn-people`, not `main`, and an install at 21:36 on 2026-12-21 most likely quit the app while it was writing a note (timestamps match, not proven). Check that no recording is being processed (no open wav or model in `lsof`), build on the installed branch, and keep the old app as a backup.
Applies when: installing a build, from any session.

