//! SQLite implementation of the repository ports. `rusqlite` types never leave this crate (ADR-0005).
#![forbid(unsafe_code)]
#![cfg_attr(
    not(test),
    deny(clippy::unwrap_used, clippy::expect_used, clippy::panic)
)]

pub mod migrate;
mod rows;
mod store;

pub use migrate::{Migration, MigrationError, MigrationReport, MIGRATIONS};
pub use store::{SqliteNonceLedger, SqliteStore, StoreOpenError};
