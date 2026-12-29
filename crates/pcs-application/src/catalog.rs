//! Catalog use cases: folders and entries (M3.1; FR-CAT-02, INV-04, INV-05, INV-12, INV-31).
//!
//! These use cases touch the catalog only. `CatalogDeps` has no provider, so a catalog change can
//! never reach a physical object (a rename, a move or a reference copy never moves bytes). Each use
//! case is one transaction: the checks and the write see the same state, and SQLite's single writer
//! serializes concurrent callers, so "check that the name is free, then insert" cannot interleave.
//!
//! Names are unique among live folders **and** entries together in one folder (data-model.md
//! section 3.6). The database can only enforce each table's own index, so this module checks both.
//! A collision is reported, never resolved: nothing is renamed, merged or overwritten.
use pcs_domain::catalog::{check_no_cycle, FileEntry, Folder};
use pcs_domain::enums::{CasePolicy, EntryKind};
use pcs_domain::names::{classify_collision, name_key, prepare_name, CollisionReason};
use pcs_domain::{AssetId, DomainError, EntryId, FolderId, OwnerId};
use pcs_ports::*;

/// What a catalog use case needs. There is deliberately no provider.
pub struct CatalogDeps<'a> {
    pub store: &'a dyn Store,
    pub clock: &'a dyn Clock,
    pub ids: &'a dyn IdGenerator,
}

impl std::fmt::Debug for CatalogDeps<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CatalogDeps").finish_non_exhaustive()
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SiblingKind {
    Folder,
    Entry,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CatalogError {
    InvalidName(DomainError),
    /// A folder, entry, asset or owner does not exist (or is not live, or belongs to another owner).
    NotFound(&'static str),
    /// A live sibling already has this logical name.
    Collision {
        existing: SiblingKind,
        /// The existing sibling's display name (NFC).
        existing_name: String,
        reason: CollisionReason,
    },
    /// The folder cannot go under itself or one of its descendants.
    Cycle,
    /// The root folder cannot be renamed, moved or removed.
    RootFolder,
    /// The caller's expected revision is not the current one: someone changed it in between.
    StaleRevision {
        expected: u64,
        found: u64,
    },
    Repo(RepoError),
}

impl std::fmt::Display for CatalogError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::InvalidName(e) => write!(f, "{e}"),
            Self::NotFound(what) => write!(f, "{what} not found"),
            Self::Collision {
                existing,
                existing_name,
                reason,
            } => write!(
                f,
                "a {existing:?} named '{existing_name}' already exists here ({})",
                reason.as_str()
            ),
            Self::Cycle => write!(f, "a folder cannot be moved into itself or its descendant"),
            Self::RootFolder => write!(f, "the root folder cannot be changed"),
            Self::StaleRevision { expected, found } => {
                write!(
                    f,
                    "changed in the meantime (expected revision {expected}, found {found})"
                )
            }
            Self::Repo(e) => write!(f, "catalog error: {e}"),
        }
    }
}

impl std::error::Error for CatalogError {}

impl From<RepoError> for CatalogError {
    fn from(e: RepoError) -> Self {
        Self::Repo(e)
    }
}

impl From<DomainError> for CatalogError {
    fn from(e: DomainError) -> Self {
        match e {
            DomainError::FolderCycle => Self::Cycle,
            other => Self::InvalidName(other),
        }
    }
}

/// The item a name check should not count as a collision (an item compared with itself).
#[derive(Clone, Copy, Debug)]
pub enum Ignore {
    Nothing,
    Folder(FolderId),
    Entry(EntryId),
}

/// Fails with `Collision` if a live folder or entry in `parent` already has the same logical name
/// as `name` under `policy`. `name` is the raw candidate (it is compared as typed, not as stored).
pub fn ensure_name_free(
    repos: &dyn Repos,
    parent: FolderId,
    name: &str,
    policy: CasePolicy,
    ignore: Ignore,
) -> Result<(), CatalogError> {
    let key = name_key(&prepare_name(name)?, policy);
    let folder = repos
        .find_child_folder(parent, &key)?
        .filter(|f| !matches!(ignore, Ignore::Folder(id) if id == f.folder_id));
    if let Some(f) = folder {
        return Err(collision(SiblingKind::Folder, &f.name, name, policy));
    }
    let entry = repos
        .find_live_entry(parent, &key)?
        .filter(|e| !matches!(ignore, Ignore::Entry(id) if id == e.entry_id));
    if let Some(e) = entry {
        return Err(collision(SiblingKind::Entry, &e.name, name, policy));
    }
    Ok(())
}

