//! H-1 (M3.7): adversarial path-safety tests. An attacker with the same user rights replaces a
//! directory inside, or above, a storage root by a link to a directory outside it, after the root was
//! opened or scanned. No operation may read, write or move anything outside the root, and none may
//! follow such a link. Junctions are used on Windows because they need no privilege. Symbolic links
//! are used elsewhere.
mod common;
use common::*;
use pcs_infra_localdisk::locator::Locator;
use pcs_infra_localdisk::{LocalDiskConfig, LocalDiskProvider, NoHooks, RootKind};
use pcs_ports::*;
use pcs_testkit::{block_on, TestDir};
use std::path::Path;
use std::sync::Arc;

const SECRET: &[u8] = b"OUTSIDE-SECRET-CONTENT";

/// Makes `link` a directory link to `target`. `Err` when the platform refuses it.
fn make_dir_link(link: &Path, target: &Path) -> std::io::Result<()> {
    #[cfg(windows)]
    {
        let out = std::process::Command::new("cmd")
            .args(["/C", "mklink", "/J"])
            .arg(link)
            .arg(target)
            .output()?;
        if out.status.success() {
            Ok(())
        } else {
            Err(std::io::Error::other(
                String::from_utf8_lossy(&out.stdout).to_string(),
            ))
        }
    }
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(target, link)
    }
}

/// A symbolic link with a **relative** target. `Err` when the platform refuses it.
fn make_relative_dir_symlink(link: &Path, target: &Path) -> std::io::Result<()> {
    #[cfg(windows)]
    {
        std::os::windows::fs::symlink_dir(target, link)
    }
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(target, link)
    }
}

/// Removes a directory link without touching its target.
fn remove_dir_link(link: &Path) {
    #[cfg(windows)]
    std::fs::remove_dir(link).unwrap();
    #[cfg(unix)]
    std::fs::remove_file(link).unwrap();
}

fn open_user(dir: &Path) -> LocalDiskProvider {
    LocalDiskProvider::open(
        dir,
        RootKind::UserDirectory,
        LocalDiskConfig::default(),
        Arc::new(NoHooks),
    )
    .unwrap()
    .0
}

fn outside_listing(outside: &Path) -> Vec<String> {
    let mut v: Vec<String> = std::fs::read_dir(outside)
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    v.sort();
    v
}

fn assert_never_reads_outside(r: PResult<GetOutcome>, temp: &Path) {
    if let Ok(out) = r {
        let got = std::fs::read(temp).unwrap_or_default();
        assert_ne!(got, SECRET, "content from outside the root was read");
        panic!("the read of a replaced parent directory succeeded: {out:?}");
    }
    assert!(!temp.exists(), "no partial file may be left");
}

#[test]
fn h1_a_parent_directory_replaced_by_a_link_after_the_scan_is_not_followed() {
    let dir = TestDir::new("ld-h1-user");
    let root = dir.path().join("root");
    std::fs::create_dir_all(root.join("sub")).unwrap();
    std::fs::write(root.join("sub/a.txt"), b"inside").unwrap();
    let outside = dir.path().join("outside");
    std::fs::create_dir_all(&outside).unwrap();
    std::fs::write(outside.join("a.txt"), SECRET).unwrap();
    let p = open_user(&root);
    let loc = Locator::UserFile("sub/a.txt".into()).encode();

    // Before the attack the locator works.
    let tmp = dir.path().join("t1.tmp");
    get_to(&p, &loc, &tmp).unwrap();
    assert_eq!(std::fs::read(&tmp).unwrap(), b"inside");

    // The attack: `sub` becomes a link to the outside directory.
    std::fs::rename(root.join("sub"), root.join("sub.orig")).unwrap();
    if make_dir_link(&root.join("sub"), &outside).is_err() {
        eprintln!("directory links are not available here: test not applicable");
        return;
    }

    let tmp = dir.path().join("t2.tmp");
    assert_never_reads_outside(get_to(&p, &loc, &tmp), &tmp);
    let v = block_on(p.verify(loc.clone(), VerifyLevel::Hash, ctx("v")));
    assert!(
        v.as_ref().map_or(true, |r| !r.exists),
        "verify must not report the outside file: {v:?}"
    );
    let t = block_on(p.trash(loc.clone(), ctx("t")));
    assert!(
        t.is_err(),
        "trash must not move a file out of a linked directory: {t:?}"
    );
    assert_eq!(
        outside_listing(&outside),
        ["a.txt"],
        "the outside directory is untouched"
    );
    assert_eq!(std::fs::read(outside.join("a.txt")).unwrap(), SECRET);
    remove_dir_link(&root.join("sub"));
}

