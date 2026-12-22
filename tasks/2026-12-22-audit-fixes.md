# Audit fixes (2026-12-22)

Three findings from an audit of PR #18, fixed on `claude/audit-fixes`.

1. **Broken letters and chopped words** (`transcribe.rs`, `split_at_gaps`). Lines were cut at pauses between any two Whisper tokens. A token can be part of a word, or half of a letter (đ, š, č), so notes got "tako\ufffd\ufffde" and "inform / acija". Tokens are now joined as bytes and a line ends only before a token that starts a new word (leading space).
2. **In-person audio without a yes** (`consent.rs`, `controller.rs`). A macOS quit kept the file; it is now deleted, as on Stop.
3. **People by first name** (`live/ask.rs`). Only invited people with a full name open past notes for live Huginn.

Checks: `scripts/check.sh` OK, `cargo test` 902 passed, 19 ignored. One real 11-minute track: 11 broken characters before, 0 after.

Open: the pre-meeting brief (`brief.rs`) still matches notes by an attendee's first name, and live Huginn reads the brief's notes.