fn collision(
    existing: SiblingKind,
    existing_name: &str,
    candidate: &str,
    policy: CasePolicy,
) -> CatalogError {
    CatalogError::Collision {
        existing,
        existing_name: existing_name.to_string(),
        // Compared on the stored name: both sides are normalized the same way, so a hit on the key
        // is at least a case or NFC match. `Identical` when they are the same text.
        reason: classify_collision(existing_name, candidate, policy)
            .unwrap_or(CollisionReason::Case),
    }
}

fn check_revision(expected: Option<u64>, found: u64) -> Result<(), CatalogError> {
    match expected {
        Some(e) if e != found => Err(CatalogError::StaleRevision { expected: e, found }),
        _ => Ok(()),
    }
}

fn live_folder(
    repos: &dyn Repos,
    owner: Option<OwnerId>,
    id: FolderId,
) -> Result<Folder, CatalogError> {
    repos
        .get_folder(id)?
        .filter(|f| f.is_live() && owner.is_none_or(|o| f.owner_id == o))
        .ok_or(CatalogError::NotFound("folder"))
}

fn live_entry(repos: &dyn Repos, id: EntryId) -> Result<FileEntry, CatalogError> {
    repos
        .get_entry(id)?
        .filter(FileEntry::is_live)
        .ok_or(CatalogError::NotFound("entry"))
}

/// Creates a folder named `name` under `parent`.
pub fn create_folder(
    deps: &CatalogDeps<'_>,
    owner: OwnerId,
    parent: FolderId,
    name: &str,
) -> Result<Folder, CatalogError> {
    let (id, now) = (FolderId::from_bytes(deps.ids.new_id()), deps.clock.now_ms());
    with_write(deps.store, |r| {
        live_folder(r, Some(owner), parent)?;
        let policy = r.case_policy(owner)?;
        ensure_name_free(r, parent, name, policy, Ignore::Nothing)?;
        let f = Folder::new_child(id, owner, parent, name, policy, now)?;
        r.insert_folder(&f)?;
        Ok(f)
    })
}

/// Renames a folder. A change that only alters case (or normal form) is a rename of the same folder,
/// not a collision with itself. The root cannot be renamed.
pub fn rename_folder(
    deps: &CatalogDeps<'_>,
    folder: FolderId,
    new_name: &str,
    expected_revision: Option<u64>,
) -> Result<Folder, CatalogError> {
    let now = deps.clock.now_ms();
    with_write(deps.store, |r| {
        let mut f = live_folder(r, None, folder)?;
        let parent = f.parent_folder_id.ok_or(CatalogError::RootFolder)?;
        check_revision(expected_revision, f.revision)?;
        let policy = r.case_policy(f.owner_id)?;
        ensure_name_free(r, parent, new_name, policy, Ignore::Folder(folder))?;
        f.rename(new_name, policy, now)?;
        r.update_folder(&f)?;
        Ok(f)
    })
}

/// Moves a folder under another parent. One row changes (INV-05). Moving it into itself or a
/// descendant is rejected, and so is a name clash at the destination.
pub fn move_folder(
    deps: &CatalogDeps<'_>,
    folder: FolderId,
    new_parent: FolderId,
    expected_revision: Option<u64>,
) -> Result<Folder, CatalogError> {
    let now = deps.clock.now_ms();
    with_write(deps.store, |r| {
        let mut f = live_folder(r, None, folder)?;
        if f.parent_folder_id.is_none() {
            return Err(CatalogError::RootFolder);
        }
        check_revision(expected_revision, f.revision)?;
        live_folder(r, Some(f.owner_id), new_parent)?;
        check_no_cycle(folder, &r.folder_ancestors(new_parent)?)?;
        if f.parent_folder_id == Some(new_parent) {
            return Ok(f); // already there: nothing to change
        }
        let policy = r.case_policy(f.owner_id)?;
        ensure_name_free(r, new_parent, &f.name, policy, Ignore::Folder(folder))?;
        f.parent_folder_id = Some(new_parent);
        f.touch(now);
        r.update_folder(&f)?;
        Ok(f)
    })
}

