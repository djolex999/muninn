//! The two label sets of a note: Serbian (the original, and the default) and English (notes of
//! English calls). Every reader accepts both sets in the same file; a writer picks one `Labels`.
//! This is the only file that holds either vocabulary, so a word changes in one place.
//!
//! The internal vocabulary is not text but the `Section` and `Owner` enums, and nothing is
//! rewritten on read: `parse_note` returns a Serbian note byte for byte, because the map
//! extraction hashes the summary (L26) and the in-place editors (tick, accept, rename) change
//! single bytes.

/// Which words a note uses for its headings, speakers, due marker and empty marker.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, serde::Serialize, serde::Deserialize)]
pub enum Labels {
    #[default]
    Sr,
    En,
}

/// The sections of a note a program reads or writes by name.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Section {
    Summary,
    Decisions,
    Actions,
    OpenQuestions,
    FollowUp,
    MyNotes,
}

const SR_HEADINGS: [&str; 6] =
    ["Sažetak", "Odluke", "Akcije", "Otvorena pitanja", "Follow-up mejl", "Moje beleške"];
const EN_HEADINGS: [&str; 6] =
    ["Summary", "Decisions", "Actions", "Open questions", "Follow-up email", "My notes"];
const ALL: [Section; 6] = [
    Section::Summary,
    Section::Decisions,
    Section::Actions,
    Section::OpenQuestions,
    Section::FollowUp,
    Section::MyNotes,
];

const SR_CALLOUT: &str = "> [!note]- Transkript";
const EN_CALLOUT: &str = "> [!note]- Transcript";

/// The words that mark the end of a line as a suggestion (added from Huginn suggests).
const SUGGESTED: [&str; 2] = ["(predlog)", "(suggested)"];
/// A section body that says there is nothing.
const NONE: [&str; 2] = ["Nema.", "None."];
/// The prefix of a due date: `(rok: 2026-11-20)` or `(due: 2026-11-20)`.
const DUE: [&str; 2] = ["(rok:", "(due:"];

#[allow(dead_code)] // the writers that use these land in the next steps
impl Labels {
    /// From the optional frontmatter key `labels:` (absent means Serbian).
    pub fn from_key(key: Option<&str>) -> Self {
        match key.map(str::trim) {
            Some("en") => Self::En,
            _ => Self::Sr,
        }
    }

    /// The value written as `labels:`; `None` for Serbian, which never writes the key.
    pub fn key(self) -> Option<&'static str> {
        match self {
            Self::Sr => None,
            Self::En => Some("en"),
        }
    }

    pub fn heading(self, s: Section) -> &'static str {
        let i = ALL.iter().position(|x| *x == s).unwrap_or(0);
        match self {
            Self::Sr => SR_HEADINGS[i],
            Self::En => EN_HEADINGS[i],
        }
    }

    /// `## Akcije` / `## Actions`.
    pub fn heading_line(self, s: Section) -> String {
        format!("## {}", self.heading(s))
    }

    pub fn callout(self) -> &'static str {
        match self {
            Self::Sr => SR_CALLOUT,
            Self::En => EN_CALLOUT,
        }
    }

    /// The speaker label of the user's own track.
    pub fn me(self) -> &'static str {
        match self {
            Self::Sr => "Ja",
            Self::En => "Me",
        }
    }

    /// The speaker label of everyone on the system-audio track.
    pub fn them(self) -> &'static str {
        match self {
            Self::Sr => "Oni",
            Self::En => "Them",
        }
    }

    /// The word before a separated voice's number: `Osoba 2` / `Person 2`.
    pub fn person_word(self) -> &'static str {
        match self {
            Self::Sr => "Osoba",
            Self::En => "Person",
        }
    }

    pub fn person(self, n: usize) -> String {
        format!("{} {n}", self.person_word())
    }

    /// `rok` / `due`, without the parenthesis and colon.
    pub fn due_word(self) -> &'static str {
        match self {
            Self::Sr => "rok",
            Self::En => "due",
        }
    }

    pub fn suggested(self) -> &'static str {
        match self {
            Self::Sr => SUGGESTED[0],
            Self::En => SUGGESTED[1],
        }
    }

    pub fn none(self) -> &'static str {
        match self {
            Self::Sr => NONE[0],
            Self::En => NONE[1],
        }
    }
}

