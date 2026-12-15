# ADR-0002: Rust workspace layout and machine-checked dependency rule

Status: Proposed
Locked decisions touched: LD-02, LD-06 (INV-01, rules 1 to 3), LD-08 (no Windows-specific deps in core)

## Context
INV-01 says domain code cannot import Telegram or TDLib. The architecture needs provider independence enforced by tooling, not by convention. A modular monolith needs crate boundaries that match the bounded contexts closely enough to enforce, without turning each context into its own crate.

## Decision
A Cargo workspace with these crates (see architecture.md §2): `pcs-domain`, `pcs-ports`, `pcs-application`, `pcs-core-api`, `pcs-testkit`, and infrastructure crates `pcs-infra-sqlite`, `pcs-infra-localdisk`, `pcs-infra-telegram`, `pcs-tdjson`, `pcs-infra-crypto`, `pcs-infra-keystore`, `pcs-infra-preview`, `pcs-infra-fs`.

Bounded contexts are modules inside `pcs-domain` and `pcs-application`, not separate crates.

Enforcement:
1. `tools/arch-lint` reads `cargo metadata` and a checked-in allowlist (`architecture/deps.toml`). It fails if a crate depends on anything outside its allowed set, transitively for domain, ports and application.
2. `cargo-deny` has a `bans` entry that forbids `pcs-tdjson`, `libloading` and database crates from the dependency tree of `pcs-domain`, `pcs-ports` and `pcs-application`.
3. A text scan fails on the strings `tdlib`, `telegram`, `tdjson` (case-insensitive) in those three crates, except inside comments that link to documentation.
4. **Database library isolation (ADR-0005):** `rusqlite` and `libsqlite3-sys` may appear only in `pcs-infra-sqlite`. `cargo-deny` bans them everywhere else, and the lint checks that no public item of `pcs-infra-sqlite` exposes a `rusqlite` type.
5. `#![forbid(unsafe_code)]` in `pcs-domain`, `pcs-ports`, `pcs-application`.
6. `cfg(windows)` and similar platform cfgs are banned in those three crates by the same text scan (LD-08).

## Alternatives considered
- One crate with modules: too easy to violate the rule. Enforcement would rely on review.
- One crate per bounded context (10+ crates): high maintenance, premature.
- Separate repositories: premature (rule 2).

## Consequences
- Positive: INV-01 and NFR-PORT-01 are testable. New providers are new crates.
- Negative: Some boilerplate for ports and DTOs. A composition root (`pcs-core-api`) knows everything.
- Risk: Overly strict lint could slow work. The allowlist file is the single place to adjust, with review.

## Validation
Phase 01 acceptance: the lint passes, and a deliberate violation in a test branch makes it fail.

## Open questions
Whether `serde` derives belong in the domain. Proposed: yes, derive only, as they affect serialization of the manifest but not behavior.
