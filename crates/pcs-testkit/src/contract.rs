//! Generic provider contract suite (AT-2). Every provider implementation must pass it.
use crate::exec::block_on;
use crate::support::TestDir;
use pcs_domain::delete::Confirmation;
use pcs_domain::storage::ProviderLocator;
use pcs_domain::StorageObjectId;
use pcs_ports::*;
use std::collections::BTreeSet;

/// How the suite obtains objects to work with.
#[allow(missing_debug_implementations)] // holds a closure
pub enum Seed<'a> {
    /// The provider supports `put`. The suite stores its own objects.
    ViaPut,
    /// The provider cannot `put` (for example a user directory, O-3). The closure creates an object
    /// outside the provider (for example writes a file) and returns its locator.
    External(&'a dyn Fn(&str, &[u8]) -> ProviderLocator),
}

fn ctx(name: &str) -> OpContext {
    OpContext::new(name, name)
}

fn oid(n: u8) -> StorageObjectId {
    let mut b = [0xC0u8; 16];
    b[15] = n;
    StorageObjectId::from_bytes(b)
}

fn seed_one(
    p: &dyn StorageProvider,
    seed: &Seed<'_>,
    scratch: &TestDir,
    n: u8,
    bytes: &[u8],
) -> ProviderLocator {
    match seed {
        Seed::ViaPut => {
            let src = scratch.write(&format!("src-{n}.bin"), bytes);
            let req = PutRequest {
                object_id: oid(n),
                source_path: src,
                expected_size: bytes.len() as u64,
                marker: format!("contract-marker-{n}"),
                hints: None,
                resume: None,
            };
            match block_on(p.put(req, ctx("seed"))) {
                Ok(PutOutcome::Stored {
                    locator,
                    stored_size,
                    ..
                }) => {
                    assert_eq!(stored_size, bytes.len() as u64, "stored size");
                    locator
                }
                other => panic!("seed put failed: {other:?}"),
            }
        }
        Seed::External(f) => f(&format!("contract-{n}.bin"), bytes),
    }
}

fn read_back(
    p: &dyn StorageProvider,
    scratch: &TestDir,
    loc: &ProviderLocator,
    name: &str,
) -> (Vec<u8>, GetOutcome) {
    let temp = scratch.path().join(name);
    let out = block_on(p.get(
        GetRequest {
            locator: loc.clone(),
            temp_path: temp.clone(),
            resume: None,
        },
        ctx("get"),
    ))
    .unwrap_or_else(|e| panic!("get failed: {e}"));
    let bytes = std::fs::read(&temp).unwrap_or_else(|e| panic!("{e}"));
    (bytes, out)
}

/// Runs the whole suite. Panics with a descriptive message on the first violation.
pub fn run(p: &dyn StorageProvider, seed: Seed<'_>) {
    run_inner(p, seed, true);
}

/// Runs the suite without the trash, restore and purge section. Only for a provider whose trash
/// is not implemented yet (Local Disk during M2.3). Every provider must pass `run` by the end of M2.
pub fn run_core(p: &dyn StorageProvider, seed: Seed<'_>) {
    run_inner(p, seed, false);
}

