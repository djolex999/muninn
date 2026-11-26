# Handoff (2026-11-26, night, after the cloud live transcript shipped)

## Where we left off
Branch `claude/muninn-realtime-transcription-7f703d` (worktree) adds the "live colleague": a local live transcript drawer (P1), ⌘⇧J Huginn on demand with the brief and Add to notes (P2), and an opt-in Speechmatics cloud live transcript (about 1.3 s behind instead of 7-12 s) with one fallback to local. Local real-time streaming was measured and ruled out on this M1 Pro. Everything is committed, reviewed (Fable final reviews, all findings fixed), and the signed build is installed in /Applications (backup in ~/Applications-backup/Muninn-20261126-0222.app). 636 tests, check.sh OK. Nothing pushed or merged.

## In flight
- First real use: Djole's interview on 2026-11-27 morning. Nothing has been tried on a real call yet (P1, P2 or cloud).
- Speechmatics price in code is $0.80/h, unconfirmed.

- Meeting map (Meetings → Map) built on this branch: people from calendar invites + renamed voices. The index schema went to v2; the first start of the new build rebuilds the index and drops Vir's retry queue once (documented risk in vir_store.rs). Check the map by eye after the interview.

## Blockers
- None. Djole to do: rotate the Speechmatics key (it was pasted in chat), save the new one in Settings, pick the live source, fix the recording notice text if cloud is on.

## Next session: start here
1. Ask how the interview went: drawer lag, ⌘⇧J cards (useful vs wrong, latency), any fallback notice, note ready time after Stop. Read the note.
2. Then tasks/todo.md "Live colleague + cloud": price confirmation, key rotation, event-triggered Huginn spec (only if ⌘⇧J proved useful), merge decision for this branch.
