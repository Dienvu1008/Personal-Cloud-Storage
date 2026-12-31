//! M4 security tests for `CryptoService` (ADR-0010 validation table: K-1, K-3, K-4, K-5, K-7, K-8,
//! K-9). Envelopes are made with a small segment size (4 KiB) so that every byte of a three-segment
//! file can be damaged in turn.
use pcs_domain::enums::KeyGenState;
use pcs_domain::security::KeyGeneration;
use pcs_domain::storage::EncryptionMeta;
use pcs_domain::{AssetId, KeyId, Sha256Digest};
use pcs_infra_crypto::{CryptoService, OsRandom, RandomSource};
use pcs_ports::*;
use sha2::{Digest, Sha256};
use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex};

const SEG: usize = 4096;

#[derive(Debug, Default)]
struct MemKeys {
    map: Mutex<HashMap<KeyId, [u8; 32]>>,
    fail_put: Mutex<bool>,
}
impl DeviceKeyStore for MemKeys {
    fn put(&self, id: KeyId, key: [u8; 32]) -> Result<(), KeyStoreError> {
        if *self.fail_put.lock().unwrap() {
            return Err(KeyStoreError::Unavailable("locked".into()));
        }
        self.map.lock().unwrap().insert(id, key);
        Ok(())
    }
    fn get(&self, id: KeyId) -> Result<Option<[u8; 32]>, KeyStoreError> {
        Ok(self.map.lock().unwrap().get(&id).copied())
    }
    fn delete(&self, id: KeyId) -> Result<(), KeyStoreError> {
        self.map.lock().unwrap().remove(&id);
        Ok(())
    }
}

#[derive(Debug, Default)]
struct MemLedger(Mutex<HashSet<(KeyId, Vec<u8>)>>);
impl NonceLedger for MemLedger {
    fn claim(&self, id: KeyId, n: &[u8]) -> Result<bool, String> {
        Ok(self.0.lock().unwrap().insert((id, n.to_vec())))
    }
}

#[derive(Debug)]
struct NoRandom;
impl RandomSource for NoRandom {
    fn fill(&self, _: &mut [u8]) -> Result<(), CryptoError> {
        Err(CryptoError::Random)
    }
}

struct Device {
    keys: Arc<MemKeys>,
    svc: CryptoService,
}

/// A "device": its own key store, over a ledger that may be shared with another device.
fn device(ledger: &Arc<MemLedger>) -> Device {
    let keys = Arc::new(MemKeys::default());
    let svc = CryptoService::new(keys.clone(), ledger.clone(), Arc::new(OsRandom))
        .with_segment_size(SEG as u32)
        .unwrap();
    Device { keys, svc }
}

fn data(n: usize, seed: u8) -> Vec<u8> {
    (0..n)
        .map(|i| ((i * 7 + usize::from(seed)) % 251) as u8)
        .collect()
}

fn sha(b: &[u8]) -> Sha256Digest {
    Sha256Digest(Sha256::digest(b).into())
}

fn request(asset: u8, version: u32, key: KeyId, plain: &[u8]) -> EncryptRequest {
    EncryptRequest {
        asset_id: AssetId::from_bytes([asset; 16]),
        asset_version: version,
        key_id: key,
        metadata: AssetMetadata {
            original_name: "Report \u{e9}.pdf".into(),
            mime_type: "application/pdf".into(),
            plaintext_size: plain.len() as u64,
            plaintext_hash: Some(sha(plain)),
            created_at: 1_700_000_000_000,
        },
    }
}

fn seal(d: &Device, asset: u8, key: KeyId, plain: &[u8]) -> (Vec<u8>, EncryptOutcome) {
    let mut out = Vec::new();
    let o = d
        .svc
        .encrypt(&request(asset, 1, key, plain), &mut &plain[..], &mut out)
        .expect("encrypt");
    (out, o)
}

fn unseal(d: &Device, env: &[u8]) -> (Result<DecryptOutcome, CryptoError>, Vec<u8>) {
    let mut out = Vec::new();
    let r = d.svc.decrypt(&mut &env[..], &mut out);
    (r, out)
}

