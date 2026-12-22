# Map upgrade and leftovers (2026-12-22)

Branch `claude/map-and-leftovers`, off `claude/elastic-mccarthy-5a0a06` (the installed build). Local only: not pushed, not installed.

- Merged in: PR #10 (mic fallback), PR #11 (language detection). PR #12 left out: PR #13's Answers toggle does the same.
- Map: "Same as…" merges doubles, one-meeting names hidden by default, open items and decisions per node, keyboard access, layout settles before drawing and is remembered.
- Also: trashing a note trashes its Huginn leads, `I’ll` counts as an ask, a one-word user name drops your full name from the invited, title bars follow the theme.
- Checks: `scripts/check.sh` OK, `cargo test` 899 passed, 19 ignored.
- Review findings 1-5, 7, 8 fixed (899 tests); 6 (re-read old notes) and 9 (restored duplicate) left as accepted.
