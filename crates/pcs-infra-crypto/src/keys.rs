//! Key derivation for one key generation (ADR-0010 section 2).
//!
//! ```text
//! E (32 B, CSPRNG) --HKDF-Extract(salt "PCS-RK-SALT-v1")--> PRK_g
//!   PRK_g --HKDF-Expand("pcs/v1/recovery-kek" 0x00 key_id, 32)--> RKEK_g   (wraps data keys, never content)
//!   PRK_g --HKDF-Expand("pcs/v1/fingerprint"  0x00 key_id, 32)--> first 8 bytes: the fingerprint
//! ```
//! `E` is never used as a key. Labels are a closed registry: a label is never reused.
use hkdf::Hkdf;
use pcs_domain::KeyId;
use pcs_ports::{CryptoError, RecoveryEntropy};
use sha2::Sha256;
use zeroize::Zeroizing;

pub const SALT: &[u8] = b"PCS-RK-SALT-v1";
pub const LABEL_KEK: &[u8] = b"pcs/v1/recovery-kek";
pub const LABEL_FINGERPRINT: &[u8] = b"pcs/v1/fingerprint";

/// The secret and the public check value of one generation.
pub struct GenerationKeys {
    pub key_id: KeyId,
    /// The recovery KEK. Wraps data keys and older generations only.
    pub rkek: Zeroizing<[u8; 32]>,
    pub fingerprint: [u8; 8],
}

impl std::fmt::Debug for GenerationKeys {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("GenerationKeys")
            .field("key_id", &self.key_id)
            .field("rkek", &"[REDACTED]")
            .field("fingerprint", &self.fingerprint)
            .finish()
    }
}

fn info(label: &[u8], key_id: KeyId) -> Vec<u8> {
    let mut v = Vec::with_capacity(label.len() + 17);
    v.extend_from_slice(label);
    v.push(0x00);
    v.extend_from_slice(&key_id.as_bytes());
    v
}

/// Derives the keys of the generation named `key_id` from the recovery entropy.
pub fn derive_generation(
    e: &RecoveryEntropy,
    key_id: KeyId,
) -> Result<GenerationKeys, CryptoError> {
    let hk = Hkdf::<Sha256>::new(Some(SALT), &e.0);
    let mut rkek = Zeroizing::new([0u8; 32]);
    hk.expand(&info(LABEL_KEK, key_id), &mut *rkek)
        .map_err(|_| CryptoError::Random)?;
    let mut fpr = Zeroizing::new([0u8; 32]);
    hk.expand(&info(LABEL_FINGERPRINT, key_id), &mut *fpr)
        .map_err(|_| CryptoError::Random)?;
    let mut fingerprint = [0u8; 8];
    fingerprint.copy_from_slice(&fpr[..8]);
    Ok(GenerationKeys {
        key_id,
        rkek,
        fingerprint,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn kid(n: u8) -> KeyId {
        KeyId::from_bytes([n; 16])
    }

    /// RFC 5869, test case 1 (SHA-256). It checks the HKDF primitive this module relies on.
    #[test]
    fn hkdf_known_answer_rfc5869_case_1() {
        let ikm = [0x0bu8; 22];
        let salt: Vec<u8> = (0x00..=0x0c).collect();
        let info: Vec<u8> = (0xf0..=0xf9).collect();
        let hk = Hkdf::<Sha256>::new(Some(&salt), &ikm);
        let mut okm = [0u8; 42];
        hk.expand(&info, &mut okm).unwrap();
        let hex: String = okm.iter().map(|b| format!("{b:02x}")).collect();
        assert_eq!(
            hex,
            "3cb25f25faacd57a90434f64d0362f2a2d2d0a90cf1a5a4c5db02d56ecc4c5bf34007208d5b887185865"
        );
    }

    /// Fixed vectors for `derive_generation`. They fix the labels and the salt: a change to either
    /// would make every existing phrase derive a different key, so it must fail this test.
    #[test]
    fn k1_derivation_is_stable_separated_and_bound_to_the_key_id() {
        let e = RecoveryEntropy([0x11; 32]);
        let a = derive_generation(&e, kid(1)).unwrap();
        let a2 = derive_generation(&e, kid(1)).unwrap();
        assert_eq!(
            (*a.rkek, a.fingerprint),
            (*a2.rkek, a2.fingerprint),
            "deterministic"
        );
        let hex = |b: &[u8]| b.iter().map(|x| format!("{x:02x}")).collect::<String>();
        assert_eq!(hex(&a.fingerprint), FIXED_FINGERPRINT);
        assert_eq!(hex(&*a.rkek), FIXED_RKEK);

        let other_id = derive_generation(&e, kid(2)).unwrap();
        assert_ne!(*a.rkek, *other_id.rkek, "another key id, another KEK");
        let other_entropy = derive_generation(&RecoveryEntropy([0x12; 32]), kid(1)).unwrap();
        assert_ne!(*a.rkek, *other_entropy.rkek);
        assert_ne!(a.fingerprint, other_entropy.fingerprint);
        assert_ne!(
            &a.rkek[..8],
            &a.fingerprint[..],
            "the fingerprint is not a part of the key"
        );
        assert_ne!(&*a.rkek, &e.0, "the entropy is never the key");
    }

    #[test]
    fn debug_output_never_shows_key_material() {
        let g = derive_generation(&RecoveryEntropy([0x77; 32]), kid(3)).unwrap();
        let shown = format!("{g:?}");
        let rkek_hex: String = g.rkek.iter().map(|b| format!("{b:02x}")).collect();
        assert!(
            shown.contains("REDACTED") && !shown.contains(&rkek_hex),
            "{shown}"
        );
        assert!(format!("{:?}", RecoveryEntropy([0x77; 32])).contains("REDACTED"));
    }

    // Produced once by this code and cross-checked with an independent implementation (Python,
    // `hmac` and `hashlib`) in the M4 evidence. They are fixed here so that a change is noticed.
    const FIXED_FINGERPRINT: &str = "a371f3959144c22c";
    const FIXED_RKEK: &str = "d06b355eb6f24cdb5f54a9b70b83a192bac887f34489122f04adc9d1d4c022ba";
}
