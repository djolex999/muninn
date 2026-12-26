# "Who was that?" Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** A card in the note plays each unnamed voice and names it with one click.

**Architecture:** `voice_cards.rs` works out which voices to ask about and cuts clips from the note's own transcript times and the raw WAV. Naming goes through the existing `rename_voice`, which learns to merge. The pipeline puts names back before a reprocessed note replaces the old one.

**Tech Stack:** Rust (hound, serde, tauri-specta), React + TanStack Query, Web Audio. No new dependency.

**Spec:** `docs/superpowers/specs/2026-12-26-who-was-that-design.md`

## Global Constraints

- Ask only about voices with a fingerprint and at least 40 words; a clip is a line of 5+ words and 3+ s, at most 6 s, best three.
- Nothing is renamed without a click. No clip while anything records.
- Voiceprints stay in the app data folder. No new network call.
- The Mac's checks: `scripts/check.sh`, `cargo test`; `src/bindings.ts` comes from `cargo test export_bindings`.

## Review Focus

- A voice named like the user in an English note ("Me"): refused, never merged into the user. Task 2.
- Two voices with one name, then renamed again: both follow. Task 2.
- A Reprocess that swaps voice numbers: names follow the voice, not the number; remembered samples too. Task 3.
- The last line of a call and a clip past the WAV's end: shorter clip, no error. Task 1.
- A note renamed, moved or with its audio deleted: the card still names, without Play. Task 1.

### Task 1: Cards and clips

**Files:** create `src-tauri/src/voice_cards.rs`; modify `voice_store.rs`, `lib.rs`.

**Produces:** `voice_cards(note_path) -> VoiceCards { cards: Vec<VoiceCard>, known: Vec<String>, no_audio: Option<String> }`, `VoiceCard { label, seconds, clips: Vec<String> (quotes), suggestions }`, `voice_clip(note_path, label, n: u32) -> String` (base64 WAV), `skip_voices(note_path, labels: Vec<String>)`; `NoteVoice.skipped: bool`.

- [ ] Tests: `only_unnamed_voices_with_enough_words_are_asked_about_most_talkative_first`, `clips_are_the_longest_lines_capped_at_six_seconds`, `a_clip_past_the_end_of_the_recording_is_shorter_not_an_error`, `person_and_osoba_labels_give_the_same_cards`, `suggestions_come_from_the_voice_then_the_summary_then_a_lone_guest`, `an_old_sidecar_without_skipped_loads`.
- [ ] Implement, run `cargo test voice`, commit.

### Task 2: Merge, and English notes

**Files:** modify `notes.rs`, `voice_store.rs`, `commands.rs`.

**Produces:** `rename_voice(path, from, to, merge: bool, huginn_dir)`; `voice_store::relabel` returns `Vec<(u8, Vec<f32>)>`, every voice with that label; `voice_rename_info` answers with the note's own labels.

- [ ] Tests: `a_second_voice_of_one_person_merges_only_when_asked`, `me_and_them_are_reserved_too`, `relabel_moves_every_voice_with_that_name`, `by_label_finds_person_n`.
- [ ] Implement, run, commit.

### Task 3: Names survive a Reprocess

**Files:** modify `voice_store.rs`, `notes.rs`, `pipeline.rs`.

**Produces:** `voice_store::carry(old: &NoteVoices, new: &BTreeMap<u8, Vec<f32>>) -> Vec<Carried { from: u8, to: u8, label: Option<String>, skipped: bool }>`; `Store::renumber(note_id, &[(u8, u8, Vec<f32>)])`; `notes::rename_voices_in_file(path, &[(String, String)])`. `SAME_CALL_MIN_COSINE` measured with an ignored test on two real calls.

- [ ] Tests: `names_follow_the_voice_when_numbers_swap`, `an_uncertain_voice_gets_no_name`, `remembered_samples_move_with_the_new_number`, `a_reprocess_puts_the_names_back_before_ticks_are_carried`.
- [ ] Implement, measure, run, commit.

### Task 4: The card

**Files:** create `src/meetings/VoiceCard.tsx`; modify `NoteViewPane.tsx`, `meetings.css`, `src/popover/Processing.tsx`.

- [ ] One voice at a time: Play / Another clip, quote, field with `known` as completions, suggestion buttons, remember (on), Skip, Save, × for the rest. A name already in the note asks before merging. Play is off while recording.
- [ ] `Processing.tsx`: "N voices to name" on "Note ready".
- [ ] Check in a browser with test data, then in the signed app. Commit.

### Task 5: Finish

- [ ] `scripts/check.sh`, `cargo test`, `reviewer` agent on the diff, README line, signed build.
