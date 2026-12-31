//! Wrapping of data keys and of older generations with AES-256-GCM (ADR-0010 section 3).
//!
//! Every wrap uses a 96-bit random nonce that is **claimed in a durable ledger before use**
//! (`UNIQUE(key_id, nonce)`), so no (key, nonce) pair is ever used twice, also across crashes. A
//! claim that collides is retried with a fresh nonce, at most 8 times.
use crate::keys::GenerationKeys;
use crate::rng::RandomSource;
use aes_gcm::aead::{Aead, Payload};
use aes_gcm::{Aes256Gcm, KeyInit};
use pcs_domain::{AssetId, KeyId};
use pcs_ports::{CryptoError, NonceLedger};
use zeroize::Zeroizing;

pub const NONCE_LEN: usize = 12;
pub const DEK_LEN: usize = 32;
pub const WRAPPED_DEK_LEN: usize = DEK_LEN + 16;
pub const MAX_NONCE_TRIES: usize = 8;
const LABEL_DEK: &[u8] = b"pcs/v1/dek";
const LABEL_CHAIN: &[u8] = b"pcs/v1/chain";

/// A random data encryption key. One per file version, never derived from anything.
pub struct Dek(pub(crate) Zeroizing<[u8; DEK_LEN]>);

impl Dek {
    pub fn generate(rng: &dyn RandomSource) -> Result<Self, CryptoError> {
        let mut k = Zeroizing::new([0u8; DEK_LEN]);
        rng.fill(&mut *k)?;
        Ok(Self(k))
    }
    #[cfg(test)]
    pub(crate) fn bytes(&self) -> [u8; DEK_LEN] {
        *self.0
    }
}

impl std::fmt::Debug for Dek {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Dek([REDACTED])")
    }
}

/// `"pcs/v1/dek" 0x00 key_id asset_id asset_version envelope_version scheme_version`.
/// It binds a wrapped data key to one object, so it cannot be moved to another file or version.
pub fn dek_aad(
    key_id: KeyId,
    asset_id: AssetId,
    asset_version: u32,
    envelope_version: u16,
    scheme_version: u16,
) -> Vec<u8> {
    let mut a = Vec::with_capacity(LABEL_DEK.len() + 1 + 16 + 16 + 4 + 2 + 2);
    a.extend_from_slice(LABEL_DEK);
    a.push(0);
    a.extend_from_slice(&key_id.as_bytes());
    a.extend_from_slice(&asset_id.as_bytes());
    a.extend_from_slice(&asset_version.to_be_bytes());
    a.extend_from_slice(&envelope_version.to_be_bytes());
    a.extend_from_slice(&scheme_version.to_be_bytes());
    a
}

/// `"pcs/v1/chain" 0x00 old_key_id new_key_id`.
pub fn chain_aad(old: KeyId, new: KeyId) -> Vec<u8> {
    let mut a = Vec::with_capacity(LABEL_CHAIN.len() + 1 + 32);
    a.extend_from_slice(LABEL_CHAIN);
    a.push(0);
    a.extend_from_slice(&old.as_bytes());
    a.extend_from_slice(&new.as_bytes());
    a
}

/// Claims a fresh nonce for `key_id`. Retries on a collision, then gives up.
pub fn claim_nonce(
    ledger: &dyn NonceLedger,
    rng: &dyn RandomSource,
    key_id: KeyId,
) -> Result<[u8; NONCE_LEN], CryptoError> {
    for _ in 0..MAX_NONCE_TRIES {
        let mut n = [0u8; NONCE_LEN];
        rng.fill(&mut n)?;
        match ledger.claim(key_id, &n) {
            Ok(true) => return Ok(n),
            Ok(false) => continue,
            Err(e) => return Err(CryptoError::Nonce(e)),
        }
    }
    Err(CryptoError::Nonce(format!(
        "no unused nonce after {MAX_NONCE_TRIES} tries"
    )))
}

fn cipher(key: &[u8; 32]) -> Result<Aes256Gcm, CryptoError> {
    Aes256Gcm::new_from_slice(key).map_err(|_| CryptoError::Random)
}

pub(crate) fn seal(
    key: &[u8; 32],
    nonce: &[u8; NONCE_LEN],
    aad: &[u8],
    msg: &[u8],
) -> Result<Vec<u8>, CryptoError> {
    cipher(key)?
        .encrypt(nonce.into(), Payload { msg, aad })
        .map_err(|_| CryptoError::AuthenticationFailed)
}

