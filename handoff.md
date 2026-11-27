# Handoff (2026-11-27, late)

## Where we left off
Branch `claude/muninn-completion-status-69017c` (worktree) = main (M0-M25) + M26-M29, all committed, nothing pushed, not merged:
- M26 name a voice in a note ("Osoba 3" -> "Nevena") + per-call voice fingerprints + Settings "Remembered voices" (2e4eda1; hand fix: inflected names mid-line stay).
- M27 one-click name SUGGESTIONS on `Osoba N` chips (4626015). Not auto-rename: measured 2026-11-27, different people reach 0.852 cosine, so MATCH_THRESHOLD 0.85 + MATCH_MARGIN 0.05 (table in voices.rs).
- M28 people table, named action owners (`Nevena:` -> owner person), People page in Meetings (5f4ead3). Index schema 2: rebuilds itself on first start.
- M29 Add to Reminders for open `Ja:` actions, deduped in `<app data>/reminders.json` (a46dcf9).
check.sh OK, 606 tests. Job cost M26-M29 $8.29 (ledger $62.20 of $90).

## Not verified (needs the signed app)
Every new UI (chips, suggestions, Settings lists, People page, Who filter, Reminders buttons), the Reminders permission dialog under the hardened runtime (if no dialog: check entitlements.plist first), a real reminder with a due date, fingerprints on a new call.

## Next session: start here
1. Build the signed release from this branch, swap it into /Applications (L3), and walk the new screens. Name the voices on the 19:57 note: that note has no fingerprint file, so Reprocess it first if "Remember this voice" is missing.
2. After 2-3 more calls, rerun the real-WAV test with known names and revisit the threshold (it stays a hint).
3. Merge this branch into main after the walk-through.
4. Follow-ups in LOG.md: move Brief (M23) onto the people table; ticking a reminder does not tick the note.
