# Engineering Rules

Reminder of constraints you set in your Step 2 review: no production features and no change to the approved architecture baseline during review; no microservices; provider-specific identifiers stay outside the domain; never silently delete the last known valid copy; reconcile every uncertain upload outcome before retrying.

Rules 1..15 are **locked** (spec §21). Rules 16..30 are **proposed**.

## Locked rules

1. Modular monolith first.
2. No premature microservices.
3. No Telegram-specific types in domain entities.
4. No direct database access from Flutter.
5. No network operations on the UI thread.
6. No unbounded background queues.
7. No unbounded memory buffering for large files.
8. No silent data deletion.
9. No implicit cross-provider replication.
10. No untested database migrations.
11. No hardcoded provider limits.
12. No AI-controlled destructive operations.
13. All state transitions must be explicit.
14. All external operations must be observable.
15. Every critical operation must have a recovery path.

## Proposed rules

### Code and dependencies
16. `#![forbid(unsafe_code)]` in `pcs-domain`, `pcs-ports` and `pcs-application`. `unsafe` is allowed only in `pcs-tdjson`, `pcs-core-api` and platform shims, with a `// SAFETY:` comment on each block and review.
17. Dependency versions are pinned in `Cargo.lock` and `pubspec.lock` (committed). Major upgrades need an ADR and a regression run (spec §5).
18. `cargo-deny` runs in CI for licenses, advisories, bans and duplicate versions. License allowlist is reviewed before any commercial release.
19. No `unwrap()`, `expect()` or `panic!` in non-test code outside `main`-like entry points. Enforced with `clippy::unwrap_used` and `clippy::expect_used` set to `deny`.
20. Every bounded queue and channel states its bound and its overflow policy in code.
21. Time, randomness, filesystem, network and key store are injected through ports so tests can control them.

### State and data
22. A state machine is a type with an explicit transition function that returns `Result`. Illegal transitions are errors, not panics. Each machine has a transition-table test.
23. Every table that can ever sync carries `revision`, `updated_at`, `deleted_at` and a UUID primary key (ADR-0016).
24. SQL schema changes are forward-only migration files with a version number. Each has a golden-database test.
25. Provider calls never run inside an open database transaction.

### Security and secrets
26. Secrets use wrapper types that zeroize on drop and print as `[REDACTED]`.
27. API credentials, Telegram sessions, TDLib databases, key material and `.env` files are listed in `.gitignore` from the first commit. A secret scanner runs in a pre-commit hook and in CI.
28. Telemetry is off by default. No network call is made except to the configured providers.

### Process
29. Significant architectural decisions get an ADR with rationale, alternatives, consequences and status.
30. Commits are small, reference the requirement or ADR ID, and are made only after the relevant tests pass.

## Definition of done (per task)

1. Acceptance criteria written before implementation.
2. Tests written and passing, including negative and fault cases for critical operations.
3. Regression suite passing.
4. Invariant coverage reviewed against [invariants.md](invariants.md).
5. Documentation updated, including ADR status if a decision changed.
6. No secrets in the diff. Dependency changes justified.
7. Evidence (command output, test report, benchmark) recorded in the phase report.

## Definition of done (per phase)

The phase report contains: implemented functionality, changed files, tests executed, test results, performance evidence, remaining defects, invariant coverage, known limitations, and next-phase readiness (spec §23 Step 6). A phase is complete only when its acceptance criteria are verified, not when the files exist.
