# Contributing

Muninn started as one person's tool, so the bar is "small, tested, and explainable".

- **Check before a PR:** `./scripts/check.sh` (clippy with `-D warnings` and `tsc --noEmit`) and `cd src-tauri && cargo test`.
- **macOS only builds natively.** Windows code lives in `*_windows.rs`; the Mac cannot compile it, so the `windows-check` workflow (Actions > windows-check > Run workflow, or push a `windows/**` branch) is the check. Keep macOS-only code behind `cfg(target_os = "macos")`.
- **Test audio from the signed bundle,** not `pnpm tauri dev` (permissions are flaky there). See [README](README.md#why-sign-with-a-keychain-identity) and `tasks/lessons.md`.
- **The note format is a contract.** Section headings and speaker labels (`Ja`, `Oni`, `Osoba N`, `Sažetak`, `Akcije`, ...) are read by Commitments, Ask, briefs and the MCP server. Change them only with a version bump (see `BRIEF2.md`).
- **No secrets, ever.** API keys live in the Keychain. Never commit real meeting transcripts, audio or people's names in test data.
- **Dependencies carry cost.** Say why a new crate or package is needed; keep it permissively licensed.
- By contributing you agree your work is licensed under Apache-2.0.
- **Security issues:** please email djordje@growthqlab.com instead of opening a public issue.