/// The section a heading name (without `## `) names, in either set.
pub fn section_of_name(name: &str) -> Option<Section> {
    let i = SR_HEADINGS.iter().position(|h| *h == name).or_else(|| EN_HEADINGS.iter().position(|h| *h == name))?;
    Some(ALL[i])
}

/// The section a `## Heading` line names, in either set; `None` for any other line.
pub fn section_of_line(line: &str) -> Option<Section> {
    section_of_name(line.trim_end().strip_prefix("## ")?)
}

/// The set a piece of text is written in: the first of its `## ` headings that belongs to
/// exactly one set decides, so a summary Huginn wrote or a note on disk keeps its words. Serbian
/// when there is no such heading.
pub fn detect(text: &str) -> Labels {
    for line in text.lines() {
        let Some(name) = line.trim_end().strip_prefix("## ") else { continue };
        if SR_HEADINGS.contains(&name) {
            return Labels::Sr;
        }
        if EN_HEADINGS.contains(&name) {
            return Labels::En;
        }
    }
    Labels::Sr
}

/// Whether `line` is the transcript callout line, in either set.
pub fn is_callout_line(line: &str) -> bool {
    line.starts_with(SR_CALLOUT) || line.starts_with(EN_CALLOUT)
}

/// The byte index of the `\n` before the last transcript callout of `text`, in either set (the
/// later one when a hand-edited file has both).
pub fn rfind_callout(text: &str) -> Option<usize> {
    let sr = text.rfind(&format!("\n{SR_CALLOUT}"));
    let en = text.rfind(&format!("\n{EN_CALLOUT}"));
    sr.max(en)
}

/// The length of the callout line's marker at the start of `text` (which starts with a callout).
pub fn callout_len(text: &str) -> usize {
    if text.starts_with(EN_CALLOUT) {
        EN_CALLOUT.len()
    } else {
        SR_CALLOUT.len()
    }
}

/// Whether the line (comments already stripped) ends in a suggestion marker, in either set.
pub fn ends_suggested(line: &str) -> bool {
    SUGGESTED.iter().any(|s| line.ends_with(s))
}

/// `s` without a trailing suggestion marker (either set).
pub fn strip_suggested(s: &str) -> Option<&str> {
    SUGGESTED.iter().find_map(|m| s.strip_suffix(m))
}

/// Whether a section body line is the empty marker, in either set.
pub fn is_none(line: &str) -> bool {
    let t = line.trim();
    NONE.contains(&t)
}

/// The first `(rok:` or `(due:` in `text` at or after `from`, as (start, marker length).
pub fn find_due(text: &str, from: usize) -> Option<(usize, usize)> {
    DUE.iter()
        .filter_map(|m| text[from..].find(m).map(|i| (from + i, m.len())))
        .min_by_key(|(i, _)| *i)
}

/// An action owner word at the start of `body`: `Ja:`/`Me:` (the user) or `Oni:`/`Them:`
/// (everyone else). Returns whether it is the user and the text after the colon.
pub fn speaker_prefix(body: &str) -> Option<(bool, &str)> {
    for w in ["Ja", "Me"] {
        if let Some(t) = body.strip_prefix(w).and_then(|t| t.strip_prefix(':')) {
            return Some((true, t));
        }
    }
    for w in ["Oni", "Them"] {
        if let Some(t) = body.strip_prefix(w).and_then(|t| t.strip_prefix(':')) {
            return Some((false, t));
        }
    }
    None
}

/// `text` starting with an owner word (`Ja: `, `Oni: `, `Me: `, `Them: `) with that word in the
/// set `to`; any other text is returned as it is.
pub fn owner_in(text: &str, to: Labels) -> String {
    for (word, mine) in [("Ja: ", true), ("Me: ", true), ("Oni: ", false), ("Them: ", false)] {
        if let Some(rest) = text.strip_prefix(word) {
            let new = if mine { to.me() } else { to.them() };
            return format!("{new}: {rest}");
        }
    }
    text.to_owned()
}

