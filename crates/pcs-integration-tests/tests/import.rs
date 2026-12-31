//! Import with a real SQLite catalog and a real Local Disk user-directory root (D-2):
//! I-1..I-12, N-9, N-10, CF-9, D-3 and D-4.
mod common;

use common::*;
use pcs_application::import::{ImportDeps, ImportError, RescanMode, FP_AFTER_FILE};
use pcs_domain::catalog::{FileAsset, FileEntry};
use pcs_domain::enums::*;
use pcs_domain::storage::{ProviderLocator, StorageObject};
use pcs_domain::{AssetId, EntryId, ProviderId, StorageObjectId};
use pcs_ports::*;
use pcs_testkit::block_on;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::Arc;

/// FIPS 180-2 SHA-256 test vector for "abc": independent of every PCS hashing path.
const SHA256_ABC: &str = "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad";

#[test]
fn i1_i11_import_of_a_tree_creates_folders_assets_objects_and_entries() {
    let e = env(
        "pcs-it-i1",
        &[
            ("a.txt", b"alpha"),
            ("docs/b.txt", b"bravo"),
            ("docs/sub/c.txt", b"abc"),
        ],
    );
    std::fs::create_dir(e.path("empty")).unwrap();
    let r = e.import(RescanMode::Fast);
    assert_eq!(r.imported, 3, "{r:#?}");
    assert_eq!(r.folders_created, 3, "docs, docs/sub, empty");
    assert_eq!(
        (
            r.unplaced,
            r.name_collisions,
            r.issues.len(),
            r.skipped.len()
        ),
        (0, 0, 0, 0),
        "{r:#?}"
    );
    let s = e.snapshot();
    assert_eq!(s.assets.len(), 3);
    assert_eq!(s.storage_objects.len(), 3);
    assert_eq!(s.entries.len(), 3);
    assert_eq!(s.folders.len(), 4, "root plus three");
    assert_eq!(e.entries_in(&[])[0].name, "a.txt");
    assert_eq!(e.entries_in(&["docs"])[0].name, "b.txt");
    assert_eq!(e.entries_in(&["docs", "sub"])[0].name, "c.txt");
    assert!(e.entries_in(&["empty"]).is_empty());
    for o in &s.storage_objects {
        // I-11 (INV-21): unencrypted import, payload = plaintext, verified by the hash just computed.
        assert_eq!(o.encryption_mode, EncryptionMode::None);
        assert_eq!(o.payload_hash, Some(o.plaintext_hash));
        assert_eq!(o.state, ObjectState::Present);
        assert_eq!(o.verification, Verification::VerifiedHash);
        assert_eq!(o.provider_id, e.target.provider);
    }
    let a = s
        .assets
        .iter()
        .find(|a| a.original_name == "c.txt")
        .unwrap();
    assert_eq!(
        a.plaintext_hash.map(|h| h.to_hex()).as_deref(),
        Some(SHA256_ABC),
        "known-answer SHA-256"
    );
    assert_eq!(a.size_bytes, 3);
    assert_eq!(a.status, AssetStatus::Active);
}

#[test]
fn i2_reimport_changes_nothing_and_reports_every_file_as_known() {
    let e = env(
        "pcs-it-i2",
        &[("a.txt", b"a"), ("d/b.txt", b"b"), ("d/c.txt", b"c")],
    );
    e.import(RescanMode::Fast);
    let before = e.snapshot();
    let r = e.import(RescanMode::Fast);
    assert_eq!((r.imported, r.folders_created), (0, 0), "{r:#?}");
    assert_eq!(r.metadata_unchanged, 3, "fast rescan: metadata matched");
    assert_eq!(
        r.content_verified, 0,
        "fast rescan does not claim content verification"
    );
    let after = e.snapshot();
    assert_eq!(after.assets, before.assets);
    assert_eq!(after.entries, before.entries);
    assert_eq!(
        after.storage_objects, before.storage_objects,
        "no catalog field changed"
    );
    assert_eq!(after.folders, before.folders);
    // Deep verification re-reads every file and records the result.
    let r = e.import(RescanMode::Deep);
    assert_eq!(
        (r.content_verified, r.metadata_unchanged, r.imported),
        (3, 0, 0),
        "{r:#?}"
    );
    let deep = e.snapshot();
    for (o, b) in deep.storage_objects.iter().zip(&before.storage_objects) {
        assert_eq!(o.verification, Verification::VerifiedHash);
        assert!(
            o.verified_at > b.verified_at,
            "verification timestamp updated"
        );
    }
    assert_eq!(deep.storage_objects.len(), 3);
}

