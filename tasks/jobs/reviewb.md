Budget: 5

# Review B: app shell, commands, settings UI, frontend, security
Follow tasks/jobs/_review.md. Report: tasks/reviews/reviewb.md.
Area: `src-tauri/src/{lib,commands,state,error,tray}.rs` and every other Rust file in `src-tauri/src/` NOT covered by review A (capture, models, transcribe, notes, summarize, pipeline, settings), plus all of `src/` (React), `src-tauri/tauri.conf.json`, `src-tauri/Info.plist`, `src-tauri/capabilities/**`. Pay special attention to: Tauri command surface and capabilities (what can the webview do?), the global shortcut and notifications code, how the meetings list and note view read files (path handling, huge folders, symlinks), settings persistence, opener/obsidian URL building, and whether any secret can reach logs, events or the webview.
