//! Real SQLite catalog plus a real Local Disk user-directory root, wired to the import use case.
#![allow(dead_code)] // each test binary uses a different subset
pub mod eng;
pub mod timed;

use pcs_application::import::{
    import_directory, ImportDeps, ImportError, ImportReport, ImportTarget, RescanMode,
};
use pcs_domain::catalog::{FileEntry, Folder, Owner};
use pcs_domain::conflict::Conflict;
use pcs_domain::enums::*;
use pcs_domain::snapshot::Snapshot;
use pcs_domain::storage::{Account, StorageProvider as ProviderRow};
use pcs_domain::{AccountId, FolderId, OwnerId, ProviderId};
use pcs_infra_localdisk::{LocalDiskConfig, LocalDiskProvider, NoHooks, RootKind};
use pcs_infra_sqlite::SqliteStore;
use pcs_ports::*;
use pcs_testkit::{block_on, SeqIds, StepClock, TestDir};
use std::path::{Path, PathBuf};
use std::sync::Arc;

/// Fields drop in declaration order: the store and the provider close their files before the
/// directories that contain them are removed.
pub struct Env {
    pub store: SqliteStore,
    pub provider: LocalDiskProvider,
    pub ids: SeqIds,
    pub clock: StepClock,
    pub target: ImportTarget,
    pub src: TestDir,
    pub db_dir: TestDir,
}

pub fn id(prefix: u8, n: u8) -> [u8; 16] {
    let mut b = [prefix; 16];
    b[15] = n;
    b
}

/// Creates the source tree with `files` (relative path, bytes), then the catalog and the provider.
pub fn env(label: &str, files: &[(&str, &[u8])]) -> Env {
    let src = TestDir::new(label);
    for (rel, bytes) in files {
        src.write(rel, bytes);
    }
    env_in(src)
}

pub fn env_in(src: TestDir) -> Env {
    let db_dir = TestDir::new("pcs-it-db");
    let (store, _) = SqliteStore::open(&db_dir.path().join("catalog.db"), 1).unwrap();
    let owner = OwnerId::from_bytes(id(0xA0, 1));
    let root = FolderId::from_bytes(id(0xA0, 2));
    let account = AccountId::from_bytes(id(0xA0, 3));
    let provider_id = ProviderId::from_bytes(id(0xA0, 4));
    with_write(&store, |r| {
        r.insert_owner(&Owner {
            owner_id: owner,
            display_name: "Me".into(),
            created_at: 1,
            updated_at: 1,
            revision: 1,
        })?;
        r.insert_folder(&Folder::new_root(root, owner, CasePolicy::Insensitive, 1))?;
        insert_provider_row(r, owner, account, provider_id)
    })
    .unwrap();
    let (provider, _) = LocalDiskProvider::open(
        src.path(),
        RootKind::UserDirectory,
        LocalDiskConfig::default(),
        Arc::new(NoHooks),
    )
    .unwrap();
    Env {
        db_dir,
        src,
        store,
        provider,
        ids: SeqIds::new(0xB0),
        clock: StepClock::new(1_000),
        target: ImportTarget {
            owner,
            provider: provider_id,
            folder: root,
        },
    }
}

pub fn insert_provider_row(
    r: &dyn Repos,
    owner: OwnerId,
    account: AccountId,
    provider: ProviderId,
) -> Result<(), RepoError> {
    r.insert_account(&Account {
        account_id: account,
        owner_id: owner,
        provider_type: ProviderType::LocalDisk,
        external_ref: format!("local-{}", account.as_bytes()[15]),
        display_name: "Local folder".into(),
        status: AccountStatus::Active,
        created_at: 1,
        updated_at: 1,
        revision: 1,
    })?;
    r.insert_provider(&ProviderRow {
        provider_id: provider,
        account_id: account,
        provider_type: ProviderType::LocalDisk,
        display_name: "Local folder".into(),
        connection_status: ConnectionStatus::Connected,
        configuration_ref: "root".into(),
        encryption_policy: EncryptionPolicy::Off,
        created_at: 1,
        updated_at: 1,
        revision: 1,
    })
}

