//! Shared test support: executor-free `block_on`, gates and counting wakers, deterministic ids,
//! clock and failpoints, a std-only `TestDir`, an in-memory `FakeProvider`, and the provider contract
//! suite. Standard library only (no runtime, no `tempfile`).
#![forbid(unsafe_code)]

pub mod contract;
pub mod exec;
pub mod fake;
pub mod files;
pub mod harness;
pub mod support;

pub use exec::{block_on, poll_once, CountingWaker, Gate};
pub use fake::{FakeFault, FakeProvider};
pub use files::FakeLocalFiles;
pub use harness::{run_bounded, ManualClock, MapRegistry, MemoryDiagnostics, ScriptedExecution};
pub use support::{ScriptedFailpoints, SeqIds, StepClock, TestDir};