#[test]
fn i3_d4_changed_file_opens_local_modified_once_and_changes_nothing_else() {
    let e = env("pcs-it-i3", &[("a.txt", b"original"), ("b.txt", b"other")]);
    e.import(RescanMode::Fast);
    let before = e.snapshot();
    std::thread::sleep(std::time::Duration::from_millis(30));
    std::fs::write(e.path("a.txt"), b"modified, and longer").unwrap();
    for _ in 0..2 {
        let r = e.import(RescanMode::Fast);
        assert_eq!(r.local_modified, 1, "{r:#?}");
        assert_eq!(r.metadata_unchanged, 1);
        let lm: Vec<_> = e
            .conflicts()
            .into_iter()
            .filter(|c| c.kind == ConflictKind::LocalModified)
            .collect();
        assert_eq!(lm.len(), 1, "one open conflict, not one per rescan");
        assert!(lm[0].details.contains("a.txt"));
        let after = e.snapshot();
        assert_eq!(
            after.storage_objects, before.storage_objects,
            "I-3: no catalog field changes"
        );
        assert_eq!(after.assets, before.assets);
        assert_eq!(after.entries, before.entries);
    }
    // Deep mode records the failed content verification (D-4) and still keeps one conflict.
    let r = e.import(RescanMode::Deep);
    assert_eq!((r.local_modified, r.content_verified), (1, 1), "{r:#?}");
    let a = e.snapshot();
    let changed = a
        .storage_objects
        .iter()
        .find(|o| o.size_bytes == 8)
        .unwrap();
    assert_eq!(changed.verification, Verification::Failed);
    assert!(!changed.is_valid_copy());
    assert_eq!(e.conflicts().len(), 1);
}

#[test]
fn d4_same_size_change_with_preserved_mtime_escapes_fast_rescan_but_not_deep() {
    // The documented limitation of fast rescans: matching metadata does not prove matching content.
    let e = env("pcs-it-d4", &[("a.txt", b"AAAA")]);
    e.import(RescanMode::Fast);
    let md = std::fs::metadata(e.path("a.txt")).unwrap();
    let mtime = md.modified().unwrap();
    std::fs::write(e.path("a.txt"), b"BBBB").unwrap();
    std::fs::File::options()
        .write(true)
        .open(e.path("a.txt"))
        .unwrap()
        .set_modified(mtime)
        .unwrap();
    let fast = e.import(RescanMode::Fast);
    assert_eq!(
        (fast.metadata_unchanged, fast.local_modified),
        (1, 0),
        "escapes fast rescan: {fast:#?}"
    );
    let deep = e.import(RescanMode::Deep);
    assert_eq!(
        deep.local_modified, 1,
        "deep verification detects it: {deep:#?}"
    );
}

#[test]
fn i7_t16_reserved_folders_are_never_imported() {
    let e = env("pcs-it-i7", &[("a.txt", b"a"), ("b.txt", b"b")]);
    // Trash one file first: its payload sits in .pcs-trash.
    let loc = pcs_infra_localdisk::locator::Locator::UserFile("b.txt".into()).encode();
    block_on(e.provider.trash(loc, OpContext::new("t", "t"))).unwrap();
    let r = e.import(RescanMode::Fast);
    assert_eq!(r.imported, 1, "{r:#?}");
    assert!(
        r.skipped.is_empty(),
        "reserved folders are not even reported: {r:#?}"
    );
    let names: Vec<_> = e
        .snapshot()
        .assets
        .into_iter()
        .map(|a| a.original_name)
        .collect();
    assert_eq!(names, vec!["a.txt".to_string()]);
}

