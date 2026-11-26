# Handoff (2026-11-26, late morning)

## Where we left off
Branch `claude/muninn-realtime-transcription-7f703d` (worktree) now has the live colleague (local live transcript, ⌘⇧J Huginn, opt-in Speechmatics cloud transcript with one local fallback), the meeting map (Meetings → Map, people from calendar invites + renamed voices, index schema v2), and Settings in the Meetings left nav. All reviewed (Fable final reviews, findings fixed) and committed; 657 tests, check.sh OK. Installed in /Applications is the build of 8622382 (backups in ~/Applications-backup/, newest Muninn-20261126-1042.app). Nothing pushed or merged.

## In flight
- Notepad "stays on top while a meeting records" (Djole said yes): not built yet. Plan: `windows::set_notepad_on_top(app, bool)` using the window's `set_always_on_top` + `set_visible_on_all_workspaces`, called when a meeting starts, when the notepad opens during a recording, and false at Stop; a small pure decision fn with a test.
- Two commits on this branch came from another session: f5f2476 (Silero VAD now really runs, port of 47eb980 from claude/peaceful-cori-cb8247: whisper-rs `full()` skipped VAD, so "Thank you." filled 4.5 min of silence on the 2026-11-26 09:27 call) and 2555443 (`MUNINN_LANG` for live_replay). The installed app does not include them.
- The index schema bump (v2) dropped Vir's retry queue once on first start (documented risk in vir_store.rs).

## Blockers
- None. Djole to do: rotate the Speechmatics key (pasted in chat) and save the new one in Settings; add Google in macOS Internet Accounts (Calendars); confirm the Speechmatics price (code uses an unconfirmed $0.80/h).

## Next session: start here
1. Build the notepad-on-top change, then rebuild and install (that build also brings f5f2476).
2. Ask how the 2026-11-26 calls went: live transcript lag, ⌘⇧J cards (useful vs wrong), the Map with real names; read the notes.
3. From the peaceful-cori line (merged 2026-11-26): Reprocess the 2026-11-26 09:27 note now that VAD runs and the quiet-mic boost and bleed removal are in; watch the next call for changed timing or line splits (VAD now on for every track). The live decoder already uses the real VAD (f5f2476).

## 2026-11-26: merged into this branch
- claude/reverent-swanson-fe38d5 (Huginn picks the template from the transcript, summary cap 16000 tokens, template block keeps the meeting's language)
- claude/template-alignment-2e7ec2 (Template selector aligned with the note buttons)
- claude/peaceful-cori-cb8247 (2f88ea1 quiet-mic boost + speaker-bleed removal; 47eb980 VAD, already ported as f5f2476; lessons renumbered: their L18 is L24 here)
