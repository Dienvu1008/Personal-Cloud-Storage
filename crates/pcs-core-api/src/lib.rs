//! Composition root and the future Flutter boundary.
//!
//! STATUS: the production clock and id generator (M3.0). The rest is milestone M5 (see
//! `docs/03-implementation/phase-01-status.md`).
#![forbid(unsafe_code)]
#![cfg_attr(
    not(test),
    deny(clippy::unwrap_used, clippy::expect_used, clippy::panic)
)]

pub mod system;

pub use system::{SystemClock, UuidV7Generator};
