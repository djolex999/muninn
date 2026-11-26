# Handoff (2026-11-26, afternoon)

## Where we left off
Branch `claude/muninn-realtime-transcription-7f703d` (worktree) now holds everything: live colleague (local live transcript, ⌘⇧J Huginn, opt-in Speechmatics cloud with one local fallback), meeting map, Settings in the Meetings nav, notepad that stays on top during a Meeting/In-person recording (846fe7b), plus three merged branches: claude/reverent-swanson-fe38d5 (Huginn picks the template, 16000-token cap, language kept), claude/template-alignment-2e7ec2, claude/peaceful-cori-cb8247 (quiet-mic boost, speaker-bleed removal `drop_bleed`, VAD; merge b89dc8d). 673 tests, check.sh OK. Built signed and installed in /Applications at 13:54 (backup of the previous app: ~/Applications-backup/Muninn-20261126-1354.app). Nothing pushed or merged to main.

## In flight
- Nothing half-built. Untested on a real call: notepad on top, cloud live transcript, the merged mic fixes.
- Four `muninn-mcp` helpers from Claude sessions still run the old binary until those sessions restart (harmless).
- Lessons renumbered in the merge: peaceful-cori's L18 is L24 here.

## Blockers
- None. Djole to do: rotate the Speechmatics key (pasted in chat) and save the new one in Settings; add Google in macOS Internet Accounts (Calendars); confirm the Speechmatics price (code uses an unconfirmed $0.80/h).

## Next session: start here
1. Ask how the 2026-11-27 interview went: live transcript lag, ⌘⇧J cards (useful vs wrong), did the notepad stay on top, note time after Stop. Read the note.
2. Reprocess the 2026-11-26 09:27 note (VAD + quiet-mic boost + bleed removal) and compare with the old one.
3. Look at the Map with real names once a calendar invite lands.
