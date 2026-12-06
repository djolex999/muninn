//! Action lines (`- [ ] Ja: ...`) in the `## Akcije` section of a note: a pure parser, and a
//! write-back that ticks one checkbox and changes no other byte of the file.

use std::path::Path;

use chrono::NaiveDate;

use crate::error::AppError;
use crate::notes::{lock_note_writes, write_atomic};
use crate::huginn::note_inside;

const SECTION: &str = "## Akcije";

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Owner {
    Me,
    Oni,
    /// A line whose prefix is not a name (see `name_prefix`): the whole line is the text.
    Other,
    /// `Nevena:`, `Nevena (Osoba 2):` (owner `Nevena`) or `Osoba 2:`.
    Person(String),
}

impl Owner {
    /// The value stored in the `owner` column of the index.
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Me => "me",
            Self::Oni => "oni",
            Self::Other => "other",
            Self::Person(_) => "person",
        }
    }

    /// The value stored in the nullable `owner_name` column.
    pub fn name(&self) -> Option<&str> {
        match self {
            Self::Person(n) => Some(n),
            _ => None,
        }
    }

    /// From the two index columns. A `person` row without a name is `Other`.
    pub fn from_columns(owner: &str, name: Option<String>) -> Self {
        match (owner, name) {
            ("me", _) => Self::Me,
            ("oni", _) => Self::Oni,
            ("person", Some(n)) => Self::Person(n),
            _ => Self::Other,
        }
    }
}

/// The owner name of an action body such as `Nevena (Osoba 2): Pošalji ponudu`, and the text after
/// the colon. The prefix before the first `:` must be at most 4 words, start with an uppercase
/// letter, hold only letters, digits, spaces, `()-'.` and be followed by whitespace or the end of
/// the line (so `10:30` and `https://` are never a prefix). `Ja` and `Oni` are handled before.
/// A `(...)` suffix is dropped from the name: `Nevena (Osoba 2)` is `Nevena`.
fn name_prefix(body: &str) -> Option<(String, &str)> {
    let colon = body.find(':')?;
    let (prefix, after) = (body[..colon].trim(), &body[colon + 1..]);
    if !after.is_empty() && !after.starts_with(char::is_whitespace) {
        return None;
    }
    if prefix.split_whitespace().count() > 4 || !prefix.chars().next()?.is_uppercase() {
        return None;
    }
    if !prefix.chars().all(|c| c.is_alphanumeric() || matches!(c, ' ' | '(' | ')' | '-' | '\'' | '.')) {
        return None;
    }
    let name = match prefix.find('(') {
        Some(open) => {
            if !prefix.ends_with(')') {
                return None;
            }
            prefix[..open].trim()
        }
        None => prefix,
    };
    if name.is_empty() || name.contains(')') || matches!(name, "Ja" | "Oni") {
        return None;
    }
    Some((name.to_owned(), after))
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Action {
    /// 1-based over the whole file as written.
    pub line_no: u32,
    pub owner: Owner,
    /// Without the owner prefix, the `(rok: ...)` marker and the `<!--L:n-->` comment.
    pub text: String,
    pub due: Option<NaiveDate>,
    pub done: bool,
}

/// An action with the byte position of the character between its brackets.
struct Found {
    action: Action,
    box_at: usize,
}

/// `YYYY-MM-DD` exactly (chrono alone would also accept `2026-1-5`).
fn strict_date(s: &str) -> Option<NaiveDate> {
    let b = s.as_bytes();
    let shape = b.len() == 10 && b[4] == b'-' && b[7] == b'-';
    if !shape {
        return None;
    }
    NaiveDate::parse_from_str(s, "%Y-%m-%d").ok()
}

/// Removes the first valid `(rok: YYYY-MM-DD)` from `text` (plus one adjacent space) and returns
/// it. An invalid date leaves the text alone.
fn take_due(text: &str) -> (String, Option<NaiveDate>) {
    let mut from = 0;
    while let Some(rel) = text[from..].find("(rok:") {
        let start = from + rel;
        let inner_start = start + "(rok:".len();
        if let Some(close_rel) = text[inner_start..].find(')') {
            let close = inner_start + close_rel;
            if let Some(date) = strict_date(text[inner_start..close].trim()) {
                let before = text[..start].trim_end();
                let after = text[close + 1..].trim_start();
                let joined = if before.is_empty() || after.is_empty() {
                    format!("{before}{after}")
                } else {
                    format!("{before} {after}")
                };
                return (joined, Some(date));
            }
        }
        from = start + 1;
    }
    (text.to_owned(), None)
}

/// Drops a trailing `<!--L:n-->` comment (the notepad line link from M6a).
pub(crate) fn strip_line_comment(text: &str) -> &str {
    let t = text.trim_end();
    if let Some(inner) = t.strip_suffix("-->") {
        if let Some(open) = inner.rfind("<!--") {
            let body = inner[open + 4..].trim();
            if body.strip_prefix("L:").is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit())) {
                return t[..open].trim_end();
            }
        }
    }
    t
}

