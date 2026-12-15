use crate::enums::{ConflictKind, ConflictState};
use crate::{AssetId, ConflictId, Millis, ProviderId, StorageObjectId};
use serde::{Deserialize, Serialize};

/// A recorded disagreement or uncertainty. Conflicts never delete anything by themselves (INV-11).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Conflict {
    pub conflict_id: ConflictId,
    pub asset_id: Option<AssetId>,
    pub storage_object_id: Option<StorageObjectId>,
    pub provider_id: Option<ProviderId>,
    pub kind: ConflictKind,
    pub state: ConflictState,
    pub detected_at: Millis,
    pub resolved_at: Option<Millis>,
    /// Non-secret diagnostic text.
    pub details: String,
}