#[test]
fn i8_interrupted_import_restarts_without_duplicates() {
    let files: Vec<(String, Vec<u8>)> = (0..7)
        .map(|i| (format!("d{}/f{i}.txt", i % 3), vec![i as u8; 10 + i]))
        .collect();
    let refs: Vec<(&str, &[u8])> = files
        .iter()
        .map(|(p, b)| (p.as_str(), b.as_slice()))
        .collect();
    let e = env("pcs-it-i8", &refs);

    /// Simulates process death after the third committed file.
    struct CrashOnThird(AtomicUsize);
    impl Failpoints for CrashOnThird {
        fn hit(&self, name: &'static str) -> Result<(), Crash> {
            if name == FP_AFTER_FILE && self.0.fetch_add(1, Ordering::SeqCst) == 2 {
                return Err(Crash(name));
            }
            Ok(())
        }
    }
    let mut deps = e.deps();
    deps.failpoints = Arc::new(CrashOnThird(AtomicUsize::new(0)));
    assert_eq!(
        e.try_import(&deps, RescanMode::Fast),
        Err(ImportError::Crash(FP_AFTER_FILE))
    );
    assert_eq!(
        e.snapshot().storage_objects.len(),
        3,
        "three files committed before the crash"
    );
    let r = e.import(RescanMode::Fast);
    assert_eq!((r.imported, r.metadata_unchanged), (4, 3), "{r:#?}");
    let s = e.snapshot();
    assert_eq!(
        (s.assets.len(), s.storage_objects.len(), s.entries.len()),
        (7, 7, 7)
    );
    assert_eq!(s.folders.len(), 4, "d0, d1, d2 created once");
}

/// A provider wrapper that, the first time a chosen file is hashed, lets a "concurrent importer"
/// record the same location first (D-3 race, I-9 rollback).
struct RacingProvider<'a> {
    inner: &'a dyn StorageProvider,
    store: &'a dyn Store,
    provider_id: ProviderId,
    owner: pcs_domain::OwnerId,
    victim: ProviderLocator,
    fired: AtomicBool,
}

impl RacingProvider<'_> {
    fn race(&self, loc: &ProviderLocator) {
        if *loc != self.victim || self.fired.swap(true, Ordering::SeqCst) {
            return;
        }
        let (asset, obj) = (
            AssetId::from_bytes([0xEE; 16]),
            StorageObjectId::from_bytes([0xEF; 16]),
        );
        let h = pcs_domain::Sha256Digest([0; 32]);
        with_write(self.store, |r| {
            let mut a = FileAsset::new(asset, self.owner, "b.txt", "x", 1, Some(h), 1).unwrap();
            a.status = AssetStatus::Active;
            r.insert_asset(&a)?;
            let mut o = StorageObject::new_pending(
                obj,
                asset,
                1,
                self.provider_id,
                h,
                1,
                "other-importer".into(),
                1,
            );
            o.mark_stored(loc.clone(), 1, h, 1).unwrap();
            r.insert_object(&o)
        })
        .unwrap();
    }
}

macro_rules! delegate {
    ($($name:ident($($arg:ident: $ty:ty),*) -> $ret:ty;)*) => {
        $(fn $name(&self, $($arg: $ty),*) -> BoxFuture<'_, PResult<$ret>> { self.inner.$name($($arg),*) })*
    };
}

impl StorageProvider for RacingProvider<'_> {
    fn descriptor(&self) -> ProviderDescriptor {
        self.inner.descriptor()
    }
    fn validate_locator(&self, l: &ProviderLocator) -> PResult<()> {
        self.inner.validate_locator(l)
    }
    fn capabilities(&self) -> BoxFuture<'_, PResult<ProviderCapabilities>> {
        self.inner.capabilities()
    }
    fn verify(
        &self,
        l: ProviderLocator,
        level: VerifyLevel,
        ctx: OpContext,
    ) -> BoxFuture<'_, PResult<VerificationReport>> {
        self.race(&l);
        self.inner.verify(l, level, ctx)
    }
    delegate! {
        list_objects(req: ListRequest, ctx: OpContext) -> ProviderPage;
        object_metadata(l: ProviderLocator, ctx: OpContext) -> ProviderObjectMetadata;
        find_by_marker(m: String, ctx: OpContext) -> Vec<ProviderObjectMetadata>;
        put(req: PutRequest, ctx: OpContext) -> PutOutcome;
        get(req: GetRequest, ctx: OpContext) -> GetOutcome;
        trash(l: ProviderLocator, ctx: OpContext) -> TrashOutcome;
        restore(req: RestoreRequest, ctx: OpContext) -> RestoreOutcome;
        list_trash(ctx: OpContext) -> Vec<TrashItem>;
        purge(c: PurgeConfirmation, ctx: OpContext) -> PurgeOutcome;
    }
}

