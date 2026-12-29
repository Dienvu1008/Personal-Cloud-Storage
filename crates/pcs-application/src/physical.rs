//! Physical removal of storage objects: trash, restore, purge, and recovery after a crash (M3.2).
//!
//! Every step follows the same shape (INV-12, INV-23):
//! 1. take the object's lock (one operation per object at a time),
//! 2. in one short transaction, check the rules and **write the intent** (`Deleting`),
//! 3. call the provider, outside any transaction,
//! 4. in one short transaction, record the outcome.
//!
//! If the process dies between 2 and 4 the object stays `Deleting`, and `recover_physical_removals`
//! decides from the provider's own state whether the removal happened. A failed provider call that
//! did not change anything puts the object back where it was. Nothing is deleted without the
//! provider's trash and the right confirmation, and purge is a separate, confirmed step.
use crate::delete::{hex, DeleteDeps, DeleteError};
use pcs_domain::conflict::Conflict;
use pcs_domain::delete::Confirmation;
use pcs_domain::enums::{ConflictKind, ConflictState, ObjectState};
use pcs_domain::storage::{ProviderLocator, StorageObject};
use pcs_domain::{ProviderId, StorageObjectId};
use pcs_ports::*;
use std::collections::HashSet;
use std::sync::Arc;

fn hit(ctx: &OpContext, name: &'static str) -> Result<(), DeleteError> {
    ctx.failpoints
        .hit(name)
        .map_err(|c| DeleteError::Crash(c.0))
}

fn provider_err(e: ProviderError) -> DeleteError {
    match e {
        ProviderError::SimulatedCrash(p) => DeleteError::Crash(p),
        e => DeleteError::Provider(e),
    }
}

/// Opens a conflict unless an open one of the same kind already exists for the object.
fn open_conflict(
    deps: &DeleteDeps<'_>,
    r: &dyn Repos,
    kind: ConflictKind,
    obj: &StorageObject,
    details: String,
) -> Result<(), RepoError> {
    let exists = r
        .open_conflicts()?
        .iter()
        .any(|c| c.kind == kind && c.storage_object_id == Some(obj.storage_object_id));
    if exists {
        return Ok(());
    }
    r.insert_conflict(&Conflict {
        conflict_id: pcs_domain::ConflictId::from_bytes(deps.ids.new_id()),
        asset_id: Some(obj.asset_id),
        storage_object_id: Some(obj.storage_object_id),
        provider_id: Some(obj.provider_id),
        kind,
        state: ConflictState::Open,
        detected_at: deps.clock.now_ms(),
        resolved_at: None,
        details,
    })
}

/// Applies `f` to the object inside one transaction. Fails if the object vanished.
fn update_object(
    deps: &DeleteDeps<'_>,
    id: StorageObjectId,
    f: impl FnOnce(&mut StorageObject, &dyn Repos) -> Result<(), DeleteError>,
) -> Result<(), DeleteError> {
    with_write(deps.store, |r| {
        let mut o = r
            .get_object(id)?
            .ok_or(DeleteError::NotFound("storage object"))?;
        f(&mut o, r)?;
        r.update_object(&o)?;
        Ok(())
    })
}

fn other_valid_copies(r: &dyn Repos, o: &StorageObject) -> Result<usize, RepoError> {
    Ok(r.objects_for_asset(o.asset_id)?
        .iter()
        .filter(|x| x.storage_object_id != o.storage_object_id && x.is_valid_copy())
        .count())
}

fn provider_of(
    deps: &DeleteDeps<'_>,
    id: ProviderId,
) -> Result<Arc<dyn StorageProvider>, DeleteError> {
    deps.providers
        .provider(id)
        .ok_or(DeleteError::UnknownProvider)
}

fn read_object(deps: &DeleteDeps<'_>, id: StorageObjectId) -> Result<StorageObject, DeleteError> {
    with_read(deps.store, |r| {
        r.get_object(id)?
            .ok_or(DeleteError::NotFound("storage object"))
    })
}

