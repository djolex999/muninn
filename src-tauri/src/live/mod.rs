//! Live transcript during a meeting recording (spec: docs/superpowers/specs/2026-11-24-live-colleague-design.md).
//! Reads the growing WAVs the recorder writes; never touches `capture/`.
// Not wired into the app until Task 5 of the plan; remove this then.
#![allow(dead_code)]

pub mod filters;
pub mod tail;
pub mod decoder;
#[cfg(test)]
mod replay;