pub(crate) fn open(
    key: &[u8; 32],
    nonce: &[u8; NONCE_LEN],
    aad: &[u8],
    ct: &[u8],
) -> Result<Zeroizing<Vec<u8>>, CryptoError> {
    cipher(key)?
        .decrypt(nonce.into(), Payload { msg: ct, aad })
        .map(Zeroizing::new)
        .map_err(|_| CryptoError::AuthenticationFailed)
}

/// A data key wrapped under a generation KEK: the nonce and 32 + 16 bytes of ciphertext and tag.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WrappedDek {
    pub nonce: [u8; NONCE_LEN],
    pub ct: [u8; WRAPPED_DEK_LEN],
}

pub fn wrap_dek(
    keys: &GenerationKeys,
    ledger: &dyn NonceLedger,
    rng: &dyn RandomSource,
    dek: &Dek,
    aad: &[u8],
) -> Result<WrappedDek, CryptoError> {
    let nonce = claim_nonce(ledger, rng, keys.key_id)?;
    wrap_dek_with(&keys.rkek, nonce, dek, aad)
}

pub(crate) fn wrap_dek_with(
    kek: &[u8; 32],
    nonce: [u8; NONCE_LEN],
    dek: &Dek,
    aad: &[u8],
) -> Result<WrappedDek, CryptoError> {
    let ct = seal(kek, &nonce, aad, &*dek.0)?;
    let ct: [u8; WRAPPED_DEK_LEN] = ct
        .try_into()
        .map_err(|_| CryptoError::BadEnvelope("unexpected wrapped key length".into()))?;
    Ok(WrappedDek { nonce, ct })
}

pub fn unwrap_dek(kek: &[u8; 32], w: &WrappedDek, aad: &[u8]) -> Result<Dek, CryptoError> {
    let plain = open(kek, &w.nonce, aad, &w.ct)?;
    let k: [u8; DEK_LEN] = plain
        .as_slice()
        .try_into()
        .map_err(|_| CryptoError::BadEnvelope("unexpected data key length".into()))?;
    Ok(Dek(Zeroizing::new(k)))
}

/// `(nonce, ciphertext)` of `old` wrapped under `new`, for the key chain.
pub fn wrap_generation(
    new: &GenerationKeys,
    old: &GenerationKeys,
    ledger: &dyn NonceLedger,
    rng: &dyn RandomSource,
) -> Result<([u8; NONCE_LEN], Vec<u8>), CryptoError> {
    let nonce = claim_nonce(ledger, rng, new.key_id)?;
    let ct = seal(
        &new.rkek,
        &nonce,
        &chain_aad(old.key_id, new.key_id),
        &*old.rkek,
    )?;
    Ok((nonce, ct))
}