fn run_inner(p: &dyn StorageProvider, seed: Seed<'_>, with_trash: bool) {
    let scratch = TestDir::new("contract");
    let caps = block_on(p.capabilities()).unwrap_or_else(|e| panic!("capabilities: {e}"));
    if with_trash {
        assert!(caps.trash, "Phase 01 providers declare a trash");
    }
    assert!(
        !caps.resumable_put && !caps.resumable_get,
        "no resume in Phase 01 providers (O-4)"
    );
    assert_eq!(
        caps.put,
        matches!(seed, Seed::ViaPut),
        "put capability matches the seeding mode"
    );

    // Locator validation is pure and rejects garbage.
    assert!(
        p.validate_locator(&ProviderLocator(vec![])).is_err(),
        "empty locator must be rejected"
    );
    assert!(p
        .validate_locator(&ProviderLocator(b"\xff\xfe garbage".to_vec()))
        .is_err());

    // Round trip and hash consistency.
    let data_a: Vec<u8> = (0..70_000u32).map(|i| (i % 251) as u8).collect();
    let loc_a = seed_one(p, &seed, &scratch, 1, &data_a);
    p.validate_locator(&loc_a)
        .unwrap_or_else(|e| panic!("own locator rejected: {e}"));
    let (bytes, got) = read_back(p, &scratch, &loc_a, "get-a.tmp");
    assert_eq!(bytes, data_a, "get returns the stored bytes");
    assert_eq!(got.size, data_a.len() as u64);

    // Get never overwrites an existing temp file.
    let existing = scratch.write("exists.tmp", b"keep me");
    let e = block_on(p.get(
        GetRequest {
            locator: loc_a.clone(),
            temp_path: existing.clone(),
            resume: None,
        },
        ctx("get-existing"),
    ));
    assert!(e.is_err(), "get onto an existing file must fail");
    assert_eq!(
        std::fs::read(&existing).unwrap_or_default(),
        b"keep me",
        "existing file untouched"
    );

    // Verify.
    let v = block_on(p.verify(loc_a.clone(), VerifyLevel::Hash, ctx("verify")))
        .unwrap_or_else(|e| panic!("verify: {e}"));
    assert!(v.exists);
    assert_eq!(v.size, Some(data_a.len() as u64));
    assert_eq!(
        v.payload_hash,
        Some(got.payload_hash),
        "verify hash equals get hash"
    );
    let m = block_on(p.object_metadata(loc_a.clone(), ctx("meta")))
        .unwrap_or_else(|e| panic!("metadata: {e}"));
    assert_eq!(m.size, data_a.len() as u64);

    // Put-specific rules.
    if matches!(seed, Seed::ViaPut) {
        let src = scratch.write("dup.bin", &data_a);
        let dup = block_on(p.put(
            PutRequest {
                object_id: oid(1),
                source_path: src.clone(),
                expected_size: data_a.len() as u64,
                marker: "dup".into(),
                hints: None,
                resume: None,
            },
            ctx("dup"),
        ));
        assert!(
            matches!(dup, Err(ProviderError::Collision(_))),
            "same object id twice must collide: {dup:?}"
        );
        let wrong = block_on(p.put(
            PutRequest {
                object_id: oid(9),
                source_path: src,
                expected_size: 3,
                marker: "wrong-size".into(),
                hints: None,
                resume: None,
            },
            ctx("wrong"),
        ));
        assert!(wrong.is_err(), "expected-size mismatch must fail");
        let found = block_on(p.find_by_marker("contract-marker-1".into(), ctx("find")))
            .unwrap_or_else(|e| panic!("find: {e}"));
        assert_eq!(
            found.len(),
            1,
            "find_by_marker finds exactly the stored object"
        );
        assert!(
            block_on(p.find_by_marker("wrong-size".into(), ctx("find2")))
                .unwrap_or_default()
                .is_empty(),
            "failed put is not findable"
        );
        let resume = block_on(p.put(
            PutRequest {
                object_id: oid(8),
                source_path: scratch.write("r.bin", b"x"),
                expected_size: 1,
                marker: "r".into(),
                hints: None,
                resume: Some(ResumeToken(vec![1])),
            },
            ctx("resume"),
        ));
        assert!(
            matches!(resume, Err(ProviderError::Unsupported(_))),
            "resume tokens are rejected (O-4)"
        );
    } else {
        let src = scratch.write("nope.bin", b"x");
        let r = block_on(p.put(
            PutRequest {
                object_id: oid(7),
                source_path: src,
                expected_size: 1,
                marker: "n".into(),
                hints: None,
                resume: None,
            },
            ctx("put-unsupported"),
        ));
        assert!(
            matches!(r, Err(ProviderError::Unsupported(_))),
            "put must be unsupported: {r:?}"
        );
    }

    // Listing paginates and returns every object once.
    let loc_b = seed_one(p, &seed, &scratch, 2, b"second object");
    let loc_c = seed_one(p, &seed, &scratch, 3, b"third");
    let mut seen = BTreeSet::new();
    let mut cursor = None;
    for _ in 0..100 {
        let page = block_on(p.list_objects(
            ListRequest {
                cursor: cursor.clone(),
                limit: 1,
            },
            ctx("list"),
        ))
        .unwrap_or_else(|e| panic!("list: {e}"));
        for it in page.items {
            assert!(seen.insert(it.locator.0.clone()), "object listed twice");
        }
        match page.next {
            Some(c) => cursor = Some(c),
            None => break,
        }
    }
    for l in [&loc_a, &loc_b, &loc_c] {
        assert!(seen.contains(&l.0), "listing misses an object");
    }

    if with_trash {
        trash_section(p, &scratch, loc_b);
    }

    // Cancellation before start.
    let c = ctx("cancelled");
    c.cancel.cancel();
    assert!(
        matches!(
            block_on(p.verify(loc_a, VerifyLevel::Size, c)),
            Err(ProviderError::Cancelled)
        ),
        "a cancelled context is honored before start"
    );
}