impl Env {
    pub fn deps(&self) -> ImportDeps<'_> {
        ImportDeps {
            store: &self.store,
            scanner: &self.provider,
            provider: &self.provider,
            clock: &self.clock,
            ids: &self.ids,
            failpoints: Arc::new(NoFailpoints),
            page_size: 2,
        }
    }
    pub fn import(&self, mode: RescanMode) -> ImportReport {
        self.try_import(&self.deps(), mode)
            .unwrap_or_else(|e| panic!("import: {e}"))
    }
    pub fn try_import(
        &self,
        deps: &ImportDeps<'_>,
        mode: RescanMode,
    ) -> Result<ImportReport, ImportError> {
        block_on(import_directory(
            deps,
            self.target,
            mode,
            OpContext::new("import", "import"),
        ))
    }
    pub fn snapshot(&self) -> Snapshot {
        with_read(&self.store, |r| r.read_snapshot()).unwrap()
    }
    pub fn conflicts(&self) -> Vec<Conflict> {
        with_read(&self.store, |r| r.open_conflicts()).unwrap()
    }
    pub fn path(&self, rel: &str) -> PathBuf {
        self.src.path().join(rel)
    }
    /// Live entries of the folder at the logical path (`""` = the import target).
    pub fn entries_in(&self, folder_path: &[&str]) -> Vec<FileEntry> {
        with_read(&self.store, |r| {
            let mut f = self.target.folder;
            for name in folder_path {
                let key = pcs_domain::names::name_key(name, CasePolicy::Insensitive);
                f = r
                    .find_child_folder(f, &key)?
                    .ok_or(RepoError::NotFound("folder"))?
                    .folder_id;
            }
            r.list_entries(f, None, 1000)
        })
        .unwrap()
    }
}

