//! Application services and the transfer engine.
//!
//! STATUS: only the narrow `import` use case exists (M2.5, O-2). Everything else is milestone M3
//! (see `docs/03-implementation/phase-01-status.md`).
#![forbid(unsafe_code)]
#![cfg_attr(
    not(test),
    deny(clippy::unwrap_used, clippy::expect_used, clippy::panic)
)]

pub mod catalog;
pub mod delete;
pub mod import;
pub mod locks;
pub mod physical;
pub mod transfer;
