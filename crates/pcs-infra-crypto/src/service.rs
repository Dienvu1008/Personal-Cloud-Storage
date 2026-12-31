//! `CryptoService`: the implementation of the `KeyService` and `PayloadCipher` ports.
//!
//! It holds no key material itself. Recovery KEKs live in the `DeviceKeyStore`, wrap nonces are
//! claimed in the `NonceLedger`, and every random byte comes from the injected `RandomSource`.
//! Encryption is a mechanism here, not a policy: whether an upload may be encrypted at all
//! (`recovery_state = CONFIRMED`, INV-26) is decided by the application before it calls in.
use crate::bip39;
use crate::envelope::{
    decrypt_stream, encrypt_stream, CountingHashWriter, Header, DEFAULT_SEGMENT, MAX_SEGMENT,
    MIN_SEGMENT,
};
use crate::keys::{derive_generation, GenerationKeys};
use crate::rng::RandomSource;
use crate::wrap::{
    claim_nonce, dek_aad, unwrap_dek, unwrap_generation, wrap_dek_with, wrap_generation, Dek,
    WrappedDek, NONCE_LEN, WRAPPED_DEK_LEN,
};
use pcs_domain::enums::KeyGenState;
use pcs_domain::security::{ChainEntry, KeyGeneration, ENVELOPE_VERSION, SCHEME_VERSION};
use pcs_domain::storage::EncryptionMeta;
use pcs_domain::{AssetId, KeyId, Millis, Sha256Digest};
use pcs_ports::{
    AssetMetadata, CryptoError, DecryptOutcome, DeviceKeyStore, EncryptOutcome, EncryptRequest,
    EnvelopeHeaderInfo, KeyService, NewGeneration, NonceLedger, PayloadCipher, RecoveryEntropy,
    Rotation,
};
use std::collections::HashMap;
use std::io::{Read, Write};
use std::sync::{Arc, Mutex};
use zeroize::Zeroizing;

pub struct CryptoService {
    keys: Arc<dyn DeviceKeyStore>,
    ledger: Arc<dyn NonceLedger>,
    rng: Arc<dyn RandomSource>,
    segment: u32,
    /// Fingerprints of the generations this process knows (public values, from the catalog).
    fingerprints: Mutex<HashMap<KeyId, [u8; 8]>>,
}

impl std::fmt::Debug for CryptoService {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CryptoService").finish_non_exhaustive()
    }
}

fn store_err(e: pcs_ports::KeyStoreError) -> CryptoError {
    CryptoError::Io(e.to_string())
}

impl CryptoService {
    pub fn new(
        keys: Arc<dyn DeviceKeyStore>,
        ledger: Arc<dyn NonceLedger>,
        rng: Arc<dyn RandomSource>,
    ) -> Self {
        Self {
            keys,
            ledger,
            rng,
            segment: DEFAULT_SEGMENT,
            fingerprints: Mutex::new(HashMap::new()),
        }
    }

    /// Another segment size (for tests and benchmarks). Within the limits the format allows.
    pub fn with_segment_size(mut self, bytes: u32) -> Result<Self, CryptoError> {
        if !(MIN_SEGMENT..=MAX_SEGMENT).contains(&bytes) {
            return Err(CryptoError::BadEnvelope("segment size out of range".into()));
        }
        self.segment = bytes;
        Ok(self)
    }

    /// Tells the service the public fingerprint of a generation that exists in the catalog, so that
    /// new envelopes can carry it. Call it for every generation after the catalog is opened.
    pub fn remember(&self, g: &KeyGeneration) {
        self.fingerprints
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(g.key_id, g.fingerprint);
    }

    fn fingerprint(&self, id: KeyId) -> Option<[u8; 8]> {
        self.fingerprints
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(&id)
            .copied()
    }

    fn kek(&self, id: KeyId) -> Result<Zeroizing<[u8; 32]>, CryptoError> {
        match self.keys.get(id).map_err(store_err)? {
            Some(k) => Ok(Zeroizing::new(k)),
            None => Err(CryptoError::KeyUnavailable),
        }
    }

    fn new_key_id(&self) -> Result<KeyId, CryptoError> {
        let mut b = [0u8; 16];
        self.rng.fill(&mut b)?;
        Ok(KeyId::from_bytes(b))
    }

    /// The 24 words for the user. Shown once, never stored.
    pub fn phrase(&self, e: &RecoveryEntropy) -> Zeroizing<String> {
        bip39::entropy_to_phrase(e)
    }

    /// The entropy of a typed phrase, or an error that names a position and never a word.
    pub fn entropy_from_phrase(&self, text: &str) -> Result<RecoveryEntropy, CryptoError> {
        bip39::phrase_to_entropy(text)
    }

