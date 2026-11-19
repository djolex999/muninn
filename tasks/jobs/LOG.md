2026-11-19 [m2a] reqwest 0.13 has no `rustls-tls` feature; the TLS feature is `rustls` (aws-lc-rs backend, built without cmake). Cargo.toml: `reqwest = { default-features = false, features = ["stream", "rustls"] }`.
2026-11-19 [m2a] sha2 0.11 / digest 0.11: `Sha256::new()`, `Digest::update`, `finalize()` works; hex-format the bytes by hand, no hex crate needed.
2026-11-19 [m2a] Cargo registry sources are readable with Read/Glob (`~/.cargo/registry/src/index.crates.io-1949cf8c6b5b557f/<crate>/`), not with ls via Bash (sandbox).
2026-11-19 [m2a] `capture::writer::tests::gap_is_padded_and_length_matches_timeline` failed once in one full `cargo test` run (output not captured), then passed 4 more times (alone, 2x --lib, 1x full). Unexplained flake; it writes to a fixed temp dir `muninn-test-<rate>-<jitter>`. Investigate if it recurs.
2026-11-19 [m2a] Progress bar follows only the turbo file: the 885 KB VAD file goes first and would make an aggregate bar jump to ~100%.
2026-11-19 [m2a] downloaded files are written with blocking std::fs inside the async command (16 KB-ish chunks); fine for one download, revisit if it ever stalls the UI.
