//! Provider trash (C-5). STATUS: stub until M2.4. Every operation returns `Unsupported` and the
//! capabilities declare `trash: false`, so nothing pretends the trash exists.
use crate::provider::{RecoveryReport, Shared};
use pcs_domain::storage::ProviderLocator;
use pcs_ports::*;

pub(crate) const TRASH_ENABLED: bool = false;

pub(crate) fn recover_trash(_sh: &Shared, _r: &mut RecoveryReport) -> PResult<()> {
    Ok(())
}
pub(crate) fn trash_blocking(
    _sh: &Shared,
    _loc: &ProviderLocator,
    _ctx: &OpContext,
) -> PResult<TrashOutcome> {
    Err(ProviderError::Unsupported("trash (M2.4)"))
}
pub(crate) fn restore_blocking(
    _sh: &Shared,
    _req: RestoreRequest,
    _ctx: &OpContext,
) -> PResult<RestoreOutcome> {
    Err(ProviderError::Unsupported("restore (M2.4)"))
}
pub(crate) fn list_trash_blocking(_sh: &Shared, _ctx: &OpContext) -> PResult<Vec<TrashItem>> {
    Err(ProviderError::Unsupported("list_trash (M2.4)"))
}
pub(crate) fn purge_blocking(
    _sh: &Shared,
    _c: PurgeConfirmation,
    _ctx: &OpContext,
) -> PResult<PurgeOutcome> {
    Err(ProviderError::Unsupported("purge (M2.4)"))
}
