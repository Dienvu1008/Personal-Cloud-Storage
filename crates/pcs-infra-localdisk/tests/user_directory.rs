//! Local Disk user-directory root: contract suite with external seeding, the directory scan (D-1),
//! T-4 and T-16 for user directories.
mod common;

use common::*;
use pcs_infra_localdisk::locator::Locator;
use pcs_infra_localdisk::{LocalDiskConfig, LocalDiskProvider, NoHooks, RootKind};
use pcs_ports::*;
use pcs_testkit::contract::{self, Seed};
use pcs_testkit::{block_on, TestDir};
use std::path::Path;
use std::sync::Arc;

fn open_user(dir: &Path) -> LocalDiskProvider {
    LocalDiskProvider::open(
        dir,
        RootKind::UserDirectory,
        LocalDiskConfig::default(),
        Arc::new(NoHooks),
    )
    .unwrap_or_else(|e| panic!("open user dir: {e}"))
    .0
}

/// Every item of a full scan, in order, as text: `D a/b`, `F a/b/c.txt`, `S reason path`.
fn scan_all(p: &LocalDiskProvider, limit: usize) -> Vec<String> {
    let mut out = Vec::new();
    let mut cursor = None;
    for _ in 0..100_000 {
        let page = block_on(p.scan(
            ScanRequest {
                cursor: cursor.clone(),
                limit,
            },
            ctx("scan"),
        ))
        .unwrap_or_else(|e| panic!("scan: {e}"));
        assert!(
            page.entries.len() + page.skipped.len() <= limit,
            "page bound"
        );
        // Within one page, skipped items are reported separately; order them by position for display.
        for e in page.entries {
            out.push(match e {
                ScanEntry::Directory { components } => format!("D {}", components.join("/")),
                ScanEntry::File(f) => format!("F {}", f.components.join("/")),
            });
        }
        for s in page.skipped {
            out.push(format!("S {:?} {}", s.reason, s.display_path));
        }
        match page.next {
            Some(c) => cursor = Some(c),
            None => return out,
        }
    }
    panic!("scan did not terminate");
}

fn sorted(mut v: Vec<String>) -> Vec<String> {
    v.sort();
    v
}

#[test]
fn at2_full_contract_suite_on_a_user_directory_root() {
    let dir = TestDir::new("ld-user-contract");
    dir.write("existing/photo.jpg", b"jpeg");
    let p = open_user(dir.path());
    let root = p.root().to_path_buf();
    let seed = move |name: &str, bytes: &[u8]| {
        std::fs::write(root.join(name), bytes).unwrap();
        Locator::UserFile(name.to_string()).encode()
    };
    contract::run(&p, Seed::External(&seed));
    assert_eq!(
        std::fs::read(dir.path().join("existing/photo.jpg")).unwrap(),
        b"jpeg"
    );
}

#[test]
fn scan_is_ordered_complete_and_identical_for_every_page_size() {
    let dir = TestDir::new("ld-scan");
    for f in [
        "b.txt",
        "a/z.txt",
        "a/b/c.txt",
        "a/b/d.txt",
        "c/e.txt",
        "Caf\u{e9}.txt",
        ".hidden",
    ] {
        dir.write(f, f.as_bytes());
    }
    std::fs::create_dir(dir.path().join("empty")).unwrap();
    let p = open_user(dir.path());
    let full = scan_all(&p, 1000);
    assert_eq!(
        full,
        vec![
            "F .hidden",
            "F Caf\u{e9}.txt",
            "D a",
            "D a/b",
            "F a/b/c.txt",
            "F a/b/d.txt",
            "F a/z.txt",
            "F b.txt",
            "D c",
            "F c/e.txt",
            "D empty",
        ],
        "depth-first, each directory before its contents, byte order; PCS folders absent (T-16)"
    );
    for limit in [1, 2, 3, 5] {
        assert_eq!(scan_all(&p, limit), full, "limit {limit}");
    }
    // Scanning never touches the files (part of I-12).
    let md = std::fs::metadata(dir.path().join("a/b/c.txt")).unwrap();
    scan_all(&p, 2);
    assert_eq!(
        std::fs::metadata(dir.path().join("a/b/c.txt"))
            .unwrap()
            .modified()
            .unwrap(),
        md.modified().unwrap()
    );
}