/// The older KEK, unwrapped with the newer one.
pub fn unwrap_generation(
    new_kek: &[u8; 32],
    old: KeyId,
    new: KeyId,
    nonce: &[u8],
    ct: &[u8],
) -> Result<Zeroizing<[u8; 32]>, CryptoError> {
    let nonce: [u8; NONCE_LEN] = nonce
        .try_into()
        .map_err(|_| CryptoError::BadEnvelope("chain nonce length".into()))?;
    let plain = open(new_kek, &nonce, &chain_aad(old, new), ct)?;
    let k: [u8; 32] = plain
        .as_slice()
        .try_into()
        .map_err(|_| CryptoError::BadEnvelope("chain key length".into()))?;
    Ok(Zeroizing::new(k))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::keys::derive_generation;
    use pcs_ports::RecoveryEntropy;
    use std::collections::HashSet;
    use std::sync::Mutex;

    #[derive(Debug, Default)]
    pub(crate) struct MemLedger(pub Mutex<HashSet<(KeyId, Vec<u8>)>>);
    impl NonceLedger for MemLedger {
        fn claim(&self, key_id: KeyId, nonce: &[u8]) -> Result<bool, String> {
            Ok(self.0.lock().unwrap().insert((key_id, nonce.to_vec())))
        }
    }

    /// Counts up, so a test knows every nonce that will ever be offered.
    #[derive(Debug, Default)]
    pub(crate) struct CountingRandom(pub Mutex<u64>);
    impl RandomSource for CountingRandom {
        fn fill(&self, buf: &mut [u8]) -> Result<(), CryptoError> {
            let mut c = self.0.lock().unwrap();
            for chunk in buf.chunks_mut(8) {
                *c += 1;
                let b = c.to_be_bytes();
                chunk.copy_from_slice(&b[..chunk.len()]);
            }
            Ok(())
        }
    }

    pub(crate) fn kid(n: u8) -> KeyId {
        KeyId::from_bytes([n; 16])
    }
    pub(crate) fn gen(seed: u8, id: u8) -> GenerationKeys {
        derive_generation(&RecoveryEntropy([seed; 32]), kid(id)).unwrap()
    }

    /// NIST SP 800-38D / the GCM specification, test case 16 (AES-256, 96-bit nonce, with AAD).
    #[test]
    fn aes_256_gcm_known_answer() {
        let h = |s: &str| -> Vec<u8> {
            (0..s.len())
                .step_by(2)
                .map(|i| u8::from_str_radix(&s[i..i + 2], 16).unwrap())
                .collect()
        };
        let key: [u8; 32] = h("feffe9928665731c6d6a8f9467308308feffe9928665731c6d6a8f9467308308")
            .try_into()
            .unwrap();
        let nonce: [u8; 12] = h("cafebabefacedbaddecaf888").try_into().unwrap();
        let aad = h("feedfacedeadbeeffeedfacedeadbeefabaddad2");
        let pt = h("d9313225f88406e5a55909c5aff5269a86a7a9531534f7da2e4c303d8a318a721c3c0c95956809532fcf0e2449a6b525b16aedf5aa0de657ba637b39");
        let ct = seal(&key, &nonce, &aad, &pt).unwrap();
        let expect = h("522dc1f099567d07f47f37a32a84427d643a8cdcbfe5c0c97598a2bd2555d1aa8cb08e48590dbb3da7b08b1056828838c5f61e6393ba7a0abcc9f662");
        let tag = h("76fc6ece0f4e1768cddf8853bb2d551b");
        assert_eq!(ct[..pt.len()], expect[..]);
        assert_eq!(ct[pt.len()..], tag[..]);
        assert_eq!(open(&key, &nonce, &aad, &ct).unwrap().as_slice(), &pt[..]);
    }

    #[test]
    fn k2_a_wrapped_key_round_trips_and_is_bound_to_its_object() {
        let g = gen(1, 1);
        let (ledger, rng) = (MemLedger::default(), CountingRandom::default());
        let dek = Dek::generate(&rng).unwrap();
        let asset = AssetId::from_bytes([9; 16]);
        let aad = dek_aad(g.key_id, asset, 3, 1, 1);
        let w = wrap_dek(&g, &ledger, &rng, &dek, &aad).unwrap();
        assert_eq!(unwrap_dek(&g.rkek, &w, &aad).unwrap().bytes(), dek.bytes());

        // Every part of the binding matters.
        for (name, other) in [
            (
                "asset",
                dek_aad(g.key_id, AssetId::from_bytes([8; 16]), 3, 1, 1),
            ),
            ("version", dek_aad(g.key_id, asset, 4, 1, 1)),
            ("key id", dek_aad(kid(2), asset, 3, 1, 1)),
            ("envelope version", dek_aad(g.key_id, asset, 3, 2, 1)),
            ("scheme version", dek_aad(g.key_id, asset, 3, 1, 2)),
        ] {
            assert_eq!(
                unwrap_dek(&g.rkek, &w, &other).unwrap_err(),
                CryptoError::AuthenticationFailed,
                "{name}"
            );
        }
        // The wrong key, and any flipped bit of the nonce or the ciphertext.
        assert!(unwrap_dek(&gen(2, 1).rkek, &w, &aad).is_err());
        for i in 0..NONCE_LEN {
            let mut t = w.clone();
            t.nonce[i] ^= 1;
            assert!(unwrap_dek(&g.rkek, &t, &aad).is_err(), "nonce byte {i}");
        }
        for i in 0..WRAPPED_DEK_LEN {
            let mut t = w.clone();
            t.ct[i] ^= 1;
            assert!(
                unwrap_dek(&g.rkek, &t, &aad).is_err(),
                "ciphertext byte {i}"
            );
        }
    }

    #[test]
    fn k3_nonces_are_claimed_before_use_retried_on_collision_and_bounded() {
        let g = gen(3, 3);
        let ledger = MemLedger::default();
        // A random source that offers the same nonce twice, then a new one.
        #[derive(Debug)]
        struct Replay(Mutex<Vec<[u8; 12]>>);
        impl RandomSource for Replay {
            fn fill(&self, buf: &mut [u8]) -> Result<(), CryptoError> {
                let n = self.0.lock().unwrap().remove(0);
                buf.copy_from_slice(&n[..buf.len()]);
                Ok(())
            }
        }
        let rng = Replay(Mutex::new(vec![[1; 12], [1; 12], [2; 12]]));
        // First claim takes [1;12]; the second wrap is offered [1;12] again, skips it, takes [2;12].
        let n1 = claim_nonce(&ledger, &rng, g.key_id).unwrap();
        assert_eq!(n1, [1; 12]);
        let n2 = claim_nonce(&ledger, &rng, g.key_id).unwrap();
        assert_eq!(n2, [2; 12], "a collision is retried with a new nonce");
        // Another key may use the same bytes: uniqueness is per key.
        let rng = Replay(Mutex::new(vec![[1; 12]]));
        assert_eq!(claim_nonce(&ledger, &rng, kid(9)).unwrap(), [1; 12]);
        // Bounded: eight collisions in a row end in an error, not a loop.
        let rng = Replay(Mutex::new(vec![[1; 12]; 8]));
        let err = claim_nonce(&ledger, &rng, g.key_id).unwrap_err();
        assert!(matches!(err, CryptoError::Nonce(_)), "{err:?}");
        // A failing ledger fails the wrap. It never proceeds with an unclaimed nonce.
        #[derive(Debug)]
        struct Broken;
        impl NonceLedger for Broken {
            fn claim(&self, _: KeyId, _: &[u8]) -> Result<bool, String> {
                Err("disk full".into())
            }
        }
        let dek = Dek::generate(&CountingRandom::default()).unwrap();
        assert!(matches!(
            wrap_dek(&g, &Broken, &CountingRandom::default(), &dek, b"aad"),
            Err(CryptoError::Nonce(_))
        ));
        // A failing random source is an error too.
        #[derive(Debug)]
        struct NoRandom;
        impl RandomSource for NoRandom {
            fn fill(&self, _: &mut [u8]) -> Result<(), CryptoError> {
                Err(CryptoError::Random)
            }
        }
        assert_eq!(
            claim_nonce(&ledger, &NoRandom, g.key_id).unwrap_err(),
            CryptoError::Random
        );
        assert_eq!(Dek::generate(&NoRandom).unwrap_err(), CryptoError::Random);
    }

    #[test]
    fn k3b_many_wraps_never_repeat_a_nonce() {
        let g = gen(4, 4);
        let (ledger, rng) = (MemLedger::default(), crate::OsRandom);
        let dek = Dek::generate(&rng).unwrap();
        let mut seen = HashSet::new();
        for _ in 0..5000 {
            let w = wrap_dek(&g, &ledger, &rng, &dek, b"a").unwrap();
            assert!(seen.insert(w.nonce), "a nonce repeated");
        }
        assert_eq!(ledger.0.lock().unwrap().len(), 5000);
    }

    #[test]
    fn k5_a_generation_is_wrapped_under_the_next_one_and_bound_to_both_ids() {
        let (old, new) = (gen(5, 1), gen(6, 2));
        let (ledger, rng) = (MemLedger::default(), CountingRandom::default());
        let (nonce, ct) = wrap_generation(&new, &old, &ledger, &rng).unwrap();
        let back = unwrap_generation(&new.rkek, old.key_id, new.key_id, &nonce, &ct).unwrap();
        assert_eq!(*back, *old.rkek);
        assert!(
            unwrap_generation(&new.rkek, new.key_id, old.key_id, &nonce, &ct).is_err(),
            "ids swapped"
        );
        assert!(
            unwrap_generation(&old.rkek, old.key_id, new.key_id, &nonce, &ct).is_err(),
            "wrong key"
        );
        let mut bad = ct.clone();
        bad[0] ^= 1;
        assert!(unwrap_generation(&new.rkek, old.key_id, new.key_id, &nonce, &bad).is_err());
    }
}
