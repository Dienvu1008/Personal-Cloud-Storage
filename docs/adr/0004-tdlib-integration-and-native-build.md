# ADR-0004: TDLib integration through the JSON interface and per-platform native builds

Status: Proposed
Locked decisions touched: LD-03 (TDLib, no hand-written MTProto), LD-07 (compliance gate), INV-01, INV-29 (proposed)

## Context
The spec says use TDLib through the JSON/C interface. Findings from this review:
- TDLib `master` is version 1.8.72. Its JSON interface is only guaranteed compatible within a major version. The TDLib API itself can change in minor and patch versions [README, verified].
- The Rust wrapper `tdlib-rs` 1.4.0 provides prebuilt binaries only for Linux, macOS and Windows, and tracks TDLib 1.8.61. It has nothing for Android or iOS.
- The older `tdlib` (0.10.0, 2023) and `tdlib-sys` (0.2.0, 2020) crates are unmaintained.
- TDLib keeps its own database and file cache and encrypts them with `database_encryption_key`.

## Decision
1. **Interface**: use the JSON interface (`td_create_client_id`, `td_send`, `td_receive`, `td_execute`) from a small in-house crate `pcs-tdjson`. The library is loaded dynamically at runtime (`libloading`), so a missing or incompatible library disables the Telegram provider cleanly.
2. **Typed layer**: hand-written serde types for the subset PCS uses (authorization, chat creation, `sendMessage`, file upload and download, history, search, delete, options). Unknown fields are ignored. Unknown update types are logged at debug level. Revisit generating types from `td_api.tl` if the used surface exceeds about 60 methods.
3. **Version pinning (approved: tag `v1.8.71`, commit `b04fce43724cbbe58646f8a1966bb8fc9c3c2a6d`, not master)**: build TDLib from that commit. Record the commit SHA and the artifact checksums in `/native/tdlib/VERSION` and `/native/tdlib/CHECKSUMS`. At startup, call `getOption("version")` and refuse to start the provider on a mismatch.
4. **Builds**: from source, per platform, scripted (see technology matrix §3). Android, Linux, macOS and iOS build in CI. Windows builds locally and in CI. Binaries are never committed.
5. **TDLib as transport only**: call `setTdlibParameters` with the smallest local state that works. The `database_encryption_key` is a random key stored in the OS keystore. Downloaded files are verified, moved into the PCS cache and deleted from TDLib (`deleteFile`).
6. **Threading**: one dedicated thread runs the blocking `td_receive` loop and forwards responses to a bounded channel. Requests are correlated through the JSON `@extra` field.
7. **Process isolation**: in process for the MVP. A desktop sidecar is possible later and is not planned.
8. **Gate**: the crate `pcs-infra-telegram` is built only with the Cargo feature `telegram`, and enabled at runtime only when `compliance_approved` is set (INV-29).

## Alternatives considered
| Option | Pros | Cons |
|---|---|---|
| `tdlib-rs` (typed, auto-download) | Fast start on desktop. Typed API. | No mobile. TDLib 1.8.61. Third-party maintainer risk. Hides the build. |
| Generate Rust types from `td_api.tl` ourselves | Full typed surface | More code to maintain per TDLib version |
| TDLib C++ API through `cxx` | Typed | C++ build complexity, no portability gain |
| Hand-written MTProto | – | Rejected by spec (LD-03) |
| Telegram Bot API | Simple | Wrong identity model (bots, size limits, not a user account). Out of spec. |
| Use `tdlib-rs` only as a Phase 00 accelerator | Quick feasibility on Windows | Acceptable inside spikes. Not for production. |

## Consequences
- Positive: Same wrapper on all platforms. Version control. Mobile support.
- Negative: We own five native builds. OpenSSL for Android and iOS must be built. Maintenance on each TDLib update.
- Risks: R-05 (build drift), R-14 (API change). Mitigated by pinning and a contract test suite against recorded JSON fixtures plus test-DC runs.

## Validation
- **S-03 Windows: done** ([evidence](../evidence/step4/tdlib-windows-validation.md)): build from the pinned commit, dynamic load from Rust with no third-party crates, `getOption` version and commit hash match, JSON client loop works, no network connection made. Reproducibility (second build) not yet verified.
- S-03 remaining: Android build in CI, a repeat Windows build, Linux, macOS and iOS in CI.
- S-04: authentication, upload, download, history, search, delete on test DCs.
- Measure the disk-use cost of encrypted upload and evaluate `inputFileGenerated` (F-13).

## Open questions
- The TDLib option or config that reports the current upload limit (see compliance assessment §2).
- Whether `use_message_database = false` is workable for history paging and updates.
- Cross-restart upload resume (AS-02).
