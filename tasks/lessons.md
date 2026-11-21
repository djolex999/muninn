# Lessons

## L1: Core Audio tap: idle output gives no callbacks (2026-11-18)
cpal 0.18.2 loopback tap in the bundled app: sound playing gave 555,008 stereo-48k samples; idle device gave NO callbacks (not zero buffers) in 6 s, same permission. Place "Oni" frames by capture timestamp and pad gaps, never by counting samples. cpal `Xrun` errors are non-fatal: count them. Mic: 48 kHz mono f32.
Applies when: cpal 0.18.x loopback on macOS 14.6+, built-in speakers. Revisit if: a global tap (objc2-core-audio) or another output device behaves differently, or mid-call silence is tested.

## L2: macOS signing and permissions for the Tauri bundle (2026-11-18)
Tauri's bundler turns on hardened runtime even for ad-hoc signing, so entitlements apply; ad-hoc designated requirement is a cdhash that changes every build. Sign with a keychain identity: `APPLE_SIGNING_IDENTITY=<sha1> pnpm tauri build --debug --bundles app` (hash from `security find-identity -v -p codesigning`), keeping tauri.conf.json at "-" so no email enters the repo. TCC.db is unreadable without Full Disk Access: prove permissions with the probe from the bundle, not the database.
Applies when: Tauri 2.12.x on macOS, tauri.conf.json signingIdentity "-". Revisit if: a dedicated cert replaces the Apple Development identity.

## L3: Launching and debugging the bundled app (2026-11-18)
Sandboxed Bash can `open` a GUI app that then dies silently, and attribution may go to the wrong parent. Launch from the user's Terminal panel: `open -n --stderr /tmp/x.err Muninn.app`, then read the file. A debug build must not export bindings to a relative path: a bundle runs with cwd `/` and panicked (`CARGO_MANIFEST_DIR` absolute path fixed it).
Applies when: macOS, Tauri bundle launched via `open`. Revisit if: launches are driven by a tool that keeps the app attached.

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
