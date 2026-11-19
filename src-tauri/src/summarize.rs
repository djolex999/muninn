//! Summary step. M2c has only the stub; the real Claude and Ollama calls are M3.

// SYSTEM_PROMPT is first used by the M3 summarizers.
#![allow(dead_code)]

/// Copied VERBATIM from meet.py. Do not reword: new instructions (vocabulary, notepad outline,
/// the `(rok: YYYY-MM-DD)` hint) go in the user message, not here.
pub const SYSTEM_PROMPT: &str = r#"Ti praviš beleške sa sastanka za Djoleta.
Transkript je automatski i ima greške. Ispravi očigledne greške u imenima i terminima samo kad si siguran.
"Ja" je Djole. "Oni" su ostali učesnici (može biti više osoba na tom kanalu).
Piši na jeziku sastanka (srpski latinicom ili engleski).
Nikad ne koristi em dash (dugu crtu). Koristi zareze, tačke ili zagrade.
Ne izmišljaj ništa što nije rečeno. Ako sekcija nema sadržaj, napiši "Nema."
Vrati samo Markdown sa tačno ovim sekcijama:

## Sažetak
(3 do 5 rečenica)

## Odluke

## Akcije
(- [ ] Ko: šta (rok, ako je pomenut))

## Otvorena pitanja

## Follow-up mejl
(kratak draft, spreman za slanje, na jeziku sastanka)
"#;

/// The section skeleton with a placeholder summary, until M3.
pub fn stub() -> String {
    "## Sažetak\n\nSažetak nije uključen (M3).\n\n## Odluke\n\n## Akcije\n\n## Otvorena pitanja\n\n## Follow-up mejl\n"
        .to_owned()
}

/// Body of the summary section when the summary step failed: the note is still written, with
/// the error and the transcript (meet.py did the same).
pub fn failure_text(error: &str) -> String {
    format!("## Sažetak\n\nSažetak nije uspeo: {error}\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn prompt_keeps_its_hard_rules() {
        assert!(SYSTEM_PROMPT.contains("Nikad ne koristi em dash"));
        assert!(SYSTEM_PROMPT.contains("napiši \"Nema.\""));
        assert!(SYSTEM_PROMPT.ends_with("na jeziku sastanka)\n"));
    }

    #[test]
    fn stub_has_every_section_in_order() {
        let s = stub();
        let pos: Vec<_> = ["## Sažetak", "## Odluke", "## Akcije", "## Otvorena pitanja", "## Follow-up mejl"]
            .iter()
            .map(|h| s.find(h).expect(h))
            .collect();
        assert!(pos.windows(2).all(|w| w[0] < w[1]));
        assert!(s.contains("Sažetak nije uključen (M3)."));
    }

    #[test]
    fn failure_text_carries_the_error() {
        assert_eq!(
            failure_text("no key"),
            "## Sažetak\n\nSažetak nije uspeo: no key\n"
        );
    }
}
