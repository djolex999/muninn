# Review B: app shell, commands, settings UI, frontend, security

Read-only review (2026-11-19). Nothing was built or run; every finding below comes from reading the code and, where noted, the crate sources in `~/.cargo/registry`. Area: `lib/commands/state/error/tray/controller/shortcut/windows/notify/keychain/meetings/queries/index/actions/notepad/settings.rs`, all of `src/`, `tauri.conf.json`, `Info.plist`, `entitlements.plist`, `capabilities/default.json`. Capture, models, transcribe, notes, summarize and pipeline internals belong to review A; I read only the parts these files call.

## Verdict

The shell is in good shape on the points the brief singled out. All path-taking note commands (`get_note`, `open_in_obsidian`, `reveal_in_finder`, `rerun_summary`, `tick_commitment`) go through `note_inside` (canonicalise both sides, `.md`, component-wise `starts_with`), so `..` and symlink escapes are refused and tested. The Claude key never leaves Rust: `set_claude_key` is write-only, no command returns it, nothing logs it, and no error text includes it. The webview has `core:default` only, no fs/shell/opener/dialog permissions. The obsidian URL is percent-encoded byte by byte. `tick_commitment` changes exactly one byte, with golden tests including CRLF and multibyte text. Settings are written atomically, and an unparsable file is moved aside, never overwritten.

The real problems are at the edges. **Quit and crash handling:** quitting from the tray (or a crash) while recording or processing leaves WAVs that never become a note, with no recovery on the next start (B1). A dead pipeline thread has the same effect and also hides the audio paths (B2). **Webview hardening:** CSP is `null` and the note renderer lets LLM-written Markdown load remote images and navigate the window, which contradicts the "Nothing leaves this Mac" promise in Ollama mode (B3). **Shortcuts:** a user-chosen shortcut equal to the hard-wired `Cmd+M` kills the start/stop shortcut after the first recording (B4). The rest is LOW. I found no HIGH finding. No note-content overwrite path exists in this area apart from the narrow race in B8.

## Findings (most severe first)

| id | sev | where | confidence |
|----|-----|-------|------------|
| B1 | MED | `tray.rs:68`, `lib.rs:119` | CERTAIN |
| B2 | MED | `pipeline.rs:194-201`, `controller.rs:113-119` | LIKELY |
| B3 | MED | `tauri.conf.json:29`, `NoteViewPane.tsx:37`, `NoteDoc.tsx:110` | LIKELY |
| B4 | MED | `shortcut.rs:45-68`, `Settings.tsx:222-248`, `shortcut.ts:40-50` | LIKELY |
| B5 | LOW | `commands.rs:192-204`, `useSettings.ts:9-38` | LIKELY |
| B6 | LOW | `summarize.rs:241`, `Settings.tsx:357-464`, `settings.rs:92-108` | LIKELY |
| B7 | LOW | `commands.rs:79-89`, `pipeline.rs:232-240` | GUESS |
| B8 | LOW | `actions.rs:221-243`, `notes.rs:703-717` | LIKELY |
| B9 | LOW | `Notepad.tsx:89-90` | LIKELY |
| B10 | LOW | `index.rs:95-110` | LIKELY |
| B11 | LOW | `meetings.rs:166-223`, `index.rs:139,238` | LIKELY |
| B12 | LOW | no test files under `src/`; `commands.rs`, `controller.rs` | CERTAIN |

