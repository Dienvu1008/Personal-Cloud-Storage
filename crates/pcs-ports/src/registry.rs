//! Looks up the configured provider instance for a catalog `ProviderId` (M3.2).
//!
//! A `ProviderId` names one configured provider instance (one account, one root), not a provider
//! type. Use cases that touch physical objects resolve the instance through this port, so the
//! application never constructs or owns providers.
use crate::provider::StorageProvider;
use pcs_domain::ProviderId;
use std::sync::Arc;

pub trait ProviderRegistry: Send + Sync {
    /// The instance for `id`, or `None` when it is unknown or disabled.
    fn provider(&self, id: ProviderId) -> Option<Arc<dyn StorageProvider>>;
}