/// Adds an entry for an existing asset to a folder (an upload or an import creates the asset first).
pub fn create_entry(
    deps: &CatalogDeps<'_>,
    owner: OwnerId,
    asset: AssetId,
    parent: FolderId,
    name: &str,
    kind: EntryKind,
) -> Result<FileEntry, CatalogError> {
    let (id, now) = (EntryId::from_bytes(deps.ids.new_id()), deps.clock.now_ms());
    with_write(deps.store, |r| {
        r.get_asset(asset)?
            .filter(|a| a.owner_id == owner)
            .ok_or(CatalogError::NotFound("asset"))?;
        live_folder(r, Some(owner), parent)?;
        let policy = r.case_policy(owner)?;
        ensure_name_free(r, parent, name, policy, Ignore::Nothing)?;
        let e = FileEntry::new(id, owner, asset, parent, name, kind, policy, now)?;
        r.insert_entry(&e)?;
        Ok(e)
    })
}

/// Renames an entry. Only the logical name changes: the asset and its storage objects are untouched
/// and the physical name never changes (N-10).
pub fn rename_entry(
    deps: &CatalogDeps<'_>,
    entry: EntryId,
    new_name: &str,
    expected_revision: Option<u64>,
) -> Result<FileEntry, CatalogError> {
    let now = deps.clock.now_ms();
    with_write(deps.store, |r| {
        let mut e = live_entry(r, entry)?;
        check_revision(expected_revision, e.revision)?;
        let policy = r.case_policy(e.owner_id)?;
        ensure_name_free(
            r,
            e.parent_folder_id,
            new_name,
            policy,
            Ignore::Entry(entry),
        )?;
        e.rename(new_name, policy, now)?;
        r.update_entry(&e)?;
        Ok(e)
    })
}

/// Moves an entry to another folder. One row changes (INV-05, INV-31).
pub fn move_entry(
    deps: &CatalogDeps<'_>,
    entry: EntryId,
    new_parent: FolderId,
    expected_revision: Option<u64>,
) -> Result<FileEntry, CatalogError> {
    let now = deps.clock.now_ms();
    with_write(deps.store, |r| {
        let mut e = live_entry(r, entry)?;
        check_revision(expected_revision, e.revision)?;
        live_folder(r, Some(e.owner_id), new_parent)?;
        if e.parent_folder_id == new_parent {
            return Ok(e);
        }
        let policy = r.case_policy(e.owner_id)?;
        ensure_name_free(r, new_parent, &e.name, policy, Ignore::Entry(entry))?;
        e.move_to(new_parent, now);
        r.update_entry(&e)?;
        Ok(e)
    })
}

/// Creates a reference: a second entry on the same asset, in another place or under another name.
/// No bytes are copied and no storage object is created (the asset keeps the ones it has).
pub fn create_reference(
    deps: &CatalogDeps<'_>,
    source: EntryId,
    parent: FolderId,
    name: Option<&str>,
) -> Result<FileEntry, CatalogError> {
    let (id, now) = (EntryId::from_bytes(deps.ids.new_id()), deps.clock.now_ms());
    with_write(deps.store, |r| {
        let src = live_entry(r, source)?;
        live_folder(r, Some(src.owner_id), parent)?;
        let name = name.unwrap_or(&src.name);
        let policy = r.case_policy(src.owner_id)?;
        ensure_name_free(r, parent, name, policy, Ignore::Nothing)?;
        let e = FileEntry::new(
            id,
            src.owner_id,
            src.asset_id,
            parent,
            name,
            EntryKind::Reference,
            policy,
            now,
        )?;
        r.insert_entry(&e)?;
        Ok(e)
    })
}
