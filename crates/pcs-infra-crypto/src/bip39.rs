//! BIP-39 encoding of 256 bits of entropy as 24 English words (ADR-0010 section 1).
//!
//! Only the word encoding is used. The BIP-39 seed (PBKDF2) and passphrase are not. The word list
//! is the official `english.txt` of the BIP-39 specification, vendored in `data/` and checked by
//! SHA-256 in a test (`2f5eed53...dbda`), so a corrupted or edited list is detected.
use pcs_ports::{CryptoError, RecoveryEntropy};
use sha2::{Digest, Sha256};
use std::sync::OnceLock;
use zeroize::Zeroizing;

const LIST: &str = include_str!("../data/bip39-english.txt");
pub const WORDS: usize = 24;

fn list() -> &'static Vec<&'static str> {
    static L: OnceLock<Vec<&'static str>> = OnceLock::new();
    L.get_or_init(|| LIST.lines().filter(|l| !l.is_empty()).collect())
}

/// Encodes entropy as 24 words separated by single spaces. The text is wiped when dropped.
pub fn entropy_to_phrase(e: &RecoveryEntropy) -> Zeroizing<String> {
    let checksum = Sha256::digest(e.0)[0];
    // 256 entropy bits followed by 8 checksum bits, read as 24 groups of 11 bits.
    let mut bits = Zeroizing::new([0u8; 33]);
    bits[..32].copy_from_slice(&e.0);
    bits[32] = checksum;
    let words = list();
    let mut out = Zeroizing::new(String::with_capacity(WORDS * 9));
    for i in 0..WORDS {
        let mut idx = 0usize;
        for b in 0..11 {
            let bit = i * 11 + b;
            let v = (bits[bit / 8] >> (7 - bit % 8)) & 1;
            idx = (idx << 1) | usize::from(v);
        }
        if i > 0 {
            out.push(' ');
        }
        out.push_str(words.get(idx).copied().unwrap_or("?"));
    }
    out
}

