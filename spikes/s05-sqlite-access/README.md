# Spike S-05a: rusqlite vs sqlx (throwaway, no installation required)

Purpose: evidence for ADR-0005. This code is **not production code**. It was built and run from `%TEMP%\pcs-spike-s05` with `CARGO_TARGET_DIR` outside the repository. It used only the already-installed Rust 1.98.0 toolchain and `cargo-ndk` 4.1.2 with the installed NDK 28.2.13676358 (environment variables were set for the process only).

Scope of this spike: plain bundled SQLite. SQLCipher builds were attempted and fail for a documented reason (see the evidence file). No device run was possible (no Android device or emulator).

Run: `cargo build --release` in `rq/` or `sx/`, then run the binary with a row count. Results: `docs/evidence/step3/s05a-sqlite-access-results.md`.
