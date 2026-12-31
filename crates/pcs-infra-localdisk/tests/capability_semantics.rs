//! What the capability library does with a junction (Windows only). It is the reason `sandbox.rs`
//! can rely on it: a junction whose target lies outside the opened directory is refused, whether it
//! is followed implicitly or opened without following, and a metadata query reports it as a link.
#![cfg(windows)]
use cap_fs_ext::{DirExt, FollowSymlinks, OpenOptionsFollowExt};
use cap_std::ambient_authority;
use cap_std::fs::{Dir, OpenOptions};
use pcs_testkit::TestDir;

#[test]
fn a_junction_that_leaves_the_directory_is_refused_and_reported_as_a_link() {
    let t = TestDir::new("cap-semantics");
    let (root, outside) = (t.path().join("root"), t.path().join("outside"));
    std::fs::create_dir_all(root.join("sub.orig")).unwrap();
    std::fs::create_dir_all(&outside).unwrap();
    std::fs::write(outside.join("a.txt"), b"OUTSIDE").unwrap();
    let dir = Dir::open_ambient_dir(&root, ambient_authority()).unwrap();
    let made = std::process::Command::new("cmd")
        .args(["/C", "mklink", "/J"])
        .arg(root.join("sub"))
        .arg(&outside)
        .output()
        .unwrap();
    assert!(made.status.success(), "mklink /J needs no privilege");

    assert!(
        dir.open("sub/a.txt").is_err(),
        "an implicit walk through the junction escapes"
    );
    assert!(
        dir.open_dir_nofollow("sub").is_err(),
        "an explicit no-follow open refuses it"
    );
    let mut o = OpenOptions::new();
    o.read(true);
    o.follow(FollowSymlinks::No);
    assert!(dir.open_with("sub/a.txt", &o).is_err());
    let md = dir.symlink_metadata("sub").unwrap();
    assert!(
        md.file_type().is_symlink(),
        "reported as a link, never as a directory"
    );
    std::fs::remove_dir(root.join("sub")).unwrap();
}