#[test]
fn i9_d3_a_concurrent_duplicate_rolls_back_the_whole_file_and_is_reconciled() {
    let e = env(
        "pcs-it-i9",
        &[("a.txt", b"a"), ("b.txt", b"b"), ("c.txt", b"c")],
    );
    let victim = pcs_infra_localdisk::locator::Locator::UserFile("b.txt".into()).encode();
    let racing = RacingProvider {
        inner: &e.provider,
        store: &e.store,
        provider_id: e.target.provider,
        owner: e.target.owner,
        victim: victim.clone(),
        fired: AtomicBool::new(false),
    };
    let mut deps = e.deps();
    deps.provider = &racing;
    let r = e.try_import(&deps, RescanMode::Fast).unwrap();
    assert_eq!((r.imported, r.reconciled_duplicates), (2, 1), "{r:#?}");
    let s = e.snapshot();
    // I-9: the losing transaction left no asset, object, entry or source row behind.
    assert_eq!(
        s.assets.len(),
        3,
        "a, c and the other importer's b: no orphan asset"
    );
    assert_eq!(s.entries.len(), 2, "no entry for the rolled-back file");
    let for_b: Vec<_> = s
        .storage_objects
        .iter()
        .filter(|o| o.locator.as_ref() == Some(&victim))
        .collect();
    assert_eq!(for_b.len(), 1, "never a second mapping for one location");
    assert_eq!(
        for_b[0].intent_marker, "other-importer",
        "the existing row was kept"
    );
    // A rescan sees b.txt as known.
    let r = e.import(RescanMode::Fast);
    assert_eq!(r.imported, 0, "{r:#?}");
}

/// Store and provider wrappers that fail the test if a provider call happens inside a transaction.
struct WatchedStore<'a> {
    inner: &'a dyn Store,
    in_tx: &'a AtomicBool,
    txs: AtomicUsize,
}
impl Store for WatchedStore<'_> {
    fn read(
        &self,
        f: &mut dyn FnMut(&dyn Repos) -> Result<(), RepoError>,
    ) -> Result<(), RepoError> {
        self.in_tx.store(true, Ordering::SeqCst);
        let r = self.inner.read(f);
        self.in_tx.store(false, Ordering::SeqCst);
        r
    }
    fn write(
        &self,
        f: &mut dyn FnMut(&dyn Repos) -> Result<(), RepoError>,
    ) -> Result<(), RepoError> {
        self.txs.fetch_add(1, Ordering::SeqCst);
        self.in_tx.store(true, Ordering::SeqCst);
        let r = self.inner.write(f);
        self.in_tx.store(false, Ordering::SeqCst);
        r
    }
}
struct WatchedProvider<'a> {
    inner: &'a pcs_infra_localdisk::LocalDiskProvider,
    in_tx: &'a AtomicBool,
    calls: AtomicUsize,
}
impl WatchedProvider<'_> {
    fn check(&self) {
        self.calls.fetch_add(1, Ordering::SeqCst);
        assert!(
            !self.in_tx.load(Ordering::SeqCst),
            "I-10: provider call inside a transaction"
        );
    }
}
impl DirectoryScan for WatchedProvider<'_> {
    fn scan(&self, req: ScanRequest, ctx: OpContext) -> BoxFuture<'_, PResult<ScanPage>> {
        self.check();
        self.inner.scan(req, ctx)
    }
}
impl StorageProvider for WatchedProvider<'_> {
    fn descriptor(&self) -> ProviderDescriptor {
        self.inner.descriptor()
    }
    fn validate_locator(&self, l: &ProviderLocator) -> PResult<()> {
        self.inner.validate_locator(l)
    }
    fn capabilities(&self) -> BoxFuture<'_, PResult<ProviderCapabilities>> {
        self.check();
        self.inner.capabilities()
    }
    fn verify(
        &self,
        l: ProviderLocator,
        level: VerifyLevel,
        ctx: OpContext,
    ) -> BoxFuture<'_, PResult<VerificationReport>> {
        self.check();
        self.inner.verify(l, level, ctx)
    }
    delegate! {
        list_objects(req: ListRequest, ctx: OpContext) -> ProviderPage;
        object_metadata(l: ProviderLocator, ctx: OpContext) -> ProviderObjectMetadata;
        find_by_marker(m: String, ctx: OpContext) -> Vec<ProviderObjectMetadata>;
        put(req: PutRequest, ctx: OpContext) -> PutOutcome;
        get(req: GetRequest, ctx: OpContext) -> GetOutcome;
        trash(l: ProviderLocator, ctx: OpContext) -> TrashOutcome;
        restore(req: RestoreRequest, ctx: OpContext) -> RestoreOutcome;
        list_trash(ctx: OpContext) -> Vec<TrashItem>;
        purge(c: PurgeConfirmation, ctx: OpContext) -> PurgeOutcome;
    }
}