#[test]
fn k1_a_generation_is_random_distinct_stored_and_never_half_made() {
    let l = Arc::new(MemLedger::default());
    let d = device(&l);
    let a = d.svc.create_generation(10).unwrap();
    let b = d.svc.create_generation(11).unwrap();
    assert_ne!(a.generation.key_id, b.generation.key_id);
    assert_ne!(a.generation.fingerprint, b.generation.fingerprint);
    assert_ne!(a.entropy.0, b.entropy.0);
    assert_eq!(
        (a.generation.state, a.generation.scheme_version),
        (KeyGenState::Active, 1)
    );
    assert!(d.svc.has_key(a.generation.key_id) && d.svc.has_key(b.generation.key_id));
    // The phrase is a faithful encoding of the entropy and matches the generation.
    let words = d.svc.phrase(&a.entropy);
    assert_eq!(words.split(' ').count(), 24);
    let back = d.svc.entropy_from_phrase(&words).unwrap();
    assert!(d.svc.phrase_matches(&back, &a.generation));
    assert!(!d.svc.phrase_matches(&back, &b.generation));

    // A failing random source fails the call and stores nothing.
    let keys = Arc::new(MemKeys::default());
    let broken = CryptoService::new(keys.clone(), l.clone(), Arc::new(NoRandom));
    assert_eq!(
        broken.create_generation(1).unwrap_err(),
        CryptoError::Random
    );
    assert!(keys.map.lock().unwrap().is_empty());
    // A failing key store fails the call too. The generation is not announced as usable.
    let keys = Arc::new(MemKeys::default());
    *keys.fail_put.lock().unwrap() = true;
    let svc = CryptoService::new(keys.clone(), l.clone(), Arc::new(OsRandom));
    assert!(matches!(svc.create_generation(1), Err(CryptoError::Io(_))));
    assert!(keys.map.lock().unwrap().is_empty());
}

#[test]
fn k4_envelopes_round_trip_for_every_size_and_describe_themselves() {
    let l = Arc::new(MemLedger::default());
    let d = device(&l);
    let g = d.svc.create_generation(1).unwrap().generation;
    for n in [0, 1, SEG - 1, SEG, SEG + 1, 2 * SEG, 3 * SEG + 17, 100_000] {
        let plain = data(n, 3);
        let (env, o) = seal(&d, 5, g.key_id, &plain);
        assert_eq!(o.payload_size, env.len() as u64, "size {n}");
        assert_eq!(
            o.payload_hash,
            sha(&env),
            "size {n}: the payload hash is the hash of what is stored"
        );
        let segments = (n / SEG) + 1;
        assert!(env.len() >= 135 + 4 + 16 + n + 16 * segments, "size {n}");
        let (r, out) = unseal(&d, &env);
        let r = r.unwrap_or_else(|e| panic!("size {n}: {e}"));
        assert_eq!(out, plain, "size {n}");
        assert_eq!(
            (r.plaintext_size, r.plaintext_hash),
            (n as u64, sha(&plain))
        );
        assert_eq!(r.metadata.original_name, "Report \u{e9}.pdf");
        assert_eq!(
            (r.asset_id, r.asset_version, r.key_id),
            (AssetId::from_bytes([5; 16]), 1, g.key_id)
        );
    }
    // The header is readable with no key at all (recovery capability 2).
    let (env, _) = seal(&d, 5, g.key_id, &data(10, 1));
    let empty = device(&l);
    let h = empty.svc.read_header(&mut &env[..]).unwrap();
    assert_eq!(
        (h.key_id, h.fingerprint, h.asset_id),
        (g.key_id, g.fingerprint, AssetId::from_bytes([5; 16]))
    );
    // Two encryptions of the same file differ completely (fresh data key and nonces).
    let (again, _) = seal(&d, 5, g.key_id, &data(10, 1));
    assert_ne!(env, again);
    assert_eq!(env[..4], *b"PCSE");
}

