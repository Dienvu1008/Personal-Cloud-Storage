# Risk Register

L = likelihood, I = impact (H/M/L). Status: Open, Mitigating, Accepted, Closed. Ratings are my judgment at review time and need your validation.

| ID | Risk | L | I | Mitigation | Related | Status |
|---|---|---|---|---|---|---|
| R-01 | **Policy.** A storage-only client may not satisfy API Terms §1.3 ("all the basic features of the main Telegram apps function correctly"). | M | H | Compliance gate. Written clarification request. Telegram stays optional. | ADR-0012 | Open |
| R-02 | **Policy.** API Terms §3.3 requires sponsored-message support if the app "allows accessing content from Telegram channels". It is unclear whether a private storage channel counts. | M | M | Ask Telegram. Prepare an implementation of `getSponsoredMessages` as a fallback design. | ADR-0012 | Open |
| R-03 | **Account safety.** Telegram states that accounts logging in with unofficial clients "are automatically put under observation" and flooding leads to a permanent ban. Bulk uploads may look like abuse. | M | H | Conservative concurrency, FLOOD_WAIT compliance, dedicated-account recommendation in the UI, rate-limit tests on test DCs. | ADR-0013 | Open |
| R-04 | Users treat Telegram as a permanent backup. Telegram makes no such documented guarantee that I found. | H | H | UI language, last-copy checks, local replica prompts, manifest export. | FR-REC-04 | Open |
| R-05 | (Windows build succeeded, v1.8.71, one build, reproducibility unverified.) TDLib native build fails or drifts on Android or iOS. The Rust wrapper `tdlib-rs` 1.4.0 ships prebuilt binaries only for Linux, macOS and Windows, and tracks TDLib 1.8.61, not 1.8.72. | H | H | Own pinned build per platform. Spike S-03. | ADR-0004 | Open |
| R-06 | Local catalog loss or corruption. | M | H | Manifest export, rolling backups, SQLite integrity checks, remote encrypted manifest option. | ADR-0009 | Open |
| R-07 | Encryption key loss makes files unrecoverable. | M | H | Recovery key confirmed before first encrypted upload. Slots. Honest UI. | ADR-0010 | Open |
| R-08 | Crash during upload leaves an unknown outcome. This causes duplicate or orphaned remote objects. | H | M | Write-ahead intent, marker, reconcile before retry. | ADR-0011 | Open |
| R-09 | Mobile OS kills or suspends transfers. Android 15 `dataSync` limit is 6 h per 24 h. iOS is stricter [UNVERIFIED]. | H | M | Suspension is a state. Resume is the default path. User-initiated data transfer jobs on Android. | ADR-0011 | Open |
| R-10 | `flutter_rust_bridge` limitations: long-lived core, streams, headless operation. | M | M | Spike S-02. Fallback: hand-written C ABI for the lifecycle, FRB for queries. | ADR-0003 | Open |
| R-11 | Migration of user data when schema lacked fields (encryption, hashes). | M | H | Add the fields in Phase 01 (AQ-07). Golden-DB tests. | INV-13 | Open |
| R-12 | Toolchain drift: Flutter 3.47.2, VS 2026, Rust 1.98, NDK 28.2. Newer than most ecosystem testing. | M | M | Pin baseline after S-01. `rust-toolchain.toml`. CI with locked versions. | platform matrix | Open |
| R-13 | SQLCipher: build complexity on Windows and Android, FTS5 availability, overhead. S-05a showed both build routes fail here without OpenSSL (`OPENSSL_DIR`) or native Perl. | H | M | S-05b with vcpkg OpenSSL (I-03/I-04). Comparison in ADR-0006. Fallback to OS-level protection with documented residual risk. | ADR-0006 | Mitigating |
| R-14 | Telegram API behavior change: file limits, rate limits, TDLib API changes between minor versions. | M | M | Runtime limit discovery. Pinned TDLib. Contract tests against test DCs. | ADR-0004 | Open |
| R-15 | `api_id` handling. A distributed client cannot hide `api_hash`. The documentation says to obtain your own `api_id`. A sample `api_id` fails with `API_ID_PUBLISHED_FLOOD`. | M | M | Per-distribution `api_id`. Provide instructions for users or developers. Never commit it to the repository. | Compliance | Open |
| R-16 | Disk space: encrypted upload requires a ciphertext copy. Downloads need temp space. Disk-full during a large transfer. | M | M | Pre-flight space check. Evaluate `inputFileGenerated`. Temp cleanup on start. | F-13 | Open |
| R-17 | Large catalog performance (100k to 500k rows) with FTS5 and thumbnails. | L | M | Benchmarks from Phase 01. Indexes designed for keyset pagination. | NFR-PERF | Open |
| R-18 | Duplicate remote messages and conflicting states during indexing. | M | M | Conflict records. No automatic deletion. | ADR-0016 | Open |
| R-19 | Dependency licenses (TDLib Boost, SQLCipher BSD-style with attribution, OpenSSL) and commercial distribution. | L | M | `cargo-deny`, notices screen. Review before release. | NFR-LIC-01 | Open |
| R-20 | Scope creep into OS integration or sync before the MVP is solid. | M | M | Locked decisions LD-10. Phase 09 stays deferred. | LD-10 | Open |
| R-21 | Content-licensing terms prohibit using Telegram data for ML or AI. Future AI classification of Telegram-sourced files could breach this. | L | M | AI excluded (LD-10). A future AI spec must treat Telegram-sourced content separately. | Compliance | Open |
| R-22 | iOS and macOS cannot be tested from this Windows machine. | H | M | CI macOS runners and a physical device later. These are last in priority. | ADR-0015 | Accepted |
| R-23 | Account-security: session theft from the TDLib database. | L | H | TDLib DB key in the OS keystore. Restrictive file ACLs. Logout wipes data. | security-model | Open |
| R-25 | The `api_id` can only be registered by logging in with a real Telegram number, which then receives all official developer notices and any breach notice. | H | M | Decide the registering identity deliberately (dedicated number recommended). Procedure in telegram-test-credentials.md. | AQ-13 | Open |
| R-26 | Plaintext exposure of decrypted content through temp files, OS thumbnail caches, indexers and crash leftovers. SSD erasure cannot be guaranteed. | M | H | Temp registry, app-private directories, startup cleanup, encrypted preview cache, documented limits. | ADR-0017 | Open |
| R-27 | `sqlx-sqlite 0.9.1` pins `libsqlite3-sys <0.41`. `rusqlite` 0.x minors ship every 2 to 4 weeks. Either choice carries upgrade churn. | M | L | Isolate the access layer in `pcs-infra-sqlite`. Plain portable SQL. | ADR-0005 | Open |
| R-28 | No verified official Telegram route for binding API policy answers. | H | M | Treat support replies as non-binding. Owner decides under scenario D. | telegram-correspondence | Open |
| R-29 | iOS background behavior of TDLib is unknown and cannot be validated in CI. | H | M | Foreground-first design. Real-device test plan iOS-1 to iOS-7. | ADR-0011 | Open |
| R-30 | The BIP-39 recovery phrase is mistaken for a wallet seed, photographed, stored in cloud notes, or typed into a phishing site. | M | H | Warning text, no copy button, shown once, confirmation retype, the label "PCS recovery phrase". | ADR-0010 | Open |
| R-31 | Static OpenSSL on Windows needs extra system libraries (`crypt32`, `advapi32`, `user32`, `ws2_32`). A missing one breaks the link. | L | L | Put them in the `pcs-infra-sqlite` build script. Clean-checkout CI build (Q-8). | S-05b | Mitigating |
| R-32 | SQLCipher writes errors to stderr on wrong key. Risk of noisy or sensitive logs. | M | L | Route and redact, canary test (Q-6). | S-05b | Open |
| R-33 | `tdjson.dll` needs the Visual C++ v14 redistributable at runtime. | M | L | Installer ships it or requires it. | TDLib validation T-2 | Open |
| R-34 | Android, the second-priority platform, has no TDLib or SQLCipher validation. OpenSSL for Android is outside the approved installs. | H | M | Choose a CI route or approve tooling (DF-17). | DF-17 | Open |
| R-24 | Windows Defender or antivirus flags native binaries or file operations. | L | L | Signed builds in Phase 08. | Phase 08 | Open |
