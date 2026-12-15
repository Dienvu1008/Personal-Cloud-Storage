//! Explicit delete scopes, plans and confirmations (INV-10, INV-11, INV-19).
use crate::{AssetId, EntryId, StorageObjectId};

/// There is no default scope: callers must choose one (INV-10).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DeleteScope {
    /// Trash one catalog entry. Never touches storage objects.
    RemoveEntry(EntryId),
    /// Trash every entry of the asset. Physical copies remain, now unreferenced.
    RemoveAssetFromCatalog(AssetId),
    /// Delete one physical copy at its provider.
    RemoveStorageObject(StorageObjectId),
    /// Delete every physical copy of the asset.
    RemoveAllReplicas(AssetId),
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct DeletePlan {
    pub entries_to_trash: Vec<EntryId>,
    pub assets_to_trash: Vec<AssetId>,
    pub objects_to_delete: Vec<StorageObjectId>,
    /// True when executing the plan removes the last valid physical copy of some asset.
    pub removes_last_valid_copy: bool,
    /// Assets that would lose their last valid copy.
    pub assets_losing_last_copy: Vec<AssetId>,
}

/// Explicit confirmation required by every destructive operation (INV-19).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Confirmation {
    /// The user saw the plan and confirmed.
    Confirmed,
    /// The user also confirmed that the last valid copy will be deleted (INV-11).
    ConfirmedIncludingLastCopy,
}

impl DeletePlan {
    pub fn is_authorized_by(&self, c: Confirmation) -> bool {
        !self.removes_last_valid_copy || c == Confirmation::ConfirmedIncludingLastCopy
    }
}