#[test]
fn h1b_a_shard_directory_of_a_managed_root_replaced_by_a_link_is_not_followed() {
    let dir = TestDir::new("ld-h1-managed");
    let p = open_managed(&dir);
    let (loc, _, _) = put_ok(&p, put_req(&dir, 1, &pattern(5000, 1), "m1"));
    let id = match Locator::decode(&loc).unwrap() {
        Locator::Managed(id) => id,
        other => panic!("{other:?}"),
    };
    let h = pcs_infra_localdisk::locator::hex(&id);
    let shard = managed_root(&dir)
        .join(pcs_infra_localdisk::locator::MANAGED_OBJECTS_DIR)
        .join(&h[..2]);
    let outside = dir.path().join("outside");
    std::fs::create_dir_all(&outside).unwrap();
    std::fs::write(outside.join(format!("{h}.obj")), SECRET).unwrap();
    let orig = shard.with_file_name(format!("{}.orig", &h[..2]));
    std::fs::rename(&shard, &orig).unwrap();
    if make_dir_link(&shard, &outside).is_err() {
        eprintln!("directory links are not available here: test not applicable");
        return;
    }
    let tmp = dir.path().join("t.tmp");
    assert_never_reads_outside(get_to(&p, &loc, &tmp), &tmp);
    let before = outside_listing(&outside);
    let t = block_on(p.trash(loc.clone(), ctx("t")));
    assert!(t.is_err(), "{t:?}");
    assert_eq!(
        outside_listing(&outside),
        before,
        "nothing was written or moved outside"
    );
    remove_dir_link(&shard);
}

#[test]
fn h1c_a_trash_directory_replaced_by_a_link_never_receives_files() {
    let dir = TestDir::new("ld-h1-trashlink");
    let p = open_managed(&dir);
    let (loc, _, _) = put_ok(&p, put_req(&dir, 2, &pattern(4000, 2), "m2"));
    let trash = managed_root(&dir).join(".pcs-trash");
    let outside = dir.path().join("outside");
    std::fs::create_dir_all(&outside).unwrap();
    let orig = managed_root(&dir).join(".pcs-trash.orig");
    std::fs::rename(&trash, &orig).unwrap();
    if make_dir_link(&trash, &outside).is_err() {
        eprintln!("directory links are not available here: test not applicable");
        return;
    }
    let t = block_on(p.trash(loc.clone(), ctx("t")));
    assert!(
        t.is_err(),
        "trash into a linked trash directory must fail: {t:?}"
    );
    assert!(
        outside_listing(&outside).is_empty(),
        "nothing may land outside the root"
    );
    // The object is still where it was.
    let tmp = dir.path().join("t.tmp");
    get_to(&p, &loc, &tmp).unwrap();
    remove_dir_link(&trash);
}

#[test]
fn h1d_the_root_directory_replaced_by_a_link_after_opening_is_not_followed() {
    let dir = TestDir::new("ld-h1-rootswap");
    let root = dir.path().join("root");
    std::fs::create_dir_all(&root).unwrap();
    std::fs::write(root.join("a.txt"), b"inside").unwrap();
    let outside = dir.path().join("outside");
    std::fs::create_dir_all(&outside).unwrap();
    std::fs::write(outside.join("a.txt"), SECRET).unwrap();
    let p = open_user(&root);
    let loc = Locator::UserFile("a.txt".into()).encode();
    let moved = dir.path().join("root.moved");
    // On Windows the directory handle held by the provider already forbids moving the root while
    // it is open (a sharing violation): the attack cannot even start, which is the safest outcome.
    if std::fs::rename(&root, &moved).is_err() {
        assert!(
            root.join("a.txt").exists(),
            "a refused move changes nothing"
        );
        return;
    }
    if make_dir_link(&root, &outside).is_err() {
        eprintln!("directory links are not available here: test not applicable");
        return;
    }
    // The provider holds a handle to the directory it opened. It keeps serving that directory (the
    // moved one) and never the link that took its name.
    let tmp = dir.path().join("t.tmp");
    match get_to(&p, &loc, &tmp) {
        Ok(_) => assert_eq!(std::fs::read(&tmp).unwrap(), b"inside"),
        Err(_) => assert!(!tmp.exists()),
    }
    remove_dir_link(&root);
}

#[test]
fn h1e_a_link_that_stays_inside_the_root_is_not_followed_either() {
    // "Never follow an unexpected link": a link whose target is inside the root is still a link.
    // The catalog knows `real/a.txt`. A link `alias` that points at `real` must not be a second
    // way to reach it, for reads, trash or scans.
    let dir = TestDir::new("ld-h1-inside");
    let root = dir.path().join("root");
    std::fs::create_dir_all(root.join("real")).unwrap();
    std::fs::write(root.join("real/a.txt"), b"inside").unwrap();
    let p = open_user(&root);
    // A relative symbolic link (needs Developer Mode on Windows). A junction cannot show this case:
    // its target is an absolute path, which a capability sandbox always treats as leaving the root.
    if make_relative_dir_symlink(&root.join("alias"), Path::new("real")).is_err() {
        eprintln!("directory links are not available here: test not applicable");
        return;
    }
    let via_alias = Locator::UserFile("alias/a.txt".into()).encode();
    let tmp = dir.path().join("t.tmp");
    let r = get_to(&p, &via_alias, &tmp);
    assert!(r.is_err(), "a link inside the root was followed: {r:?}");
    assert!(!tmp.exists());
    let t = block_on(p.trash(via_alias.clone(), ctx("t")));
    assert!(t.is_err(), "{t:?}");
    assert_eq!(std::fs::read(root.join("real/a.txt")).unwrap(), b"inside");
    remove_dir_link(&root.join("alias"));
}