#[test]
fn scanned_files_carry_locators_raw_components_and_fingerprints() {
    let dir = TestDir::new("ld-scan-fp");
    let decomposed = "Cafe\u{301}.txt";
    dir.write(&format!("Docs/{decomposed}"), b"12345");
    let p = open_user(dir.path());
    let page = block_on(p.scan(
        ScanRequest {
            cursor: None,
            limit: 10,
        },
        ctx("s"),
    ))
    .unwrap();
    let file = page
        .entries
        .iter()
        .find_map(|e| match e {
            ScanEntry::File(f) => Some(f.clone()),
            _ => None,
        })
        .unwrap();
    assert_eq!(
        file.components,
        vec!["Docs".to_string(), decomposed.to_string()],
        "not normalized"
    );
    assert_eq!(file.fingerprint.size, 5);
    assert!(file.fingerprint.modified_ns.is_some());
    assert!(file.fingerprint.identity.is_some());
    // The locator reads the same physical file.
    let temp = TestDir::new("ld-scan-fp-out");
    let got = get_to(&p, &file.locator, &temp.path().join("x")).unwrap();
    assert_eq!(got.size, 5);
    // A changed file gives a different fingerprint.
    std::thread::sleep(std::time::Duration::from_millis(20));
    std::fs::write(dir.path().join("Docs").join(decomposed), b"123456").unwrap();
    let page = block_on(p.scan(
        ScanRequest {
            cursor: None,
            limit: 10,
        },
        ctx("s"),
    ))
    .unwrap();
    let changed = page.entries.iter().find_map(|e| match e {
        ScanEntry::File(f) => Some(f.fingerprint.clone()),
        _ => None,
    });
    assert_ne!(changed, Some(file.fingerprint));
}

#[test]
fn nested_pcs_roots_and_reserved_names_are_not_user_content() {
    let dir = TestDir::new("ld-scan-nested");
    dir.write("inner/keep.txt", b"x");
    dir.write(
        "docs/.pcs-trash/user-made.txt",
        b"a user folder deeper down is fine",
    );
    drop(open_user(&dir.path().join("inner")));
    let p_err = LocalDiskProvider::open(
        dir.path(),
        RootKind::UserDirectory,
        LocalDiskConfig::default(),
        Arc::new(NoHooks),
    );
    // The outer folder can still be opened: it is not inside another root.
    let p = p_err.unwrap().0;
    let all = scan_all(&p, 100);
    assert!(all.contains(&"S NestedRoot inner".to_string()), "{all:?}");
    assert!(
        all.contains(&"F docs/.pcs-trash/user-made.txt".to_string()),
        "{all:?}"
    );
    assert!(
        !all.iter().any(|s| s.contains("keep.txt")),
        "never descends into a nested root"
    );
}

#[test]
fn scan_on_a_managed_root_is_unsupported() {
    let dir = TestDir::new("ld-scan-managed");
    let p = open_managed(&dir);
    let r = block_on(p.scan(
        ScanRequest {
            cursor: None,
            limit: 10,
        },
        ctx("s"),
    ));
    assert!(matches!(r, Err(ProviderError::Unsupported(_))), "{r:?}");
    let bad = TestDir::new("ld-scan-bad");
    let p = open_user(bad.path());
    let r = block_on(p.scan(
        ScanRequest {
            cursor: Some(ScanCursor(vec![1, 2])),
            limit: 10,
        },
        ctx("s"),
    ));
    assert!(r.is_err(), "garbage cursor rejected");
}

#[test]
fn t4_restore_into_a_user_directory_recreates_parents() {
    let dir = TestDir::new("ld-user-t4");
    dir.write("a/b/c.txt", b"deep");
    let p = open_user(dir.path());
    let loc = Locator::UserFile("a/b/c.txt".into()).encode();
    let t = block_on(p.trash(loc.clone(), ctx("t"))).unwrap().trash;
    std::fs::remove_dir(dir.path().join("a/b")).unwrap();
    std::fs::remove_dir(dir.path().join("a")).unwrap();
    block_on(p.restore(
        RestoreRequest {
            trash: t,
            alternative: None,
        },
        ctx("r"),
    ))
    .unwrap();
    assert_eq!(
        std::fs::read(dir.path().join("a/b/c.txt")).unwrap(),
        b"deep"
    );
}