/// Damaging any byte, or cutting, extending, dropping, repeating or swapping segments, never
/// yields a successful decryption. What was written before the failure is a whole number of
/// authenticated segments and a prefix of the real plaintext.
#[test]
fn k4_tampering_is_always_detected() {
    let l = Arc::new(MemLedger::default());
    let d = device(&l);
    let g = d.svc.create_generation(1).unwrap().generation;
    let plain = data(3 * SEG + 100, 9);
    let (env, _) = seal(&d, 1, g.key_id, &plain);
    let check = |label: String, mutated: &[u8]| {
        let (r, out) = unseal(&d, mutated);
        assert!(r.is_err(), "{label}: tampering was not detected");
        assert!(
            plain.starts_with(&out),
            "{label}: released bytes are not a prefix of the plaintext"
        );
        assert_eq!(
            out.len() % SEG,
            0,
            "{label}: a partial segment was released"
        );
    };
    // Every bit position of the header, and a bit in many places after it.
    for i in 0..env.len() {
        let dense = i < 135 + 4 + 40 || i % 61 == 0 || i + 40 > env.len();
        if !dense {
            continue;
        }
        let mut m = env.clone();
        m[i] ^= 1 << (i % 8);
        check(format!("bit flip at byte {i}"), &m);
    }
    // Truncation at every length, extension, and the structure of the segments.
    for cut in 0..env.len() {
        check(format!("cut at {cut}"), &env[..cut]);
    }
    let mut ext = env.clone();
    ext.push(0);
    check("one extra byte".into(), &ext);
    let seg_ct = SEG + 16;
    let first = 135 + 4 + metadata_len(&env) as usize;
    let s = |k: usize| first + k * seg_ct..(first + (k + 1) * seg_ct).min(env.len());
    let mut swapped = env.clone();
    swapped[s(0)].copy_from_slice(&env[s(1)]);
    swapped[s(1)].copy_from_slice(&env[s(0)]);
    check("segments 0 and 1 swapped".into(), &swapped);
    let mut dup = env[..s(1).end].to_vec();
    dup.extend_from_slice(&env[s(1)]);
    dup.extend_from_slice(&env[s(2).start..]);
    check("segment 1 repeated".into(), &dup);
    let mut dropped = env[..s(1).start].to_vec();
    dropped.extend_from_slice(&env[s(2).start..]);
    check("segment 1 dropped".into(), &dropped);
    // A valid envelope of another asset with this one's payload: the header binds the payload.
    let (other, _) = seal(&d, 2, g.key_id, &plain);
    let mut grafted = other[..135].to_vec();
    grafted.extend_from_slice(&env[135..]);
    check("header of another envelope".into(), &grafted);
}

fn metadata_len(env: &[u8]) -> u32 {
    u32::from_be_bytes([env[135], env[136], env[137], env[138]])
}

#[test]
fn k4_a_wrong_or_missing_key_is_reported_as_such() {
    let l = Arc::new(MemLedger::default());
    let d = device(&l);
    let g = d.svc.create_generation(1).unwrap().generation;
    let (env, _) = seal(&d, 1, g.key_id, &data(5000, 2));
    // No key on this device.
    let other = device(&l);
    assert_eq!(
        unseal(&other, &env).0.unwrap_err(),
        CryptoError::KeyUnavailable
    );
    // A key with the right id and the wrong bytes (a corrupted key store).
    other.keys.put(g.key_id, [0x42; 32]).unwrap();
    let (r, out) = unseal(&other, &env);
    assert_eq!(r.unwrap_err(), CryptoError::AuthenticationFailed);
    assert!(
        out.is_empty(),
        "nothing is released when the data key cannot be unwrapped"
    );
    // The original device still reads it.
    assert!(unseal(&d, &env).0.is_ok());
}

