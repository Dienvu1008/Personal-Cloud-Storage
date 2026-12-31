# Autonomous Execution Status

Last updated: stage 0. Statuses: `NOT_STARTED`, `IN_PROGRESS`, `IMPLEMENTED`, `TESTED`, `VERIFIED`, `BLOCKED`, `DEFERRED`.

| ID | Task | Priority | Status | Files and modules | Tests run and result | Commit | Limitations | Independent verification |
|---|---|---|---|---|---|---|---|---|
| H-1 | Path safety | Critical | TESTED | `sandbox.rs`, `provider.rs`, `trash.rs`, `scan.rs`, `files.rs`, `locator.rs` | `path_safety` 5 tests pass; 4 failed on M3.6 code; workspace 296 pass | see pushed list | Windows only executed. Unix compiled for Android, not run | No (own mutation checks only) |
| H-2 | Download recovery | Critical | TESTED | `recover.rs`, `run.rs`, `pcs-domain/transfer.rs` (`AdoptPublished`) | `rr9` x4 pass; `pk2` real kill; 2 mutations caught | see pushed list | Proves size and hash, not authorship | No (own mutation checks only) |
| H-3 | Ownership-aware rollback | High | TESTED | `sandbox.rs`, `provider.rs`, `trash.rs`, `files.rs` | `rollback_ownership` 3 tests; 3 mutations caught | see pushed list | A microsecond interval between identity check and removal remains | No |
| H-4 | Worker pool | High | TESTED | `pool.rs`, `provider.rs` | `pool_reliability` 5 tests; 3 mutations caught (one as a hang) | see pushed list | Needs CI job timeouts | No |
| H-5 | Process-kill harness | High | TESTED | `tests/process_kill.rs` | 4 scenarios, 17 kill points, pass; 2 mutations caught | see pushed list | Process termination only, not power loss | No |
| H-6 | Other M3 review items | High | TESTED | `tests/hardening.rs`, `tests/corrupt_metadata.rs` (no production change: no new defect found) | 4 new tests pass; race test mutation caught | see pushed list | Real-kill of replication not tested | No |
| P-1 | Profiling | High | TESTED | `tests/large_tree.rs` (`profile_import_*`), `tests/common/timed.rs` | 1K, 10K, 20K, 80K, 100K measured, each part timed alone; 500K not completed | 70afd4b | Cause of the M3.6 superlinear fall not reproduced and not proven; 500K missing | No |
| P-2 | Optimization and benchmarks | High | TESTED | `pcs-ports/repos.rs`, `pcs-infra-sqlite/store.rs`, `pcs-application/import.rs`, `pcs-infra-localdisk/provider.rs` | before/after on the same dataset: 100K first import 292->147 s, fast rescan 129->10.5 s, deep 670->86 s | 70afd4b | Relaxed commits can lose the latest import after power loss (rebuilt by the next scan) | No |
| C-1 | Envelope and streaming AEAD | Critical | TESTED | `pcs-infra-crypto` (`envelope`, `wrap`, `service`) | 23 tests; vectors checked against Python and OpenSSL; 5 mutations detected | 4bad0ca | Library only: not wired into the engine or catalog; no cryptographer review | Partly (independent vectors) |
| C-2 | Keys and recovery phrase | Critical | IN_PROGRESS | `pcs-infra-crypto` (`bip39`, `keys`, `service`) | BIP-39 vectors, HKDF vectors, rotation, clean-install recovery pass | 4bad0ca | Catalog persistence of generations/chain, INV-26 gate in the application, UI flow not done | Partly |
| C-3 | Keystore adapters | High | NOT_STARTED | | | | | No |
| C-4 | SQLite at-rest | High | NOT_STARTED | | | | | No |
| C-5 | Recovery manifest | Critical | NOT_STARTED | | | | | No |
| C-6 | Security tests | High | IN_PROGRESS | `pcs-infra-crypto/tests/service.rs`, parser random-input tests | tamper, wrong key, canary, parser robustness pass | 4bad0ca | No coverage-guided fuzzing; plaintext temp-file cleanup test not applicable yet | No |
| U-1 | Core API and bridge | Critical | NOT_STARTED | | | | | No |
| U-2 | Application UI | Critical | NOT_STARTED | | | | | No |
| U-3 | Operations, search, cache | High | NOT_STARTED | | | | | No |
| U-4 | Telegram architecture (disabled) | Medium | NOT_STARTED | | | | | No |
| R-1 | CI workflows | High | VERIFIED | `.github/workflows/{ci,extended,scheduled}.yml` | CI run on GitHub-hosted runners: lint, Android check, Windows and Ubuntu tests green (see log); macOS fixed and re-run | b5e55ff..0f3192b | Extended and scheduled workflows not yet run; no Flutter jobs yet | Yes (GitHub runners) |
| R-2 | Dependabot and supply chain | Medium | IN_PROGRESS | `.github/dependabot.yml`, `deny.toml` | `cargo deny check` (licenses, bans, sources, advisories) green in CI | b5e55ff | Dependabot opened its first PRs at once (they fail CI on exact-pinned versions, not merged); secret scanning not configured | Yes (CI) |
| R-3 | Platform builds and tests | High | NOT_STARTED | | | | | No |
| R-4 | Release preparation | Medium | NOT_STARTED | | | | | No |
| E-1 | End-to-end and matrix | High | NOT_STARTED | | | | | No |
| A-1 | Independent audit | High | NOT_STARTED | | | | | No |
| O-1 | Final review package | High | NOT_STARTED | | | | | No |

## Pushed milestones
| Commit | Remote verified | Scope |
|---|---|---|
| `84c7208` | yes (`origin/main`) | Baseline: M3.6 |

## Stage summaries
| Stage | State |
|---|---|
| 1 (M3.7) | Exit criterion met for Windows/NTFS and the tested scenarios: F-1 to F-4 fixed with regression tests. F-7, F-8, power loss, Unix execution are open and listed. Gate: 314 passed, 0 failed, 7 ignored |
| 2 (M3.8) | Done with one gap: performance causes understood and fixed with before/after numbers; the 500K stress run did not complete |
| 3 (M4) | **Partly done:** the cryptographic core is implemented and tested. Not done: platform keystore adapters, SQLite at-rest decision, recovery manifest, wiring into the engine and catalog |
| 4 (M5) | **Not started** (no Flutter application, no bridge) |
| 5 (M6) | **Started:** CI on three operating systems and Android check, Dependabot. Not done: Flutter and emulator jobs, release builds, packaging, notices, release documentation |
