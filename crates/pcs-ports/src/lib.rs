//! Ports: the traits the application needs and the infrastructure implements.
//! Only domain types appear here. No database, filesystem-library or provider-specific types (INV-01, INV-24).
//! Phase 01 ports are synchronous (ADR-0018 C-1).
#![forbid(unsafe_code)]
#![cfg_attr(
    not(test),
    deny(clippy::unwrap_used, clippy::expect_used, clippy::panic)
)]

pub mod crypto;
pub mod diag;
pub mod files;
pub mod platform;
pub mod provider;
pub mod registry;
pub mod repos;
pub mod runtime;
pub mod scan;

pub use crypto::*;
pub use diag::*;
pub use files::*;
pub use platform::*;
pub use provider::*;
pub use registry::*;
pub use repos::*;
pub use runtime::*;
pub use scan::*;