    fn generate_generation(
        &self,
        now: Millis,
    ) -> Result<(NewGeneration, GenerationKeys), CryptoError> {
        let mut e = [0u8; 32];
        self.rng.fill(&mut e)?;
        let entropy = RecoveryEntropy(e);
        zeroize::Zeroize::zeroize(&mut e);
        let id = self.new_key_id()?;
        let keys = derive_generation(&entropy, id)?;
        let generation = KeyGeneration {
            key_id: id,
            scheme_version: SCHEME_VERSION,
            fingerprint: keys.fingerprint,
            state: KeyGenState::Active,
            created_at: now,
        };
        Ok((
            NewGeneration {
                generation,
                entropy,
            },
            keys,
        ))
    }
}

impl KeyService for CryptoService {
    fn create_generation(&self, now: Millis) -> Result<NewGeneration, CryptoError> {
        let (new, keys) = self.generate_generation(now)?;
        self.keys.put(keys.key_id, *keys.rkek).map_err(store_err)?;
        self.remember(&new.generation);
        Ok(new)
    }

    fn rotate(&self, old: &KeyGeneration, now: Millis) -> Result<Rotation, CryptoError> {
        let old_kek = self.kek(old.key_id)?;
        let old_keys = GenerationKeys {
            key_id: old.key_id,
            rkek: old_kek,
            fingerprint: old.fingerprint,
        };
        let (new, new_keys) = self.generate_generation(now)?;
        // The chain entry is made before the new key is stored: a failure leaves nothing half done.
        let (nonce, wrapped) = wrap_generation(&new_keys, &old_keys, &*self.ledger, &*self.rng)?;
        self.keys
            .put(new_keys.key_id, *new_keys.rkek)
            .map_err(store_err)?;
        self.remember(&new.generation);
        Ok(Rotation {
            chain: ChainEntry {
                old_key_id: old.key_id,
                new_key_id: new.generation.key_id,
                nonce: nonce.to_vec(),
                wrapped_old_kek: wrapped,
                created_at: now,
            },
            generation: new.generation,
            entropy: new.entropy,
        })
    }

    fn phrase_matches(&self, entropy: &RecoveryEntropy, generation: &KeyGeneration) -> bool {
        derive_generation(entropy, generation.key_id)
            .map(|k| k.fingerprint == generation.fingerprint)
            .unwrap_or(false)
    }

    fn unlock(
        &self,
        entropy: &RecoveryEntropy,
        candidates: &[KeyGeneration],
        chain: &[ChainEntry],
    ) -> Result<Vec<KeyId>, CryptoError> {
        let mut unlocked: Vec<KeyId> = Vec::new();
        for g in candidates {
            self.remember(g);
            let k = derive_generation(entropy, g.key_id)?;
            if k.fingerprint == g.fingerprint {
                self.keys.put(g.key_id, *k.rkek).map_err(store_err)?;
                unlocked.push(g.key_id);
            }
        }
        // Older generations are reached through the chain, newest first, until nothing changes.
        loop {
            let mut progressed = false;
            for c in chain {
                if unlocked.contains(&c.old_key_id) || !unlocked.contains(&c.new_key_id) {
                    continue;
                }
                let new_kek = self.kek(c.new_key_id)?;
                // A damaged or foreign chain entry does not unlock anything. It is not an error of
                // the whole operation: the other generations stay unlocked.
                if let Ok(old) = unwrap_generation(
                    &new_kek,
                    c.old_key_id,
                    c.new_key_id,
                    &c.nonce,
                    &c.wrapped_old_kek,
                ) {
                    self.keys.put(c.old_key_id, *old).map_err(store_err)?;
                    unlocked.push(c.old_key_id);
                    progressed = true;
                }
            }
            if !progressed {
                break;
            }
        }
        Ok(unlocked)
    }

    fn has_key(&self, key_id: KeyId) -> bool {
        matches!(self.keys.get(key_id), Ok(Some(_)))
    }

    fn rewrap_dek(
        &self,
        meta: &EncryptionMeta,
        asset_id: AssetId,
        asset_version: u32,
        to: KeyId,
    ) -> Result<EncryptionMeta, CryptoError> {
        let from_kek = self.kek(meta.key_id)?;
        let to_kek = self.kek(to)?;
        let wrapped = wrapped_from_meta(meta)?;
        let aad = dek_aad(
            meta.key_id,
            asset_id,
            asset_version,
            meta.envelope_version,
            meta.scheme_version,
        );
        let dek = unwrap_dek(&from_kek, &wrapped, &aad)?;
        let nonce = claim_nonce(&*self.ledger, &*self.rng, to)?;
        let aad_to = dek_aad(
            to,
            asset_id,
            asset_version,
            meta.envelope_version,
            meta.scheme_version,
        );
        let w = wrap_dek_with(&to_kek, nonce, &dek, &aad_to)?;
        Ok(EncryptionMeta {
            key_id: to,
            scheme_version: meta.scheme_version,
            envelope_version: meta.envelope_version,
            wrap_nonce: w.nonce.to_vec(),
            wrapped_dek: w.ct.to_vec(),
        })
    }
}