/// Moves one present copy to its provider's trash.
///
/// Removing the last valid copy of an asset needs `ConfirmedIncludingLastCopy` (INV-11). This is
/// checked here, at the moment of removal, not only when a plan was made.
pub async fn trash_storage_object(
    deps: &DeleteDeps<'_>,
    id: StorageObjectId,
    confirmation: Confirmation,
    ctx: OpContext,
) -> Result<TrashRef, DeleteError> {
    let _guard = deps
        .locks
        .try_lock(id.as_bytes())
        .ok_or(DeleteError::Busy)?;
    // Resolve the provider before writing any intent, so an unknown provider changes nothing.
    let provider = provider_of(deps, read_object(deps, id)?.provider_id)?;
    let now = deps.clock.now_ms();
    let locator = with_write(deps.store, |r| {
        let mut o = r
            .get_object(id)?
            .ok_or(DeleteError::NotFound("storage object"))?;
        if o.state != ObjectState::Present {
            return Err(DeleteError::IllegalState(
                "only a present copy can be moved to the provider's trash",
            ));
        }
        if o.is_valid_copy()
            && other_valid_copies(r, &o)? == 0
            && confirmation != Confirmation::ConfirmedIncludingLastCopy
        {
            return Err(DeleteError::ConfirmationRequired {
                removes_last_valid_copy: true,
            });
        }
        let locator = o
            .locator
            .clone()
            .ok_or(DeleteError::IllegalState("the copy has no locator"))?;
        o.begin_physical_removal(now)?;
        r.update_object(&o)?;
        Ok(locator)
    })?;
    hit(&ctx, "del.trash.after_intent")?;

    match provider.trash(locator, ctx.clone()).await {
        Ok(out) => {
            hit(&ctx, "del.trash.after_provider")?;
            let now = deps.clock.now_ms();
            let trash = out.trash.clone();
            update_object(deps, id, |o, _| Ok(o.complete_trash(trash.0, now)?))?;
            Ok(out.trash)
        }
        Err(ProviderError::SimulatedCrash(p)) => Err(DeleteError::Crash(p)),
        Err(ProviderError::NotFound) => {
            // The object is not at its place any more: it was removed outside PCS.
            let now = deps.clock.now_ms();
            with_write(deps.store, |r| {
                let mut o = r
                    .get_object(id)?
                    .ok_or(DeleteError::NotFound("storage object"))?;
                o.mark_missing(now);
                r.update_object(&o)?;
                open_conflict(
                    deps,
                    r,
                    ConflictKind::RemoteMissing,
                    &o,
                    "the copy was not found at its provider when it was to be trashed".into(),
                )?;
                Ok::<_, DeleteError>(())
            })?;
            Err(DeleteError::Provider(ProviderError::NotFound))
        }
        Err(e) => {
            // The provider's trash is transactional: an error means nothing moved.
            let now = deps.clock.now_ms();
            update_object(deps, id, |o, _| Ok(o.abort_physical_removal(now)?))?;
            Err(DeleteError::Provider(e))
        }
    }
}

/// Restores a trashed copy, at its original place or at `alternative`. If the provider refuses (for
/// example the place is taken), the copy stays trashed and its reference stays valid.
pub async fn restore_storage_object(
    deps: &DeleteDeps<'_>,
    id: StorageObjectId,
    alternative: Option<ProviderLocator>,
    ctx: OpContext,
) -> Result<ProviderLocator, DeleteError> {
    let _guard = deps
        .locks
        .try_lock(id.as_bytes())
        .ok_or(DeleteError::Busy)?;
    let o = read_object(deps, id)?;
    let trash = match (&o.state, &o.trash_ref) {
        (ObjectState::Trashed, Some(t)) => TrashRef(t.clone()),
        _ => return Err(DeleteError::IllegalState("the copy is not in the trash")),
    };
    let provider = provider_of(deps, o.provider_id)?;
    let out = provider
        .restore(RestoreRequest { trash, alternative }, ctx.clone())
        .await
        .map_err(provider_err)?;
    hit(&ctx, "del.restore.after_provider")?;
    let (now, loc) = (deps.clock.now_ms(), out.locator.clone());
    update_object(deps, id, |o, _| Ok(o.mark_restored(loc, now)?))?;
    Ok(out.locator)
}

