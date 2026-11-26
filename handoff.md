# Handoff (2026-11-26, afternoon, 14:25)

## Where we left off
Branch `claude/muninn-realtime-transcription-7f703d` (worktree) holds everything: live colleague, cloud live transcript, notepad on top, the three merged side branches (b89dc8d), and this afternoon's work. Huginn has his own chat window during a meeting (popover "Ask Huginn" / notepad "Chat"): a running conversation over the last 10 min of the live transcript, notes and brief, with a small live transcript panel and Auto (he speaks up on his own every 90 s when >= 30 new words came in, else stays quiet). Meetings > Map is now an explorable force graph of every meeting, person, company, project and topic; Huginn reads each note once (cached by content hash, survives reindex/rebuild/rename) in a background job every 10 min; the user is left out of the graph. 688 tests, check.sh OK, installed 14:22 (backup ~/Applications-backup/Muninn-20261126-1422.app). Nothing pushed or merged to main.

## In flight
- Nothing half-built. Not yet seen on a real call or by eye: Huginn chat + Auto, the graph UI.
- First real extraction run read 6 of 9 notes (91 things); the next run (or "Read new notes now") does the rest.
- No review agent has read 2fbe7c4..0035e1b (chat, Auto, graph, entities).

## Blockers
- None. Djole to do: Settings > Language to Serbian; rotate the Speechmatics key and save it in Settings; add Google in macOS Internet Accounts; confirm the Speechmatics price ($0.80/h unconfirmed).

## Next session: start here
1. Ask how Huginn chat and Auto did on a real call (useful vs noise), and how the graph looks; tune from that.
2. Optional: a review pass over 2fbe7c4..0035e1b (entities.rs, live/ask.rs chat/nudge, GraphPane.tsx).
3. Reprocess the 2026-11-26 09:27 note (VAD + quiet-mic boost + bleed removal).