/// One line (without its `\n`; a trailing `\r` is ignored) as an action: its box position within
/// the line and the parsed parts.
fn parse_line(line: &str) -> Option<(usize, Owner, String, Option<NaiveDate>, bool)> {
    let line = line.strip_suffix('\r').unwrap_or(line);
    let indent = line.len() - line.trim_start_matches(' ').len();
    let rest = &line[indent..];
    let bytes = rest.as_bytes();
    let shape = bytes.len() >= 6
        && matches!(bytes[0], b'-' | b'*')
        && bytes[1] == b' '
        && bytes[2] == b'['
        && matches!(bytes[3], b' ' | b'x' | b'X')
        && bytes[4] == b']'
        && bytes[5] == b' ';
    if !shape {
        return None;
    }
    let done = bytes[3] != b' ';
    let body = rest[6..].trim();
    let body = strip_line_comment(body);
    let (owner, body) = if let Some(t) = body.strip_prefix("Ja:") {
        (Owner::Me, t)
    } else if let Some(t) = body.strip_prefix("Oni:") {
        (Owner::Oni, t)
    } else if let Some((name, t)) = name_prefix(body) {
        (Owner::Person(name), t)
    } else {
        (Owner::Other, body)
    };
    let (text, due) = take_due(body.trim());
    Some((indent + 3, owner, text.trim().to_owned(), due, done))
}

fn scan(text: &str) -> Vec<Found> {
    let mut found = Vec::new();
    let mut in_section = false;
    let mut offset = 0;
    for (i, line) in text.split('\n').enumerate() {
        let line_start = offset;
        offset += line.len() + 1;
        // Transcript callout lines can look like anything; they are never actions or headings.
        if line.starts_with('>') {
            continue;
        }
        if line.starts_with("## ") {
            in_section = line.trim_end() == SECTION;
            continue;
        }
        if !in_section {
            continue;
        }
        if let Some((box_in_line, owner, text, due, done)) = parse_line(line) {
            found.push(Found {
                action: Action {
                    line_no: u32::try_from(i + 1).unwrap_or(u32::MAX),
                    owner,
                    text,
                    due,
                    done,
                },
                box_at: line_start + box_in_line,
            });
        }
    }
    found
}

/// Every action line in the `## Akcije` section (up to the next `## ` heading).
pub fn parse_actions(markdown: &str) -> Vec<Action> {
    scan(markdown).into_iter().map(|f| f.action).collect()
}

/// `text` with the checkbox of the action at `line_no` set to `done`, or `StaleAction` when that
/// line is no longer the action `expected_text` (and no single other line is). Only the one byte
/// between the brackets can change.
pub fn with_action_done(
    text: &str,
    line_no: u32,
    expected_text: &str,
    done: bool,
) -> Result<String, AppError> {
    with_action_done_exact(text, line_no, &Expected { text: expected_text, owner: None, due: None }, done)
}

/// What the caller saw of the action it wants to change. `owner` and `due` (`Some(None)` = no due
/// date) are compared when given, so twins that differ only in owner or due date are never mixed up.
pub struct Expected<'a> {
    pub text: &'a str,
    pub owner: Option<Owner>,
    pub due: Option<Option<NaiveDate>>,
}

impl Expected<'_> {
    fn matches(&self, a: &Action) -> bool {
        a.text == self.text
            && self.owner.as_ref().is_none_or(|o| *o == a.owner)
            && self.due.is_none_or(|d| d == a.due)
    }
}

