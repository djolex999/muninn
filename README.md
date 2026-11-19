# Muninn

A macOS menu bar app for meeting notes. It records your microphone ("Me") and the Mac's system audio ("Others") to two local WAV files, transcribes them on this Mac with Whisper, and writes a Markdown note with a summary.

Audio and transcription stay on the Mac. The only thing that leaves it is the transcript text, sent to Claude, and only when Claude is the chosen summary engine (Ollama runs locally).

## Requirements

- macOS 14.6 or newer, Apple Silicon
- Xcode command line tools: `xcode-select --install`
- Rust (stable, via rustup)
- Node and pnpm
- cmake (builds whisper.cpp): `brew install cmake`
- A code-signing identity in your login keychain (see "Why sign" below)

## Build

```sh
pnpm install
security find-identity -v -p codesigning        # copy the 40-character SHA-1 of your identity
APPLE_SIGNING_IDENTITY=<sha1> pnpm tauri build --bundles app
cp -R src-tauri/target/release/bundle/macos/Muninn.app /Applications/
```

The first build compiles whisper with Metal and takes a while.

### Why sign with a keychain identity

macOS ties the Microphone, System Audio and Keychain grants to the app's code signature. An ad-hoc signature (the `-` in `tauri.conf.json`) changes on every build, so every rebuild loses its permissions. A keychain identity gives a stable designated requirement, so grants survive rebuilds. The identity comes from `APPLE_SIGNING_IDENTITY` at build time and never enters the repo. The bundle id stays `com.growthqlab.muninn`; do not change it or all grants reset.

## First run

1. Open Muninn from /Applications. It lives in the menu bar (no Dock icon); click the icon.
2. Download the transcription model (about 1.6 GB). The download is checked against a SHA-256 checksum.
3. Open Settings and set:
   - Notes folder
   - Language
   - Summary engine: Claude (paste your API key, stored in the macOS Keychain) or Ollama (model and URL)

## Permissions, step by step

**Microphone.** macOS asks the first time you press Start. Click Allow.

**System Audio Recording** (this is what captures "Others"):

1. System Settings > Privacy & Security > "Screen & System Audio Recording".
2. In the "System Audio Recording Only" list, add or enable Muninn.
3. Quit and relaunch Muninn.

**Calendar** (optional, for meeting detection): Settings > Capture > "Connect calendar", then click Allow. If you denied it: System Settings > Privacy & Security > Calendars.

**Automation** (optional, for "Save moment"): the first time you save a moment from Safari, Chrome, Arc, Brave or Edge, macOS asks "Muninn wants to control <browser>". Click OK. It is only used to read the front tab's title and address. If you denied it: System Settings > Privacy & Security > Automation.

**Screen Recording** (optional, for the moment's screenshot): System Settings > Privacy & Security > "Screen & System Audio Recording", add or enable Muninn in the "Screen Recording" list, then relaunch. Without it the screenshot shows the wallpaper only (macOS gives no error). There is no usage-description key for this one, so it cannot prompt.

**After a rebuild** (if the grants stopped working, for example after ad-hoc signing): remove the Muninn entry from the list, relaunch the app, and grant again. To reset from Terminal:

```sh
tccutil reset Microphone com.growthqlab.muninn
tccutil reset ScreenCapture com.growthqlab.muninn
```

The Keychain may also ask once per build to allow access to the Claude key: choose "Always Allow".

## Launching tips

- Start it from /Applications with Finder, or `open -a Muninn`.
- To debug, capture stderr: `open -n --stderr /tmp/muninn.err /Applications/Muninn.app`, then read `/tmp/muninn.err`. Launch from your own Terminal, not from a sandboxed tool.

## Using it

- Start and stop from the menu bar popover, or with the global shortcut Cmd+Shift+M (changeable in Settings).
- Notifications tell you when a note is ready or something failed.
- Each meeting becomes `YYYY-MM-DD HHMM Title.md` in your notes folder: front matter, summary, action items, and the transcript in a collapsed callout. Recent notes are in the popover and the Meetings window.
- Raw audio is kept in `~/Meetings/raw` as `YYYY-MM-DD_HHMM_me.wav` and `_them.wav`. The "delete audio after note" setting is off by default.
- "Record in person" records the room with the mic only, after you ask for consent out loud and Muninn hears a yes in the first 20 seconds (no yes: the recording is discarded). The consent clip is kept as `_consent.wav`. All lines carry one label, `Govornik`, which you can rename in the note. In-person mode needs the Mac awake with the lid open: the built-in mic turns off when it closes.
- Vir (optional): after a note is written, Muninn can hand the file to the `vir` command line tool in the background (Settings > Integrations). It never delays or fails a note: a failed hand-over waits in a retry queue (`Retry now`, and once at launch). The command is a template, default `vir ingest --source muninn {file}`, run without a shell, so `{file}` can hold spaces. A Finder-launched app has a minimal PATH and `vir` (an npm tool that needs `node`) is not on it, so Muninn asks your login shell (`zsh -lic`) once for where `vir` is and for its PATH, and passes that PATH to the command. The default arguments are a guess: check them against your Vir.

## Troubleshooting

- **The Others meter stays flat when nothing is playing.** Normal: macOS sends no system audio when nothing plays. It moves as soon as someone speaks.
- **Me is too quiet.** Check the `Mic:` line in the Saved report and use headphones.
- **Model download fails.** Retry; the partial file is removed.
- **Summary failed.** The note still has the full transcript. Use "Rerun summary" on the note.
