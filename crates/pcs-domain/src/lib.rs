//! PCS domain: entities, value objects, state machines and invariants.
//! Pure Rust. No I/O, no database, no provider or platform types (INV-01, INV-24).
#![forbid(unsafe_code)]
#![cfg_attr(
    not(test),
    deny(clippy::unwrap_used, clippy::expect_used, clippy::panic)
)]

pub mod casefold;
pub mod catalog;
pub mod conflict;
pub mod delete;
pub mod enums;
pub mod error;
pub mod hash;
pub mod ids;
pub mod names;
pub mod secret;
pub mod security;
pub mod snapshot;
pub mod storage;
pub mod transfer;

pub use error::DomainError;
pub use hash::Sha256Digest;
pub use ids::*;

/// Milliseconds since the Unix epoch, UTC.
pub type Millis = i64;