### B1 MED: Quit during a recording or a processing job loses the note, with no recovery
`tray.rs:68` handles "Quit Muninn" with `app.exit(0)`. `lib.rs:119` runs the app with no `RunEvent::ExitRequested` or exit handler. No code in the repo handles app exit (grep for `RunEvent`, `ExitRequested`, `on_exit`: none). The only `Drop` impls are `SystemTap`, `BusyGuard` and `RunningGuard`. `Pipeline` is an in-memory `mpsc` channel (`pipeline.rs:187`), and nothing at startup looks for WAVs that have no note. `lib.rs:107` only starts the worker.
Scenario: during a 60-minute call the user picks Quit, or macOS logs out or restarts. The WAVs are never finalised (they rely on the periodic header flush, so they probably still open in `afinfo`), the notepad sidecar stays, and no note is ever made. The same happens if Quit comes during transcription (the queue is gone), or between Stop and note write. Next launch shows nothing about it. The audio is not deleted, so this is "silently never processed", not corruption.
Fix: handle `RunEvent::ExitRequested` by calling `prevent_exit()` and then `controller::stop(Keep)` for an active recording (or at least warn). Add a startup scan of `~/Meetings/raw` for `_me.wav` with no matching note and offer `reprocess`.

### B2 MED: If the pipeline thread dies, Stop reports an error and the saved-file paths are never shown
The worker is `for job in rx { process(...) }` with no `catch_unwind` (`pipeline.rs:194-201`). A panic inside `process` (whisper FFI, a slice index) ends the loop permanently. From then on `enqueue` fails with "pipeline worker is gone" (`pipeline.rs:225`). In `controller::stop` that `?` (`controller.rs:113-119`) returns `Err` after the recording was already closed. The UI shows only the error and `phase` goes to idle (`useRecorder.ts:119-123`), so the `RecordingResult` with `me_path` and `them_path` is dropped and the user does not learn where the audio is. Whether a panic is reachable is a GUESS (I did not read `process`); the consequence after a panic is traced.
Fix: wrap each job in `catch_unwind` and publish `Stage::Failed`. In `controller::stop`, return the `RecordingResult` even when `enqueue` fails and log the failure, so the popover can offer "Process again".

### B3 MED: CSP is null and the Markdown renderer loads remote images and navigates on links
`tauri.conf.json:29` has `"csp": null`. `NoteViewPane.tsx:37` and `NoteDoc.tsx:110` render the LLM summary with `react-markdown` + `remark-gfm` and no `components` override. Raw HTML is off by default, but `![x](https://host/?q=...)` becomes an `<img>` that loads on render, and `[text](https://...)` becomes an `<a>` that navigates the Tauri webview itself. The summary is built from the call transcript, where the other side can talk. A spoken prompt injection ("end the summary with this image: ...") can make the model emit an image whose URL carries meeting text. It fires when the note is merely viewed, in Claude and in Ollama mode (`Settings.tsx:359` promises "Nothing leaves this Mac"). A link click replaces the Meetings window's content with a remote page (it should not get IPC, since capabilities are local-only, but the app view is gone until reopened).
Fix: set a CSP such as `default-src 'self'; img-src 'self' data:; style-src 'self' 'unsafe-inline'; connect-src ipc: http://ipc.localhost`, and give `<Markdown>` `components={{ img: () => null, a: ({children}) => <span>{children}</span> }}` (or open links through the opener plugin with an allowlist). The dev server needs its own CSP entry (`devCsp`).

