//! A mail draft with the summary of a note. It only OPENS the user's mail app with a prepared
//! message (a `mailto:` link, no recipient: the user chooses who gets it) and never sends.

use std::path::Path;

use tauri::AppHandle;
use tauri_plugin_opener::OpenerExt;

use crate::error::AppError;
use crate::notes;

/// A `mailto:` body longer than this is cut (mail apps and the OS limit the length of the link).
pub const BODY_MAX_CHARS: usize = 1800;
const FOLLOW_UP_HEADING: &str = "## Follow-up mejl";
const SUMMARY_HEADING: &str = "## Sažetak";

/// Percent-encodes the UTF-8 bytes of `s`: letters, digits and `-._~` stay, everything else
/// (space, newline, `&`, `#`, `?`, accents) becomes `%XX`. A space is `%20`, never `+`.
fn encode(s: &str) -> String {
    let mut out = String::with_capacity(s.len() * 2);
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'.' | b'_' | b'~') {
            out.push(char::from(b));
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

/// `text` cut to `BODY_MAX_CHARS` characters (not bytes: never inside a character), with `…`
/// when something was dropped.
fn truncate_body(text: &str) -> String {
    if text.chars().count() <= BODY_MAX_CHARS {
        return text.to_owned();
    }
    let mut cut: String = text.chars().take(BODY_MAX_CHARS).collect();
    cut.push('…');
    cut
}

/// `mailto:?subject=...&body=...` with no recipient. The body is truncated first.
pub fn mailto_url(subject: &str, body: &str) -> String {
    format!("mailto:?subject={}&body={}", encode(subject), encode(&truncate_body(body)))
}

/// The lines under `heading` up to the next `## ` heading, trimmed; `None` when the heading is
/// missing or the section is empty.
fn section(summary_md: &str, heading: &str) -> Option<String> {
    let mut lines = summary_md.lines();
    lines.find(|l| l.trim_end() == heading)?;
    let body: Vec<&str> = lines.take_while(|l| !l.starts_with("## ")).collect();
    let body = body.join("\n");
    let body = body.trim();
    (!body.is_empty()).then(|| body.to_owned())
}

/// Removes `<!--...-->` (the summary tags the lines it took from the notepad with them).
fn strip_comments(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(start) = rest.find("<!--") {
        out.push_str(&rest[..start]);
        match rest[start..].find("-->") {
            Some(end) => rest = &rest[start + end + 3..],
            None => {
                rest = "";
                break;
            }
        }
    }
    out.push_str(rest);
    out
}

/// The text of the draft: the follow-up mail section of the summary, or the summary section when
/// the note has no follow-up (a note written by hand, an old one, a failed summary).
pub fn draft_body(summary_md: &str) -> Option<String> {
    section(summary_md, FOLLOW_UP_HEADING)
        .or_else(|| section(summary_md, SUMMARY_HEADING))
        .map(|body| strip_comments(&body).trim().to_owned())
        .filter(|body| !body.is_empty())
}

/// The link for the note's draft: its title as the subject, `draft_body` as the body.
pub fn note_mailto(text: &str) -> Result<String, AppError> {
    let note = notes::parse_note_loose(text)?;
    let body = draft_body(&note.summary_md).ok_or_else(|| AppError::Note {
        message: "the note has no follow-up mail or summary to put in a draft".to_owned(),
    })?;
    Ok(mailto_url(&note.meta.title, &body))
}

/// Opens a mail draft with the summary of the note at `note_path`. Never sends. The caller has
/// checked that the path is inside the notes folder.
pub fn draft_summary_mail(app: &AppHandle, note_path: &Path) -> Result<(), AppError> {
    let text = std::fs::read_to_string(note_path)
        .map_err(|e| AppError::io(format!("{}: {e}", note_path.display())))?;
    let url = note_mailto(&text)?;
    // The opener's Rust API does no scope check (that is for the webview's own command), so
    // `mailto:` needs no capability.
    app.opener()
        .open_url(url, None::<&str>)
        .map_err(|e| AppError::io(format!("could not open the mail app: {e}")))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plain_ascii_stays_and_a_space_is_percent_20() {
        assert_eq!(mailto_url("Hello world", "a-b_c.d~e"), "mailto:?subject=Hello%20world&body=a-b_c.d~e");
    }

    #[test]
    fn accents_are_utf8_percent_encoded() {
        // š = C5 A1, ć = C4 87, ž = C5 BE
        assert_eq!(encode("šćž"), "%C5%A1%C4%87%C5%BE");
        assert!(mailto_url("Dogovor o roku", "Hvala").contains("subject=Dogovor%20o%20roku"));
    }

    #[test]
    fn reserved_characters_cannot_break_the_link() {
        assert_eq!(encode("a&b"), "a%26b");
        assert_eq!(encode("a#b"), "a%23b");
        assert_eq!(encode("a?b=c"), "a%3Fb%3Dc");
        assert_eq!(encode("100%"), "100%25");
        let url = mailto_url("A&B #1", "x&body=y");
        assert_eq!(url.matches('&').count(), 1, "only the separator is a raw &: {url}");
        assert_eq!(url.matches('#').count(), 0);
    }

    #[test]
    fn a_newline_is_percent_0a_and_crlf_keeps_both() {
        assert_eq!(encode("a\nb"), "a%0Ab");
        assert_eq!(encode("a\r\nb"), "a%0D%0Ab");
    }

    #[test]
    fn there_is_no_recipient() {
        assert!(mailto_url("s", "b").starts_with("mailto:?subject="));
    }

    #[test]
    fn a_long_body_is_cut_to_1800_characters_with_an_ellipsis_on_a_character_boundary() {
        let body = "š".repeat(2000);
        let cut = truncate_body(&body);
        assert_eq!(cut.chars().count(), BODY_MAX_CHARS + 1);
        assert!(cut.ends_with('…'));
        assert!(cut.starts_with('š'));
        // Exactly at the limit nothing is cut.
        let exact = "x".repeat(BODY_MAX_CHARS);
        assert_eq!(truncate_body(&exact), exact);
        let url = mailto_url("s", &body);
        assert!(url.ends_with("%E2%80%A6"), "the ellipsis is encoded: {url}");
    }

    const SUMMARY: &str = "## Sažetak\n\nKratko.\n\n## Odluke\n\nNema.\n\n## Follow-up mejl\n\nZdravo Marko,\nhvala na razgovoru. <!--L:2-->\n\n## Otvorena pitanja\n\nNema.";

    #[test]
    fn the_follow_up_section_is_the_body() {
        assert_eq!(draft_body(SUMMARY).as_deref(), Some("Zdravo Marko,\nhvala na razgovoru."));
    }

    #[test]
    fn without_a_follow_up_the_summary_section_is_the_body() {
        let md = "## Sažetak\n\nKratko.\n\n## Odluke\n\nNema.";
        assert_eq!(draft_body(md).as_deref(), Some("Kratko."));
        let empty_follow_up = "## Sažetak\n\nKratko.\n\n## Follow-up mejl\n\n## Odluke\n\nNema.";
        assert_eq!(draft_body(empty_follow_up).as_deref(), Some("Kratko."));
        assert_eq!(draft_body("## Odluke\n\nNema."), None);
        assert_eq!(draft_body(""), None);
    }

    #[test]
    fn a_note_becomes_a_link_with_its_title_and_its_follow_up() {
        let meta = notes::NoteMeta::in_person(
            "Kafa sa Markom",
            chrono::DateTime::parse_from_rfc3339("2026-11-19T10:00:00+01:00").unwrap(),
            12,
            "sr",
            Some("claude"),
            "00:07",
        );
        let text = notes::render_note(&meta, SUMMARY, "[00:07] Govornik: Važi.");
        let url = note_mailto(&text).unwrap();
        assert!(url.starts_with("mailto:?subject=Kafa%20sa%20Markom&body=Zdravo%20Marko"), "{url}");
        assert!(note_mailto("not a note").is_err());
    }
}
