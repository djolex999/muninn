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
