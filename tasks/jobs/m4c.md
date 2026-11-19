Budget: 5
Allow: Bash(cargo add --manifest-path src-tauri/Cargo.toml tauri-plugin-dialog:*)

# Job M4c: Settings window (core sections)

Goal: a real Settings window for the features that exist: notes folder, language, summary engine and models, Claude API key, microphone, shortcut, delete-audio, open at login, vocabulary. Run AFTER M4b.

Design: `design/Settings.dc.html`. Build ONLY these sections: Notes (folder, default language), Summary (engine Claude/Local, Claude API key, Ollama model), Recording (microphone, start/stop shortcut, delete audio after the note is saved, open at login), and the Vocabulary block from "Your voice and words". Do NOT build "Capture" (meeting detection, idea and moment shortcuts), "Voice profile" or "Integrations" (those are M8 to M12). Do not render disabled placeholders for them either. Plain CSS, tokens from `src/shared/tokens.css`, `-apple-system`.

Read first: `settings.rs` and the settings commands from M4a, `keychain.rs` and the key commands from M3, `windows.rs` and `src/meetings/` (query setup) from M4b, `main.tsx`.

## Do
- Crate (approved): `cargo add --manifest-path src-tauri/Cargo.toml tauri-plugin-dialog` (Rust side only, no JS package). Read its source for the blocking folder picker (`DialogExt`, `file().blocking_pick_folder` or the current equivalent). Command `pick_folder() -> Option<String>`, async or `spawn_blocking` so the UI thread is never blocked. Register the plugin in `lib.rs`.
- `src/settings/Settings.tsx` (+ css), replacing the M4b placeholder for label `settings`. Loads with `get_settings`, edits are saved on change through `update_settings` (debounce text fields about 400 ms), the saved settings returned by the command are the source of truth, errors shown inline next to the field with the Rust message. Use `@tanstack/react-query`, already installed in M4b.
- Notes folder: path text plus `Change…` (the picker). If the folder does not exist, show a small warning, do not create it from the UI (the pipeline creates it when writing).
- Engine switch with the two descriptions from the design. Claude key row: `Stored in Keychain` + masked `sk-ant-••••••••` when `has_claude_key()` is true, `Replace` opens a password input, saving calls `set_claude_key` and clears the field from React state immediately; a `Remove` link calls `clear_claude_key`. Never read the key back, never put it in settings.json, never log it. When Ollama is selected show the model field and the URL field (`ollama_url`).
- Microphone: a select filled from `list_input_devices` with "System default" first, refreshed when the window gains focus. A saved device that is no longer present shows as `<name> (not connected)`.
- Shortcut field: records a key combination (keydown capture in the field, needs at least one modifier, Esc cancels) and sends it as the plugin's shortcut string; shows ⌘ ⇧ M style glyphs. A registration error from `update_settings` is displayed and the previous shortcut stays shown.
- Toggles: delete audio after the note is saved (subtitle from the design; add one line that it only deletes after transcript AND summary both succeeded, and that it is off by default), open at login.
- Vocabulary: chips with remove, an input plus `Add` (Enter works), duplicates and empties ignored client side too.
- Popover: the design's quick Language and Summary toggles on the ready screen (read and write the same settings). Nothing else changes there.
- Settings, once loaded, are also what the recorder and pipeline use (M4a already wired it); do not duplicate state in React beyond the query cache.

## Tests
Rust: `pick_folder` has no logic worth testing; test any helper you add (for example shortcut display glyph mapping if done in Rust, or none). TypeScript has no test runner here and none may be added: keep logic pure and small, and rely on `pnpm tsc --noEmit` strictness. Say plainly that the UI was only type-checked.

## Done when
check.sh OK, cargo test passes, bindings regenerated. NOT verifiable unattended, list in the report and LOG.md: everything visual, the folder picker, the real Keychain write from the settings field, shortcut recording, mic list with real devices, autostart toggle.