#[test]
fn k5_rotation_keeps_old_objects_readable_and_unlocks_them_through_the_chain() {
    let l = Arc::new(MemLedger::default());
    let d = device(&l);
    let g1 = d.svc.create_generation(1).unwrap();
    let old_plain = data(9000, 4);
    let (old_env, _) = seal(&d, 1, g1.generation.key_id, &old_plain);

    let rot = d.svc.rotate(&g1.generation, 2).unwrap();
    assert_eq!(rot.chain.old_key_id, g1.generation.key_id);
    assert_eq!(rot.chain.new_key_id, rot.generation.key_id);
    let new_plain = data(7000, 5);
    let (new_env, _) = seal(&d, 2, rot.generation.key_id, &new_plain);
    // No stored object was touched: the old envelope still names the old key and still opens.
    assert_eq!(unseal(&d, &old_env).1, old_plain);

    let candidates = vec![g1.generation.clone(), rot.generation.clone()];
    let chain = vec![rot.chain.clone()];

    // A clean install with only the NEWEST phrase and the chain reads everything.
    let fresh = device(&l);
    let unlocked = fresh.svc.unlock(&rot.entropy, &candidates, &chain).unwrap();
    assert_eq!(unlocked.len(), 2);
    assert_eq!(unseal(&fresh, &old_env).1, old_plain);
    assert_eq!(unseal(&fresh, &new_env).1, new_plain);

    // Limit (a): the newest phrase WITHOUT the chain cannot read old-generation objects.
    let no_chain = device(&l);
    assert_eq!(
        no_chain.svc.unlock(&rot.entropy, &candidates, &[]).unwrap(),
        vec![rot.generation.key_id]
    );
    assert_eq!(
        unseal(&no_chain, &old_env).0.unwrap_err(),
        CryptoError::KeyUnavailable
    );
    assert_eq!(unseal(&no_chain, &new_env).1, new_plain);

    // The OLD phrase alone still reads old objects, and cannot read the new ones.
    let old_only = device(&l);
    assert_eq!(
        old_only
            .svc
            .unlock(&g1.entropy, &candidates, &chain)
            .unwrap(),
        vec![g1.generation.key_id]
    );
    assert_eq!(unseal(&old_only, &old_env).1, old_plain);
    assert_eq!(
        unseal(&old_only, &new_env).0.unwrap_err(),
        CryptoError::KeyUnavailable
    );

    // Rewrap of a catalog copy: another key, the same data key, the object is unchanged.
    let (_, outcome) = seal(&d, 3, g1.generation.key_id, &data(100, 1));
    let moved = d
        .svc
        .rewrap_dek(
            &outcome.encryption,
            AssetId::from_bytes([3; 16]),
            1,
            rot.generation.key_id,
        )
        .unwrap();
    assert_eq!(moved.key_id, rot.generation.key_id);
    assert_ne!(moved.wrapped_dek, outcome.encryption.wrapped_dek);
    // Binding: the same copy cannot be rewrapped for another asset or version.
    assert!(d
        .svc
        .rewrap_dek(
            &outcome.encryption,
            AssetId::from_bytes([4; 16]),
            1,
            rot.generation.key_id
        )
        .is_err());
    assert!(d
        .svc
        .rewrap_dek(
            &outcome.encryption,
            AssetId::from_bytes([3; 16]),
            2,
            rot.generation.key_id
        )
        .is_err());
}

#[test]
fn k7_damaged_key_metadata_never_unlocks_or_rewraps_anything() {
    let l = Arc::new(MemLedger::default());
    let d = device(&l);
    let g1 = d.svc.create_generation(1).unwrap();
    let rot = d.svc.rotate(&g1.generation, 2).unwrap();
    let candidates = vec![g1.generation.clone(), rot.generation.clone()];

    // Every flipped byte of the chain entry leaves the old generation locked, never a wrong key.
    for i in 0..rot.chain.wrapped_old_kek.len() {
        let mut c = rot.chain.clone();
        c.wrapped_old_kek[i] ^= 1;
        let fresh = device(&l);
        let unlocked = fresh.svc.unlock(&rot.entropy, &candidates, &[c]).unwrap();
        assert_eq!(unlocked, vec![rot.generation.key_id], "byte {i}");
        assert!(!fresh.svc.has_key(g1.generation.key_id));
    }
    let mut short = rot.chain.clone();
    short.nonce.pop();
    assert_eq!(
        device(&l)
            .svc
            .unlock(&rot.entropy, &candidates, &[short])
            .unwrap()
            .len(),
        1
    );

    // A chain entry naming the wrong generations is not believed either.
    let mut swapped = rot.chain.clone();
    std::mem::swap(&mut swapped.old_key_id, &mut swapped.new_key_id);
    assert_eq!(
        device(&l)
            .svc
            .unlock(&rot.entropy, &candidates, &[swapped])
            .unwrap()
            .len(),
        1
    );

    // A damaged catalog copy of a wrapped data key.
    let (_, o) = seal(&d, 7, g1.generation.key_id, &data(50, 1));
    let aid = AssetId::from_bytes([7; 16]);
    for i in 0..o.encryption.wrapped_dek.len() {
        let mut m: EncryptionMeta = o.encryption.clone();
        m.wrapped_dek[i] ^= 1;
        assert!(
            d.svc.rewrap_dek(&m, aid, 1, rot.generation.key_id).is_err(),
            "byte {i}"
        );
    }
    let mut short = o.encryption.clone();
    short.wrapped_dek.pop();
    assert!(matches!(
        d.svc.rewrap_dek(&short, aid, 1, rot.generation.key_id),
        Err(CryptoError::BadEnvelope(_))
    ));
}

