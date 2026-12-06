//! Conservative ijekavian-to-ekavian normaliser for Serbian Whisper transcripts.
//!
//! Whisper often writes ijekavian forms (`vidjeli`, `uvijek`, `dijete`) even when the speaker uses
//! ekavian. Only whole words from the curated table below are rewritten; everything else (names,
//! English, punctuation) passes through untouched.

// shortcut: curated list, misses unlisted ijekavian words; extend from real transcripts
const WORDS: &[(&str, &str)] = &[
    ("bijelo", "belo"),
    ("cijela", "cela"),
    ("cijeli", "celi"),
    ("cijelo", "celo"),
    ("dijelovi", "delovi"),
    ("dijete", "dete"),
    ("dio", "deo"),
    ("djeca", "deca"),
    ("gdje", "gde"),
    ("htjeti", "hteti"),
    ("lijepo", "lepo"),
    ("mjesec", "mesec"),
    ("mjesto", "mesto"),
    ("mlijeko", "mleko"),
    ("pjesma", "pesma"),
    ("podjele", "podele"),
    ("poslije", "posle"),
    ("prije", "pre"),
    ("razumijem", "razumem"),
    ("razumjeti", "razumeti"),
    ("rijec", "rec"),
    ("riječ", "reč"),
    ("sljedeći", "sledeći"),
    ("svijet", "svet"),
    ("također", "takođe"),
    ("tijekom", "tokom"),
    ("uvijek", "uvek"),
    ("vidjela", "videla"),
    ("vidjeli", "videli"),
    ("vidjeo", "video"),
    ("vidjeti", "videti"),
    ("vrijeme", "vreme"),
];

/// Rewrites whole-word ijekavian forms in `text` to ekavian, preserving case.
pub fn ekavianize(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut start = 0;
    for (idx, ch) in text.char_indices() {
        if !ch.is_alphabetic() {
            push_word(&text[start..idx], &mut out);
            out.push(ch);
            start = idx + ch.len_utf8();
        }
    }
    push_word(&text[start..], &mut out);
    out
}

fn push_word(word: &str, out: &mut String) {
    if word.is_empty() {
        return;
    }
    match translate_word(word) {
        Some(replaced) => out.push_str(&replaced),
        None => out.push_str(word),
    }
}

fn translate_word(word: &str) -> Option<String> {
    let lower = word.to_lowercase();
    WORDS
        .iter()
        .find(|(ijekavian, _)| *ijekavian == lower.as_str())
        .map(|(_, ekavian)| match_case(word, ekavian))
}

/// Applies the source word's casing to an all-lowercase replacement.
fn match_case(original: &str, replacement: &str) -> String {
    if original.chars().all(char::is_uppercase) {
        replacement.to_uppercase()
    } else if original.chars().next().is_some_and(char::is_uppercase) {
        capitalize(replacement)
    } else {
        replacement.to_owned()
    }
}

fn capitalize(word: &str) -> String {
    let mut chars = word.chars();
    match chars.next() {
        Some(first) => first.to_uppercase().chain(chars).collect(),
        None => String::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::ekavianize;

    #[test]
    fn maps_common_ijekavian_words() {
        assert_eq!(ekavianize("vidjeli"), "videli");
        assert_eq!(ekavianize("podjele"), "podele");
        assert_eq!(ekavianize("uvijek"), "uvek");
        assert_eq!(ekavianize("dijete"), "dete");
    }

    #[test]
    fn maps_every_listed_word() {
        let cases = [
            ("vidjeli", "videli"),
            ("vidjela", "videla"),
            ("vidjeti", "videti"),
            ("vidjeo", "video"),
            ("podjele", "podele"),
            ("uvijek", "uvek"),
            ("dijete", "dete"),
            ("djeca", "deca"),
            ("rijec", "rec"),
            ("riječ", "reč"),
            ("mlijeko", "mleko"),
            ("vrijeme", "vreme"),
            ("lijepo", "lepo"),
            ("htjeti", "hteti"),
            ("razumjeti", "razumeti"),
            ("razumijem", "razumem"),
            ("mjesto", "mesto"),
            ("mjesec", "mesec"),
            ("svijet", "svet"),
            ("cijeli", "celi"),
            ("cijela", "cela"),
            ("cijelo", "celo"),
            ("pjesma", "pesma"),
            ("bijelo", "belo"),
            ("prije", "pre"),
            ("poslije", "posle"),
            ("gdje", "gde"),
            ("dijelovi", "delovi"),
            ("dio", "deo"),
            ("sljedeći", "sledeći"),
            ("tijekom", "tokom"),
            ("također", "takođe"),
        ];
        for (ijekavian, ekavian) in cases {
            assert_eq!(ekavianize(ijekavian), ekavian, "word: {ijekavian}");
        }
    }

    #[test]
    fn preserves_case() {
        assert_eq!(ekavianize("Uvijek"), "Uvek");
        assert_eq!(ekavianize("UVIJEK"), "UVEK");
    }

    #[test]
    fn keeps_punctuation() {
        assert_eq!(ekavianize("Uvijek, kad"), "Uvek, kad");
    }

    #[test]
    fn leaves_ekavian_text_alone() {
        assert_eq!(
            ekavianize("Videli smo da je dete tu uvek."),
            "Videli smo da je dete tu uvek."
        );
    }

    #[test]
    fn leaves_english_and_names_alone() {
        assert_eq!(
            ekavianize("Marijeta i Mijo believe diesel."),
            "Marijeta i Mijo believe diesel."
        );
    }

    #[test]
    fn maps_every_hit_in_a_sentence() {
        assert_eq!(
            ekavianize("uvijek uvijek uvijek uvijek"),
            "uvek uvek uvek uvek"
        );
    }
}