#[cfg(windows)]
mod windows {
    use super::*;
    use std::os::windows::ffi::OsStringExt;
    use std::process::Command;

    #[test]
    fn i4_junctions_and_symlinks_are_skipped_and_never_followed() {
        let dir = TestDir::new("ld-scan-links");
        let outside = TestDir::new("ld-scan-outside");
        outside.write("secret.txt", b"outside the root");
        dir.write("real.txt", b"r");
        let junction = dir.path().join("junction");
        let st = Command::new("cmd")
            .args(["/C", "mklink", "/J"])
            .arg(&junction)
            .arg(outside.path())
            .output()
            .unwrap();
        assert!(st.status.success(), "mklink /J: {st:?}");
        // File symlinks need Developer Mode or elevation on Windows; tested when allowed.
        let symlink_made = std::os::windows::fs::symlink_file(
            outside.path().join("secret.txt"),
            dir.path().join("link.txt"),
        )
        .is_ok();
        let p = open_user(dir.path());
        let all = scan_all(&p, 100);
        assert!(all.contains(&"S Link junction".to_string()), "{all:?}");
        if symlink_made {
            assert!(all.contains(&"S Link link.txt".to_string()), "{all:?}");
        } else {
            eprintln!("note: file symlink creation not permitted here; junction case covered");
        }
        assert!(!all.iter().any(|s| s.contains("secret")), "{all:?}");
        assert!(all.contains(&"F real.txt".to_string()));
        // Remove the junction itself (not its target) before cleanup.
        std::fs::remove_dir(&junction).unwrap();
        assert!(outside.path().join("secret.txt").exists());
    }

    #[test]
    fn i5_names_that_are_not_unicode_are_skipped_and_never_renamed() {
        let dir = TestDir::new("ld-scan-wtf");
        // An unpaired surrogate: valid on NTFS, not valid Unicode.
        let name = std::ffi::OsString::from_wide(&[0x61, 0xD800, 0x62]);
        std::fs::write(dir.path().join(&name), b"x").unwrap();
        dir.write("ok.txt", b"y");
        let p = open_user(dir.path());
        let all = scan_all(&p, 100);
        assert!(
            all.contains(&"S NonUnicodeName a\u{FFFD}b".to_string()),
            "{all:?}"
        );
        assert!(all.contains(&"F ok.txt".to_string()));
        assert!(dir.path().join(&name).exists(), "the file keeps its name");
    }

    pub(crate) fn icacls(args: &[&str], path: &Path) {
        let st = Command::new("icacls")
            .arg(path)
            .args(args)
            .output()
            .unwrap();
        assert!(st.status.success(), "icacls {args:?}: {st:?}");
    }

    #[test]
    fn unreadable_directories_are_reported_and_the_scan_continues() {
        let dir = TestDir::new("ld-scan-deny");
        dir.write("locked/inside.txt", b"x");
        dir.write("open/visible.txt", b"y");
        let user = std::env::var("USERNAME").unwrap();
        let locked = dir.path().join("locked");
        icacls(&["/deny", &format!("{user}:(RD)")], &locked);
        let p = open_user(dir.path());
        let all = scan_all(&p, 100);
        icacls(&["/remove:d", &user], &locked);
        assert!(
            all.contains(&"S PermissionDenied locked".to_string()),
            "{all:?}"
        );
        assert!(all.contains(&"F open/visible.txt".to_string()), "{all:?}");
    }
}

#[test]
fn listing_a_user_directory_matches_the_scan() {
    let dir = TestDir::new("ld-user-list");
    for f in ["x/1.txt", "x/2.txt", "3.txt"] {
        dir.write(f, b"z");
    }
    let p = open_user(dir.path());
    let files: Vec<String> = sorted(
        scan_all(&p, 100)
            .into_iter()
            .filter_map(|s| s.strip_prefix("F ").map(str::to_string))
            .collect(),
    );
    let listed: Vec<String> = sorted(
        list_all(&p, 1)
            .into_iter()
            .map(|m| match Locator::decode(&m.locator).unwrap() {
                Locator::UserFile(rel) => rel,
                other => panic!("{other:?}"),
            })
            .collect(),
    );
    assert_eq!(listed, files);
}
