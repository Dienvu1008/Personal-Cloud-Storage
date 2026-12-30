# Evidence: Complete M3 Report (Application Services and Transfer Engine)
M3 is implemented and **awaiting your review**. M4 (encryption) and Telegram are not started. The Telegram gate stays closed: no adapter, no login, no real data.
## 1. Commits
| Commit | Scope |
|---|---|
| `a8ff898` | M3 plan, decisions E-1 to E-12 (documents only) |
| `194ca4f` | M3.0a: `put` publishes without replacing (E-10), race tests written first |
| `7fb4f43` | M3.0: ports `LocalFiles`, `Diagnostics`, `PlatformExecution`, `LocalDiskFiles`, production clock and id generator, test harness |
| `46f72c8` | M3.1: catalog use cases (create, rename, move, reference), an M2.5 import name-collision fix |
| `5114170` | M3.2: delete planning, logical delete and restore, write-ahead physical trash, restore and purge, recovery; closes T-1 |
| `689d497` | M3.3: transfer engine core: upload, download, verify, retry, cancel, pause, reconcile |
| `7f15de4` | M3.4: startup recovery, kill matrix, model test |
| `592029a` | M3.5: replication to a second provider |
| this commit | M3.6: HD-1 to HD-3 tests and measurements, this report |
## 2. Final gate (Windows 11, NTFS, normal user)
| Check | Result |
|---|---|
| `cargo fmt --all --check` | exit 0 |
| `cargo clippy --workspace --all-targets -- -D warnings` | exit 0 |
| `cargo test --workspace` | **287 passed, 0 failed, 7 ignored.** The ignored tests are the measurements run separately in section 6 (two M2 4 GiB tests, HD-1, two HD-2, two HD-3) |
| `cargo run -p arch-lint` | OK, R1 to R8 |
| `cargo deny check licenses bans sources` | `bans ok, licenses ok, sources ok` |
| `cargo deny check advisories` | `advisories ok`, no ignored advisory. Database at `D:\dev\security-data`, HEAD `e6a4960f`. The database on disk is not the commit recorded in M2 (`e38d1f95`), and the reason is unknown (see limitations) |
| `cargo build --release --workspace` | exit 0 |
| Android arm64 | `cargo ndk -t arm64-v8a -P 24 check --workspace --all-targets` exit 0. **Cross-compilation only. Nothing ran on an Android device or emulator** |
Test count after each step: 217 (M3.1), 242 (M3.2), 268 (M3.3), 279 (M3.4), 286 (M3.5), 287 (M3.6). Of the 287, 90 are in `pcs-integration-tests` (catalog 10, delete 19, engine 23, reliability 10, replication 7, import 19, repository 1, contention 1) and 39 in `pcs-domain`.
Stability (extra runs, 0 failures): engine 30 and 20, reliability 15, replication 30, contention 30, delete 30.
**Dependencies and migrations: none changed since M2.6a.** `Cargo.toml`, `Cargo.lock` and the SQL migrations are identical to `fb5259d`. The engine has no async runtime.
## 3. Acceptance criteria
| # | Criterion | Result |
|---|---|---|
| M3-A1 | Gate green on Windows | **Met** (section 2) |
| M3-A2 | All tests of the plan pass or are deferred with a reason | **Met.** CU-1 to CU-9 (CU-8 and CU-9 were added), DX-1 to DX-10, EN-1 to EN-15, RR-1 to RR-8, RE-1 to RE-4, HD-1 to HD-3. No test covers a behavior the code lacks. HD-2 and HD-3 are measurements by design |
| M3-A3 | Phase 01 criterion 5 (upload, download, rename, move, copy or reference, delete semantics) at catalog and Local Disk level | **Met at that level.** Rename CU-2, move CU-3 and CU-4, reference CU-5, upload and download EN-2 and EN-4, delete DX-1 to DX-10. The exception is declared: **no UI exists** |
| M3-A4 | Fault rows 1, 2, 3, 10, 12, 14, 17 pass. Rows 4 and 6 at engine level | **Met.** Row 1: scripted retryable faults (EN-6) and unknown outcomes (RR-2). Row 2: kill matrix (RR-1). Row 3: RR-6. Row 4: EN-9. Row 6: a missing object gives `MISSING` plus a conflict (EN-5, and the download path). Row 10: EN-11. Row 12: EN-7. Row 14: RR-3. Row 17: EN-6. Rows 5, 7 to 9, 11, 13, 15, 16 are not M3 |
| M3-A5 | Invariants covered by a named test | **Met**, section 4 |
| M3-A6 | No async runtime (R7). `pcs-application` has no infrastructure dependency (R3, R8). No new dependency | **Met.** arch-lint passes, `Cargo.lock` unchanged |
| M3-A7 | HD-1: bounded memory for 4 GiB through the engine | **Met:** peak **9.66 MiB** and **9.18 MiB** (limit 64 MiB) |
| M3-A8 | HD-2 numbers recorded, C-8 and K-5 decided | **Met as recommendations:** keep one writer and one reader (C-8), keep the wrapper (K-5). They need your approval (section 7) |
| M3-A9 | Evidence and report, limitations stated. Android cross-compile only. No claim about Linux, macOS, iOS or a second volume | **Met** (this document) |
## 4. Invariant coverage (M3-A5)
| INV | Named tests |
|---|---|
| 04 | `cu7_catalog_use_cases_have_no_provider` (rename and all catalog use cases run with a recording provider and make zero calls), `dx1_t1_trashing_an_entry_makes_no_provider_call_and_keeps_every_object` |
| 05, 31 | `cu3_random_catalog_operations_never_touch_storage_objects_or_break_invariants` (property test), `repositories.rs` column check (a storage object has no folder or entry column) |
| 07 | `en2b_a_copy_is_not_verified_until_the_read_back_succeeds`, domain test "stored is not completed" |
| 08 | `en1_one_active_job_per_key_even_under_concurrent_creation`, `rr8_the_database_itself_rejects_guard_violations` |
| 09 | `en4_download_publishes_without_replacing_and_leaves_no_partial_file`, `rr6_a_download_killed_mid_write_never_shows_a_partial_file`, Local Disk L-4 |
| 10 | `dx2_plans_count_valid_copies_for_every_scope` (scope is a required enum, no default) |
| 11 | `dx3_a_weak_confirmation_is_refused_and_changes_nothing`, `dx6_purge_is_separate_confirmed_and_checks_the_last_copy`, `re2_the_last_copy_needs_the_strong_confirmation_but_one_of_two_does_not` |
| 12 | `en12_en13_progress_is_monotonic_writes_are_bounded_and_no_call_runs_inside_a_transaction`, `cu6_every_use_case_is_one_transaction_that_rolls_back_completely`, import I-10 |
| 19 | `dx3_a_weak_confirmation_is_refused_and_changes_nothing` |
| 22 | `en2_upload_to_a_real_root_is_verified_only_after_a_read_back`, `en2b_a_copy_is_not_verified_until_the_read_back_succeeds` (`VERIFIED_HASH` only after a hashed read-back) |
| 23 | `dx5_a_crash_at_every_physical_step_is_repaired_from_the_providers_state`, `rr1_a_crash_at_every_upload_step_ends_with_one_verified_copy_and_no_orphan` |
| 27 | `en3_a_file_over_the_providers_limit_is_refused_before_any_byte_moves` |
| 28 | `en15_many_uploads_complete_concurrently_with_no_runtime_and_no_ui` and every engine test (no UI, no runtime) |
| 32 | `rr1_a_crash_at_every_upload_step_ends_with_one_verified_copy_and_no_orphan`, `rr2_an_unknown_outcome_is_reconciled_before_put_runs_again`, `rr7_random_crashes_faults_and_controls_keep_the_catalog_invariants`, `rr8_the_database_itself_rejects_guard_violations`, domain test `random_event_sequences_keep_every_guard` |
## 5. What M3 does, by area
- **Catalog use cases (M3.1).** Folders and entries with NFC names. Collisions (identical, NFC, case) change nothing. Rename, move (one row), reference copy. Names are unique across live folders and entries together. Every use case is one transaction. The M2.5 importer had a gap (file against folder, folder against entry) that the new tests exposed and that is fixed.
- **Delete (M3.2).** A removal of an entry trashes that entry only. Removing an asset trashes its entries and the asset and leaves storage objects. Physical trash, restore and purge are separate, planned first, confirmed, checked against the last valid copy at execution time, and written ahead of the provider call. Recovery trusts the provider's state and never deletes. Per-object locks are try-only (`Busy`).
- **`put` and file publication (M3.0a, M2.6a).** No operation replaces an existing destination. A hard link publishes, and an occupied destination gives `Collision`. File systems without hard links fail closed. Tested on NTFS only.
- **Transfer engine (M3.3).** Runtime-free. `plan` decides, `run_job` does one attempt. Every state change is one short transaction through the domain state machine. Reconcile before retry (G-1). `Err` from `put` is definite, `Unknown` is reconciled. Retries use 8 attempts, base 5 s, factor 2, cap 15 min, 20% jitter. Cancel, pause (the attempt stops and a resume restarts at byte 0), suspend, platform policy, per-provider limits, rate limits, progress that never blocks and touches the database only at step boundaries.
- **Reliability (M3.4).** Startup recovery treats every lease the engine does not run itself as stale. Periodic recovery takes only expired leases. Kill matrix at every upload step, with recovery, always ends with one verified copy. A model test with 40 seeds keeps the invariants. The database itself rejects the illegal rows of G-1, G-4 and a second active job per key.
- **Replication (M3.5).** A copy is fetched into a bounded temporary file, uploaded and read back like any upload. The source must be verified, is hash-checked after the fetch, and stays locked while the job runs. The temporary file is removed on every end.
## 6. Measurements (details in [m3.6](m3.6-headless-scale-contention.md))
| Measurement | Result |
|---|---|
| HD-1, 4 GiB upload, verify, download and replicate through the engine | peak **9.66 / 9.18 MiB**, 142 to 149 s, all hashes equal the independent value |
| 4 GiB Local Disk `put`, `verify`, `get` after the M3.0a change | peak **5.79 MiB** (6.37 in M2) |
| 4 GiB import and deep rescan | peak **8.47 MiB** (8.9 in M2) |
| HD-2, 4 readers with the engine at full load | read wait p99 **10.3 ms** (threshold 16 ms). With 16 tight-loop readers 30.2 ms |
| HD-2, writer | one write holds 0.2 ms, commit about 1 ms. Throughput is bound by sequential commits (85 jobs/s with 1 to 32 workers) |
| HD-3, import of 10K and 100K files | 452 and 342 files/s. Deep rescan 602 and 149 files/s. Memory 11.9 MiB for both |
## 7. Decisions I need from you
1. **C-8 (reader pool):** keep one writer and one reader for Phase 01, with the revisit trigger of a measured p99 read wait over 16 ms. C-8 was only proposed before, so I treat this as a recommendation.
2. **K-5 (`with_write` and `with_read` wrapper):** keep as is and close K-5.
3. **Rescan scale (HD-3):** should I investigate why the per-file rate falls as the tree grows, **before M4**, or leave it for M5 when the UI depends on rescans? I did not profile it and do not know the cause.
4. **Approval to start M4** (encryption). I will not start it, or Telegram, without your approval.
## 8. Limitations and unverified items
- **Platforms:** everything ran on Windows 11 with NTFS. **Nothing ran on Linux, macOS, iOS or Android.** Android is a cross-compile check. The hard-link publication needs a file system with hard links and was tested on NTFS only. **Cross-volume behavior was simulated, never tested on a real second volume.** Linux- and macOS-only variants (non-UTF-8 names, case-sensitive folders) did not run, and there is no CI (M6).
- **A crash is simulated** by a failpoint plus a new engine over the same open database. No test kills an OS process or cuts power.
- **Only `FakeProvider` and Local Disk exist.** Nothing here proves any Telegram behavior. One contract rule matters for it: an `Err` from `put` must mean that nothing was created, and an adapter must return `Unknown` for every ambiguous failure (provider-contract CN-8).
- **No Android or iOS background execution** is implemented or tested. The platform interface is only exercised with a scripted fake.
- **Download resume is not implemented.** A recovered or paused download restarts from byte 0 (E-6).
- **Rescan at scale (HD-3):** the per-file rate falls with tree size and the cause is unknown. A deep rescan of 100K files took 669 s.
- **Replication limits:** the concurrency limit counts the destination provider only. The temporary file holds the whole object on disk. Encrypted copies cannot be replicated until M4. A temporary file that cannot be removed has no startup sweep.
- **The advisory database** on disk is HEAD `e6a4960f`, not the `e38d1f95` recorded in M2. I do not know why. It is a local copy, nothing was fetched on purpose by me, and the check passed with no ignored advisory.
- **Not built, by decision E-12:** collections, tags, search and cache. Catalog purge (`PURGED` for assets and entries) and folder trash are not implemented. `UuidV7Generator` takes its randomness from `RandomState`, which is not cryptographic. That is fine for identifiers and must not be used for secrets (M4 uses a proper source).
- **Statistics:** each measurement is one run on one machine, apart from HD-1 (two runs).
## 9. Risks for the next milestones
| Risk | Affects |
|---|---|
| Telegram may report ambiguous outcomes as errors. Reconcile-before-retry depends on `Unknown` being used correctly, and on a settle delay that is designed but unmeasured | Telegram adapter |
| Importer and rescan slow down with catalog size, cause unknown | M5 UI, large libraries |
| One SQLite reader connection: 16 or more concurrent readers push the p99 wait above one frame | M5 |
| Hard-link publication and `Collision` semantics are unproven off NTFS | Linux, macOS, Android |
| Encrypted objects need the hash model of M4: the engine compares payload hashes, replication refuses encrypted copies | M4 |
| No CI, so nothing guards other platforms | M6 |
