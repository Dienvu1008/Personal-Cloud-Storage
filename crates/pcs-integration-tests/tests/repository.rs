//! D-3 with real SQLite: the unique (provider_id, locator) index and the lookup by locator.
mod common;

use common::*;
use pcs_domain::catalog::FileAsset;
use pcs_domain::enums::AssetStatus;
use pcs_domain::storage::{ProviderLocator, SourceFingerprint, SourceState, StorageObject};
use pcs_domain::{AccountId, AssetId, ProviderId, Sha256Digest, StorageObjectId};
use pcs_ports::*;

fn object(n: u8, provider: ProviderId, loc: &ProviderLocator) -> (FileAsset, StorageObject) {
    let h = Sha256Digest([n; 32]);
    let asset = AssetId::from_bytes(id(0xC0, n));
    let mut a = FileAsset::new(
        asset,
        pcs_domain::OwnerId::from_bytes(id(0xA0, 1)),
        "f",
        "x",
        1,
        Some(h),
        1,
    )
    .unwrap();
    a.status = AssetStatus::Active;
    let mut o = StorageObject::new_pending(
        StorageObjectId::from_bytes(id(0xC1, n)),
        asset,
        1,
        provider,
        h,
        1,
        format!("marker-{n}"),
        1,
    );
    o.mark_stored(loc.clone(), 1, h, 1).unwrap();
    (a, o)
}

#[test]
fn one_row_per_provider_instance_and_location() {
    let e = env("pcs-it-repo", &[]);
    let p1 = e.target.provider;
    let p2 = ProviderId::from_bytes(id(0xA0, 9));
    with_write(&e.store, |r| {
        insert_provider_row(r, e.target.owner, AccountId::from_bytes(id(0xA0, 8)), p2)
    })
    .unwrap();
    let loc = ProviderLocator(b"LD\x01\x02a.txt".to_vec());

    let (a1, o1) = object(1, p1, &loc);
    with_write(&e.store, |r| {
        r.insert_asset(&a1)?;
        r.insert_object(&o1)
    })
    .unwrap();
    // Same provider instance and location: rejected by the database, and the whole transaction
    // (including the asset inserted first) rolls back.
    let (a2, o2) = object(2, p1, &loc);
    let r = with_write(&e.store, |r| {
        r.insert_asset(&a2)?;
        r.insert_object(&o2)
    });
    assert!(matches!(r, Err(RepoError::Duplicate(_))), "{r:?}");
    assert_eq!(
        with_read(&e.store, |r| r.get_asset(a2.asset_id)).unwrap(),
        None
    );
    // Another provider instance (same type, another account) may hold the same locator bytes.
    let (a3, o3) = object(3, p2, &loc);
    with_write(&e.store, |r| {
        r.insert_asset(&a3)?;
        r.insert_object(&o3)
    })
    .unwrap();

    let found1 = with_read(&e.store, |r| r.find_object_by_locator(p1, &loc))
        .unwrap()
        .unwrap();
    let found2 = with_read(&e.store, |r| r.find_object_by_locator(p2, &loc))
        .unwrap()
        .unwrap();
    assert_eq!(found1.storage_object_id, o1.storage_object_id);
    assert_eq!(found2.storage_object_id, o3.storage_object_id);
    let other = ProviderLocator(b"LD\x01\x02b.txt".to_vec());
    assert_eq!(
        with_read(&e.store, |r| r.find_object_by_locator(p1, &other)).unwrap(),
        None
    );

    // Source fingerprints round-trip and are replaced in place.
    let mut s = SourceState {
        storage_object_id: o1.storage_object_id,
        fingerprint: SourceFingerprint {
            size: 1,
            modified_ns: Some(-5),
            identity: Some(vec![1, 2]),
        },
        observed_at: 10,
    };
    with_write(&e.store, |r| r.put_source_state(&s)).unwrap();
    s.fingerprint.modified_ns = None;
    s.observed_at = 11;
    with_write(&e.store, |r| r.put_source_state(&s)).unwrap();
    assert_eq!(
        with_read(&e.store, |r| r.get_source_state(o1.storage_object_id)).unwrap(),
        Some(s)
    );
}