#[test]
fn i10_no_provider_call_happens_inside_a_transaction() {
    let e = env(
        "pcs-it-i10",
        &[("a.txt", b"a"), ("x/b.txt", b"b"), ("x/y/c.txt", b"c")],
    );
    let in_tx = AtomicBool::new(false);
    let store = WatchedStore {
        inner: &e.store,
        in_tx: &in_tx,
        txs: AtomicUsize::new(0),
    };
    let p = WatchedProvider {
        inner: &e.provider,
        in_tx: &in_tx,
        calls: AtomicUsize::new(0),
    };
    let deps = ImportDeps {
        store: &store,
        scanner: &p,
        provider: &p,
        ..e.deps()
    };
    for mode in [RescanMode::Fast, RescanMode::Deep] {
        e.try_import(&deps, mode).unwrap();
    }
    assert!(
        p.calls.load(Ordering::SeqCst) >= 6,
        "scans and hashes went through the wrapper"
    );
    assert!(
        store.txs.load(Ordering::SeqCst) >= 3,
        "transactions went through the wrapper"
    );
}

#[test]
fn i12_source_files_are_never_modified_moved_or_written() {
    let e = env(
        "pcs-it-i12",
        &[
            ("a.txt", b"a"),
            ("d/b.bin", &[7u8; 100_000]),
            ("Caf\u{e9}.txt", b"c"),
        ],
    );
    // Read-only files: an import that tried to write would fail.
    for f in ["a.txt", "d/b.bin", "Caf\u{e9}.txt"] {
        let mut perm = std::fs::metadata(e.path(f)).unwrap().permissions();
        perm.set_readonly(true);
        std::fs::set_permissions(e.path(f), perm).unwrap();
    }
    let before = source_state(e.src.path());
    let r = e.import(RescanMode::Fast);
    e.import(RescanMode::Deep);
    assert_eq!((r.imported, r.issues.len()), (3, 0), "{r:#?}");
    assert_eq!(
        source_state(e.src.path()),
        before,
        "names, bytes and modification times unchanged"
    );
    for f in ["a.txt", "d/b.bin", "Caf\u{e9}.txt"] {
        let mut perm = std::fs::metadata(e.path(f)).unwrap().permissions();
        #[allow(clippy::permissions_set_readonly_false)]
        perm.set_readonly(false);
        std::fs::set_permissions(e.path(f), perm).unwrap();
    }
}

/// True when the file system kept fewer names than the test created: the two names compared are
/// the same name for it (normalization- or case-insensitive, as APFS is). The test is then not
/// applicable on this system.
fn names_merged(e: &Env, expected: usize) -> bool {
    let kept = std::fs::read_dir(e.src.path())
        .map(|d| d.count())
        .unwrap_or(0);
    if kept < expected {
        eprintln!("not applicable here: the file system keeps {kept} of {expected} names");
        return true;
    }
    false
}

