# PCS Documentation Index

Status: **Step 3 decisions recorded and the approved toolchain and TDLib validation executed.** No production code exists. No dependencies were installed. No Telegram authentication was performed. Throwaway spike code is in `spikes/` and is not production code.

## Reading order

| # | Document | Purpose |
|---|---|---|
| 1 | [00-governance/decision-register.md](00-governance/decision-register.md) | Locked vs Proposed decisions, and the decisions that need your approval |
| 2 | [00-governance/architecture-review-findings.md](00-governance/architecture-review-findings.md) | Spec conflicts, gaps, and critical architectural risks found in review |
| 3 | [01-requirements/requirements.md](01-requirements/requirements.md) | Functional and non-functional requirements with traceability |
| 4 | [02-architecture/architecture.md](02-architecture/architecture.md) | Layers, crates, process model, Flutter-Rust boundary, provider contract |
| 5 | [02-architecture/data-model.md](02-architecture/data-model.md) | Entities, relationships, schema, state enums |
| 6 | [02-architecture/technology-compatibility-matrix.md](02-architecture/technology-compatibility-matrix.md) | Dependency versions and platform compatibility |
| 7 | [02-architecture/platform-toolchain-matrix.md](02-architecture/platform-toolchain-matrix.md) | Installed vs required tooling, and the install plan awaiting approval |
| 8 | [03-implementation/implementation-plan.md](03-implementation/implementation-plan.md) | Updated roadmap, Phase 00 spikes, gates, acceptance criteria |
| 9 | [04-security/security-model.md](04-security/security-model.md) | Threat model, key hierarchy, encryption envelope, recovery |
| 10 | [04-security/telegram-compliance-assessment.md](04-security/telegram-compliance-assessment.md) | Mandatory feasibility gate: documented terms, interpretations, open questions |
| 11 | [05-testing/testing-strategy.md](05-testing/testing-strategy.md) | Test layers, fault injection, invariant coverage, benchmarks |
| 12 | [00-governance/risk-register.md](00-governance/risk-register.md) | Risks with likelihood, impact, mitigation |
| 13 | [00-governance/invariants.md](00-governance/invariants.md) | INV-01..20 (locked) plus proposed additions, with enforcement |
| 14 | [00-governance/engineering-rules.md](00-governance/engineering-rules.md) | Rules 1..15 (locked) plus proposed practices, definition of done |
| 15 | [adr/](adr/README.md) | Architecture Decision Records (all Proposed, some record approved directions) |
| 16 | [02-architecture/install-review-I01-I06.md](02-architecture/install-review-I01-I06.md) | Install review table. **Nothing approved or installed.** |
| 17 | [04-security/telegram-test-credentials.md](04-security/telegram-test-credentials.md) | How test API credentials are obtained and stored (AQ-13) |
| 18 | [04-security/telegram-correspondence/README.md](04-security/telegram-correspondence/README.md) | Contact-route verification and the **unsent** draft questions (AQ-12) |
| 19 | [evidence/step3/s05a-sqlite-access-results.md](evidence/step3/s05a-sqlite-access-results.md) | Measured evidence for ADR-0005 |
| 20 | [evidence/step4/install-results.md](evidence/step4/install-results.md) | Installation results, disk use, differences, rollback |
| 21 | [evidence/step4/tdlib-windows-validation.md](evidence/step4/tdlib-windows-validation.md) | TDLib v1.8.71 Windows build and offline validation |
| 22 | [evidence/step4/s05b-sqlcipher-windows-results.md](evidence/step4/s05b-sqlcipher-windows-results.md) | SQLCipher Windows spike (not a production approval) |
| 23 | `../native/tdlib/` | Recorded TDLib pin, build configuration and checksum |
| 24 | [05-testing/telegram-test-server-spike-plan.md](05-testing/telegram-test-server-spike-plan.md) | Prepared, **not authorized** test-server spike plan |
| 25 | [03-implementation/phase-01-status.md](03-implementation/phase-01-status.md) | Phase 01 milestones, crate status, build directory, editing discipline (**Phase 01 not complete**) |
| 26 | [evidence/step5/m1-checkpoint.md](evidence/step5/m1-checkpoint.md) | M1 foundation stabilization evidence |
| 27 | [02-architecture/provider-contract.md](02-architecture/provider-contract.md) | Async storage provider contract v1 (C-1) and its test strategy |
| 28 | [02-architecture/local-disk-provider.md](02-architecture/local-disk-provider.md) | Local Disk provider design: locators, crash safety, reserved namespace, trash (C-5), import |
| 29 | [02-architecture/dependency-list-c3.md](02-architecture/dependency-list-c3.md) | **C-3 dependency list awaiting approval**, cargo-deny policy |
| 30 | [03-implementation/m2-plan.md](03-implementation/m2-plan.md) | M2 sub-checkpoints, test cases, acceptance criteria, open items O-1..O-4 |

## Conventions

- **Approved / [LOCKED]**: explicitly approved by the owner, either in the original specification or in a later instruction. **Proposed** and **Deferred** items are listed in the decision register.
- **[LOCKED]** (same as approved): Changing one needs the owner's explicit approval.
- **[PROPOSED]**: a recommendation. It becomes locked only when the owner approves it, and then its ADR moves to `Accepted`.
- **[VERIFIED]**: confirmed in this session from an official source or from the local machine.
- **[UNVERIFIED]**: stated from general knowledge. It must be confirmed by a Phase 00 spike before anyone relies on it.
- **[INTERPRETATION]**: my reading of a policy text. It is not an approval from the policy owner.

## Source basis

Primary sources consulted during this review:

- Telegram API Terms of Service, `core.telegram.org/api/terms`
- Telegram Terms of Service and Content Licensing terms, `telegram.org/tos`
- Telegram `obtaining_api_id`, `mtproto/security_guidelines`, `api/files`, `api/auth`, `api/sponsored-messages`
- TDLib repository README, `CMakeLists.txt` and `td_api.tl` (master, version 1.8.72)
- Android developer documentation (Android 15 foreground-service behavior, data transfer options)
- crates.io and winget metadata for version data
- Local machine inspection (`flutter doctor -v`, `rustup show`, SDK directory listing)

Apple developer documentation could not be fetched. All iOS background-execution statements are [UNVERIFIED].