/// Trash, list, restore, trash again, purge.
fn trash_section(p: &dyn StorageProvider, scratch: &TestDir, loc_b: ProviderLocator) {
    let t = block_on(p.trash(loc_b.clone(), ctx("trash")))
        .unwrap_or_else(|e| panic!("trash: {e}"))
        .trash;
    let v = block_on(p.verify(loc_b.clone(), VerifyLevel::Size, ctx("v-after-trash")))
        .map(|r| r.exists)
        .unwrap_or(false);
    assert!(!v, "a trashed object is no longer at its locator");
    let items =
        block_on(p.list_trash(ctx("list-trash"))).unwrap_or_else(|e| panic!("list_trash: {e}"));
    assert!(
        items
            .iter()
            .any(|i| i.trash == t && i.state == TrashItemState::Trashed),
        "trashed item listed"
    );
    let r = block_on(p.restore(
        RestoreRequest {
            trash: t.clone(),
            alternative: None,
        },
        ctx("restore"),
    ))
    .unwrap_or_else(|e| panic!("restore: {e}"));
    assert_eq!(r.locator, loc_b, "restore returns to the original locator");
    let (bytes, _) = read_back(p, scratch, &loc_b, "get-b.tmp");
    assert_eq!(bytes, b"second object", "restored bytes identical");
    let again = block_on(p.restore(
        RestoreRequest {
            trash: t,
            alternative: None,
        },
        ctx("restore-twice"),
    ));
    assert!(again.is_err(), "a restored item is gone from the trash");
    let t2 = block_on(p.trash(loc_b.clone(), ctx("trash2")))
        .unwrap_or_else(|e| panic!("trash2: {e}"))
        .trash;
    let purged = block_on(p.purge(
        PurgeConfirmation {
            trash: t2.clone(),
            confirmed: Confirmation::Confirmed,
        },
        ctx("purge"),
    ))
    .unwrap_or_else(|e| panic!("purge: {e}"));
    assert_eq!(purged, PurgeOutcome::Purged);
    assert!(
        !block_on(p.list_trash(ctx("list-trash2")))
            .unwrap_or_default()
            .iter()
            .any(|i| i.trash == t2),
        "purged item gone"
    );
    let twice = block_on(p.purge(
        PurgeConfirmation {
            trash: t2,
            confirmed: Confirmation::Confirmed,
        },
        ctx("purge-twice"),
    ))
    .unwrap_or_else(|e| panic!("purge twice: {e}"));
    assert_eq!(twice, PurgeOutcome::AlreadyAbsent);
    let missing = block_on(p.trash(loc_b, ctx("trash-missing")));
    assert!(
        matches!(missing, Err(ProviderError::NotFound)),
        "trash of a missing object: {missing:?}"
    );
}