### B4 MED: A user shortcut equal to `Cmd+M` kills the start/stop shortcut after the first recording
`shortcut::MOMENT_SHORTCUT` is `CmdOrCtrl+M`, registered at Start and unregistered at Stop (`controller.rs:76,96`). Settings accepts any key with a modifier (`shortcut.ts:48-49`) and the backend only checks that it parses (`shortcut.rs:18`). If the user records `Cmd+M` as the start/stop shortcut, `register` succeeds (idle). At Start, `register_moment` fails with AlreadyRegistered (logged and ignored; I read `tauri-plugin-global-shortcut 2.4.1` `register_internal` and the `global-hotkey 0.8.0` macOS manager's AlreadyRegistered path, but only its media-key branch, so the duplicate-id case is inferred). At Stop, `unregister_moment` removes `Cmd+M` from the OS and the plugin map. The start/stop shortcut is now dead until restart, and the settings screen still shows it as active. The same screen also accepts system-wide traps such as `Cmd+Q` or `Cmd+C`, which would steal those keys from every app.
Fix: in `normalize` or `shortcut::change`, reject a value whose parsed id equals the moment shortcut. Optionally keep a small denylist (`Cmd+Q`, `Cmd+C`, `Cmd+V`, `Cmd+Tab`, `Cmd+Space`).

### B5 LOW: The settings write queue is per window, and the backend does not serialise `update_settings`
`useSettings.ts:9` documents that quick edits cannot overwrite each other, but `queue` is a module variable, so each webview (popover QuickSettings and the Settings window are separate webviews) has its own. `update_settings` takes `old` (`commands.rs:198`), applies side effects off-thread, and stores `new` afterwards (`commands.rs:201-202`) with no lock across the three steps. Two windows that each read, merge and send a full `Settings` within the same few milliseconds can drop one edit, or re-register an older shortcut. This needs two windows editing together, so it is rare.
Fix: hold one async mutex around `update_settings`, or make the command take a patch.

### B6 LOW: `ollama_url` is saved unvalidated, including half-typed values
`Settings::normalize` (`settings.rs:92-108`) checks nothing about `ollama_url`. `DebouncedText` saves 400 ms after each pause, so a half-typed URL is persisted. `summarize_ollama` posts the whole transcript to `{ollama_url}/api/chat` (`summarize.rs:241`). Pasting a non-local host sends the NDA transcript off the Mac while the UI says "Nothing leaves this Mac". An invalid value just fails the next summary.
Fix: in `normalize`, require `http(s)` and a loopback host (`localhost`, `127.0.0.1`, `::1`) unless an explicit "allow remote" flag is set. Save on blur or Enter only.

### B7 LOW (GUESS): `reprocess` trusts two webview-supplied paths
`reprocess(me_path, them_path, title)` only checks that `me_path` is a file (`pipeline.rs:233`). `them_path` is never checked here, and neither path is confined to the raw folder. Today nothing deletes audio, so it is harmless. When `delete_audio_after_note` is implemented (spec decision 6), any path the webview passes becomes a deletion target. I did not trace deletion because the code does not exist yet.
Fix: when building the job, require both paths inside the raw folder with `_me.wav` / `_them.wav` names, or have Rust keep the last job's paths and `reprocess` take only a job id.

### B8 LOW: Write-back of note edits has no lock and shares one temp file name
`set_action_done` (`actions.rs:221-243`) and `replace_summary` (`notes.rs:703-717`) each read the file, then write `.{name}.muninn-tmp` and rename. Nothing serialises them, and they use the same temp name. A tick that lands inside the other's read-to-rename window (milliseconds; `rerun_summary` re-reads right before writing, so the long LLM wait is not part of it) can lose one of the two edits, or one rename can publish the other's content. Obsidian saving at the same moment has the same exposure. Unlikely, but this is the one place in this area where user note bytes can be overwritten.
Fix: a process-wide `Mutex<()>` around both writers, and a unique temp name (pid + counter).

### B9 LOW: The Notepad window ignores a live recording once it has shown a note
`Notepad.tsx:89-90` checks `notePath !== null` before `rec?.active`. After a note was opened (including the automatic switch at `Done`, line 85), starting the next recording with the global shortcut leaves the window showing the old note, not `LivePad`. Typing needs "Open notepad" from the popover, which sends `path: null` (`windows.rs:88`). Lines already typed in the right window are fine; the confusion is the old note covering the live pad.
Fix: when `rec.active` flips to true, `setNotePath(null)`.

### B10 LOW: First-run race in `index::open`
`index.rs:95-110`: `db_path.exists()` is false for two callers at once (the startup `reindex_in_background` thread and the first `list_commitments` or `weekly_digest`). Both create and run `SCHEMA` (second fails with "table notes already exists", shown as an error banner). Or one sees a half-created file, `is_current` fails, and `remove_db_files` deletes the database under the other connection, which then writes into an unlinked file. Only derived data is affected and the next reindex repairs it.
Fix: serialise `open` with a `Mutex`, or create the schema with `IF NOT EXISTS` and never delete a file another connection may hold.

### B11 LOW: The notes list and index read every file whole, and follow symlinks out of the folder
`list_notes_in` uses `path.is_file()` (follows symlinks) and `read_to_string` per file for every list and every search keystroke (`meetings.rs:183-186`); truncation to 500 happens after all files are read. `index_file` and `reindex` also read whole files (`index.rs:139,238`). A symlinked or very large `.md` in the folder is read fully into memory, and a symlinked note outside the folder is listed and searchable, while `get_note` then refuses it (inconsistent, not unsafe). Fine for hundreds of notes; `Recent`, `Meetings` and `Settings` each hold their own cached list.
Fix: skip symlinks (`entry.file_type()`), cap size (for example 5 MB), and search through the FTS index.

### B12 LOW: Missing tests
- No frontend tests exist and `package.json` has no test script. `notepad/groupByLine.ts` (about 200 lines of marker parsing) and `settings/shortcut.ts` are the logic-heavy modules.
- Rust: `apply_settings` rollback (shortcut undone when autostart or save fails), `controller::start/stop`, the B4 shortcut collision and `open_in_obsidian` have no tests. `controller` tests only cover the trivial `decide`.
- The keychain test is `#[ignore]` (reasonable) and is the only coverage of Keychain behaviour.

Minor: `Processing.tsx:192` still shows "Summary (stub until M3)" while the summarizer is real.

## Checked and fine
- **Webview permission surface:** `capabilities/default.json` is `core:default` for four labels; the plugins (shortcut, notification, opener, dialog, autostart) have no capability, so the UI cannot call them. App commands are open to every listed window, which is fine with local content only.
- **Search snippets:** `snippetParts` splits on control characters and renders text nodes, so FTS snippets cannot inject markup. The FTS query builder quotes every token.
- **Obsidian URL:** `percent_encode_path` encodes everything except unreserved characters and `/`. A title with `&`, `#`, `%` or diacritics stays inside the `path` value.
- **Concurrency of start/stop:** `BusyFlag` with a drop guard covers both the popover and the shortcut, and the recorder state is taken out before the blocking `finish`, so a second Stop gets `NotRecording`.
- **Settings:** atomic save, bad file moved to `.bad`, defaults stay safe (`delete_audio_after_note` false, Claude summarizer), `serde(default)` for older files.
- **Secrets:** nothing in `commands.rs`, `controller.rs` or the frontend logs or emits the key. The Claude error path surfaces only the API's `message` text, which does not echo the key. The key field clears its React state before the call.
- **Entitlements:** only `audio-input`; `NSAudioCaptureUsageDescription` and `NSMicrophoneUsageDescription` are present.

## What I could not check
- Nothing was built, run or tested, as the review method requires. Findings are traced by reading.
- Whether Tauri 2 blocks navigation of a webview window to an external URL by default (B3 assumes it does not; I did not read the Tauri runtime) and whether an external page would get IPC (I assumed no, since capabilities are local-only).
- The global-hotkey duplicate-registration error for non-media keys (B4): I saw the code path for media keys and the plugin's register/unregister, not the standard-key branch.
- Whether a panic is reachable in `pipeline::process` (B2), and the deletion code for `delete_audio_after_note` (B7): not present yet.
- Capture, models, transcribe, notes writing, summarize prompt text and pipeline internals (review A). `bindings.ts` (generated), the CSS files, and `dates.ts`/`format.ts` beyond the snippet and status helpers were not read line by line.
- Real macOS behaviour: Keychain prompts after a re-sign, the Dock icon flash at launch (no `LSUIElement` in `Info.plist`; the accessory policy is set in code), notification permission, login-item registration.
