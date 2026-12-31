use cap_fs_ext::{DirExt, OpenOptionsFollowExt};
use cap_std::ambient_authority;
use cap_std::fs::{Dir, OpenOptions};
use std::io::Read;

#[test]
fn scratch() {
    let base = std::env::temp_dir().join(format!("scratch-cap-{}", std::process::id()));
    let root = base.join("root");
    let outside = base.join("outside");
    std::fs::create_dir_all(root.join("sub.orig")).unwrap();
    std::fs::create_dir_all(&outside).unwrap();
    std::fs::write(root.join("sub.orig/a.txt"), b"inside").unwrap();
    std::fs::write(outside.join("a.txt"), b"OUTSIDE").unwrap();
    let dir = Dir::open_ambient_dir(&root, ambient_authority()).unwrap();
    let out = std::process::Command::new("cmd")
        .args(["/C", "mklink", "/J"])
        .arg(root.join("sub"))
        .arg(&outside)
        .output()
        .unwrap();
    println!("mklink: {}", out.status.success());
    let r1 = dir.open("sub/a.txt");
    println!(
        "plain open through junction: {:?}",
        r1.as_ref().map(|_| ()).map_err(|e| e.to_string())
    );
    if let Ok(mut f) = r1 {
        let mut s = String::new();
        f.read_to_string(&mut s).unwrap();
        println!("  content: {s}");
    }
    let r2 = dir.open_dir_nofollow("sub");
    println!(
        "open_dir_nofollow(sub): {:?}",
        r2.as_ref().map(|_| ()).map_err(|e| e.to_string())
    );
    let mut o = OpenOptions::new();
    o.read(true).follow(cap_fs_ext::FollowSymlinks::No);
    let r3 = dir.open_with("sub/a.txt", &o);
    println!(
        "nofollow open_with sub/a.txt: {:?}",
        r3.as_ref().map(|_| ()).map_err(|e| e.to_string())
    );
    let r4 = dir.symlink_metadata("sub");
    println!(
        "symlink_metadata(sub): {:?}",
        r4.as_ref()
            .map(|m| (m.is_dir(), m.file_type().is_symlink()))
            .map_err(|e| e.to_string())
    );
    let _ = std::fs::remove_dir(root.join("sub"));
    let _ = std::fs::remove_dir_all(&base);
}
