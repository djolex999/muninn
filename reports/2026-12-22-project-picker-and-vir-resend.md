# 2026-12-22: project picker on notes, edited notes go to vir again

**What:** the note view has a project picker (`src/meetings/ProjectPicker.tsx`). Setting, changing or
clearing a project, and renaming a note, now hand the note to vir again.

**Why renames never reached vir:** `vir_hook::after_note` had one caller, the pipeline, for new notes
only. `rename_note` never called it. vir keys on the note `id`, which a rename keeps, so sending the
note again updates the same vault note.

**How:** `meetings::set_note_project` changes only the `project:` line (note-write lock, atomic
write). `vir_hook::after_change` uses the same switch, "which notes" rule and retry queue as a new
note; after a rename a waiting retry moves to the new path. Notes without `muninn: 1` are not sent,
because `vir ingest` refuses them.

**Checked:** Rust tests, `scripts/check.sh`, a separate debug app with test notes and a fake vir, and
the picker by mouse and keyboard in a browser with test data. The real vir was not called.

**Known limits**
- Rerun summary, Reprocess, ticked actions and speaker names still do not reach vir after an edit.
- vir's name match keeps only a-z and 0-9, so two names that differ only in č/š/ž can end up as one there.
- Deletes: vir 0.43 allows `--remove` only with `--source capture`. Muninn needs
  `vir ingest --source muninn --remove <id>`: delete the vault note and its database row, exit 0 when
  the note is already gone.
