# Windows PC test plan (all port jobs, 2026-11-30)

Everything below compiles on Windows CI (clippy -D warnings, tests built) but has never run on a real
Windows machine. A VM on Apple Silicon is not enough for audio and detection. Report pass/fail per step;
on a fail, the exact text, a screenshot, and the console output if there is one.

## 0. Get the installer and install (Windows 10 2004+ or 11, x64)
1. On GitHub: repo > Releases > "Windows beta (untested)" (tag `windows-beta`) > download
   `Muninn_0.1.0_x64-setup.exe`. A new build replaces it; Actions > windows-check > "Run workflow" on
   `main` makes a fresh one. No build tools needed on the test PC. (To build it yourself instead:
   Rust MSVC, VS Build Tools C++, CMake, LLVM, Node 22, pnpm 12; set
   `$env:CMAKE_POLICY_DEFAULT_CMP0091="NEW"; $env:CMAKE_MSVC_RUNTIME_LIBRARY="MultiThreaded"`; then
   `pnpm install` and `pnpm tauri build`.)
2. Unsigned, so SmartScreen warns: "More info" > "Run anyway". The installer fetches WebView2 if missing.
3. What the tester needs: their own Claude API key (console.anthropic.com) for summaries, OR Ollama
   running locally (Settings > summary engine) for no key at all. Transcription is local (Whisper, free).
   Optional: a Google/Outlook secret ICS address for the calendar tests.
4. Install and start. Pass: tray icon appears; clicking it opens the popover ABOVE the icon (bottom
   taskbar), inside the screen.
5. Settings: your name, paste the Claude API key (or pick Ollama), download the Whisper model (and the voice model if used).
   Pass: key shows "Stored in Windows Credential Manager"; downloads finish.

## 1. Recording and system audio (win4)
| # | Do | Pass |
|---|---|---|
| 1.1 | Start a meeting recording, play a YouTube video in Edge or Chrome 30 s, stop | The note is made; the "them" WAV in `%USERPROFILE%\Meetings\raw` has the video at normal pitch/speed, about the same length as the "me" WAV |
| 1.2 | Record 60 s: 10 s silence, 20 s video, 20 s pause, 10 s video | WAV about 60 s; audio at 10-30 s and 50-60 s, silence elsewhere |
| 1.3 | Teams/Zoom/Meet call with a headset, 3+ min | Far end in "them", your voice in "me", Muninn's own sounds not in "them"; the note has both sides |
| 1.4 | Switch output device mid-recording (speakers to headset/Bluetooth and back) | "them" keeps recording with at most a short gap; both WAVs end at the same length |
| 1.5 | Play a sharp click from the speakers so the mic hears it; record 5 min | Click in "me" and "them" within ~30 ms at the start AND at the end (no drift) |
| 1.6 | Turn on watch mode with audio playing, then start a meeting | No error; watch buffer fills |
| 1.7 | Start/stop 5 times quickly; then kill the app mid-recording | No hang on Stop; WAVs readable; no stuck process in Task Manager |

## 2. Meeting detection (win5)
Run the 12 steps in `tasks/jobs/win5-test-plan.md` (Zoom, new Teams, Meet in Chrome and Edge, Slack,
a non-default headset mic, Muninn's own recording never prompting, Discord/Webex, short mic tests).

## 3. Calendar from an ICS feed (win6)
| # | Do | Pass |
|---|---|---|
| 3.1 | Google Calendar > Settings > your calendar > "Secret address in iCal format"; paste it in Muninn Settings > Calendar | "Feed connected"; the address is never shown again |
| 3.2 | Same with an Outlook "Publish calendar" ICS link (if you use Outlook) | Same |
| 3.3 | A recurring meeting (weekly) in the next hour, one instance moved, one cancelled | The pre-meeting brief shows the right meeting at the right local time; the cancelled one never shows |
| 3.4 | Record during a calendar meeting with attendees | Invitee names land in the note's people; you are left out on Google (Outlook may list you) |
| 3.5 | Turn off Wi-Fi for 10 min | No error for the first hour (last good copy); Remove button clears the feed |

## 4. Clipboard, Recycle Bin, Explorer (win3, win8)
| # | Do | Pass |
|---|---|---|
| 4.1 | Start a recording with the recording notice on | Notification says "(Ctrl+V)"; Ctrl+V pastes the notice, č/ć/š intact |
| 4.2 | Delete a note from the meetings window | It goes to the Recycle Bin (restore works); no console window flashes |
| 4.3 | "Show in Explorer" on a note | Explorer opens with the note selected |
| 4.4 | Note with a name containing spaces, quotes or `;` | Delete and Show in Explorer still work |

## 5. Moments (win9)
| # | Do | Pass |
|---|---|---|
| 5.1 | During watch mode, press the moment shortcut in Chrome, Edge, Firefox | Note title = tab title without the browser name; PNG of only that window in `Moments/`; URL empty |
| 5.2 | Same in Zoom/Teams, VS Code, Notepad, a password manager | Title = app name; NO picture (browsers only, as on the Mac) |
| 5.3 | 150% scaling; a second monitor left of the primary; mixed DPI | PNG matches the window exactly (not shifted or cropped) |
| 5.4 | Minimized window or locked screen | Moment saves without a picture, no error |
| 5.5 | Throughout | No PowerShell window ever flashes; no "Screen Recording" row or notice |

## 6. UI wording and keys (win8)
| # | Do | Pass |
|---|---|---|
| 6.1 | Look through Settings, popover, meetings window, notepad | Ctrl (not ⌘), "this computer", Recycle Bin, Explorer, "tray popover", "Windows light or dark mode" |
| 6.2 | Record a new shortcut in Settings with Ctrl+Shift+K | Shown as `Ctrl+Shift+K`; works globally |
| 6.3 | Ctrl+F in the meetings window; Ctrl+1/2/3 and Ctrl+M in the live notepad | Each works |

## 7. Also check
- Autostart at login (Settings), notifications appear (an unsigned build may need the app installed,
  not run from `target/`), dark mode follows Windows, the MCP binary (`muninn-mcp.exe`) answers Claude
  Desktop if you use it.
- Not ported: the vir hook (off on Windows), browser tab URLs in moments, Whisper GPU (CPU only for now:
  note how long a 30-minute call takes to transcribe).