/// The two speaker words of either set are never a person's name.
pub fn is_speaker_word(name: &str) -> bool {
    matches!(name, "Ja" | "Oni" | "Me" | "Them")
}

impl Labels {
    /// The set for a call language setting (`en`, `sr`, `auto`): English only when the user said
    /// English. `auto` stays Serbian until the detected language is measured on real recordings.
    pub fn for_language(language_key: &str) -> Self {
        if language_key == "en" {
            Self::En
        } else {
            Self::Sr
        }
    }

    /// The speaker label for a voice-separated person or the room, in this set.
    pub fn room(self) -> &'static str {
        match self {
            Self::Sr => "Govornik",
            Self::En => "Speaker",
        }
    }
}

/// A voice label in the stored (Serbian) form: `Person 3` is `Osoba 3`; anything else is as it is.
pub fn stored_voice_label(label: &str) -> String {
    match label.strip_prefix("Person ") {
        Some(n) if is_voice_label(label) => format!("Osoba {n}"),
        _ => label.to_owned(),
    }
}

/// `Osoba 3` / `Person 3`: a separated voice nobody named yet.
pub fn is_voice_label(s: &str) -> bool {
    let rest = s.strip_prefix("Osoba ").or_else(|| s.strip_prefix("Person "));
    rest.is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))
}

/// Serbian prompt tokens and their English label-set words, longest first so `## Sažetak` is
/// swapped before the bare `Sažetak`. Only label tokens: the prose around them stays Serbian.
const TO_ENGLISH: &[(&str, &str)] = &[
    ("## Sažetak", "## Summary"),
    ("## Odluke", "## Decisions"),
    ("## Akcije", "## Actions"),
    ("## Otvorena pitanja", "## Open questions"),
    ("## Follow-up mejl", "## Follow-up email"),
    ("Follow-up mejl", "Follow-up email"),
    ("Otvorena pitanja", "Open questions"),
    ("Sažetak", "Summary"),
    ("Akcije", "Actions"),
    ("Odluke", "Decisions"),
    ("\"Ja:\"", "\"Me:\""),
    ("\"Oni:\"", "\"Them:\""),
    ("\"Osoba N:\"", "\"Person N:\""),
    ("\"Osoba N\"", "\"Person N\""),
    ("\"Ja / Oni", "\"Me / Them"),
    ("\"Ja\"", "\"Me\""),
    ("\"Oni\"", "\"Them\""),
    ("Ja:", "Me:"),
    ("Oni:", "Them:"),
    ("Osoba ", "Person "),
    ("Ja / Oni", "Me / Them"),
    ("(rok", "(due"),
    ("\"Nema.\"", "\"None.\""),
];

/// `text` (a Serbian prompt or message) with its label tokens in the set `to`. Serbian returns it
/// as it is. The `protect` strings (the transcript, the title, the user's notepad lines) are set
/// aside while the swap runs, so what people said is never rewritten.
pub fn prompt(text: &str, to: Labels, protect: &[&str]) -> String {
    if to == Labels::Sr {
        return text.to_owned();
    }
    let mut keep: Vec<&str> = protect.iter().copied().filter(|p| !p.is_empty()).collect();
    keep.sort_by_key(|p| std::cmp::Reverse(p.len()));
    let mut out = text.to_owned();
    let mut slots: Vec<&str> = Vec::new();
    for p in keep {
        if out.contains(p) {
            out = out.replace(p, &format!("\u{1}{}\u{1}", slots.len()));
            slots.push(p);
        }
    }
    for (from, new) in TO_ENGLISH {
        out = out.replace(from, new);
    }
    for (i, p) in slots.iter().enumerate() {
        out = out.replace(&format!("\u{1}{i}\u{1}"), p);
    }
    out
}

