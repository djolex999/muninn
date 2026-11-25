//! Live transcript during a meeting recording (spec: docs/superpowers/specs/2026-11-24-live-colleague-design.md).
//! Reads the growing WAVs the recorder writes; never touches `capture/`.
// Not wired into the app until Task 5 of the plan; remove this then.
#![allow(dead_code)]

pub mod filters;
pub mod tail;
pub mod decoder;
#[cfg(test)]
mod replay;

/// P0 measurement (2026-11-24, `live_replay` on the first 20 min of the 2026-11-23 19:57 call,
/// both tracks, M1 Pro 16 GB, release build). decode/audio is total decode time for both tracks
/// over the audio length (pass mark < 0.33); "loop" = lines whose text appears 4+ times.
///
/// | model          | window          | p95 s/window | decode/audio | RSS MB | loop | prompt echo |
/// |----------------|-----------------|--------------|--------------|--------|------|-------------|
/// | turbo          | 10 s fixed      | 5.31         | 0.254        | ~1700  | 6    | 1           |
/// | turbo          | 15 s fixed      | 5.31         | 0.269        | 1669   | 0    | 1           |
/// | turbo          | 30 s fixed      | 7.92         | 0.223        | 1703   | 0    | 2           |
/// | turbo          | pause 10-30 s   | 3.17         | 0.206        | 1689   | 0    | 4 (1 after echo filter) |
/// | turbo          | pause 5-15 s    | 1.57         | 0.220        | 1703   | 4    | 13 (2 after echo filter) |
/// | turbo          | pause 7-20 s *  | 2.09         | 0.184        | 1696   | 9    | 1           |
/// | medium-q5_0    | 15 s fixed      | 2.03         | 0.139        | 964    | 0    | -           |
/// | medium-q5_0    | pause 10-30 s   | 2.10         | 0.142        | 967    | 7    | -           |
///
/// (*) with the echo filter. The remaining "loop" lines on turbo are short replies ("Hvala.",
/// "Vem.") and a YouTube-style "Top 10 ... na svijetu", not the L15 kind. medium-q5_0 is faster but
/// wrote ijekavian and split names ("I Sidora"), so turbo is the live model and no second download
/// ships. Pause-cut 5-15 s keeps the lag near 5-10 s (window + ~1.6 s decode).
pub const LIVE_MODEL: &crate::models::ModelSpec = &crate::models::TURBO;
/// Shortest live window, in 0.1 s levels (`filters::next_window`): 5 s.
pub const WINDOW_MIN: usize = 50;
/// Longest live window, in 0.1 s levels: 15 s.
pub const WINDOW_MAX: usize = 150;
