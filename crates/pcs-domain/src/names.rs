//! Logical names (C-4, O-1; data-model.md sections 1a and 1b).
//!
//! - Stored names are Unicode NFC.
//! - The comparison key depends on the owner's case policy:
//!   insensitive = NFC(full_case_fold(NFD(name))) (canonical caseless matching), sensitive = NFC(name).
//! - Physical names of imported files are never changed by anything in this module.
use crate::casefold::full_case_fold;
use crate::enums::CasePolicy;
use crate::DomainError;
use unicode_normalization::UnicodeNormalization;

pub const MAX_NAME_BYTES: usize = 255;

/// Unicode NFC.
pub fn nfc(s: &str) -> String {
    s.nfc().collect()
}

/// Unicode NFD.
pub fn nfd(s: &str) -> String {
    s.nfd().collect()
}

/// Validates a logical name (already in NFC).
/// Rejects empty names, `.` and `..`, path separators, control characters, leading or trailing
/// whitespace, and names longer than 255 bytes.
pub fn validate_name(name: &str) -> Result<(), DomainError> {
    if name.is_empty() {
        return Err(DomainError::InvalidName("empty"));
    }
    if name.len() > MAX_NAME_BYTES {
        return Err(DomainError::InvalidName("too long"));
    }
    if name == "." || name == ".." {
        return Err(DomainError::InvalidName("reserved"));
    }
    if name
        .chars()
        .any(|c| c == '/' || c == '\\' || c.is_control())
    {
        return Err(DomainError::InvalidName(
            "contains a path separator or control character",
        ));
    }
    if name.trim() != name {
        return Err(DomainError::InvalidName("leading or trailing whitespace"));
    }
    Ok(())
}

/// Normalizes user or file-system input to the stored logical name (NFC), then validates it.
pub fn prepare_name(input: &str) -> Result<String, DomainError> {
    let n = nfc(input);
    validate_name(&n)?;
    Ok(n)
}

/// The uniqueness and lookup key for a name under a case policy.
pub fn name_key(name: &str, policy: CasePolicy) -> String {
    match policy {
        CasePolicy::Insensitive => nfc(&full_case_fold(&nfd(name))),
        CasePolicy::Sensitive => nfc(name),
    }
}

/// Why two names are considered the same logical name.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CollisionReason {
    /// Byte-identical input.
    Identical,
    /// Different code points, equal after NFC (canonically equivalent).
    Nfc,
    /// Different NFC forms, equal under the case policy.
    Case,
}

impl CollisionReason {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Identical => "IDENTICAL",
            Self::Nfc => "NFC",
            Self::Case => "CASE",
        }
    }
}

/// Classifies whether two raw names collide under the policy. `None` means they are distinct.
pub fn classify_collision(a: &str, b: &str, policy: CasePolicy) -> Option<CollisionReason> {
    if a == b {
        return Some(CollisionReason::Identical);
    }
    if nfc(a) == nfc(b) {
        return Some(CollisionReason::Nfc);
    }
    if name_key(a, policy) == name_key(b, policy) {
        return Some(CollisionReason::Case);
    }
    None
}

