//! User-directory listing and scanning. STATUS: stub until M2.5.
use crate::provider::Shared;
use pcs_ports::*;

pub(crate) fn list_user_files(_sh: &Shared, _req: ListRequest) -> PResult<ProviderPage> {
    Err(ProviderError::Unsupported("user-directory listing (M2.5)"))
}
