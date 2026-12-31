//! Key hierarchy, envelope encryption and recovery-phrase handling (ADR-0010, security model).
//!
//! - `bip39`: the 24-word recovery phrase, an **encoding** of 32 bytes of entropy. It is never a key.
//! - `keys`: HKDF derivation of the recovery KEK and the fingerprint of one key generation.
//! - `wrap`: AES-256-GCM wrapping of data keys and of older generations (chain), with nonces claimed
//!   in a durable ledger before use.
//! - `envelope`: the `PCSE` streaming file format (segmented AES-256-GCM).
//! - `service`: `CryptoService`, the implementation of the `KeyService` and `PayloadCipher` ports.
//!
//! Every secret is held in a type that wipes its memory when dropped and prints as `[REDACTED]`.
//! Wiping is best effort: copies the operating system or the allocator made (swap, a moved `Vec`)
//! are outside the control of this crate. No algorithm of its own is invented here.
#![forbid(unsafe_code)]
#![cfg_attr(
    not(test),
    deny(clippy::unwrap_used, clippy::expect_used, clippy::panic)
)]
pub mod bip39;
pub mod envelope;
pub mod keys;
pub mod rng;
pub mod service;
pub mod wrap;

pub use rng::{OsRandom, RandomSource};
pub use service::CryptoService;
