# Autonomous Findings

Suspected problems are investigation targets until reproduced. Each finding gets: ID, source, severity, reproduction, fix, regression test, status.

| ID | Source | Suspected problem | Severity (initial) | Status |
|---|---|---|---|---|
| F-1 | Owner brief 3.1 | Local Disk operations check final paths but may follow a replaced parent directory, link or junction after the scan | High | Open, to reproduce |
| F-2 | Owner brief 3.2 | Crash after publishing a download and before the SQLite update leaves a published file with an active job | High | Open, to reproduce |
| F-3 | Owner brief 3.3 | Rollback removes a pathname that another process may have replaced | High | Open, to reproduce |
| F-4 | Owner brief 3.4 | Worker pool: partial creation, zero workers, waiter bounds | Medium | Open, to review |
| F-5 | M3.6 report | Rescan and import rate falls with tree size (452 to 342 files/s, deep 602 to 149 files/s) | Medium | Open, to profile |
| F-6 | M3.6 report | One reader connection shared by UI and engine reads (p99 above one frame at 16 readers) | Low | Recommendation recorded |
| F-7 | M3.6 report | Source provider is not counted in concurrency limits during replication | Low | Open |
| F-8 | M3.6 report | Replication temporary files have no startup sweep | Low | Open |

## Status updates
| ID | Result |
|---|---|
| F-1 | **Reproduced** (4 attacks, including a write outside the root). **Fixed** in M3.7a. Regression tests `path_safety.rs` (5). Windows only executed |
| F-3 | **Reproduced as a design weakness** (rollback by name). **Fixed**: ownership-aware rollback and publication. Residual: microsecond interval between identity check and removal, documented |

## Autonomous decisions to ratify (collected for `FINAL_OWNER_DECISIONS.md`)
| ID | Decision | Where |
|---|---|---|
| AD-1 | Dependencies `cap-std`, `cap-fs-ext`, `same-file`, and license `Apache-2.0 WITH LLVM-exception` allowed in `deny.toml` | m3.7a evidence |

| F-2 | **Reproduced** (a crash after publication made the next start fail the job and open a conflict on its own file). **Fixed** in M3.7b. `rr9` x4, `pk2` |
| F-4 | **Reproduced** (3 defects: threads that failed to start ignored, panicking job killed a worker, unbounded waker list). **Fixed**. `pool_reliability` x5 |