/// Permanently removes a trashed copy from its provider. A separate, confirmed step.
///
/// The application alone constructs the provider's `PurgeConfirmation`. If no other valid copy of
/// the asset exists, the confirmation must be `ConfirmedIncludingLastCopy` (INV-11).
pub async fn purge_storage_object(
    deps: &DeleteDeps<'_>,
    id: StorageObjectId,
    confirmation: Confirmation,
    ctx: OpContext,
) -> Result<PurgeOutcome, DeleteError> {
    let _guard = deps
        .locks
        .try_lock(id.as_bytes())
        .ok_or(DeleteError::Busy)?;
    let provider = provider_of(deps, read_object(deps, id)?.provider_id)?;
    let now = deps.clock.now_ms();
    let trash = with_write(deps.store, |r| {
        let mut o = r
            .get_object(id)?
            .ok_or(DeleteError::NotFound("storage object"))?;
        let trash = match (&o.state, &o.trash_ref) {
            (ObjectState::Trashed, Some(t)) => TrashRef(t.clone()),
            _ => return Err(DeleteError::IllegalState("the copy is not in the trash")),
        };
        if other_valid_copies(r, &o)? == 0
            && confirmation != Confirmation::ConfirmedIncludingLastCopy
        {
            return Err(DeleteError::ConfirmationRequired {
                removes_last_valid_copy: true,
            });
        }
        o.begin_physical_removal(now)?;
        r.update_object(&o)?;
        Ok(trash)
    })?;
    hit(&ctx, "del.purge.after_intent")?;

    let result = provider
        .purge(
            PurgeConfirmation {
                trash,
                confirmed: confirmation,
            },
            ctx.clone(),
        )
        .await;
    match result {
        Ok(outcome) => {
            hit(&ctx, "del.purge.after_provider")?;
            let now = deps.clock.now_ms();
            update_object(deps, id, |o, _| Ok(o.complete_purge(now)?))?;
            Ok(outcome)
        }
        Err(ProviderError::SimulatedCrash(p)) => Err(DeleteError::Crash(p)),
        Err(e) => {
            // For example a damaged item that needs the strongest confirmation: still trashed.
            let now = deps.clock.now_ms();
            update_object(deps, id, |o, _| Ok(o.abort_physical_removal(now)?))?;
            Err(DeleteError::Provider(e))
        }
    }
}

/// What a recovery pass did.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct PhysicalRecovery {
    /// A trash that the provider completed but the catalog did not record.
    pub trash_completed: usize,
    /// A trash or purge that did not happen: the object is back where it was.
    pub rolled_back: usize,
    pub purge_completed: usize,
    /// A restore that the provider completed but the catalog did not record.
    pub restore_completed: usize,
    /// Objects the provider no longer has anywhere. Marked missing, with a conflict.
    pub missing: usize,
    /// Objects whose marker matches more than one provider object. A conflict is open.
    pub duplicates: usize,
    /// Objects another operation was using. Left for the next pass.
    pub skipped_busy: usize,
    /// Objects the provider could not answer for. Left unchanged.
    pub unresolved: usize,
}

