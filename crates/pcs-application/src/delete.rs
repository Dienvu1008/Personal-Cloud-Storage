//! Delete planning and logical delete (M3.2; INV-10, INV-11, INV-12, INV-19, C-5).
//!
//! Two different things share the word "delete":
//! - **Logical** (`trash_entry`, `restore_entry`, the catalog part of `execute_delete`): catalog only.
//!   It never calls a provider. `CatalogDeps` has no provider, so this is true by construction (T-1).
//! - **Physical** (`physical.rs`): a storage object moves to the provider's trash, comes back, or is
//!   purged. Every physical step writes its intent before the provider call (INV-23) and no provider
//!   call happens inside a transaction (INV-12).
//!
//! A `DeletePlan` is produced first and shown to the user (INV-10). Executing it needs a
//! `Confirmation` that matches (INV-19). The last-valid-copy rule (INV-11) is checked again for every
//! object at the moment of removal, not only when the plan was made, because the copies may have
//! changed in between.
use crate::catalog::{ensure_name_free, CatalogDeps, CatalogError, Ignore, SiblingKind};
use crate::locks::ItemLocks;
use crate::physical;
use pcs_domain::catalog::FileEntry;
use pcs_domain::conflict::Conflict;
use pcs_domain::delete::{Confirmation, DeletePlan, DeleteScope};
use pcs_domain::enums::{AssetStatus, ConflictKind, ConflictState, ObjectState};
use pcs_domain::{ConflictId, DomainError, EntryId, StorageObjectId};
use pcs_ports::*;

/// What the delete use cases need. The provider registry is only used by the physical steps.
pub struct DeleteDeps<'a> {
    pub store: &'a dyn Store,
    pub clock: &'a dyn Clock,
    pub ids: &'a dyn IdGenerator,
    pub providers: &'a dyn ProviderRegistry,
    pub locks: &'a ItemLocks,
}

impl std::fmt::Debug for DeleteDeps<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("DeleteDeps").finish_non_exhaustive()
    }
}

