# ADR-0015: Platform priority and CI strategy

Status: Proposed
Locked decisions touched: LD-08 (platform priority), P-08, NFR-PORT-01

## Context
You set the order: Windows 11 (primary), Android (secondary), then Linux, macOS, iOS for portability validation. The development machine is Windows with an Android SDK, but with no Mac or Linux host. The architecture must stay cross-platform from the beginning.

## Decision
1. **Windows 11** is the daily development and benchmark platform. Every phase is implemented and verified here first.
2. **Android** is validated at the end of each phase on a physical device or emulator (I-22 in the install plan, pending approval) and in nightly CI.
3. **Linux, macOS and iOS** are validated through CI. Each phase keeps their builds compiling. Full test runs happen at the end of Phase 01, 05 and 08 (portability checkpoints).
4. **Portability guardrails** (machine-enforced):
   - No `cfg(windows)` or other platform cfgs in `pcs-domain`, `pcs-ports`, `pcs-application` (ADR-0002 lint).
   - Platform code lives behind ports in `pcs-infra-*` crates: keystore, filesystem scopes (SAF, security-scoped URLs), preview decoding, platform execution and connectivity.
   - Paths are handled as `PathBuf` at the edge and as normalized logical paths in the domain.
   - Case-insensitive and Unicode-normalized filename rules are tested on all platforms (Windows and macOS are case-insensitive by default).
   - Line endings, path separators, reserved Windows names and path-length limits are covered by tests for the Local Disk provider.
5. **CI**: GitHub Actions or an equivalent (final choice at Phase 01). Jobs per testing-strategy §9. Native TDLib artifacts are built per platform and cached by the pinned version and checksum.
6. **Native builds on this machine**: Windows only. Android natives for TDLib come from CI artifacts unless a local route is approved (I-23).
7. **Android specifics**: minSdk 24 and targetSdk 36 (Flutter 3.47.2 defaults), NDK 28.2.13676358 (Flutter's pinned default and installed). ABIs: `arm64-v8a` and `x86_64`, with `armeabi-v7a` optional.

## Alternatives considered
- Windows only first and port later: violates "cross-platform from the beginning".
- All platforms at every commit: not possible with the available hardware, and slows development.
- Cross-platform build host via WSL for Linux: allowed as a convenience, not as a substitute for CI.

## Consequences
- Positive: realistic given the hardware. Portability regressions are caught early by lint and CI.
- Negative: macOS and iOS issues may appear late. R-22 accepted.

## Validation
- Phase 01 acceptance includes a CI run that builds `pcs-domain`, `pcs-ports` and `pcs-application` for `x86_64-unknown-linux-gnu`, `aarch64-apple-darwin`, `aarch64-apple-ios` and `aarch64-linux-android` targets.
- The dependency lint fails on platform cfgs in the protected crates.

## Open questions
- CI provider and paid runner budget for macOS.
- Who owns the Apple developer account.
