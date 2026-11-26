//! People for the meeting map (spec 2026-11-26): which names a note's frontmatter really holds,
//! and a strict "does this text mention that person" rule. The brief keeps its own, looser rule.
// Used from plan Task 2-3 (2026-11-26 meeting map); remove this then.
#![allow(dead_code)]

/// Labels that are not a person: the two tracks and unnamed voices.
const NOT_PEOPLE: &[&str] = &["ja", "oni", "me", "others"];

/// True for "Osoba 3" / "Person 2" (an unnamed voice).
fn is_voice_label(s: &str) -> bool {
    let mut parts = s.split_whitespace();
    matches!(
        (parts.next().map(str::to_lowercase).as_deref(), parts.next(), parts.next()),
        (Some("osoba" | "person"), Some(n), None) if n.chars().all(|c| c.is_ascii_digit())
    )
}

/// A frontmatter `people` / `invited` entry as a person's name, or `None` when it is a track label
/// or an unnamed voice. "Nevena (Osoba 2)" (a voice renamed after the call) is "Nevena".
pub fn clean_person(label: &str) -> Option<String> {
    let mut name = label.trim();
    if let Some(open) = name.rfind(" (") {
        if name.ends_with(')') && is_voice_label(&name[open + 2..name.len() - 1]) {
            name = name[..open].trim();
        }
    }
    let name = name.split_whitespace().collect::<Vec<_>>().join(" ");
    if name.is_empty() || NOT_PEOPLE.contains(&name.to_lowercase().as_str()) || is_voice_label(&name) {
        return None;
    }
    Some(name)
}

/// Lowercase, Serbian diacritics folded to ASCII, one space between words: the form names are
/// compared in ("Petrović" and "petrovic" are the same person).
pub fn person_key(name: &str) -> String {
    let folded: String = name
        .to_lowercase()
        .chars()
        .flat_map(|c| match c {
            'č' | 'ć' => "c".chars().collect::<Vec<_>>(),
            'š' => vec!['s'],
            'ž' => vec!['z'],
            'đ' => "dj".chars().collect(),
            other => vec![other],
        })
        .collect();
    folded.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// The words of `text`, keyed (letters and digits only).
fn words(text: &str) -> Vec<String> {
    person_key(text)
        .split(|c: char| !c.is_alphanumeric())
        .filter(|w| !w.is_empty())
        .map(str::to_owned)
        .collect()
}

/// A word is the name in a Serbian ending ("nevena", "neveni", "nevenom"). Names under 5 letters
/// must match exactly; longer ones by all but their last letter, in a word up to 3 letters longer
/// ("neven" is not "nevena"). Same rule as the brief's `is_name_word`.
fn is_name_word(word: &str, name: &str) -> bool {
    if word == name {
        return true;
    }
    let len = name.chars().count();
    if len < 5 {
        return false;
    }
    let stem: String = name.chars().take(len - 1).collect();
    let word_len = word.chars().count();
    word.starts_with(&stem) && (len..=len + 3).contains(&word_len)
}

fn first_word(name: &str) -> Option<String> {
    person_key(name).split_whitespace().next().map(str::to_owned)
}

/// Whether `text` mentions the person `name`: the full name (keyed) anywhere, or the first name
/// alone (Serbian endings allowed) when no other entry of `known` shares that first name. When in
/// doubt, no: the map would rather leave an item out than put it under the wrong person.
pub fn mentions(text: &str, name: &str, known: &[String]) -> bool {
    let key = person_key(name);
    let text_words = words(text);
    let name_words: Vec<&str> = key.split_whitespace().collect();
    if name_words.len() > 1 && text_words.windows(name_words.len()).any(|w| w.iter().zip(&name_words).all(|(a, b)| a == b)) {
        return true;
    }
    let Some(first) = first_word(name) else {
        return false;
    };
    let shared = known
        .iter()
        .filter(|k| person_key(k) != key && first_word(k).as_deref() == Some(first.as_str()))
        .count();
    shared == 0 && text_words.iter().any(|w| is_name_word(w, &first))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn known(names: &[&str]) -> Vec<String> {
        names.iter().map(|s| (*s).to_owned()).collect()
    }

    #[test]
    fn voice_labels_are_dropped_and_renamed_voices_kept() {
        assert_eq!(clean_person("Osoba 3"), None);
        assert_eq!(clean_person("Person 2"), None);
        assert_eq!(clean_person("Ja"), None);
        assert_eq!(clean_person("Oni"), None);
        assert_eq!(clean_person("Me"), None);
        assert_eq!(clean_person("Others"), None);
        assert_eq!(clean_person("   "), None);
        assert_eq!(clean_person("Nevena (Osoba 2)").as_deref(), Some("Nevena"));
        assert_eq!(clean_person("  Marko  ").as_deref(), Some("Marko"));
    }

    #[test]
    fn keys_ignore_case_and_diacritics() {
        assert_eq!(person_key("Nevena Petrović"), person_key("nevena  petrovic"));
        assert_eq!(person_key("Đorđe"), "djordje");
        assert_eq!(person_key("Šćepan Žarić"), "scepan zaric");
    }

    #[test]
    fn full_name_always_matches() {
        let two = known(&["Nevena Petrović", "Nevena Ilić"]);
        assert!(mentions("Pošalji ponudu: Nevena Petrovic, do petka", "Nevena Petrović", &two));
    }

    #[test]
    fn unique_first_name_matches_with_endings() {
        let k = known(&["Nevena Petrović", "Marko Ilić"]);
        assert!(mentions("Ja: javi se Neveni", "Nevena Petrović", &k));
        assert!(mentions("Oni: Nevena šalje deck", "Nevena Petrović", &k));
    }

    #[test]
    fn shared_first_name_is_left_out() {
        let k = known(&["Nevena Petrović", "Nevena Ilić"]);
        assert!(!mentions("Ja: javi se Neveni", "Nevena Petrović", &k));
        assert!(!mentions("Ja: javi se Neveni", "Nevena Ilić", &k));
    }

    #[test]
    fn short_names_do_not_match_longer_words() {
        let k = known(&["Ana"]);
        assert!(!mentions("Nevenka zove sutra", "Ana", &k));
        assert!(mentions("Ana zove sutra", "Ana", &k));
        assert!(!mentions("Neven dolazi", "Nevena", &known(&["Nevena"])), "Neven is not Nevena");
    }
}
