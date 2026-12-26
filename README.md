<p align="center"><img src="src/assets/muninn-icon.png" width="96" alt="Muninn icon" /></p>

<h1 align="center">Muninn</h1>

<p align="center">
Meeting notes without a bot in the call.<br />
Muninn records your mic and your Mac's sound, transcribes on your machine, and writes a plain Markdown note you own.
</p>

<p align="center">
macOS 14.6+ · Apple Silicon · Windows 10 (2004+) / 11 in beta · Tauri v2 · Rust + React
</p>

<p align="center"><img src="docs/popover.png" width="320" alt="The Muninn menu bar popover: meeting title, language, summary engine, Start recording, Record idea, Record in person, Watch mode" /></p>

---

## Why

My calls switch between Serbian and English, sometimes mid-sentence. Every notetaker I tried did one of three things: sent a bot into the call, lost the Serbian half, or kept my notes on its own server. I had a Python script with BlackHole that worked on a good day. Muninn is that script rebuilt as an app I leave running all day.

Three rules shaped it:

1. **Your machine first.** Audio is recorded and transcribed locally. Anything that leaves is opt-in, and the README says exactly what (see [What leaves your machine](#what-leaves-your-machine)).
2. **The note is a contract.** A meeting becomes one Markdown file with a fixed structure, so other tools (Obsidian, grep, Claude Code over MCP) can rely on it. The app's index is a cache you can rebuild from the files.
3. **Say what was not checked.** The model suggests; it does not invent. Huginn's suggestions are marked, names are only guessed when the transcript supports them, and this README lists what is untested.

Named after Odin's raven of memory. Its partner, **Huginn** (thought), is the part that reads the transcript and writes the summary.

## What it does

**Capture**
- **Two tracks, no bot.** One track is you (your mic), the other is everyone else (the Mac's system audio). Both are recorded locally to aligned 16 kHz WAVs and streamed to disk, so a 2-hour call never sits in memory.
- **Follows your output.** System audio comes from a global Core Audio process tap, so it keeps recording when you switch to AirPods mid-call. No BlackHole, no virtual device.
- **Meeting detection.** Notices Zoom, Meet, Teams and FaceTime calls (plus your calendar) and offers to record.
- **In person.** Mic-only mode for a room. It records only after it hears a spoken "yes" to your consent question in the first 20 seconds.
- **Idea and moment.** A quick voice memo (⌘⇧I), or "Save moment" (⌘⇧S) to keep the last 90 seconds of system audio with the front app, tab and a screenshot.
- **Recording notice.** On Record, a short English heads-up that you're recording goes to the clipboard (editable in Settings), ready to paste in the chat.

**Notes**
- **Local transcription.** Whisper large-v3-turbo through whisper.cpp with Metal, with VAD, silence gates and filters for Whisper's usual junk (loops, "thanks for watching").
- **Who said what.** On-device voice split (sherpa-onnx) tells the other people on the call apart as person 1, 2, 3. Names from the calendar invite help Huginn name them, but only when the transcript supports it. "Who was that?" on a finished note plays a few seconds of each voice so you can name it; a voice you choose to remember is suggested the next time, and its fingerprint never leaves your computer.
- **Summary by Huginn.** Claude or a local Ollama model writes the summary, decisions, action items, open questions and a follow-up email. Five templates (general, interview, 1:1, sales, deals): Huginn picks one from the transcript in the same call (the title is the fallback), and a template you pick by hand in the note always wins, also on Reprocess.
- **Vocabulary.** Names and terms you add go into the Whisper prompt and into the summary prompt as correct spellings.
- **Notepad.** Type your own notes during the call; "Enhance notes" folds them into the summary.
- **Your edits survive.** Rerun summary and Reprocess keep your ticks and the lines you added by hand.

**During the call (optional)**
- **Live transcript.** A drawer shows the conversation as it happens (RAM only, nothing written until the note). Default is local Whisper, 7 to 12 seconds behind. Opt in to Speechmatics (EU) for about 1 second; that sends call audio to them while recording, with one automatic fallback to local if the network drops. The note after Stop is always the full local pass.
- **Ask Huginn.** ⌘⇧J or the chat box: "what did they mean?", "what should I ask next?". Huginn reads the last 10 minutes of the live transcript and your notes. With **Auto** on it speaks up on its own, and in an interview call it suggests an answer when they ask you something. A reference text you write (CV, price list, talking points) is used for those answers.

**After the call**
- **Ask Muninn.** Ask across all meetings ("what did I promise Ana?") and get a short answer with links to the notes it used.
- **Commitments.** Every action item from every note in one list, grouped by meeting, overdue first. Ticking one writes back to the note file.
- **Pre-meeting brief.** About 10 minutes before a call: related notes, open commitments with the same people, open questions.
- **Map.** Huginn reads each note once in the background and names the people, companies, projects and topics in it. The map shows one person or project with their newest meetings and what is still open with them. It is read from the index; nothing is written to your notes.
- **Reminders.** "Add to Reminders" sends your own `Ja:` actions to Apple Reminders, one click at a time, one way. It never reads or changes your other reminders.
- **Weekly digest, rename voices and notes, Reprocess, export to PDF, move to Trash.**
- **MCP server.** A read-only `muninn-mcp` binary lets Claude Code or Claude Desktop search your notes.

A short first-run setup walks through the permissions, the model download and the kinds of calls you take.

## How it works

```
Mic (cpal) ─────────┐
                    ├─► two WAVs ─► Whisper (Metal) ─► merge + voice split ─► Huginn ─► Markdown note
System audio (tap) ─┘                                                   (Claude or Ollama)
```

| Step | Where it runs |
|---|---|
| Recording | On your Mac |
| Transcription and voice split | On your Mac |
| Summary, Ask, suggestions | **Claude:** the transcript text (and a moment's screenshot) goes to the Anthropic API with your key from the Keychain. **Ollama:** on your Mac, nothing leaves. |
| Notes, index, audio | Files on your Mac |

Muninn has no account, no server of its own and no telemetry. Audio is never uploaded for the note. With Ollama, nothing leaves the machine. With Claude, text does. The one exception is the opt-in cloud live transcript, which streams call audio to Speechmatics while you record.

### What leaves your machine

| Feature | Sent | To | Default |
|---|---|---|---|
| Summary, Rerun, Reprocess | transcript text, your notes, names you added as vocabulary | Anthropic (your key) | on, if you pick Claude |
| Ask Muninn, Huginn chat and Auto, map extraction | note excerpts or the live transcript text | Anthropic (your key) | on demand, if you pick Claude |
| Save moment | the window screenshot | Anthropic (your key) | on demand |
| Cloud live transcript | call audio, both tracks, while recording | Speechmatics (EU) | **off**, local Whisper is the default |
| Everything else | nothing | none | |

Pick Ollama and the first three rows stay on your machine. Keys are stored in the macOS Keychain (Windows Credential Manager).

## Requirements

- macOS 14.6 or newer, Apple Silicon
- Xcode command line tools: `xcode-select --install`
- Rust (stable, via rustup), Node, pnpm
- cmake (builds whisper.cpp): `brew install cmake`
- A code-signing identity in your login keychain (see [Why sign](#why-sign-with-a-keychain-identity))
- Optional: [Ollama](https://ollama.com) for fully local summaries, or a Claude API key

## Build

There is no prebuilt download yet. Build it yourself:

```sh
pnpm install
security find-identity -v -p codesigning        # copy the 40-character SHA-1 of your identity
APPLE_SIGNING_IDENTITY=<sha1> pnpm tauri build --bundles app
cp -R src-tauri/target/release/bundle/macos/Muninn.app /Applications/
```

The first build compiles whisper.cpp with Metal and takes a while.

**No signing identity?** A free Apple ID works: Xcode > Settings > Accounts > Manage Certificates > "Apple Development" creates one in your login keychain, and `security find-identity -v -p codesigning` then lists it. Or skip signing entirely with `pnpm tauri build --bundles app` (ad-hoc): everything works, but macOS forgets the Microphone and System Audio grants after every rebuild.

### Why sign with a keychain identity

macOS ties the Microphone, System Audio and Keychain grants to the app's code signature. An ad-hoc signature (the `-` in `tauri.conf.json`) changes on every build, so every rebuild loses its permissions. A keychain identity gives a stable designated requirement, so grants survive rebuilds. The identity comes from `APPLE_SIGNING_IDENTITY` at build time and never enters the repo. Keep the bundle id `com.growthqlab.muninn`; changing it resets every grant.

## First run

1. Open Muninn from /Applications. It lives in the menu bar (no Dock icon).
2. Download the models from the popover: Whisper (about 574 MB), the VAD model and the two voice-split models. Each file is checked against a SHA-256 before it is used.
3. Open Settings and set the notes folder (default `~/Documents/Muninn`), language (Serbian, English or auto) and the summary engine: Claude (paste your API key, stored in the macOS Keychain) or Ollama (model and URL).
4. Under "Your voice and words", set **Your name**. Huginn uses it to know who *Ja* (your mic) is; left empty, notes just say "the user".

<details>
<summary><strong>Permissions, step by step</strong></summary>

<br>

**Microphone.** macOS asks the first time you press Start. Click Allow.

**System Audio Recording** (captures the other side of the call):

1. System Settings > Privacy & Security > "Screen & System Audio Recording".
2. In the "System Audio Recording Only" list, add or enable Muninn.
3. Quit and relaunch Muninn.

**Calendar** (optional, for detection, briefs and invited names): Settings > Capture > "Connect calendar", then Allow. If you denied it: System Settings > Privacy & Security > Calendars.

**Automation** (optional, for Save moment): the first time you save a moment from Safari, Chrome, Arc, Brave or Edge, macOS asks "Muninn wants to control <browser>". Click OK. It only reads the front tab's title and address. If you denied it: System Settings > Privacy & Security > Automation.

**Screen Recording** (optional, for the moment's screenshot): System Settings > Privacy & Security > "Screen & System Audio Recording", enable Muninn in the "Screen Recording" list, then relaunch. Without it, moments are saved without a screenshot and Muninn tells you once.

**After a rebuild**, if grants stopped working (for example after ad-hoc signing): remove Muninn from the list, relaunch, grant again. Or reset from Terminal:

```sh
tccutil reset Microphone com.growthqlab.muninn
tccutil reset ScreenCapture com.growthqlab.muninn
```

The Keychain may ask once per build to allow access to the Claude key: choose "Always Allow".

</details>

## Windows (beta)

Muninn also builds for Windows 10 (version 2004 or newer) and Windows 11, x64. It compiles and its tests pass on Windows CI, but it has **not been tried on a real Windows PC yet**: expect rough edges. The test plan is [`tasks/windows-test-plan.md`](tasks/windows-test-plan.md).

**Get it.** On GitHub, open Releases > **Windows beta (untested)** (tag `windows-beta`, rebuilt by the `windows-check` workflow) and download `Muninn_<version>_x64-setup.exe`. The installer is not signed, so SmartScreen warns: click "More info", then "Run anyway". It installs WebView2 if it is missing. There are no permission prompts; just make sure Settings > Privacy & security > Microphone > "Let desktop apps access your microphone" is on.

**Build it yourself** (instead of the artifact): Rust (stable, MSVC), Visual Studio Build Tools with C++, CMake, LLVM, Node and pnpm. Then, in PowerShell:

```powershell
$env:CMAKE_POLICY_DEFAULT_CMP0091="NEW"; $env:CMAKE_MSVC_RUNTIME_LIBRARY="MultiThreaded"
pnpm install
pnpm tauri build
```

The two variables make whisper.cpp use the static C runtime, which sherpa-onnx's Windows libraries require (see `src-tauri/.cargo/config.toml`). The installer lands in `src-tauri/target/release/bundle/nsis/`.

**Bring your own key.** Each user pastes their own Claude API key in Settings (stored in Windows Credential Manager), or picks Ollama and needs no key. Transcription runs locally with Whisper, as on the Mac.

**What differs from the Mac**

| | macOS | Windows |
|---|---|---|
| Others (system audio) | global Core Audio tap | WASAPI process loopback: every app except Muninn, on any output device |
| Call detection | Core Audio process list | active capture sessions on every microphone; Zoom, Teams, Slack, Discord, Webex, browsers |
| Calendar | system calendar (EventKit) | paste your calendar's secret ICS address in Settings (Google: Settings > your calendar > "Secret address in iCal format"; Outlook: Publish calendar > ICS) |
| Save moment | browser tab title, address and window screenshot | browser tab title and window screenshot; no address yet |
| Transcription | Whisper on Metal (GPU) | Whisper on the CPU: slower |
| Lives in | menu bar | system tray (popover opens above the taskbar) |
| Deleted notes go to | Trash | Recycle Bin |
| Shortcuts | ⌘ | Ctrl |
| Notes and raw audio | `~/Documents/Muninn`, `~/Meetings/raw` | `%USERPROFILE%\Documents\Muninn`, `%USERPROFILE%\Meetings\raw` |

Not on Windows yet: the vir hook, browser addresses in moments, GPU transcription, a signed installer.

## Using it

| Action | How |
|---|---|
| Start / stop a meeting | Menu bar popover, or ⌘⇧M |
| Idea (voice memo) | ⌘⇧I |
| Save moment (Watch mode) | ⌘⇧S |
| Notes, Ask, Commitments, Digest | Meetings window |

All shortcuts can be changed in Settings.

Each meeting becomes `YYYY-MM-DD HHMM Title.md` in your notes folder. Ideas and moments go to `Ideas/` and `Moments/` inside that folder. Notes are plain files: open them in Obsidian, grep them, keep them.

### Reading a note

Huginn writes each note in the language of the meeting (Serbian or English). The headings and speaker labels come in two fixed sets, and every reader (Commitments, Ask, briefs, the MCP server) understands both:

- **English call** (Settings language is English): `Summary`, `Decisions`, `Actions`, `Open questions`, `Follow-up email`, `My notes`, `Transcript`; speakers `Me`, `Them`, `Person N`; `(due: …)`; `(suggested)`. The note carries `labels: en` in its frontmatter.
- **Serbian (the default, and Auto for now):** the Serbian set shown in the table below. A note keeps its set for life: Rerun, Reprocess and Enhance never mix them.

Ideas, moments and in-person notes still use the Serbian set. Language Auto writes Serbian until the detected language has been measured on real recordings.

| Serbian set | English set | Means |
|---|---|---|
| **Ja** | **Me** | Lines from your mic, actions you own |
| **Oni** | **Them** | Everyone on the system-audio side, actions they own |
| **Osoba 1, 2, …** | **Person 1, 2, …** | Separate voices on the "them" side (when voice split is on) |
| **Sažetak** | **Summary** | The summary |
| **Odluke** | **Decisions** | Decisions |
| **Akcije** | **Actions** | Action items (`rok:` / `due:` = due date) |
| **Otvorena pitanja** | **Open questions** | Open questions |
| **Follow-up mejl** | **Follow-up email** | Follow-up email draft |
| **Moje beleške** | **My notes** | Your own notepad lines |
| **Transkript** | **Transcript** | The transcript, in a collapsed callout |

A short example of an English call (frontmatter trimmed):

```markdown
---
muninn: 1
kind: meeting
title: "Supabase migration sync"
date: 2026-11-21T10:00:00+01:00
duration_min: 24
language: en
labels: en
---

# Supabase migration sync

## Summary

Migration to Supabase moves to Friday, after a production backup. The team will drop two unused tables.

## Decisions

- Migration on Friday, 28 Nov.

## Actions

- [ ] Me: back up the production database (due: 2026-11-27)
- [ ] Them: send the list of tables that stay behind

## Open questions

- Who runs the rollback if the migration fails?

## Follow-up email

Hi all, quick recap of today's call: …

> [!note]- Transcript
> [00:00] Person 1: Can we do the migration this week?
> [00:04] Me: Yes, but backup first.
> [00:09] Person 2: Friday works for me.
```
<details>
<summary><strong>Where things are stored</strong></summary>

<br>

- **Notes:** your notes folder, default `~/Documents/Muninn` (point it at an Obsidian vault if you use one).
- **Raw audio:** `~/Meetings/raw/YYYY-MM-DD_HHMM_me.wav` and `_them.wav` (in-person also keeps `_consent.wav`). "Delete audio after note" is off by default.
- **Models, settings, search index:** `~/Library/Application Support/com.growthqlab.muninn/` (`settings.json`, `index.sqlite`).
- **Claude API key:** macOS Keychain.

</details>

<details>
<summary><strong>Connect Claude Code (MCP)</strong></summary>

<br>

`muninn-mcp` is a read-only stdio MCP server over the notes index. Tools: `search_notes`, `get_note`, `list_commitments`, `recent_notes`. It opens the index read-only and refuses paths outside the notes folder.

```sh
cd src-tauri && cargo build --release --bin muninn-mcp
claude mcp add muninn -- "$(pwd)/target/release/muninn-mcp"
```

Whatever Claude Code reads through it goes to Claude like anything else in that session.

</details>

<details>
<summary><strong>Vir integration</strong></summary>

<br>

After a note is written, Muninn can hand the file to the `vir` CLI in the background (Settings > Integrations). It never delays or fails a note: a failed hand-over waits in a retry queue (`Retry now`, and once at launch). The command is a template, default `vir ingest --source muninn {file}`, run without a shell, so `{file}` can hold spaces. A Finder-launched app has a minimal PATH, so Muninn asks your login shell (`zsh -lic`) once where `vir` is and passes that PATH along.

</details>

## FAQ

<details>
<summary><strong>Does anyone in the call see a bot?</strong></summary>

<br>

> No. Muninn records your mic and what your Mac plays. Nothing joins the call, so tell people you're recording. The recording notice on your clipboard is there for that.

</details>

<details>
<summary><strong>What leaves my Mac?</strong></summary>

<br>

> With Ollama, nothing. With Claude: the transcript text for the summary, note excerpts for Ask, and a moment's screenshot. Audio leaves only if you turn on the cloud live transcript (Settings, off by default). See [What leaves your machine](#what-leaves-your-machine).

</details>

<details>
<summary><strong>What if the summary fails?</strong></summary>

<br>

> The note is still written with the full transcript and the error. Use "Rerun summary" on the note.

</details>

<details>
<summary><strong>Which languages?</strong></summary>

<br>

> Built and tested on Serbian and English, including calls that switch between them. Serbian output is ekavian, Latin script. Other languages depend on Whisper.

</details>

<details>
<summary><strong>Does it run on Intel or Windows?</strong></summary>

<br>

> Apple Silicon Macs only (macOS 14.6+). There is no Intel build. Windows 10/11 x64 is a beta that has not been tried on a real PC yet, see [Windows (beta)](#windows-beta).

</details>

## Troubleshooting

- **The Others meter stays flat when nothing plays.** Normal: macOS sends no system audio when nothing is playing.
- **Your lines repeat what the others said.** Speaker bleed into the mic without headphones. Muninn gates it, but headphones are cleaner.
- **Your voice (Me) is too quiet.** Check the `Mic:` line in the Saved report.
- **Model download fails.** Retry; the partial file is removed.
- **Debugging a launch.** `open -n --stderr /tmp/muninn.err /Applications/Muninn.app`, then read `/tmp/muninn.err`. Launch from your own Terminal, not from a sandboxed tool.

## Project layout

```
src-tauri/src/
  capture/         mic (cpal) + system audio (tap.rs: global Core Audio tap via objc2-core-audio),
                   shared clock, streaming WAV writers
  transcribe.rs    whisper-rs per track, VAD, junk filters, merge
  voices.rs        sherpa-onnx voice split (Osoba N = person N)
  huginn.rs        summaries, rerun, suggestions, Ask, templates (Claude + Ollama)
  live/            live transcript: local Whisper windows, opt-in Speechmatics stream, Huginn chat
  pipeline.rs      Stop → transcribe → summarize → note, reprocess
  notes.rs         note contract: frontmatter, sections, atomic writes, write-back
  index.rs         SQLite FTS5 index; queries.rs: search, commitments, digest
  detect.rs        call detection; calendar.rs: EventKit; brief.rs: pre-meeting brief
  entities.rs, map.rs   Huginn's per-note extraction (own tables, keyed by content hash) and the map
  reminders.rs     Apple Reminders, one way
  moment.rs        Save moment; consent.rs: in-person consent
  *_windows.rs     Windows side: capture/tap_windows.rs (WASAPI process loopback),
                   detect_windows.rs (mic users), calendar_windows.rs + calendar_ics.rs (ICS feed),
                   moment_windows.rs; paths.rs holds the per-OS folders
  mcp.rs           MCP server (binary in bin/muninn-mcp.rs)
  models.rs        model download with SHA-256
src/               React UI: popover, meetings (notes, Ask, Brief, Map), notepad, Huginn chat,
                   commitments, digest, onboarding, settings
design/            visual spec (reference only, not shipped)
```

Commands are typed end to end with `tauri-specta`; `src/bindings.ts` is generated.

## Design notes

Decisions that are not obvious from the code. The longer write-ups, with the measurements, are in [`tasks/lessons.md`](tasks/lessons.md).

- **Own Core Audio tap, not a loopback device.** A global process tap follows your output, so switching to AirPods mid-call keeps recording. cpal's loopback is device-bound and treats headsets as microphones (L1).
- **Whisper is gated, not trusted.** On silence or quiet murmur Whisper invents text and loops. Each track is gated against its own speech level and the output is filtered whole-sentence (L12 to L15, L22).
- **No local streaming.** Measured: every Whisper call costs about 1.2 s whatever the audio length, so true streaming is not possible on this hardware. The live view cuts windows at pauses instead; the cloud option exists because of that number (L18).
- **Thresholds are tuned on real calls.** On one 41-minute call the voice-split clustering threshold gave 9 voices at 0.5 and 5 (the right number) at 0.55, so that is the value, measured and not guessed (L16).
- **AI-derived data lives outside the schema.** Paid extraction results are keyed by content hash, so an index rebuild never makes you pay for them twice (L26).

## Development

```sh
pnpm tauri dev           # dev build (permissions are flaky here, test from the signed bundle)
./scripts/check.sh       # cargo clippy -D warnings + tsc --noEmit
cd src-tauri && cargo test
```

The original spec is [`BRIEF.md`](BRIEF.md) and [`BRIEF2.md`](BRIEF2.md) (the note format contract). Build lessons are in [`tasks/lessons.md`](tasks/lessons.md). See [CONTRIBUTING.md](CONTRIBUTING.md) before opening a PR.

## Status

Version 0.1. A personal tool that one person has used on real calls since November 2026. Be clear about what that means:

- **Tried on real calls:** recording, local transcription, the summary, commitments, Ask, voice split.
- **Unit-tested, few real calls so far:** live transcript (local and cloud), Huginn chat and Auto, the map, Reminders, onboarding.
- **Not tried on real hardware:** the Windows port. It compiles and its tests pass on Windows CI.
- **Not available:** a signed or notarized build, an Intel Mac build, an auto-updater. Build it yourself.
- **Language:** tuned for Serbian and English. Notes of English calls use English headings and labels, Serbian calls the Serbian set, and Language Auto writes Serbian for now (see [Reading a note](#reading-a-note)). Other languages depend on Whisper and are not tested.

Bug reports with the `Mic:` line from the Saved report and your OS version are the most useful thing you can send. For security issues see [SECURITY.md](SECURITY.md).

## License

[Apache-2.0](LICENSE). Third-party notes and model licenses are in [NOTICE](NOTICE).

## Credits

[whisper.cpp](https://github.com/ggml-org/whisper.cpp) and [whisper-rs](https://crates.io/crates/whisper-rs), [sherpa-onnx](https://github.com/k2-fsa/sherpa-onnx), [Tauri](https://tauri.app), [cpal](https://github.com/RustAudio/cpal), [objc2](https://github.com/madsmtm/objc2), [wasapi-rs](https://github.com/HEnquist/wasapi-rs), [rrule](https://crates.io/crates/rrule). The tap approach owes a lot to [AudioCap](https://github.com/insidegui/AudioCap) and Apple's Core Audio tap documentation.

Made by Đorđe Marković · GrowthQ Lab · djordje@growthqlab.com