#[test]
fn n9_n10_nfc_equal_physical_names_give_one_entry_and_one_collision() {
    let composed = "Caf\u{e9}.txt";
    let decomposed = "Cafe\u{301}.txt";
    let e = env(
        "pcs-it-n9",
        &[(composed, b"composed"), (decomposed, b"decomposed")],
    );
    // NTFS (and Linux) store both forms as distinct names. APFS treats them as one name, so the
    // premise of this test does not exist there (the test is then not applicable, and says so).
    if names_merged(&e, 2) {
        return;
    }
    assert!(e.path(composed).exists() && e.path(decomposed).exists());
    let r = e.import(RescanMode::Fast);
    assert_eq!(
        (r.imported, r.unplaced, r.name_collisions),
        (2, 1, 1),
        "{r:#?}"
    );
    let entries = e.entries_in(&[]);
    assert_eq!(entries.len(), 1);
    assert_eq!(entries[0].name, composed, "logical name is NFC");
    let c = e.conflicts();
    assert_eq!(c.len(), 1);
    assert_eq!(c[0].kind, ConflictKind::NameCollision);
    assert!(c[0].details.contains("(NFC)"), "{}", c[0].details);
    // N-10: physical names and original names are byte-for-byte unchanged.
    let mut originals: Vec<_> = e
        .snapshot()
        .assets
        .into_iter()
        .map(|a| a.original_name)
        .collect();
    originals.sort();
    let mut expected = vec![composed.to_string(), decomposed.to_string()];
    expected.sort();
    assert_eq!(originals, expected);
    assert_eq!(std::fs::read(e.path(composed)).unwrap(), b"composed");
    assert_eq!(std::fs::read(e.path(decomposed)).unwrap(), b"decomposed");
    // A rescan opens nothing new.
    let r = e.import(RescanMode::Fast);
    assert_eq!((r.imported, r.name_collisions), (0, 0), "{r:#?}");
    assert_eq!(e.conflicts().len(), 1);
}

#[test]
fn cf9_case_collisions_use_full_case_folding() {
    // NTFS treats "STRASSE" and "straße" as different names (its upcase table has no ß -> SS), so both
    // files exist side by side. Unicode full case folding makes them the same logical name.
    let e = env(
        "pcs-it-cf9",
        &[("STRASSE.txt", b"upper"), ("stra\u{df}e.txt", b"sharp s")],
    );
    if names_merged(&e, 2) {
        return;
    }
    let r = e.import(RescanMode::Fast);
    assert_eq!((r.imported, r.name_collisions), (2, 1), "{r:#?}");
    assert!(
        e.conflicts()[0].details.contains("(CASE)"),
        "{}",
        e.conflicts()[0].details
    );
    assert_eq!(e.entries_in(&[]).len(), 1);
}

#[test]
fn cf9_import_collides_with_an_existing_catalog_entry_by_case() {
    let e = env("pcs-it-cf9b", &[("report.pdf", b"new")]);
    // An entry the user created earlier, not from this folder.
    let asset = AssetId::from_bytes([0xD1; 16]);
    with_write(&e.store, |r| {
        let mut a = FileAsset::new(asset, e.target.owner, "Report.pdf", "x", 3, None, 1).unwrap();
        a.status = AssetStatus::Active;
        r.insert_asset(&a)?;
        r.insert_entry(
            &FileEntry::new(
                EntryId::from_bytes([0xD2; 16]),
                e.target.owner,
                asset,
                e.target.folder,
                "Report.pdf",
                EntryKind::Primary,
                CasePolicy::Insensitive,
                1,
            )
            .unwrap(),
        )
    })
    .unwrap();
    let r = e.import(RescanMode::Fast);
    assert_eq!(
        (r.imported, r.unplaced, r.name_collisions),
        (1, 1, 1),
        "{r:#?}"
    );
    let c = &e.conflicts()[0];
    assert!(
        c.details.contains("(CASE)") && c.details.contains("Report.pdf"),
        "{}",
        c.details
    );
    let entries = e.entries_in(&[]);
    assert_eq!(
        entries.len(),
        1,
        "the existing entry is untouched, nothing merged"
    );
    assert_eq!(entries[0].asset_id, asset);
}

#[test]
fn folder_name_collisions_do_not_merge_folders() {
    let e = env(
        "pcs-it-fold",
        &[("Caf\u{e9}/one.txt", b"1"), ("Cafe\u{301}/two.txt", b"2")],
    );
    if names_merged(&e, 2) {
        return;
    }
    let r = e.import(RescanMode::Fast);
    assert_eq!(
        (r.folders_created, r.imported, r.unplaced, r.name_collisions),
        (1, 2, 1, 1),
        "{r:#?}"
    );
    let c = e.conflicts();
    assert_eq!(c.len(), 1);
    assert!(
        c[0].details.starts_with("folder name collision (NFC)"),
        "{}",
        c[0].details
    );
    // Only the first physical folder's file has an entry; the other is tracked without one.
    assert_eq!(e.snapshot().entries.len(), 1);
    let r = e.import(RescanMode::Fast);
    assert_eq!(
        (r.name_collisions, r.imported),
        (0, 0),
        "no duplicate conflict on rescan"
    );
    assert_eq!(e.conflicts().len(), 1);
}

