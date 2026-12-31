//! H-6 (M3.7): provider metadata that is damaged, truncated or hostile. The stored object is the
//! user's data: damaged metadata must never lose it, never panic, and never be believed.
mod common;
use common::*;
use pcs_infra_localdisk::locator::{hex, Locator, MANAGED_OBJECTS_DIR};
use pcs_infra_localdisk::meta::Meta;
use pcs_infra_localdisk::{LocalDiskConfig, LocalDiskProvider, NoHooks, RootKind};
use pcs_ports::*;
use pcs_testkit::{block_on, TestDir};
use std::sync::Arc;

fn sidecar_file(dir: &TestDir, loc: &pcs_domain::storage::ProviderLocator) -> std::path::PathBuf {
    let Locator::Managed(id) = Locator::decode(loc).unwrap() else {
        panic!("managed locator expected")
    };
    let h = hex(&id);
    managed_root(dir)
        .join(MANAGED_OBJECTS_DIR)
        .join(&h[..2])
        .join(format!("{h}.meta.pcs"))
}

#[test]
fn h6c_a_damaged_sidecar_never_hides_loses_or_misdescribes_the_object() {
    let sidecar_ok = |p: &std::path::Path| std::fs::read_to_string(p).unwrap();
    type Damage = Box<dyn Fn(&str) -> Vec<u8>>;
    let variants: Vec<(&str, Damage)> = vec![
        ("empty", Box::new(|_| Vec::new())),
        (
            "binary garbage",
            Box::new(|_| vec![0xFF, 0x00, 0xFE, 0x80, 0x01, 0x02]),
        ),
        (
            "truncated",
            Box::new(|s| s.as_bytes()[..s.len() / 2].to_vec()),
        ),
        (
            "hash of the wrong length",
            Box::new(|s| s.replace("payload_hash=", "payload_hash=00").into_bytes()),
        ),
        (
            "size that does not fit",
            Box::new(|s| {
                s.lines()
                    .map(|l| {
                        if l.starts_with("size=") {
                            "size=99999999999999999999999999".to_string()
                        } else {
                            l.to_string()
                        }
                    })
                    .collect::<Vec<_>>()
                    .join("\n")
                    .into_bytes()
            }),
        ),
        (
            "key missing",
            Box::new(|s| {
                s.lines()
                    .filter(|l| !l.starts_with("marker="))
                    .collect::<Vec<_>>()
                    .join("\n")
                    .into_bytes()
            }),
        ),
        (
            "unknown key and a duplicate",
            Box::new(|s| format!("{s}\nsurprise=1\nsize=1\n").into_bytes()),
        ),
    ];
    for (name, damage) in variants {
        let dir = TestDir::new("ld-h6-sidecar");
        let bytes = pattern(9000, 4);
        let loc = {
            let p = open_managed(&dir);
            let (loc, _, _) = put_ok(&p, put_req(&dir, 1, &bytes, "the-marker"));
            loc
        };
        let sc = sidecar_file(&dir, &loc);
        let good = sidecar_ok(&sc);
        std::fs::write(&sc, damage(&good)).unwrap();

        // Reopening reads every sidecar: it must neither panic nor remove anything.
        let (p, report) = LocalDiskProvider::open(
            &managed_root(&dir),
            RootKind::Managed,
            LocalDiskConfig::default(),
            Arc::new(NoHooks),
        )
        .unwrap_or_else(|e| panic!("{name}: open failed: {e}"));
        let Locator::Managed(id) = Locator::decode(&loc).unwrap() else {
            panic!()
        };
        assert!(
            report.orphan_objects.contains(&id) || report.removed_uncommitted_sidecars == 0,
            "{name}: {report:?}"
        );
        // The marker lookup does not believe a sidecar it cannot read.
        let found = block_on(p.find_by_marker("the-marker".into(), ctx("f"))).unwrap();
        assert!(
            found.is_empty(),
            "{name}: a damaged sidecar was believed: {found:?}"
        );
        // The user's bytes are intact and retrievable.
        let tmp = dir.path().join("out.tmp");
        get_to(&p, &loc, &tmp).unwrap_or_else(|e| panic!("{name}: the object was lost: {e}"));
        assert_eq!(std::fs::read(&tmp).unwrap(), bytes, "{name}");
        // Listing and metadata do not fail either.
        let page = block_on(p.list_objects(
            ListRequest {
                cursor: None,
                limit: 10,
            },
            ctx("l"),
        ))
        .unwrap_or_else(|e| panic!("{name}: listing failed: {e}"));
        assert_eq!(page.items.len(), 1, "{name}");
        assert!(
            page.items[0].marker.is_none(),
            "{name}: the marker of a damaged sidecar is unknown"
        );
    }
}

/// Parsers must treat any input as data. A deterministic stream of random and mutated inputs
/// goes through the metadata parser: no panic is allowed, whatever the result.
#[test]
fn h6d_the_metadata_parser_survives_random_and_mutated_input() {
    let mut m = Meta::new("sidecar");
    m.set("object_id", "0123456789abcdef0123456789abcdef")
        .set("marker", "m")
        .set("size", "10")
        .set("payload_hash", "0".repeat(64));
    let valid = m.serialize();
    let mut seed = 0x9E37_79B9_7F4A_7C15u64;
    let mut next = move || {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        seed
    };
    let keys = ["object_id", "marker", "size", "payload_hash"];
    let mut accepted = 0u32;
    for _ in 0..40_000 {
        let mut bytes = valid.as_bytes().to_vec();
        for _ in 0..(next() % 6) {
            if bytes.is_empty() {
                break;
            }
            let i = (next() as usize) % bytes.len();
            match next() % 4 {
                0 => bytes[i] = (next() & 0xFF) as u8,
                1 => {
                    bytes.remove(i);
                }
                2 => bytes.insert(i, (next() & 0xFF) as u8),
                _ => bytes.truncate(i),
            }
        }
        // Invalid UTF-8 never reaches the text parser (the readers use `read_to_string`).
        if let Ok(text) = std::str::from_utf8(&bytes) {
            if Meta::parse(text, "sidecar", &keys).is_ok() {
                accepted += 1;
            }
        }
    }
    assert!(
        accepted > 0,
        "the unmutated shape must still be accepted sometimes"
    );
}