/// `with_action_done` comparing the whole action line (owner and due date as well as the text).
pub fn with_action_done_exact(
    text: &str,
    line_no: u32,
    expected: &Expected<'_>,
    done: bool,
) -> Result<String, AppError> {
    let found = scan(text);
    let at_line = found
        .iter()
        .find(|f| f.action.line_no == line_no && expected.matches(&f.action));
    let target = match at_line {
        Some(f) => f,
        None => {
            let mut same = found.iter().filter(|f| expected.matches(&f.action));
            match (same.next(), same.next()) {
                (Some(only), None) => only,
                _ => return Err(AppError::StaleAction),
            }
        }
    };
    let current = text.as_bytes()[target.box_at];
    let wanted = match (done, current) {
        (true, b' ') => b'x',
        (false, b'x' | b'X') => b' ',
        _ => return Ok(text.to_owned()),
    };
    let mut bytes = text.as_bytes().to_vec();
    bytes[target.box_at] = wanted;
    // Both bytes are ASCII, so the text is still valid UTF-8.
    String::from_utf8(bytes).map_err(|e| AppError::Internal { message: e.to_string() })
}

/// Ticks or unticks one action in a note on disk: validates the path (a `.md` file inside
/// `notes_dir`), changes the one byte, and writes through a temp file in the same folder and a
/// rename. Returns the canonical path of the note.
pub fn set_action_done(
    notes_dir: &Path,
    note_path: &Path,
    line_no: u32,
    expected_text: &str,
    done: bool,
) -> Result<std::path::PathBuf, AppError> {
    let path = note_inside(notes_dir, note_path)?;
    let _guard = lock_note_writes();
    let bytes = std::fs::read(&path).map_err(|e| AppError::io(format!("{}: {e}", path.display())))?;
    let text = String::from_utf8(bytes).map_err(|_| AppError::Note {
        message: format!("{} is not valid UTF-8", path.display()),
    })?;
    let updated = with_action_done(&text, line_no, expected_text, done)?;
    if updated == text {
        return Ok(path);
    }
    write_atomic(&path, &updated)?;
    Ok(path)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn d(y: i32, m: u32, day: u32) -> NaiveDate {
        NaiveDate::from_ymd_opt(y, m, day).unwrap()
    }

    #[test]
    fn parses_owners_done_due_and_comments() {
        let md = "# T\n\n## Akcije\n\
- [ ] Ja: Send the deck (rok: 2026-11-20)\n\
- [x] Oni: Pay the invoice <!--L:3-->\n\
- [X] Someone: shared\n\
* [ ] Ja: star marker\n\
  - [ ] Oni: indented (rok: 2026-02-30)\n\
- [ ] Ja: both (rok: 2026-12-01) <!--L:12-->\n\
- [ ] Ja: short date (rok: 2026-1-5)\n\
- [ ]no space\n\
- [y] Ja: junk\n\
plain line\n\
\n\
## Odluke\n- [ ] Ja: outside the section\n";
        let a = parse_actions(md);
        let got: Vec<_> = a
            .iter()
            .map(|x| (x.line_no, x.owner.clone(), x.text.as_str(), x.due, x.done))
            .collect();
        assert_eq!(
            got,
            vec![
                (4, Owner::Me, "Send the deck", Some(d(2026, 11, 20)), false),
                (5, Owner::Oni, "Pay the invoice", None, true),
                (6, Owner::Person("Someone".to_owned()), "shared", None, true),
                (7, Owner::Me, "star marker", None, false),
                (8, Owner::Oni, "indented (rok: 2026-02-30)", None, false),
                (9, Owner::Me, "both", Some(d(2026, 12, 1)), false),
                (10, Owner::Me, "short date (rok: 2026-1-5)", None, false),
            ]
        );
    }

    fn owner_and_text(line: &str) -> (Owner, String) {
        let a = parse_actions(&format!("## Akcije\n{line}\n"));
        assert_eq!(a.len(), 1, "{line}");
        (a[0].owner.clone(), a[0].text.clone())
    }

    fn person(n: &str) -> Owner {
        Owner::Person(n.to_owned())
    }

    #[test]
    fn owner_forms() {
        let own = |o: Owner, t: &str| (o, t.to_owned());
        assert_eq!(owner_and_text("- [ ] Ja: Pošalji"), own(Owner::Me, "Pošalji"));
        assert_eq!(owner_and_text("- [ ] Oni: Plate"), own(Owner::Oni, "Plate"));
        assert_eq!(owner_and_text("- [ ] Osoba 2: Pošalje račun"), own(person("Osoba 2"), "Pošalje račun"));
        assert_eq!(owner_and_text("- [ ] Isidora (Osoba 2): Javi se"), own(person("Isidora"), "Javi se"));
        assert_eq!(owner_and_text("- [ ] Nevena: Ugovor (rok: 2026-12-01)"), own(person("Nevena"), "Ugovor"));
        assert_eq!(owner_and_text("- [ ] Ja: pitati: zašto"), own(Owner::Me, "pitati: zašto"));
        assert_eq!(owner_and_text("- [ ] Đorđe Marković: x"), own(person("Đorđe Marković"), "x"));
    }

    /// A capitalized prefix of 1 to 4 words IS a name, so `Napomena:` is a person called
    /// Napomena (decision in tasks/jobs/LOG.md). Everything else keeps today's whole-line text.
    #[test]
    fn non_names_stay_other_with_the_whole_line() {
        let other = |t: &str| (Owner::Other, t.to_owned());
        assert_eq!(owner_and_text("- [ ] Napomena: sutra"), (person("Napomena"), "sutra".to_owned()));
        assert_eq!(owner_and_text("- [ ] napomena za sutra: x"), other("napomena za sutra: x"));
        assert_eq!(owner_and_text("- [ ] Jedan dva tri četiri pet: x"), other("Jedan dva tri četiri pet: x"));
        assert_eq!(owner_and_text("- [ ] Sastanak u 10:30 kod njih"), other("Sastanak u 10:30 kod njih"));
        assert_eq!(owner_and_text("- [ ] Pogledaj https://x.rs/a"), other("Pogledaj https://x.rs/a"));
        assert_eq!(owner_and_text("- [ ] Slobodan tekst bez dvotačke"), other("Slobodan tekst bez dvotačke"));
        assert_eq!(owner_and_text("- [ ] Ime (Osoba 2: x"), other("Ime (Osoba 2: x"));
        assert_eq!(owner_and_text("- [ ] 3 stvari: x"), other("3 stvari: x"));
    }

    /// Every line form ticks exactly one byte and unticks back to the original.
    #[test]
    fn every_owner_form_ticks_one_byte() {
        let md = "## Akcije\n- [ ] Ja: a\n- [ ] Oni: b\n- [ ] Osoba 2: c\n- [ ] Ime (Osoba 2): d\n- [ ] Ime: e\n- [ ] Ja: pitati: zašto\n- [ ] kratko: f\n";
        for a in parse_actions(md) {
            let ticked = with_action_done(md, a.line_no, &a.text, true).unwrap();
            let diff: Vec<_> = md.bytes().zip(ticked.bytes()).filter(|(x, y)| x != y).collect();
            assert_eq!(diff, vec![(b' ', b'x')], "{}", a.text);
            assert_eq!(ticked.len(), md.len());
            assert_eq!(with_action_done(&ticked, a.line_no, &a.text, false).unwrap(), md);
        }
    }

    #[test]
    fn owner_columns_round_trip() {
        for o in [Owner::Me, Owner::Oni, Owner::Other, person("Nevena")] {
            assert_eq!(Owner::from_columns(o.as_str(), o.name().map(str::to_owned)), o);
        }
        assert_eq!(Owner::from_columns("person", None), Owner::Other);
    }

    #[test]
    fn due_in_the_middle_is_removed_cleanly() {
        let a = parse_actions("## Akcije\n- [ ] Ja: call (rok: 2026-11-20) the bank\n");
        assert_eq!(a[0].text, "call the bank");
        assert_eq!(a[0].due, Some(d(2026, 11, 20)));
    }

    #[test]
    fn nema_and_empty_sections_yield_nothing() {
        assert!(parse_actions("## Akcije\nNema.\n\n## Odluke\nNema.\n").is_empty());
        assert!(parse_actions("## Akcije\n").is_empty());
        assert!(parse_actions("").is_empty());
    }

    #[test]
    fn transcript_lines_are_never_actions_or_headings() {
        let md = "## Akcije\n- [ ] Ja: real\n\n> [!note]- Transkript\n> - [ ] Ja: x\n> ## Akcije\n> - [ ] Ja: y\n";
        let a = parse_actions(md);
        assert_eq!(a.len(), 1);
        assert_eq!(a[0].line_no, 2);
    }

    #[test]
    fn crlf_lines_parse() {
        let a = parse_actions("## Akcije\r\n- [ ] Ja: crlf (rok: 2026-11-20)\r\n");
        assert_eq!(a.len(), 1);
        assert_eq!(a[0].text, "crlf");
        assert_eq!(a[0].due, Some(d(2026, 11, 20)));
    }

    const LF: &str = "---\nmuninn: 1\n---\n# T\n\n## Akcije\n- [ ] Ja: Pošalji ponudu (rok: 2026-11-20)\n- [x] Oni: Šalje račun\n\n> [!note]- Transkript\n> - [ ] Ja: Pošalji ponudu (rok: 2026-11-20)\n";

    fn tick(text: &str, line: u32, expected: &str, done: bool) -> Result<String, AppError> {
        with_action_done(text, line, expected, done)
    }

    #[test]
    fn golden_lf_changes_exactly_one_byte() {
        let out = tick(LF, 7, "Pošalji ponudu", true).unwrap();
        assert_eq!(out, LF.replacen("- [ ] Ja: Pošalji ponudu (rok", "- [x] Ja: Pošalji ponudu (rok", 1));
        assert_eq!(out.len(), LF.len());
        assert_eq!(tick(&out, 7, "Pošalji ponudu", false).unwrap(), LF);
    }

    #[test]
    fn golden_crlf() {
        let crlf = LF.replace('\n', "\r\n");
        let out = tick(&crlf, 7, "Pošalji ponudu", true).unwrap();
        let diff: Vec<_> = crlf.bytes().zip(out.bytes()).filter(|(a, b)| a != b).collect();
        assert_eq!(diff, vec![(b' ', b'x')]);
        assert_eq!(out.len(), crlf.len());
        assert_eq!(tick(&out, 7, "Pošalji ponudu", false).unwrap(), crlf);
        // Unticking a done item in a CRLF file.
        let un = tick(&crlf, 8, "Šalje račun", false).unwrap();
        assert!(un.contains("- [ ] Oni: Šalje račun\r\n"));
    }

    #[test]
    fn golden_no_trailing_newline() {
        let md = "## Akcije\n- [ ] Ja: last";
        let out = tick(md, 2, "last", true).unwrap();
        assert_eq!(out, "## Akcije\n- [x] Ja: last");
    }

    #[test]
    fn golden_multibyte_before_and_after() {
        let md = "# Šđčćž 日本語 🙂\n\n## Akcije\n- [ ] Ja: čćž 🙂 kraj\nposle 日本\n";
        let out = tick(md, 4, "čćž 🙂 kraj", true).unwrap();
        assert_eq!(out, "# Šđčćž 日本語 🙂\n\n## Akcije\n- [x] Ja: čćž 🙂 kraj\nposle 日本\n");
    }

    #[test]
    fn golden_transcript_lookalike_is_never_touched() {
        let md = "## Akcije\n\n> [!note]- Transkript\n> - [ ] Ja: x\n";
        assert!(matches!(tick(md, 4, "x", true), Err(AppError::StaleAction)));
    }

    #[test]
    fn golden_identical_texts_only_the_addressed_line_changes() {
        let md = "## Akcije\n- [ ] Ja: same\n- [ ] Ja: same\n";
        assert_eq!(tick(md, 3, "same", true).unwrap(), "## Akcije\n- [ ] Ja: same\n- [x] Ja: same\n");
        assert_eq!(tick(md, 2, "same", true).unwrap(), "## Akcije\n- [x] Ja: same\n- [ ] Ja: same\n");
    }

    #[test]
    fn a_moved_line_is_found_by_text_when_unique() {
        let md = "## Akcije\n- [ ] Ja: new first\n- [ ] Ja: moved\n";
        assert_eq!(tick(md, 2, "moved", true).unwrap(), "## Akcije\n- [ ] Ja: new first\n- [x] Ja: moved\n");
    }

    #[test]
    fn stale_when_text_changed_or_ambiguous() {
        let md = "## Akcije\n- [ ] Ja: same\n- [ ] Ja: same\n- [ ] Ja: other\n";
        assert!(matches!(tick(md, 4, "gone", true), Err(AppError::StaleAction)));
        // Wrong line number and two candidates: ambiguous.
        assert!(matches!(tick(md, 9, "same", true), Err(AppError::StaleAction)));
    }

    #[test]
    fn upper_x_stays_when_ticking_again() {
        let md = "## Akcije\n- [X] Ja: a\n";
        assert_eq!(tick(md, 2, "a", true).unwrap(), md);
        assert_eq!(tick(md, 2, "a", false).unwrap(), "## Akcije\n- [ ] Ja: a\n");
    }

    // C4: twins with the same words but another owner or due date. The line number is shifted by
    // one, so the line at `line_no` is the OTHER twin: matching on text alone ticks the wrong box.
    const TWINS: &str = "## Akcije\n- [ ] Oni: Pošalji ponudu\n- [ ] Ja: Pošalji ponudu\n- [ ] Ja: Pošalji ponudu (rok: 2026-12-01)\n";

    #[test]
    fn exact_tick_compares_owner_and_due_not_only_text() {
        // The UI still says line 2 (now the Oni twin) but means the Ja twin that moved to line 3.
        let ja = Expected { text: "Pošalji ponudu", owner: Some(Owner::Me), due: Some(None) };
        let out = with_action_done_exact(TWINS, 2, &ja, true).unwrap();
        assert_eq!(
            out,
            "## Akcije\n- [ ] Oni: Pošalji ponudu\n- [x] Ja: Pošalji ponudu\n- [ ] Ja: Pošalji ponudu (rok: 2026-12-01)\n"
        );
        let dated = Expected { text: "Pošalji ponudu", owner: Some(Owner::Me), due: Some(Some(d(2026, 12, 1))) };
        let out = with_action_done_exact(TWINS, 2, &dated, true).unwrap();
        assert!(out.ends_with("- [x] Ja: Pošalji ponudu (rok: 2026-12-01)\n"));
        assert!(out.contains("- [ ] Oni: Pošalji ponudu\n- [ ] Ja: Pošalji ponudu\n"));
        // Text only still finds three candidates: ambiguous, never a guess.
        assert!(matches!(tick(TWINS, 9, "Pošalji ponudu", true), Err(AppError::StaleAction)));
    }

    #[test]
    fn exact_tick_is_stale_when_the_owner_no_longer_matches() {
        let md = "## Akcije\n- [ ] Oni: Pošalji ponudu\n";
        let ja = Expected { text: "Pošalji ponudu", owner: Some(Owner::Me), due: None };
        assert!(matches!(with_action_done_exact(md, 2, &ja, true), Err(AppError::StaleAction)));
    }

    // B8: a tick racing a rerun used to share one temp name and no lock.
    #[test]
    fn a_tick_waits_for_the_note_write_lock() {
        let dir = temp_dir("lock");
        let path = dir.join("2026-11-19 0900 T.md");
        std::fs::write(&path, LF).unwrap();
        let guard = lock_note_writes();
        let (tx, rx) = std::sync::mpsc::channel();
        let (d2, p2) = (dir.clone(), path.clone());
        let t = std::thread::spawn(move || {
            let r = set_action_done(&d2, &p2, 7, "Pošalji ponudu", true);
            tx.send(r.is_ok()).unwrap();
        });
        assert!(rx.recv_timeout(std::time::Duration::from_millis(300)).is_err(), "ran under the lock");
        drop(guard);
        assert!(rx.recv_timeout(std::time::Duration::from_secs(5)).unwrap());
        t.join().unwrap();
    }

    fn temp_dir(tag: &str) -> std::path::PathBuf {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!("muninn-act-{tag}-{}-{nanos}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn disk_write_back_and_untouched_on_stale() {
        let dir = temp_dir("disk");
        let path = dir.join("2026-11-19 0900 T.md");
        std::fs::write(&path, LF).unwrap();
        let out = set_action_done(&dir, &path, 7, "Pošalji ponudu", true).unwrap();
        assert!(out.ends_with("2026-11-19 0900 T.md"));
        let after = std::fs::read(&path).unwrap();
        assert_eq!(after, LF.replacen("- [ ] Ja: Pošalji", "- [x] Ja: Pošalji", 1).into_bytes());
        // No temp file is left behind.
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 1);

        let before = std::fs::read(&path).unwrap();
        let err = set_action_done(&dir, &path, 7, "not there", true).unwrap_err();
        assert!(matches!(err, AppError::StaleAction));
        assert_eq!(std::fs::read(&path).unwrap(), before);
    }

    #[test]
    fn disk_refuses_paths_outside_the_folder_and_non_md() {
        let dir = temp_dir("guard");
        let other = temp_dir("guard-other");
        let outside = other.join("x.md");
        std::fs::write(&outside, LF).unwrap();
        assert!(set_action_done(&dir, &outside, 7, "Pošalji ponudu", true).is_err());
        let txt = dir.join("x.txt");
        std::fs::write(&txt, LF).unwrap();
        assert!(set_action_done(&dir, &txt, 7, "Pošalji ponudu", true).is_err());
        assert_eq!(std::fs::read(&outside).unwrap(), LF.as_bytes());
    }
}
