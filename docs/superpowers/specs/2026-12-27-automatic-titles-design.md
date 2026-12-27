# Automatic titles

Date: 2026-12-27. Status: waiting for approval.

## Why

8 of 22 notes are called "Sastanak" or "Meeting", because a call started from the shortcut or the prompt has no name. They cannot be told apart in the list, the Map or a search.

**Done means:** a call you did not name gets a title that says what it was about. A title you typed, or one from the calendar, is never changed.

## What you see

```
before   2026-12-21 2047 Sastanak.md
after    2026-12-21 2047 Rok i cena za novi sajt.md
```

- **New calls, online and in person:** the note is written with its title from the start.
- **Older notes:** Rerun summary or Reprocess on a note that is still called "Sastanak" gives it a title. Nothing happens to old notes by itself.
- **Not happy with it:** click the title and type, as today. From then on it is yours.

## Rules

- **Which titles count as unnamed:** only a title made of nothing but Sastanak, Meeting, Razgovor, Call or Poziv, with or without a number. "HR", "1:1" and "Sastanak Acme" are names and stay.
- **What a title is:** 2 to 6 words about the topic, in the language of the call. A company or project name is welcome when it was said. No date, no "Osoba 2", nothing that was not said.
- **When there is nothing to say** (a 10 second test, a failed summary, a reply without a usable title) the note keeps "Sastanak".
- **A title is given once.** Later reruns do not rename a note that already has one, so a file does not keep moving.

## Problems this has to solve

Found in the code while writing this:

1. **A made-up title could carry one client's note into another client's call.** Live Huginn reads a past note when its title equals the calendar event's title. Two clients can both have a "Rok i cena". So a note named by Huginn says so in its header (`title_by: huginn`), and live matching by title skips it. Matching by a guest's full name still works. A title you type removes the mark. If the header cannot be read, the note is skipped.
2. **Reprocess keeps the old file name** while the title inside the note changes, so the two would disagree. After a Reprocess or a rerun, the file is renamed with the same safe rename the title field uses: it never overwrites a note, keeps the note's `id`, and moves its index row and its Vir entry.

## Approaches considered

1. **Ask for the title in the same request as the summary (chosen).** Huginn already puts the kind of meeting on its first line (`Vrsta:`), and ideas already get a `Naslov:` line. No extra call and no extra wait. Works with Claude and Ollama.
2. A separate small request after the summary. Could name old notes without rewriting their summary, but it is one more call that can fail, for 8 notes.
3. Suggest a title and wait for a click. Safer, but asking has not worked here: 52 voices stayed unnamed until there was a card for it. A wrong title costs one click to fix.
4. Only use calendar titles. Already done when there is an event. No note so far had calendar guests.

## How it is built

- **Request:** only when the title counts as unnamed, the message asks for one more line, `Naslov: ...`. For a call that has a title, the message stays byte for byte what it is today.
- **Reply:** the line is taken off before the summary is saved, in either order with `Vrsta:`. The title goes through the existing cleaning for titles and file names, and one that is empty, unnamed, longer than 60 characters or has `Osoba N` in it is dropped.
- **Pipeline:** the note is written with the new title and the mark, and Vir gets the title from the note. The notification keeps the title the call started with.
- **Rerun:** returns the note's path, since the file can move, and the window follows it as it does after a rename.
- **Note contract:** one new optional header line, `title_by: huginn`. Absent on every note today.
- **The mark on screen:** the title's tooltip says "Named by Huginn. Click to rename."

## Privacy

The title comes from what was said, and it shows in the "Note ready" notification, in the list and in the file name. Someone watching your screen could read what the last call was about. Today they see "Sastanak". My call: the notification keeps saying "Sastanak", and the title shows only inside Muninn and in the vault.

## Not in this change

Titles for ideas (they have them), moments and voice comments, renaming notes that have a real title, naming all old notes at once, and a setting to turn this off.

## Tests

- Which titles count as unnamed, Serbian letters and numbers included.
- The message is unchanged for a call with a title.
- `Naslov:` alone, with `Vrsta:` in either order, missing, empty, too long, with markup.
- A failed summary and a too short call keep "Sastanak".
- A note named by Huginn does not enter a live call through an equal title; the same note with a typed title does.
- Reprocess and rerun rename the file, keep the `id`, and do not overwrite another note.
- By hand, in the signed app: rerun the summary of one old "Sastanak", then one short new call.
