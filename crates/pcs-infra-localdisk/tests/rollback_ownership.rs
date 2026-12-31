//! H-3 (M3.7): a rollback removes only a file that the failed operation created. If another process
//! replaced the name between the publication and the rollback, the replacement is not ours and is
//! left alone. The race is made deterministic with a hook that swaps the file at the failing step.
mod common;
use common::*;
use pcs_infra_localdisk::{
    ChunkHook, IoHooks, LocalDiskConfig, LocalDiskFiles, LocalDiskProvider, RootKind,
};
use pcs_ports::*;
use pcs_testkit::{block_on, TestDir};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

const FOREIGN: &[u8] = b"FOREIGN-FILE-OWNED-BY-SOMEONE-ELSE";

/// At `point`, another process replaces `path` by a different file, and the step then fails.
#[derive(Debug, Default)]
struct SwapHooks {
    swap: Mutex<Option<(&'static str, PathBuf)>>,
    /// Whether the step also reports a failure after the swap.
    fail_after: std::sync::atomic::AtomicBool,
}
impl SwapHooks {
    fn arm(&self, point: &'static str, path: PathBuf) {
        self.fail_after
            .store(true, std::sync::atomic::Ordering::SeqCst);
        *self.swap.lock().unwrap_or_else(|e| e.into_inner()) = Some((point, path));
    }
    /// Swaps the file and lets the step carry on, as a quiet attacker would.
    fn arm_quiet(&self, point: &'static str, path: PathBuf) {
        self.fail_after
            .store(false, std::sync::atomic::Ordering::SeqCst);
        *self.swap.lock().unwrap_or_else(|e| e.into_inner()) = Some((point, path));
    }
}
impl ChunkHook for SwapHooks {}
impl IoHooks for SwapHooks {
    fn inject(&self, point: &'static str) -> Option<std::io::Error> {
        let hit = {
            let mut g = self.swap.lock().unwrap_or_else(|e| e.into_inner());
            if g.as_ref().is_some_and(|(p, _)| *p == point) {
                g.take()
            } else {
                None
            }
        };
        let (_, path) = hit?;
        // Replace the name: delete the published link and put another file in its place.
        std::fs::remove_file(&path).unwrap_or_else(|e| panic!("swap hook: {e}"));
        std::fs::write(&path, FOREIGN).unwrap_or_else(|e| panic!("swap hook: {e}"));
        self.fail_after
            .load(std::sync::atomic::Ordering::SeqCst)
            .then(|| std::io::Error::other("injected failure"))
    }
}

#[test]
fn h3_a_download_rollback_never_removes_a_file_that_replaced_the_published_name() {
    let dir = TestDir::new("ld-h3-files");
    let hooks = Arc::new(SwapHooks::default());
    let f = LocalDiskFiles::new(&LocalDiskConfig::default(), hooks.clone());
    let from = dir.write("a.part", b"mine");
    let to = dir.path().join("a.txt");
    hooks.arm("ld.files.remove_source", to.clone());
    let r = f.publish_no_replace(&from, &to);
    assert!(matches!(r, Err(ProviderError::Io(_))), "{r:?}");
    assert_eq!(
        std::fs::read(&to).unwrap(),
        FOREIGN,
        "the replacement is not ours: it must survive the rollback"
    );
    assert_eq!(
        std::fs::read(&from).unwrap(),
        b"mine",
        "the source is still there"
    );
}

#[test]
fn h3b_a_restore_rollback_never_removes_a_file_that_replaced_the_restore_target() {
    let dir = TestDir::new("ld-h3-restore");
    let hooks = Arc::new(SwapHooks::default());
    let (p, _) = LocalDiskProvider::open(
        &managed_root(&dir),
        RootKind::Managed,
        LocalDiskConfig::default(),
        hooks.clone(),
    )
    .unwrap();
    let (loc, _, _) = put_ok(&p, put_req(&dir, 1, &pattern(3000, 1), "m1"));
    let target = object_path(p.root(), &loc);
    let t = block_on(p.trash(loc.clone(), ctx("t"))).unwrap().trash;
    assert!(!target.exists());
    hooks.arm("ld.move.remove_source", target.clone());
    let r = block_on(p.restore(
        RestoreRequest {
            trash: t.clone(),
            alternative: None,
        },
        ctx("r"),
    ));
    assert!(r.is_err(), "{r:?}");
    assert_eq!(
        std::fs::read(&target).unwrap(),
        FOREIGN,
        "the replacement is not ours: it must survive the rollback"
    );
    // The trash item is intact and still restorable after the foreign file is gone.
    let items = block_on(p.list_trash(ctx("lt"))).unwrap();
    assert_eq!(items.len(), 1);
    assert_eq!(items[0].state, TrashItemState::Trashed);
}

#[test]
fn h3c_a_temporary_file_that_was_replaced_is_never_published_as_ours() {
    // The put publishes the temporary file it wrote. If another process swapped that temporary
    // name for a different file, the publication must be refused rather than expose it.
    let dir = TestDir::new("ld-h3-tmp");
    let hooks = Arc::new(SwapHooks::default());
    let (p, _) = LocalDiskProvider::open(
        &managed_root(&dir),
        RootKind::Managed,
        LocalDiskConfig::default(),
        hooks.clone(),
    )
    .unwrap();
    let req = put_req(&dir, 2, &pattern(4000, 2), "m2");
    let id = hex_of(&req);
    let tmp_obj = managed_root(&dir)
        .join(".pcs-tmp")
        .join(format!("{id}.part"));
    hooks.arm_quiet("ld.put.publish", tmp_obj);
    let r = block_on(p.put(req, ctx("put")));
    assert!(
        r.is_err(),
        "the swapped temporary file must not be published: {r:?}"
    );
    let (listed, _) = (
        block_on(p.list_objects(
            ListRequest {
                cursor: None,
                limit: 10,
            },
            ctx("l"),
        ))
        .unwrap(),
        (),
    );
    assert!(
        listed.items.is_empty(),
        "nothing became visible: {:?}",
        listed.items
    );
}

fn hex_of(req: &PutRequest) -> String {
    pcs_infra_localdisk::locator::hex(&req.object_id.as_bytes())
}