/// Hooks for Local Disk race tests: at a named point another process creates a file.
#[derive(Debug, Default)]
pub struct RaceHook {
    armed: std::sync::Mutex<Option<(&'static str, PathBuf, Vec<u8>)>>,
}

impl RaceHook {
    pub fn arm(&self, point: &'static str, path: PathBuf, bytes: &[u8]) {
        *self.armed.lock().unwrap() = Some((point, path, bytes.to_vec()));
    }
}

impl pcs_infra_localdisk::ChunkHook for RaceHook {}
impl pcs_infra_localdisk::IoHooks for RaceHook {
    fn inject(&self, point: &'static str) -> Option<std::io::Error> {
        let fire = {
            let mut g = self.armed.lock().unwrap();
            if g.as_ref().is_some_and(|(p, _, _)| *p == point) {
                g.take()
            } else {
                None
            }
        };
        if let Some((_, path, bytes)) = fire {
            std::fs::write(path, bytes).unwrap();
        }
        None
    }
}

/// A real SQLite catalog with one owner and a root folder, and no provider or source folder.
pub struct CatEnv {
    pub store: SqliteStore,
    pub ids: SeqIds,
    pub clock: StepClock,
    pub owner: OwnerId,
    pub root: FolderId,
    pub provider: ProviderId,
    _db_dir: TestDir,
}

pub fn cat_env() -> CatEnv {
    let db_dir = TestDir::new("pcs-it-cat");
    let (store, _) = SqliteStore::open(&db_dir.path().join("catalog.db"), 1).unwrap();
    let owner = OwnerId::from_bytes(id(0xA0, 1));
    let root = FolderId::from_bytes(id(0xA0, 2));
    let provider = ProviderId::from_bytes(id(0xA0, 4));
    with_write(&store, |r| {
        r.insert_owner(&Owner {
            owner_id: owner,
            display_name: "Me".into(),
            created_at: 1,
            updated_at: 1,
            revision: 1,
        })?;
        r.insert_folder(&Folder::new_root(root, owner, CasePolicy::Insensitive, 1))?;
        insert_provider_row(r, owner, AccountId::from_bytes(id(0xA0, 3)), provider)
    })
    .unwrap();
    CatEnv {
        store,
        ids: SeqIds::new(0xC0),
        clock: StepClock::new(1_000),
        owner,
        root,
        provider,
        _db_dir: db_dir,
    }
}

impl CatEnv {
    pub fn deps(&self) -> pcs_application::catalog::CatalogDeps<'_> {
        pcs_application::catalog::CatalogDeps {
            store: &self.store,
            clock: &self.clock,
            ids: &self.ids,
        }
    }
    pub fn snapshot(&self) -> Snapshot {
        with_read(&self.store, |r| r.read_snapshot()).unwrap()
    }
    /// An asset with no storage object and no entry.
    pub fn add_bare_asset(&self, original_name: &str, n: u8) -> pcs_domain::AssetId {
        use pcs_domain::catalog::FileAsset;
        let asset = pcs_domain::AssetId::from_bytes(id(0xD0, n));
        with_write(&self.store, |r| {
            let h = pcs_domain::Sha256Digest([n; 32]);
            let mut a =
                FileAsset::new(asset, self.owner, original_name, "x", 4, Some(h), 1).unwrap();
            a.status = pcs_domain::enums::AssetStatus::Active;
            r.insert_asset(&a)
        })
        .unwrap();
        asset
    }
    pub fn object(&self, id: pcs_domain::StorageObjectId) -> pcs_domain::storage::StorageObject {
        with_read(&self.store, |r| r.get_object(id))
            .unwrap()
            .unwrap()
    }
    /// An asset with one present, verified storage object (no entry yet).
    pub fn add_asset(&self, original_name: &str, n: u8) -> pcs_domain::AssetId {
        use pcs_domain::catalog::FileAsset;
        use pcs_domain::storage::{ProviderLocator, StorageObject};
        let asset = pcs_domain::AssetId::from_bytes(id(0xD0, n));
        let h = pcs_domain::Sha256Digest([n; 32]);
        with_write(&self.store, |r| {
            let mut a =
                FileAsset::new(asset, self.owner, original_name, "x", 4, Some(h), 1).unwrap();
            a.status = pcs_domain::enums::AssetStatus::Active;
            r.insert_asset(&a)?;
            let mut o = StorageObject::new_pending(
                pcs_domain::StorageObjectId::from_bytes(id(0xD1, n)),
                asset,
                1,
                self.provider,
                h,
                4,
                format!("test-marker-{n}"),
                1,
            );
            o.mark_stored(ProviderLocator(vec![b'T', n]), 4, h, 1)
                .unwrap();
            r.insert_object(&o)
        })
        .unwrap();
        asset
    }
}

/// Every source file (excluding PCS folders): relative path, bytes and modification time.
pub fn source_state(root: &Path) -> Vec<(String, Vec<u8>, std::time::SystemTime)> {
    fn walk(base: &Path, p: &Path, out: &mut Vec<(String, Vec<u8>, std::time::SystemTime)>) {
        for e in std::fs::read_dir(p).unwrap() {
            let e = e.unwrap();
            let name = e.file_name().to_string_lossy().into_owned();
            if p == base && name.starts_with(".pcs-") {
                continue;
            }
            let path = e.path();
            let md = std::fs::symlink_metadata(&path).unwrap();
            if md.is_dir() {
                walk(base, &path, out);
            } else if md.is_file() {
                out.push((
                    path.strip_prefix(base)
                        .unwrap()
                        .to_string_lossy()
                        .into_owned(),
                    std::fs::read(&path).unwrap(),
                    md.modified().unwrap(),
                ));
            }
        }
    }
    let mut v = Vec::new();
    walk(root, root, &mut v);
    v.sort();
    v
}
