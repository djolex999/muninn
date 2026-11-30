# win5 manual test plan: meeting detection on a real Windows PC

Setup: Windows 10 2004+ or 11, Muninn installed from the NSIS bundle, Settings > "Ask when a meeting
starts" on, no recording running. "Prompt" = the "Snimam?" window. Detection polls every 3 s and
needs about 10 s of an unbroken hold, so wait 15 s before calling a step failed.

First, the raw list: `cargo test --manifest-path src-tauri/Cargo.toml -- --ignored read_mic_users_smoke --nocapture`
prints `MicUser { bundle_id, pid }` for every app with a running capture stream. Run it during each
step below when something does not behave; the `bundle_id` it prints is what `classify` sees.

| # | Do | Pass |
|---|---|---|
| 1 | Zoom desktop: join a test meeting (zoom.us/test) with the mic unmuted | Prompt "Zoom is using your mic." within ~15 s; smoke test shows `zoom.exe` |
| 2 | Same call, mute in Zoom | Still held (Zoom keeps the stream); no second prompt for 30 min |
| 3 | New Teams (MSIX): Meet now, mic on | Prompt "Teams is using your mic."; smoke shows `ms-teams.exe` or `ms-teams_modulehost.exe`. If it shows `msedgewebview2.exe` or another exe, the parent walk missed: note the exe and its parent chain (PowerShell: `Get-CimInstance Win32_Process -Filter "ProcessId=<pid>" | Select Name,ParentProcessId`, repeat for the parent) |
| 4 | Google Meet in Chrome, mic on | Prompt "A browser tab is using your mic."; smoke shows `chrome.exe` |
| 5 | Google Meet in Edge, mic on | Same, smoke shows `msedge.exe` |
| 6 | Slack huddle in the desktop app | Prompt "Slack is using your mic."; smoke shows `slack.exe` |
| 7 | Headset plugged in, NOT the default input (Sound settings > Input stays on the laptop mic); Zoom set to use the headset mic | Prompt as in step 1 (all capture endpoints are read, not only the default) |
| 8 | Answer the prompt with Record, let it run 30 s, stop | No prompt during the recording; none right after stop while Zoom still holds the mic (30 min snooze) |
| 9 | With no other app on the mic, start a recording from the tray (and, separately, turn Watch on) | Never a prompt; the smoke test during it shows nothing, or only entries that are not Muninn (Muninn's own pid and its WebView2 children are dropped) |
| 10 | Discord voice channel; Webex meeting | Prompt "Discord ..." / "Webex ..."; Webex is the least certain name: record the exe the smoke test shows |
| 11 | Voice Recorder or Audacity recording | No prompt (unknown app); smoke shows its exe |
| 12 | A 5-second mic test in Zoom settings, then stop | No prompt (under the ~10 s hold) |

Report back for each step: pass/fail and, on a fail, the smoke test output. Exe names that show up but
are missing from `EXE_TABLE` in src-tauri/src/detect.rs are a one-line fix each.