/// A reply with its headings, action owners, due markers and empty markers in the set `to`, so a
/// model that answered in the other set (a local one, mostly) cannot leave a mixed note. Only
/// label positions are touched: headings, the owner at the start of an action, `(rok:`/`(due:` in
/// an action and a line that is only the empty marker.
pub fn relabel(md: &str, to: Labels) -> String {
    let mut in_actions = false;
    let mut lines = Vec::new();
    for line in md.split('\n') {
        if let Some(name) = line.trim_end().strip_prefix("## ") {
            let section = section_of_name(name);
            in_actions = section == Some(Section::Actions);
            lines.push(section.map_or_else(|| line.to_owned(), |s| to.heading_line(s)));
            continue;
        }
        if is_none(line) {
            lines.push(to.none().to_owned());
            continue;
        }
        let indent = line.len() - line.trim_start().len();
        let body_at = ["- [ ] ", "- [x] ", "- [X] "].iter().find(|b| line[indent..].starts_with(**b)).map(|b| indent + b.len());
        match body_at.filter(|_| in_actions) {
            Some(at) => lines.push(format!("{}{}", &line[..at], relabel_action(&line[at..], to))),
            None => lines.push(line.to_owned()),
        }
    }
    lines.join("\n")
}

fn relabel_action(body: &str, to: Labels) -> String {
    let mut body = owner_in(body, to);
    // `Osoba 2:` or `Ana (Osoba 2):` before the first colon.
    if let Some(colon) = body.find(':') {
        let (head, rest) = body.split_at(colon);
        let from_word = if to == Labels::En { "Osoba " } else { "Person " };
        let head = head.replace(from_word, &format!("{} ", to.person_word()));
        body = format!("{head}{rest}");
    }
    for marker in DUE {
        body = body.replace(marker, &format!("({}:", to.due_word()));
    }
    body
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn headings_round_trip_in_both_sets() {
        for labels in [Labels::Sr, Labels::En] {
            for s in ALL {
                assert_eq!(section_of_line(&labels.heading_line(s)), Some(s));
            }
        }
        assert_eq!(section_of_line("## Akcije  "), Some(Section::Actions));
        assert_eq!(section_of_line("## Something else"), None);
        assert_eq!(section_of_line("Actions"), None);
    }

    #[test]
    fn the_callout_is_found_in_either_set_and_the_later_one_wins() {
        assert_eq!(rfind_callout("a\n> [!note]- Transkript\n> x"), Some(1));
        assert_eq!(rfind_callout("a\n> [!note]- Transcript\n> x"), Some(1));
        let both = "a\n> [!note]- Transkript\n> x\n> [!note]- Transcript\n";
        assert_eq!(rfind_callout(both), both.rfind("\n> [!note]- Transcript"));
        assert_eq!(rfind_callout("no callout"), None);
        assert_eq!(callout_len("> [!note]- Transcript\n"), EN_CALLOUT.len());
        assert_eq!(callout_len("> [!note]- Transkript\n"), SR_CALLOUT.len());
    }

    #[test]
    fn speaker_prefixes_and_voice_labels() {
        assert_eq!(speaker_prefix("Ja: a"), Some((true, " a")));
        assert_eq!(speaker_prefix("Me: a"), Some((true, " a")));
        assert_eq!(speaker_prefix("Oni: a"), Some((false, " a")));
        assert_eq!(speaker_prefix("Them: a"), Some((false, " a")));
        assert_eq!(speaker_prefix("Mel: a"), None);
        assert_eq!(speaker_prefix("Themes: a"), None);
        assert!(is_voice_label("Osoba 12") && is_voice_label("Person 2"));
        assert!(!is_voice_label("Person") && !is_voice_label("Person x") && !is_voice_label("Persona 2"));
    }

    const EN_NOTE: &str = "---\nmuninn: 1\nsource: muninn\nkind: meeting\nid: 2026-12-01-1000-sync\ndate: 2026-12-01T10:00:00+01:00\ntitle: \"Sync\"\nduration_min: 5\npeople: []\nlanguage: en\nsummary_engine: claude\nconsent: none\naudio_deleted: false\nlabels: en\n---\n\n# Sync\n\n## Summary\n\nShort.\n\n## Decisions\n\nNone.\n\n## Actions\n\n- [ ] Me: back up the database (due: 2026-12-05)\n- [ ] Them: send the list\n- [ ] Person 2: pay the invoice\n- [ ] Ana (Person 2): call back\n\n## Open questions\n\n- Who runs the rollback?\n\n## Follow-up email\n\nHi all, recap. <!--L:2-->\n\n## My notes\n\n- [00:10] check the backup\n\n> [!note]- Transcript\n> [00:00] Person 1: Hello\n> [00:04] Me: Hi\n";

    #[test]
    fn an_english_note_reads_through_every_reader() {
        use crate::actions::{parse_actions, with_action_done, Owner};
        let note = crate::notes::parse_note(EN_NOTE).unwrap();
        assert!(note.summary_md.starts_with("## Summary") && note.summary_md.contains("## Follow-up email"));
        assert!(!note.summary_md.contains("My notes"), "the notepad section is split out");
        assert_eq!(note.my_notes.len(), 1);
        assert_eq!(note.transcript, "[00:00] Person 1: Hello\n[00:04] Me: Hi");

        let actions = parse_actions(&note.summary_md);
        let owners: Vec<Owner> = actions.iter().map(|a| a.owner.clone()).collect();
        assert_eq!(
            owners,
            [Owner::Me, Owner::Oni, Owner::Person("Person 2".into()), Owner::Person("Ana".into())]
        );
        assert_eq!(actions[0].text, "back up the database");
        assert_eq!(actions[0].due.map(|d| d.to_string()).as_deref(), Some("2026-12-05"));

        assert_eq!(crate::meetings::count_actions(&note.summary_md), 4);
        assert_eq!(crate::brief::open_questions(&note.summary_md), ["Who runs the rollback?"]);
        assert_eq!(crate::mail::draft_body(&note.summary_md).as_deref(), Some("Hi all, recap."));
        assert_eq!(detect(&note.summary_md), Labels::En);

        let ticked = with_action_done(EN_NOTE, actions[1].line_no, "send the list", true).unwrap();
        assert_eq!(ticked, EN_NOTE.replacen("- [ ] Them: send", "- [x] Them: send", 1));
    }

    #[test]
    fn a_hand_edited_file_with_both_sets_still_parses() {
        let mixed = EN_NOTE.replace("## Actions", "## Akcije").replace("(due:", "(rok:");
        let note = crate::notes::parse_note(&mixed).unwrap();
        assert_eq!(crate::actions::parse_actions(&note.summary_md).len(), 4);
        assert!(crate::actions::parse_actions(&note.summary_md)[0].due.is_some());
    }

    #[test]
    fn accepting_a_suggestion_into_an_english_note_uses_its_words() {
        use crate::huginn::{accept_suggestion_text, SuggestSection};
        let out = accept_suggestion_text(EN_NOTE, SuggestSection::Akcije, "Ja: book the room").unwrap();
        assert!(out.contains("- [ ] Ana (Person 2): call back\n- [ ] Me: book the room (suggested)\n"), "{out}");
        let q = accept_suggestion_text(EN_NOTE, SuggestSection::OtvorenaPitanja, "Who owns it?").unwrap();
        assert!(q.contains("- Who owns it? (suggested)"), "{q}");
        let sr = EN_NOTE
            .replace("## Summary", "## Sažetak")
            .replace("## Actions", "## Akcije")
            .replace("- [ ] Me:", "- [ ] Ja:");
        assert_eq!(detect(&sr), Labels::Sr);
        let out = accept_suggestion_text(&sr, SuggestSection::Akcije, "Me: x").unwrap();
        assert!(out.contains("- [ ] Ja: x (predlog)"), "{out}");
        assert_eq!(owner_in("Oni: a", Labels::En), "Them: a");
        assert_eq!(owner_in("Me: a", Labels::Sr), "Ja: a");
        assert_eq!(owner_in("Ana: a", Labels::En), "Ana: a");
    }

    #[test]
    fn the_renderer_writes_the_notes_own_set_and_round_trips() {
        use crate::notes::{parse_note, render_note};
        let note = parse_note(EN_NOTE).unwrap();
        assert_eq!(note.meta.labels, Labels::En);
        let out = render_note(&note.meta, &note.summary_md, &note.transcript);
        assert!(out.contains("labels: en\n---\n"), "{out}");
        assert!(out.contains("\n> [!note]- Transcript\n> [00:00] Person 1: Hello"), "{out}");
        let again = parse_note(&out).unwrap();
        assert_eq!((again.meta.labels, again.summary_md, again.transcript), (Labels::En, note.summary_md.clone(), note.transcript.clone()));

        // The same note in Serbian: no `labels:` key, the Serbian callout, the people list follows.
        let mut sr_meta = note.meta.clone().with_labels(Labels::Sr);
        sr_meta.people = vec!["Ja".into(), "Oni".into()];
        let sr = render_note(&sr_meta, "## Sažetak\n\nKratko.", "[00:00] Ja: Zdravo");
        assert!(!sr.contains("labels:") && sr.contains("\n> [!note]- Transkript\n"), "{sr}");
        assert_eq!(parse_note(&sr).unwrap().meta.labels, Labels::Sr);
        let en_people = NoteMetaProbe::people_after(Labels::En);
        assert_eq!(en_people, ["Me", "Them"]);
    }

    struct NoteMetaProbe;
    impl NoteMetaProbe {
        fn people_after(to: Labels) -> Vec<String> {
            let mut m = crate::notes::parse_note(EN_NOTE).unwrap().meta;
            m.people = vec!["Ja".into(), "Oni".into()];
            m.labels = Labels::Sr;
            m.with_labels(to).people
        }
    }

    #[test]
    fn a_serbian_prompt_is_swapped_to_english_tokens_and_the_transcript_is_left_alone() {
        let msg = "Piši \"Ja:\" ili \"Oni:\" u ## Akcije (rok: 2026-01-01). Ostali: Osoba 1, Osoba 2.\nTranskript: [00:00] Ja: Osoba 1 kaže Akcije";
        let out = prompt(msg, Labels::En, &["[00:00] Ja: Osoba 1 kaže Akcije"]);
        assert!(out.starts_with("Piši \"Me:\" ili \"Them:\" u ## Actions (due: 2026-01-01). Ostali: Person 1, Person 2."), "{out}");
        assert!(out.ends_with("[00:00] Ja: Osoba 1 kaže Akcije"), "the transcript is untouched: {out}");
        assert_eq!(prompt(msg, Labels::Sr, &[]), msg);
        assert!(!prompt(crate::huginn::SYSTEM_PROMPT, Labels::En, &[]).contains("Sažetak"));
    }

    #[test]
    fn a_reply_in_the_wrong_set_is_relabelled_and_only_at_label_positions() {
        let sr = "## Sažetak\n\nRekao je Ja: ok.\n\n## Odluke\n\nNema.\n\n## Akcije\n\n- [ ] Ja: poslati (rok: 2026-01-02)\n- [x] Ana (Osoba 2): zvati\n- [ ] Oni: javiti\n\n## Otvorena pitanja\n\n- Ko?\n\n## Follow-up mejl\n\nZdravo.";
        let en = relabel(sr, Labels::En);
        assert_eq!(
            en,
            "## Summary\n\nRekao je Ja: ok.\n\n## Decisions\n\nNone.\n\n## Actions\n\n- [ ] Me: poslati (due: 2026-01-02)\n- [x] Ana (Person 2): zvati\n- [ ] Them: javiti\n\n## Open questions\n\n- Ko?\n\n## Follow-up email\n\nZdravo."
        );
        assert_eq!(relabel(&en, Labels::En), en, "idempotent");
        assert_eq!(relabel(&en, Labels::Sr), sr, "and reversible");
    }

    #[test]
    fn markers_in_both_sets() {
        assert!(ends_suggested("- [ ] Ja: x (predlog)") && ends_suggested("- [ ] Me: x (suggested)"));
        assert_eq!(strip_suggested("x (suggested)"), Some("x "));
        assert!(is_none(" Nema. ") && is_none("None.") && !is_none("Nema"));
        assert_eq!(find_due("a (due: 2026-01-01) (rok: 2026-02-02)", 0), Some((2, 5)));
        assert_eq!(find_due("a (rok: x)", 3), None);
        assert_eq!(Labels::from_key(Some("en")), Labels::En);
        assert_eq!(Labels::from_key(None), Labels::Sr);
        assert_eq!(Labels::En.person(2), "Person 2");
        assert_eq!(Labels::Sr.key(), None);
    }
}
