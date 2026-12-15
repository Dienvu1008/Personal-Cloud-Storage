//! Unicode full default case folding (O-1, data-model.md section 1b).
//!
//! Source: the official `CaseFolding-18.0.0.txt`, vendored and embedded. Mappings with status
//! C (common) and F (full) are applied. S (simple) and T (Turkic) are never applied, so the result
//! is deterministic and locale-independent. This is NOT `str::to_lowercase`.
use std::collections::HashMap;
use std::sync::OnceLock;

/// Unicode version of the vendored data. Must equal the version used for NFC.
pub const CASE_FOLDING_UNICODE_VERSION: (u8, u8, u8) = (18, 0, 0);
/// SHA-256 of the vendored file (checked by a test that has a SHA-256 implementation available).
pub const CASE_FOLDING_SHA256: &str =
    "a004797658a457bec4dc11683e39f69249ea3b595b752dbea6721c4c9f587b0d";
/// The vendored file, byte for byte.
pub const CASE_FOLDING_DATA: &str = include_str!("../data/CaseFolding-18.0.0.txt");

/// Counts of the rows in the data file by status: (C, F, S, T).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub struct CaseFoldingStats {
    pub common: usize,
    pub full: usize,
    pub simple: usize,
    pub turkic: usize,
}

struct Table {
    map: HashMap<char, Box<[char]>>,
    stats: CaseFoldingStats,
}

fn parse_scalar(hex: &str) -> Option<char> {
    u32::from_str_radix(hex.trim(), 16)
        .ok()
        .and_then(char::from_u32)
}

fn build() -> Table {
    let mut map = HashMap::new();
    let mut stats = CaseFoldingStats::default();
    for line in CASE_FOLDING_DATA.lines() {
        let data = line.split('#').next().unwrap_or("");
        let mut fields = data.split(';');
        let (Some(code), Some(status), Some(mapping)) =
            (fields.next(), fields.next(), fields.next())
        else {
            continue;
        };
        let Some(from) = parse_scalar(code) else {
            continue;
        };
        match status.trim() {
            s @ ("C" | "F") => {
                let to: Option<Vec<char>> = mapping.split_whitespace().map(parse_scalar).collect();
                if let Some(to) = to {
                    if s == "C" {
                        stats.common += 1;
                    } else {
                        stats.full += 1;
                    }
                    map.insert(from, to.into_boxed_slice());
                }
            }
            "S" => stats.simple += 1,
            "T" => stats.turkic += 1,
            _ => {}
        }
    }
    Table { map, stats }
}

fn table() -> &'static Table {
    static TABLE: OnceLock<Table> = OnceLock::new();
    TABLE.get_or_init(build)
}

/// Applies full default case folding (statuses C and F) to every character.
pub fn full_case_fold(s: &str) -> String {
    let t = table();
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match t.map.get(&c) {
            Some(to) => out.extend(to.iter()),
            None => out.push(c),
        }
    }
    out
}

/// Row counts of the embedded data, for integrity tests.
pub fn stats() -> CaseFoldingStats {
    table().stats
}

/// The mapping applied to one character, if any (for tests).
pub fn mapping_of(c: char) -> Option<&'static [char]> {
    table().map.get(&c).map(|b| &b[..])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn data_file_is_the_pinned_unicode_18_release() {
        // CF-7 (the SHA-256 itself is verified in pcs-infra-localdisk, which owns sha2).
        assert_eq!(CASE_FOLDING_DATA.len(), 88_776);
        assert!(CASE_FOLDING_DATA.starts_with("# CaseFolding-18.0.0.txt"));
        assert_eq!(
            stats(),
            CaseFoldingStats {
                common: 1501,
                full: 105,
                simple: 32,
                turkic: 2
            }
        );
        assert_eq!(
            CASE_FOLDING_UNICODE_VERSION,
            unicode_normalization::UNICODE_VERSION
        );
    }

    #[test]
    fn every_c_and_f_row_is_applied_exactly_and_s_and_t_rows_never() {
        // CF-8: re-read the file independently and compare with the table.
        let mut checked = 0;
        for line in CASE_FOLDING_DATA.lines() {
            let data = line.split('#').next().unwrap_or("");
            let f: Vec<&str> = data.split(';').map(str::trim).collect();
            if f.len() < 3 {
                continue;
            }
            let from = parse_scalar(f[0]).unwrap();
            let to: Vec<char> = f[2]
                .split_whitespace()
                .map(|h| parse_scalar(h).unwrap())
                .collect();
            match f[1] {
                "C" | "F" => {
                    assert_eq!(mapping_of(from), Some(&to[..]), "{line}");
                    checked += 1;
                }
                "S" | "T" => {
                    // The S or T mapping must never be the one in effect.
                    assert_ne!(mapping_of(from), Some(&to[..]), "S/T row applied: {line}");
                }
                other => panic!("unknown status {other}"),
            }
        }
        assert_eq!(checked, 1501 + 105);
    }

    #[test]
    fn sharp_s_sigma_and_turkish_i_follow_default_folding() {
        assert_eq!(full_case_fold("ß"), "ss");
        assert_eq!(full_case_fold("ẞ"), "ss");
        assert_eq!(full_case_fold("Σ"), "σ");
        assert_eq!(full_case_fold("ς"), "σ");
        assert_eq!(full_case_fold("I"), "i");
        assert_eq!(full_case_fold("\u{130}"), "i\u{307}");
        assert_eq!(
            full_case_fold("\u{131}"),
            "\u{131}",
            "dotless i has no default folding"
        );
    }

    #[test]
    fn case_folding_is_not_to_lowercase() {
        // CF-6: to_lowercase keeps ß, folding expands it.
        assert_eq!("ß".to_lowercase(), "ß");
        assert_ne!("ß".to_lowercase(), full_case_fold("ß"));
        // to_lowercase is context-sensitive for final sigma, folding is not.
        assert_eq!("ΟΔΟΣ".to_lowercase(), "οδος");
        assert_eq!(full_case_fold("ΟΔΟΣ"), "οδοσ");
    }
}