/// Extension without the dot, lower-cased, for search filters. Empty when there is none.
pub fn extension_of(name: &str) -> String {
    match name.rfind('.') {
        Some(i) if i > 0 && i + 1 < name.len() => name[i + 1..].to_lowercase(),
        _ => String::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use CasePolicy::{Insensitive as I, Sensitive as S};

    #[test]
    fn validation_rules() {
        assert!(validate_name("Report.pdf").is_ok());
        for bad in [
            "",
            ".",
            "..",
            "a/b",
            "a\\b",
            "a\0b",
            " x",
            "x ",
            "tab\there",
        ] {
            assert!(validate_name(bad).is_err(), "{bad:?} must be rejected");
        }
        assert!(validate_name(&"x".repeat(256)).is_err());
    }

    #[test]
    fn n1_n2_composed_and_decomposed_store_the_same_nfc_name() {
        let composed = "Caf\u{e9}";
        let decomposed = "Cafe\u{301}";
        assert_ne!(composed, decomposed);
        assert_eq!(prepare_name(decomposed).unwrap(), composed);
        assert_eq!(prepare_name(composed).unwrap(), composed);
        assert_eq!(name_key(composed, I), name_key(decomposed, I));
        assert_eq!(
            name_key(composed, S),
            name_key(decomposed, S),
            "NFC applies under both policies"
        );
    }

    #[test]
    fn cf1_ascii_case() {
        let k = name_key("Report.PDF", I);
        assert_eq!(k, name_key("report.pdf", I));
        assert_eq!(k, name_key("REPORT.pdf", I));
        assert_eq!(
            classify_collision("Report.PDF", "report.pdf", I),
            Some(CollisionReason::Case)
        );
    }

    #[test]
    fn cf2_composed_decomposed_and_case_together() {
        assert_eq!(name_key("Caf\u{e9}", I), name_key("CAFE\u{301}", I));
        assert_eq!(
            classify_collision("Caf\u{e9}", "Cafe\u{301}", I),
            Some(CollisionReason::Nfc)
        );
        assert_eq!(
            classify_collision("Caf\u{e9}", "CAFE\u{301}", I),
            Some(CollisionReason::Case)
        );
    }

    #[test]
    fn cf3_german_sharp_s() {
        let k = name_key("stra\u{df}e", I);
        for v in ["STRASSE", "strasse", "STRA\u{1e9e}E", "Stra\u{df}e"] {
            assert_eq!(name_key(v, I), k, "{v}");
        }
        assert_eq!(
            classify_collision("stra\u{df}e", "STRASSE", I),
            Some(CollisionReason::Case)
        );
        assert_eq!(classify_collision("stra\u{df}e", "strasse", S), None);
    }

    #[test]
    fn cf4_greek_sigma_variants() {
        let k = name_key("\u{39f}\u{394}\u{39f}\u{3a3}", I); // ΟΔΟΣ
        assert_eq!(name_key("\u{3bf}\u{3b4}\u{3bf}\u{3c3}", I), k); // οδοσ
        assert_eq!(name_key("\u{3bf}\u{3b4}\u{3bf}\u{3c2}", I), k); // οδος with final sigma
    }

    #[test]
    fn cf5_turkish_i_uses_default_not_turkic_folding() {
        assert_eq!(classify_collision("I", "i", I), Some(CollisionReason::Case));
        // İ (U+0130) folds to i + combining dot above: distinct from plain i.
        assert_eq!(name_key("\u{130}", I), "i\u{307}");
        assert_eq!(classify_collision("\u{130}", "i", I), None);
        // ı (U+0131) has no default folding: distinct from i and I.
        assert_eq!(classify_collision("\u{131}", "i", I), None);
        assert_eq!(classify_collision("\u{131}", "I", I), None);
        // İ and i + U+0307 are the same key (canonical caseless match).
        assert_eq!(name_key("\u{130}", I), name_key("i\u{307}", I));
    }

    #[test]
    fn n8_nfc_is_not_nfkc() {
        // The fi ligature and "fi" are compatibility-equivalent only: they stay distinct.
        assert_ne!(name_key("\u{fb01}le", S), name_key("file", S));
        // Hangul: precomposed syllable and jamo sequence are canonically equivalent.
        assert_eq!(nfc("\u{1100}\u{1161}"), "\u{ac00}");
        assert_eq!(
            classify_collision("\u{ac00}", "\u{1100}\u{1161}", S),
            Some(CollisionReason::Nfc)
        );
    }

    #[test]
    fn cf10_sensitive_policy_keeps_case_but_applies_nfc() {
        assert_eq!(classify_collision("Report.pdf", "report.pdf", S), None);
        assert_ne!(name_key("Report.pdf", S), name_key("report.pdf", S));
    }

    #[test]
    fn n7_key_is_always_nfc_and_idempotent_over_combining_marks() {
        // Deterministic generator over letters, combining marks and special cases.
        let alphabet = [
            'a', 'A', 'e', 'E', 'i', 'I', '\u{130}', '\u{131}', 's', 'S', '\u{df}', '\u{1e9e}',
            '\u{3a3}', '\u{3c2}', '\u{3c3}', '\u{301}', '\u{308}', '\u{307}', '\u{323}', '\u{e9}',
            '\u{c5}', '\u{212b}', '\u{1100}', '\u{1161}', '\u{ac00}',
        ];
        let mut seed: u64 = 0x2545_f491_4f6c_dd1d;
        for _ in 0..5000 {
            let len = 1 + (seed % 6) as usize;
            let mut s = String::new();
            for _ in 0..len {
                seed ^= seed << 13;
                seed ^= seed >> 7;
                seed ^= seed << 17;
                s.push(alphabet[(seed % alphabet.len() as u64) as usize]);
            }
            for p in [I, S] {
                let k = name_key(&s, p);
                assert_eq!(nfc(&k), k, "key must be NFC: {s:?}");
                assert_eq!(
                    name_key(&nfd(&s), p),
                    k,
                    "key independent of input normal form: {s:?}"
                );
                assert_eq!(name_key(&nfc(&s), p), k);
            }
            assert_eq!(
                name_key(&name_key(&s, I), I),
                name_key(&s, I),
                "folding is idempotent: {s:?}"
            );
        }
    }

    #[test]
    fn extension() {
        assert_eq!(extension_of("a.tar.GZ"), "gz");
        assert_eq!(extension_of(".hidden"), "");
        assert_eq!(extension_of("noext"), "");
    }
}