/// Repairs objects left half-way by a crash, using the provider's own state as the truth. Run it
/// before the scheduler starts. It never deletes anything: it records what already happened or puts
/// an object back.
pub async fn recover_physical_removals(
    deps: &DeleteDeps<'_>,
    provider_id: ProviderId,
    ctx: OpContext,
) -> Result<PhysicalRecovery, DeleteError> {
    let provider = provider_of(deps, provider_id)?;
    let candidates: Vec<StorageObject> = with_read(deps.store, |r| {
        Ok::<_, DeleteError>(
            r.objects_in_provider(provider_id)?
                .into_iter()
                .filter(|o| matches!(o.state, ObjectState::Deleting | ObjectState::Trashed))
                .collect(),
        )
    })?;
    let mut report = PhysicalRecovery::default();
    if candidates.is_empty() {
        return Ok(report);
    }
    let items = provider
        .list_trash(ctx.clone())
        .await
        .map_err(provider_err)?;
    // Trash items some catalog object already points at belong to that object.
    let claimed: HashSet<Vec<u8>> = candidates
        .iter()
        .filter_map(|o| o.trash_ref.clone())
        .collect();
    for o in candidates {
        let id = o.storage_object_id;
        let Some(_guard) = deps.locks.try_lock(id.as_bytes()) else {
            report.skipped_busy += 1;
            continue;
        };
        let now = deps.clock.now_ms();
        match (o.state, o.trash_ref.clone()) {
            // A trash was started. Did the provider do it?
            (ObjectState::Deleting, None) => {
                let in_trash = items
                    .iter()
                    .find(|i| i.original_locator == o.locator && !claimed.contains(&i.trash.0));
                if let Some(item) = in_trash {
                    let t = item.trash.0.clone();
                    update_object(deps, id, |o, _| Ok(o.complete_trash(t, now)?))?;
                    report.trash_completed += 1;
                    continue;
                }
                match exists_at(&provider, &o, &ctx).await {
                    Some(true) => {
                        update_object(deps, id, |o, _| Ok(o.abort_physical_removal(now)?))?;
                        report.rolled_back += 1;
                    }
                    Some(false) => {
                        mark_missing(deps, id)?;
                        report.missing += 1;
                    }
                    None => report.unresolved += 1,
                }
            }
            // A purge was started. Is the item still there?
            (ObjectState::Deleting, Some(t)) => {
                if items.iter().any(|i| i.trash.0 == t) {
                    update_object(deps, id, |o, _| Ok(o.abort_physical_removal(now)?))?;
                    report.rolled_back += 1;
                } else {
                    update_object(deps, id, |o, _| Ok(o.complete_purge(now)?))?;
                    report.purge_completed += 1;
                }
            }
            // Trashed in the catalog, but the provider no longer has the item: restored, or removed
            // outside PCS.
            (ObjectState::Trashed, Some(t)) if !items.iter().any(|i| i.trash.0 == t) => {
                if exists_at(&provider, &o, &ctx).await == Some(true) {
                    let loc = o.locator.clone();
                    if let Some(loc) = loc {
                        update_object(deps, id, |o, _| Ok(o.mark_restored(loc, now)?))?;
                        report.restore_completed += 1;
                        continue;
                    }
                }
                match provider
                    .find_by_marker(o.intent_marker.clone(), ctx.clone())
                    .await
                {
                    Ok(found) if found.len() == 1 => {
                        let loc = found[0].locator.clone();
                        update_object(deps, id, |o, _| Ok(o.mark_restored(loc, now)?))?;
                        report.restore_completed += 1;
                    }
                    Ok(found) if found.len() > 1 => {
                        with_write(deps.store, |r| {
                            open_conflict(
                                deps,
                                r,
                                ConflictKind::RemoteDuplicate,
                                &o,
                                "several provider objects carry this copy's marker".into(),
                            )
                        })?;
                        report.duplicates += 1;
                    }
                    Ok(_) => {
                        mark_missing(deps, id)?;
                        report.missing += 1;
                    }
                    Err(_) => report.unresolved += 1,
                }
            }
            _ => {}
        }
    }
    Ok(report)
}

/// `Some(true/false)`: the provider answered. `None`: it could not (leave the object alone).
async fn exists_at(
    provider: &Arc<dyn StorageProvider>,
    o: &StorageObject,
    ctx: &OpContext,
) -> Option<bool> {
    let loc = o.locator.clone()?;
    provider
        .verify(loc, VerifyLevel::Size, ctx.clone())
        .await
        .ok()
        .map(|v| v.exists)
}

fn mark_missing(deps: &DeleteDeps<'_>, id: StorageObjectId) -> Result<(), DeleteError> {
    let now = deps.clock.now_ms();
    with_write(deps.store, |r| {
        let mut o = r
            .get_object(id)?
            .ok_or(DeleteError::NotFound("storage object"))?;
        o.mark_missing(now);
        r.update_object(&o)?;
        open_conflict(
            deps,
            r,
            ConflictKind::RemoteMissing,
            &o,
            format!(
                "after an interrupted removal, object {} was found neither at its place nor in the provider's trash",
                hex(&id.as_bytes())
            ),
        )?;
        Ok::<_, DeleteError>(())
    })
}