#[test]
fn k8_a_clean_install_recovers_encrypted_files_from_the_phrase_alone() {
    let l = Arc::new(MemLedger::default());
    let d = device(&l);
    let g = d.svc.create_generation(1).unwrap();
    let plain = data(20_000, 6);
    let (env, _) = seal(&d, 1, g.generation.key_id, &plain);
    let words = d.svc.phrase(&g.entropy).to_string();
    drop(d); // the whole device is gone

    // New device: only the stored object and the typed words. The key id comes from the header.
    let fresh = device(&l);
    let header = fresh.svc.read_header(&mut &env[..]).unwrap();
    let typed = fresh
        .svc
        .entropy_from_phrase(&words.to_uppercase())
        .unwrap();
    let candidate = KeyGeneration {
        key_id: header.key_id,
        scheme_version: header.scheme_version,
        fingerprint: header.fingerprint,
        state: KeyGenState::Active,
        created_at: 0,
    };
    let unlocked = fresh
        .svc
        .unlock(&typed, std::slice::from_ref(&candidate), &[])
        .unwrap();
    assert_eq!(unlocked, vec![header.key_id]);
    let (r, out) = unseal(&fresh, &env);
    let r = r.unwrap();
    assert_eq!(out, plain);
    assert_eq!(
        r.metadata.original_name, "Report \u{e9}.pdf",
        "asset identity comes out of the object itself"
    );

    // A mistyped phrase: rejected, or a different key that unlocks nothing. Never a partial result.
    let mut w: Vec<&str> = words.split(' ').collect();
    w[3] = if w[3] == "zoo" { "abandon" } else { "zoo" };
    let bad = device(&l);
    match bad.svc.entropy_from_phrase(&w.join(" ")) {
        Err(CryptoError::BadPhrase(_)) => {}
        Ok(e2) => {
            assert!(bad.svc.unlock(&e2, &[candidate], &[]).unwrap().is_empty());
            assert!(!bad.svc.has_key(header.key_id));
        }
        Err(e) => panic!("{e}"),
    }
    assert_eq!(
        unseal(&bad, &env).0.unwrap_err(),
        CryptoError::KeyUnavailable
    );
}

/// K-9: key material, the phrase and plaintext never appear in a `Debug` or error string.
#[test]
fn k9_secrets_never_appear_in_debug_or_error_text() {
    let l = Arc::new(MemLedger::default());
    let d = device(&l);
    let g = d.svc.create_generation(1).unwrap();
    let canary_plain = b"CANARY-PLAINTEXT-9f3a-do-not-print".to_vec();
    let (env, outcome) = seal(&d, 1, g.generation.key_id, &canary_plain);
    let words = d.svc.phrase(&g.entropy).to_string();
    let kek = d.keys.map.lock().unwrap()[&g.generation.key_id];

    let mut shown = vec![
        format!("{d:?}", d = d.svc),
        format!("{:?}", g.entropy),
        format!("{:?}", g.generation),
    ];
    // Errors from every failing path.
    let mut errors: Vec<CryptoError> = Vec::new();
    for i in [0usize, 40, 100, 140, env.len() - 1] {
        let mut m = env.clone();
        m[i] ^= 1;
        errors.push(unseal(&d, &m).0.unwrap_err());
    }
    errors.push(unseal(&device(&l), &env).0.unwrap_err());
    errors.push(
        d.svc
            .entropy_from_phrase(&words.replace(' ', " x "))
            .unwrap_err(),
    );
    errors.push(d.svc.entropy_from_phrase("one two").unwrap_err());
    errors.push(
        d.svc
            .rewrap_dek(
                &outcome.encryption,
                AssetId::from_bytes([9; 16]),
                1,
                g.generation.key_id,
            )
            .unwrap_err(),
    );
    for e in &errors {
        shown.push(format!("{e:?}"));
        shown.push(format!("{e}"));
    }
    let hex = |b: &[u8]| b.iter().map(|x| format!("{x:02x}")).collect::<String>();
    for s in &shown {
        assert!(!s.contains(&hex(&kek)), "KEK in: {s}");
        assert!(!s.contains(&hex(&g.entropy.0)), "entropy in: {s}");
        assert!(!s.contains("CANARY"), "plaintext in: {s}");
        for w in words.split(' ') {
            // Words are common English; the whole phrase must not appear.
            assert!(!s.contains(&words), "phrase in: {s} ({w})");
        }
    }
}