#[test]
fn a_restored_file_keeps_its_fingerprint_so_a_fast_rescan_still_matches() {
    // M2.6a: trash and restore now publish through a hard link. The file must come back with the
    // metadata the catalog recorded (size, modification time, Windows creation time).
    let e = env("pcs-it-restore-fp", &[("a.txt", b"original content")]);
    e.import(RescanMode::Fast);
    let before = e.snapshot();
    let loc = pcs_infra_localdisk::locator::Locator::UserFile("a.txt".into()).encode();
    let t = block_on(e.provider.trash(loc, OpContext::new("t", "t")))
        .unwrap()
        .trash;
    assert!(!e.path("a.txt").exists());
    block_on(e.provider.restore(
        RestoreRequest {
            trash: t,
            alternative: None,
        },
        OpContext::new("r", "r"),
    ))
    .unwrap();
    assert_eq!(std::fs::read(e.path("a.txt")).unwrap(), b"original content");
    let r = e.import(RescanMode::Fast);
    assert_eq!(
        (r.metadata_unchanged, r.local_modified, r.imported),
        (1, 0, 0),
        "{r:#?}"
    );
    assert_eq!(
        e.snapshot().storage_objects,
        before.storage_objects,
        "catalog untouched"
    );
}

#[test]
fn an_imported_file_never_shares_a_name_with_an_existing_folder() {
    // data-model.md 3.6: names are unique among live entries AND folders together in one folder.
    let e = env("pcs-it-xns-file", &[("Readme", b"a file")]);
    let d = pcs_application::catalog::CatalogDeps {
        store: &e.store,
        clock: &e.clock,
        ids: &e.ids,
    };
    let folder =
        pcs_application::catalog::create_folder(&d, e.target.owner, e.target.folder, "README")
            .unwrap();
    let r = e.import(RescanMode::Fast);
    assert_eq!(
        (r.imported, r.unplaced, r.name_collisions),
        (1, 1, 1),
        "{r:#?}"
    );
    let c = e.conflicts();
    assert_eq!(c.len(), 1);
    assert!(
        c[0].details.contains("(CASE)") && c[0].details.contains("existing folder 'README'"),
        "{}",
        c[0].details
    );
    assert!(
        e.entries_in(&[]).is_empty(),
        "no entry was created beside the folder"
    );
    let s = e.snapshot();
    assert_eq!(
        s.folders
            .iter()
            .filter(|f| f.folder_id == folder.folder_id)
            .count(),
        1
    );
    assert_eq!(
        s.assets.len(),
        1,
        "the file is still tracked, never lost from view"
    );
    // A rescan opens nothing new.
    let r = e.import(RescanMode::Fast);
    assert_eq!((r.imported, r.name_collisions), (0, 0), "{r:#?}");
    assert_eq!(e.conflicts().len(), 1);
}

#[test]
fn an_imported_folder_never_shares_a_name_with_an_existing_entry() {
    let e = env("pcs-it-xns-folder", &[("docs/a.txt", b"inside")]);
    let asset = AssetId::from_bytes([0xB1; 16]);
    with_write(&e.store, |r| {
        let mut a = FileAsset::new(asset, e.target.owner, "Docs", "x", 1, None, 1).unwrap();
        a.status = AssetStatus::Active;
        r.insert_asset(&a)?;
        r.insert_entry(
            &FileEntry::new(
                EntryId::from_bytes([0xB2; 16]),
                e.target.owner,
                asset,
                e.target.folder,
                "Docs",
                EntryKind::Primary,
                CasePolicy::Insensitive,
                1,
            )
            .unwrap(),
        )
    })
    .unwrap();
    let r = e.import(RescanMode::Fast);
    assert_eq!(
        (r.folders_created, r.imported, r.unplaced, r.name_collisions),
        (0, 1, 1, 1),
        "{r:#?}"
    );
    let c = e.conflicts();
    assert!(
        c[0].details
            .starts_with("folder name collision (IDENTICAL)")
            || c[0].details.starts_with("folder name collision (CASE)"),
        "{}",
        c[0].details
    );
    assert!(
        c[0].details.contains("existing entry 'Docs'"),
        "{}",
        c[0].details
    );
    let s = e.snapshot();
    assert_eq!(
        s.folders.len(),
        1,
        "only the root: no folder was created beside the entry"
    );
    assert_eq!(s.entries.len(), 1, "the existing entry is untouched");
    let r = e.import(RescanMode::Fast);
    assert_eq!((r.name_collisions, r.imported), (0, 0), "{r:#?}");
    assert_eq!(e.conflicts().len(), 1);
}