impl<'a> DeleteDeps<'a> {
    /// The catalog-only subset: no provider.
    pub fn catalog(&self) -> CatalogDeps<'a> {
        CatalogDeps {
            store: self.store,
            clock: self.clock,
            ids: self.ids,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DeleteError {
    NotFound(&'static str),
    /// The object, asset or entry is not in a state this operation accepts.
    IllegalState(&'static str),
    /// The confirmation is weaker than the operation needs.
    ConfirmationRequired {
        removes_last_valid_copy: bool,
    },
    /// Another operation holds this object right now. Nothing was changed. Try again.
    Busy,
    /// No provider instance is registered for the object's provider id.
    UnknownProvider,
    Provider(ProviderError),
    Catalog(CatalogError),
    Repo(RepoError),
    /// A failpoint simulated process death (tests only).
    Crash(&'static str),
}

impl std::fmt::Display for DeleteError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::NotFound(w) => write!(f, "{w} not found"),
            Self::IllegalState(w) => write!(f, "{w}"),
            Self::ConfirmationRequired {
                removes_last_valid_copy: true,
            } => write!(
                f,
                "this removes the last valid copy and needs explicit confirmation"
            ),
            Self::ConfirmationRequired { .. } => write!(f, "confirmation required"),
            Self::Busy => write!(f, "another operation is using this object"),
            Self::UnknownProvider => write!(f, "the provider is not available"),
            Self::Provider(e) => write!(f, "provider: {e}"),
            Self::Catalog(e) => write!(f, "{e}"),
            Self::Repo(e) => write!(f, "catalog error: {e}"),
            Self::Crash(p) => write!(f, "simulated crash at {p}"),
        }
    }
}

impl std::error::Error for DeleteError {}
impl From<RepoError> for DeleteError {
    fn from(e: RepoError) -> Self {
        Self::Repo(e)
    }
}
impl From<CatalogError> for DeleteError {
    fn from(e: CatalogError) -> Self {
        Self::Catalog(e)
    }
}
impl From<DomainError> for DeleteError {
    fn from(e: DomainError) -> Self {
        Self::Repo(RepoError::Constraint(e.to_string()))
    }
}

/// Builds the plan for one scope. Read-only. Nothing is changed or confirmed here.
pub fn plan_delete(store: &dyn Store, scope: DeleteScope) -> Result<DeletePlan, DeleteError> {
    with_read(store, |r| {
        let mut plan = DeletePlan::default();
        match scope {
            DeleteScope::RemoveEntry(e) => {
                let entry = r
                    .get_entry(e)?
                    .filter(FileEntry::is_live)
                    .ok_or(DeleteError::NotFound("entry"))?;
                plan.entries_to_trash.push(entry.entry_id);
            }
            DeleteScope::RemoveAssetFromCatalog(a) => {
                let asset = r.get_asset(a)?.ok_or(DeleteError::NotFound("asset"))?;
                if asset.status != AssetStatus::Active {
                    return Err(DeleteError::IllegalState("the asset is not active"));
                }
                plan.entries_to_trash = r
                    .entries_for_asset(a)?
                    .into_iter()
                    .filter(FileEntry::is_live)
                    .map(|e| e.entry_id)
                    .collect();
                plan.assets_to_trash.push(a);
            }
            DeleteScope::RemoveStorageObject(o) => {
                let obj = r
                    .get_object(o)?
                    .ok_or(DeleteError::NotFound("storage object"))?;
                if obj.state != ObjectState::Present {
                    return Err(DeleteError::IllegalState(
                        "only a present copy can be moved to the provider's trash",
                    ));
                }
                let others = r
                    .objects_for_asset(obj.asset_id)?
                    .iter()
                    .filter(|x| x.storage_object_id != o && x.is_valid_copy())
                    .count();
                plan.objects_to_delete.push(o);
                if obj.is_valid_copy() && others == 0 {
                    plan.removes_last_valid_copy = true;
                    plan.assets_losing_last_copy.push(obj.asset_id);
                }
            }
            DeleteScope::RemoveAllReplicas(a) => {
                r.get_asset(a)?.ok_or(DeleteError::NotFound("asset"))?;
                let present: Vec<_> = r
                    .objects_for_asset(a)?
                    .into_iter()
                    .filter(|o| o.state == ObjectState::Present)
                    .collect();
                plan.objects_to_delete = present.iter().map(|o| o.storage_object_id).collect();
                if present.iter().any(|o| o.is_valid_copy()) {
                    plan.removes_last_valid_copy = true;
                    plan.assets_losing_last_copy.push(a);
                }
            }
        }
        Ok(plan)
    })
}

/// What `execute_delete` did. A failed object does not stop the others.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct DeleteReport {
    pub entries_trashed: usize,
    pub assets_trashed: usize,
    pub objects_trashed: usize,
    pub failed: Vec<(StorageObjectId, DeleteError)>,
}

/// Executes a plan. The confirmation must match the plan (INV-19). The catalog part runs first and
/// atomically. Each object is then trashed on its provider, with its own check that it is not the
/// last valid copy unless the confirmation says so.
pub async fn execute_delete(
    deps: &DeleteDeps<'_>,
    plan: &DeletePlan,
    confirmation: Confirmation,
    ctx: OpContext,
) -> Result<DeleteReport, DeleteError> {
    if !plan.is_authorized_by(confirmation) {
        return Err(DeleteError::ConfirmationRequired {
            removes_last_valid_copy: plan.removes_last_valid_copy,
        });
    }
    let now = deps.clock.now_ms();
    let (entries_trashed, assets_trashed) = with_write(deps.store, |r| {
        let (mut ne, mut na) = (0, 0);
        for id in &plan.entries_to_trash {
            // A plan can be stale: an entry already trashed meanwhile is skipped, not an error.
            if let Some(mut e) = r.get_entry(*id)?.filter(FileEntry::is_live) {
                e.trash(now)?;
                r.update_entry(&e)?;
                ne += 1;
            }
        }
        for id in &plan.assets_to_trash {
            if let Some(mut a) = r
                .get_asset(*id)?
                .filter(|a| a.status == AssetStatus::Active)
            {
                a.trash(now)?;
                r.update_asset(&a)?;
                na += 1;
            }
        }
        Ok::<_, DeleteError>((ne, na))
    })?;
    let mut report = DeleteReport {
        entries_trashed,
        assets_trashed,
        ..DeleteReport::default()
    };
    for obj in &plan.objects_to_delete {
        match physical::trash_storage_object(deps, *obj, confirmation, ctx.clone()).await {
            Ok(_) => report.objects_trashed += 1,
            Err(DeleteError::Crash(p)) => return Err(DeleteError::Crash(p)),
            Err(e) => report.failed.push((*obj, e)),
        }
    }
    Ok(report)
}

/// Logical delete of one entry. Catalog only: the asset and every storage object stay as they are.
pub fn trash_entry(deps: &CatalogDeps<'_>, entry: EntryId) -> Result<FileEntry, CatalogError> {
    let now = deps.clock.now_ms();
    with_write(deps.store, |r| {
        let mut e = r
            .get_entry(entry)?
            .filter(FileEntry::is_live)
            .ok_or(CatalogError::NotFound("entry"))?;
        e.trash(now)?;
        r.update_entry(&e)?;
        Ok(e)
    })
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RestoreEntryOutcome {
    Restored(FileEntry),
    /// The name is taken now. A `NAME_COLLISION` conflict is open, and nothing was overwritten,
    /// renamed or merged. Restore again with a free `new_name` to resolve it.
    NameCollision {
        conflict: ConflictId,
    },
}

/// Restores a trashed entry, and its asset if that was trashed too. If the name is taken, no entry
/// is restored: a conflict is opened (once) and the caller chooses a new name.
pub fn restore_entry(
    deps: &CatalogDeps<'_>,
    entry: EntryId,
    new_name: Option<&str>,
) -> Result<RestoreEntryOutcome, CatalogError> {
    let (now, conflict_id) = (
        deps.clock.now_ms(),
        ConflictId::from_bytes(deps.ids.new_id()),
    );
    with_write(deps.store, |r| {
        let mut e = r
            .get_entry(entry)?
            .filter(|e| e.status == pcs_domain::enums::EntryStatus::Trashed)
            .ok_or(CatalogError::NotFound("trashed entry"))?;
        r.get_folder(e.parent_folder_id)?
            .filter(|f| f.is_live())
            .ok_or(CatalogError::NotFound("folder"))?;
        let policy = r.case_policy(e.owner_id)?;
        if let Some(name) = new_name {
            e.rename(name, policy, now)?;
        }
        match ensure_name_free(r, e.parent_folder_id, &e.name, policy, Ignore::Entry(entry)) {
            Ok(()) => {}
            Err(CatalogError::Collision {
                existing,
                existing_name,
                reason,
            }) => {
                let what = match existing {
                    SiblingKind::Folder => "folder",
                    SiblingKind::Entry => "entry",
                };
                let details = format!(
                    "restore of entry {}: a {what} named '{existing_name}' already exists in the folder ({}); nothing was changed",
                    hex(&entry.as_bytes()),
                    reason.as_str()
                );
                let open = r.open_conflicts()?;
                let existing_conflict = open
                    .iter()
                    .find(|c| c.kind == ConflictKind::NameCollision && c.details == details);
                let id = match existing_conflict {
                    Some(c) => c.conflict_id,
                    None => {
                        r.insert_conflict(&Conflict {
                            conflict_id,
                            asset_id: Some(e.asset_id),
                            storage_object_id: None,
                            provider_id: None,
                            kind: ConflictKind::NameCollision,
                            state: ConflictState::Open,
                            detected_at: now,
                            resolved_at: None,
                            details,
                        })?;
                        conflict_id
                    }
                };
                return Ok(RestoreEntryOutcome::NameCollision { conflict: id });
            }
            Err(other) => return Err(other),
        }
        e.restore(now)?;
        r.update_entry(&e)?;
        if let Some(mut a) = r
            .get_asset(e.asset_id)?
            .filter(|a| a.status == AssetStatus::Trashed)
        {
            a.restore(now)?;
            r.update_asset(&a)?;
        }
        Ok(RestoreEntryOutcome::Restored(e))
    })
}

pub(crate) fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}