fn wrapped_from_meta(m: &EncryptionMeta) -> Result<WrappedDek, CryptoError> {
    let nonce: [u8; NONCE_LEN] = m
        .wrap_nonce
        .as_slice()
        .try_into()
        .map_err(|_| CryptoError::BadEnvelope("wrap nonce length".into()))?;
    let ct: [u8; WRAPPED_DEK_LEN] = m
        .wrapped_dek
        .as_slice()
        .try_into()
        .map_err(|_| CryptoError::BadEnvelope("wrapped key length".into()))?;
    Ok(WrappedDek { nonce, ct })
}

impl PayloadCipher for CryptoService {
    fn encrypt(
        &self,
        req: &EncryptRequest,
        src: &mut dyn Read,
        dst: &mut dyn Write,
    ) -> Result<EncryptOutcome, CryptoError> {
        let kek = self.kek(req.key_id)?;
        let fingerprint = self
            .fingerprint(req.key_id)
            .ok_or(CryptoError::KeyUnavailable)?;
        let dek = Dek::generate(&*self.rng)?;
        let aad = dek_aad(
            req.key_id,
            req.asset_id,
            req.asset_version,
            ENVELOPE_VERSION,
            SCHEME_VERSION,
        );
        let nonce = claim_nonce(&*self.ledger, &*self.rng, req.key_id)?;
        let wrapped = wrap_dek_with(&kek, nonce, &dek, &aad)?;
        let mut nonce_prefix = [0u8; 7];
        self.rng.fill(&mut nonce_prefix)?;
        let header = Header {
            envelope_version: ENVELOPE_VERSION,
            scheme_version: SCHEME_VERSION,
            segment_size: self.segment,
            key_id: req.key_id,
            fingerprint,
            wrap_nonce: wrapped.nonce,
            wrapped_dek: wrapped.ct,
            nonce_prefix,
            asset_id: req.asset_id,
            asset_version: req.asset_version,
            plaintext_size: req.metadata.plaintext_size,
        };
        let metadata = serde_json::to_vec(&req.metadata)
            .map_err(|_| CryptoError::BadEnvelope("metadata".into()))?;
        let mut out = CountingHashWriter::new(dst);
        encrypt_stream(&dek, &header, &metadata, src, &mut out)?;
        let (payload_size, hash) = out.finish();
        Ok(EncryptOutcome {
            payload_hash: Sha256Digest(hash),
            payload_size,
            encryption: EncryptionMeta {
                key_id: req.key_id,
                scheme_version: SCHEME_VERSION,
                envelope_version: ENVELOPE_VERSION,
                wrap_nonce: wrapped.nonce.to_vec(),
                wrapped_dek: wrapped.ct.to_vec(),
            },
        })
    }

    fn decrypt(
        &self,
        src: &mut dyn Read,
        dst: &mut dyn Write,
    ) -> Result<DecryptOutcome, CryptoError> {
        let header = Header::read(src)?;
        let kek = self.kek(header.key_id)?;
        let aad = dek_aad(
            header.key_id,
            header.asset_id,
            header.asset_version,
            header.envelope_version,
            header.scheme_version,
        );
        let wrapped = WrappedDek {
            nonce: header.wrap_nonce,
            ct: header.wrapped_dek,
        };
        let dek = unwrap_dek(&kek, &wrapped, &aad)?;
        let done = decrypt_stream(&dek, &header, src, dst)?;
        let metadata: AssetMetadata = serde_json::from_slice(&done.metadata)
            .map_err(|_| CryptoError::BadEnvelope("metadata".into()))?;
        Ok(DecryptOutcome {
            asset_id: header.asset_id,
            asset_version: header.asset_version,
            key_id: header.key_id,
            metadata,
            plaintext_hash: Sha256Digest(done.plaintext_hash),
            plaintext_size: done.plaintext_size,
        })
    }

    fn read_header(&self, src: &mut dyn Read) -> Result<EnvelopeHeaderInfo, CryptoError> {
        let h = Header::read(src)?;
        Ok(EnvelopeHeaderInfo {
            scheme_version: h.scheme_version,
            envelope_version: h.envelope_version,
            key_id: h.key_id,
            fingerprint: h.fingerprint,
            asset_id: h.asset_id,
            asset_version: h.asset_version,
        })
    }
}