#[test]
fn import_rejects_an_unknown_target() {
    let e = env("pcs-it-target", &[("a.txt", b"a")]);
    let mut deps_target = e.target;
    deps_target.provider = ProviderId::from_bytes([0x55; 16]);
    let r = block_on(pcs_application::import::import_directory(
        &e.deps(),
        deps_target,
        RescanMode::Fast,
        OpContext::new("i", "i"),
    ));
    assert_eq!(r, Err(ImportError::InvalidTarget("provider")));
    assert!(e.snapshot().assets.is_empty());
}

#[cfg(windows)]
mod windows {
    use super::*;
    use std::os::windows::ffi::OsStringExt;
    use std::process::Command;

    fn icacls(path: &std::path::Path, args: &[&str]) {
        let out = Command::new("icacls")
            .arg(path)
            .args(args)
            .output()
            .unwrap();
        assert!(out.status.success(), "icacls {args:?}: {out:?}");
    }

    #[test]
    fn i4_i5_links_and_non_unicode_names_are_skipped_and_reported() {
        let outside = pcs_testkit::TestDir::new("pcs-it-outside");
        outside.write("secret.txt", b"must not be imported");
        let src = pcs_testkit::TestDir::new("pcs-it-i4");
        src.write("ok.txt", b"ok");
        std::fs::write(
            src.path()
                .join(std::ffi::OsString::from_wide(&[0x78, 0xDC00])),
            b"bad name",
        )
        .unwrap();
        let junction = src.path().join("jn");
        let out = Command::new("cmd")
            .args(["/C", "mklink", "/J"])
            .arg(&junction)
            .arg(outside.path())
            .output()
            .unwrap();
        assert!(out.status.success(), "{out:?}");
        let e = env_in(src);
        let r = e.import(RescanMode::Fast);
        assert_eq!(r.imported, 1, "{r:#?}");
        let mut reasons: Vec<_> = r
            .skipped
            .iter()
            .map(|s| (s.reason, s.display_path.clone()))
            .collect();
        reasons.sort_by_key(|(_, p)| p.clone());
        assert_eq!(
            reasons,
            vec![
                (SkipReason::Link, "jn".to_string()),
                (SkipReason::NonUnicodeName, "x\u{FFFD}".to_string())
            ]
        );
        assert!(!e
            .snapshot()
            .assets
            .iter()
            .any(|a| a.original_name.contains("secret")));
        std::fs::remove_dir(&junction).unwrap();
    }

    #[test]
    fn i6_permission_denied_files_are_reported_and_the_import_continues() {
        let e = env(
            "pcs-it-i6",
            &[("a.txt", b"a"), ("locked.txt", b"secret"), ("z.txt", b"z")],
        );
        let user = std::env::var("USERNAME").unwrap();
        let locked = e.path("locked.txt");
        icacls(&locked, &["/deny", &format!("{user}:(R)")]);
        let r = e.import(RescanMode::Fast);
        icacls(&locked, &["/remove:d", &user]);
        assert_eq!(r.imported, 2, "{r:#?}");
        assert_eq!(r.issues.len(), 1, "{r:#?}");
        assert_eq!(r.issues[0].path, "locked.txt");
        assert!(
            !r.issues[0].message.contains(":\\"),
            "no absolute path in the message"
        );
        // Once readable again, a rescan imports it.
        let r = e.import(RescanMode::Fast);
        assert_eq!((r.imported, r.metadata_unchanged), (1, 2), "{r:#?}");
    }
}
