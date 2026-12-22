# Audit fixes (2026-12-22)

Three findings from an audit of PR #18, fixed on `claude/audit-fixes`.

1. **Broken letters and chopped words** (`transcribe.rs`, `split_at_gaps`). Lines were cut at pauses between any two Whisper tokens. A token can be part of a word, or half of a letter (đ, š, č), so notes got "tako\ufffd\ufffde" and "inform / acija". Tokens are now joined as bytes and a line ends only before a token that starts a new word (leading space).
2. **In-person audio without a yes** (`consent.rs`, `controller.rs`). A macOS quit kept the file; it is now deleted, as on Stop.
3. **People by first name** (`live/ask.rs`). Only invited people with a full name open past notes for live Huginn.

4. **Brief in live calls** (`brief.rs`). Live Huginn gets past notes only by title or by an attendee's full name in the note's people. The brief you read yourself is unchanged. Names in the event title (yours, a guest's, an email-only guest's) do not count as a title match.
5. **Awaiting-consent marker** (`consent.rs`). An in-person recording is marked in `<app data>/awaiting-consent` until a yes; audio still marked at the next launch is deleted (covers a quit during Stop, a crash, power loss). The marker stays until the track, the sidecar and the consent clip are all gone.

Checks: `scripts/check.sh` OK, `cargo test` 905 passed, 19 ignored. One real 11-minute track: 11 broken characters before, 0 after.

Known limit: a title match is one shared significant word, so two clients' notes both called "Ponuda" still match.