/// Decodes a typed phrase. Case and spacing do not matter. Everything else must be exact: the
/// number of words, every word, and the checksum. Errors name a position, never a word.
pub fn phrase_to_entropy(text: &str) -> Result<RecoveryEntropy, CryptoError> {
    let bad = |m: String| CryptoError::BadPhrase(m);
    let typed: Vec<String> = text.split_whitespace().map(str::to_lowercase).collect();
    if typed.len() != WORDS {
        return Err(bad(format!(
            "expected {WORDS} words, found {}",
            typed.len()
        )));
    }
    let words = list();
    let mut bits = Zeroizing::new([0u8; 33]);
    for (i, w) in typed.iter().enumerate() {
        let idx = words
            .binary_search(&w.as_str())
            .map_err(|_| bad(format!("word {} is not in the word list", i + 1)))?;
        for b in 0..11 {
            if (idx >> (10 - b)) & 1 == 1 {
                let bit = i * 11 + b;
                bits[bit / 8] |= 1 << (7 - bit % 8);
            }
        }
    }
    let mut e = [0u8; 32];
    e.copy_from_slice(&bits[..32]);
    let entropy = RecoveryEntropy(e);
    if Sha256::digest(entropy.0)[0] != bits[32] {
        return Err(bad(
            "the checksum does not match: a word is wrong or out of order".into(),
        ));
    }
    Ok(entropy)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn e(b: u8) -> RecoveryEntropy {
        RecoveryEntropy([b; 32])
    }

    #[test]
    fn the_vendored_list_is_the_official_one() {
        assert_eq!(list().len(), 2048);
        assert_eq!((list()[0], list()[2047]), ("abandon", "zoo"));
        assert!(
            list().windows(2).all(|w| w[0] < w[1]),
            "sorted, so binary search is valid"
        );
        let digest = Sha256::digest(LIST.as_bytes());
        let hex: String = digest.iter().map(|b| format!("{b:02x}")).collect();
        assert_eq!(
            hex,
            "2f5eed53a4727b4bf8880d8f3f199efc90e58503646d9ff8eff3a2ed3b24dbda"
        );
    }

    /// Vectors of the BIP-39 specification and of the Trezor suite, and a sequence. The expected
    /// phrases were also produced by an independent implementation (Python `hashlib`).
    #[test]
    fn k10_known_answer_vectors() {
        let zero = "abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon art";
        let ff = "zoo zoo zoo zoo zoo zoo zoo zoo zoo zoo zoo zoo zoo zoo zoo zoo zoo zoo zoo zoo zoo zoo zoo vote";
        let seven_f = "legal winner thank year wave sausage worth useful legal winner thank year wave sausage worth useful legal winner thank year wave sausage worth title";
        let eighty = "letter advice cage absurd amount doctor acoustic avoid letter advice cage absurd amount doctor acoustic avoid letter advice cage absurd amount doctor acoustic bless";
        for (b, phrase) in [(0x00u8, zero), (0xff, ff), (0x7f, seven_f), (0x80, eighty)] {
            assert_eq!(entropy_to_phrase(&e(b)).as_str(), phrase);
            assert_eq!(phrase_to_entropy(phrase).unwrap().0, [b; 32]);
        }
        let seq = RecoveryEntropy(std::array::from_fn(|i| i as u8));
        let seq_phrase = "abandon amount liar amount expire adjust cage candy arch gather drum bullet absurd math era live bid rhythm alien crouch range attend journey unaware";
        assert_eq!(entropy_to_phrase(&seq).as_str(), seq_phrase);
        assert_eq!(phrase_to_entropy(seq_phrase).unwrap().0, seq.0);
    }

    #[test]
    fn k6_incorrect_phrases_are_rejected_and_nothing_is_derived() {
        let good = entropy_to_phrase(&e(0x42)).to_string();
        // Case and spacing are forgiven.
        let messy = format!("  {}  ", good.to_uppercase().replace(' ', "   "));
        assert_eq!(phrase_to_entropy(&messy).unwrap().0, [0x42; 32]);
        // Wrong word counts.
        for n in [0usize, 1, 12, 23, 25] {
            let t = vec!["abandon"; n].join(" ");
            assert!(
                matches!(phrase_to_entropy(&t), Err(CryptoError::BadPhrase(_))),
                "{n} words"
            );
        }
        // A word that is not in the list.
        let words: Vec<&str> = good.split(' ').collect();
        let mut w = words.clone();
        w[5] = "notaword";
        let r = phrase_to_entropy(&w.join(" "));
        assert!(
            matches!(&r, Err(CryptoError::BadPhrase(m)) if m.contains("word 6") && !m.contains("notaword"))
        );
        // A valid word in the wrong place: the checksum catches a swap of two words (almost always).
        let mut w = words.clone();
        w.swap(0, 1);
        if words[0] != words[1] {
            assert!(phrase_to_entropy(&w.join(" ")).is_err());
        }
        // Every single-word substitution is caught by the checksum or the word list, except for the
        // 1 in 256 that collide: the check is 8 bits, which is stated, not hidden.
        let mut undetected = 0;
        for pos in 0..WORDS {
            for repl in ["abandon", "zoo", "legal", "winner"] {
                if words[pos] == repl {
                    continue;
                }
                let mut w = words.clone();
                w[pos] = repl;
                if phrase_to_entropy(&w.join(" ")).is_ok() {
                    undetected += 1;
                }
            }
        }
        assert!(undetected <= 2, "{undetected} substitutions went unnoticed");
    }

    #[test]
    fn round_trip_for_many_entropies() {
        let mut x = 0x1234_5678_9abc_def0u64;
        for _ in 0..500 {
            let mut b = [0u8; 32];
            for c in b.iter_mut() {
                x ^= x << 13;
                x ^= x >> 7;
                x ^= x << 17;
                *c = x as u8;
            }
            let ent = RecoveryEntropy(b);
            assert_eq!(phrase_to_entropy(&entropy_to_phrase(&ent)).unwrap().0, b);
        }
    }
}
