# Technology Compatibility Matrix

Versions are the **latest stable releases seen during this review** (crates.io, GitHub, winget). They are candidates, not a validated baseline. The baseline is pinned after Phase 00 (spec §5). Platform cells use: **OK** (verified or documented), **Likely** (supported by documentation or common practice, unverified here), **Spike** (must be proven in Phase 00), **Gap** (known missing piece), **n/a**.

Platform order follows LD-08: Win = Windows 11, And = Android, Lin = Linux, Mac = macOS, iOS.

## 1. Core toolchain

| Component | Candidate version | Source | Win | And | Lin | Mac | iOS | Notes |
|---|---|---|---|---|---|---|---|---|
| Rust | 1.98.0 stable (installed) | local | OK | OK | Likely | Likely | Likely | `rust-toolchain.toml` pin. Android targets installed. |
| Flutter / Dart | 3.47.2 / 3.13.2 (installed) | local | OK | OK | Likely | Likely | Likely | `flutter doctor` reports no issues. Only Windows and Android are testable here. |
| flutter_rust_bridge (crate and codegen) | 2.13.0 (installed codegen 2.13.0) | crates.io, local | Spike | Spike | Spike | Spike | Spike | A 2.14.0 beta exists. Stay on stable. S-02. |
| cargo-ndk | 4.1.2 (installed) | local | OK | OK | n/a | n/a | n/a | |
| Visual Studio | 2026 Community 18.5 (installed), Windows SDK 10.0.26100 | local | OK | n/a | n/a | n/a | n/a | Flutter doctor accepts it. |
| CMake | 4.4.4 (installed) | local | OK | OK | Likely | Likely | Likely | Android SDK also has 3.22.1. |
| Android SDK / NDK | platforms 31-37.2, build-tools 34-36, NDK 28.2.13676358 (matches Flutter's pinned `ndkVersion`) and 30.0 | local | n/a | OK | n/a | n/a | n/a | Flutter defaults: compileSdk 36, targetSdk 36, minSdk 24. |

## 2. Rust libraries

| Purpose | Candidate | Alternative considered | Cross-platform | Decision |
|---|---|---|---|---|
| Async runtime | tokio 1.54.2 | async-std, smol | All | Locked by spec (Tokio) |
| Serialization | serde 1.0.230, serde_json | – | All | Locked by spec |
| Errors | thiserror 2.0.21 | anyhow only at the binary edge | All | Proposed |
| Logging | tracing 0.1.45 plus tracing-subscriber | log | All | Locked by spec ("structured tracing") |
| SQLite access | **`rusqlite` 0.44.0 (libsqlite3-sys 0.41.0), approved Phase 01 baseline** | sqlx 0.9.1 (not chosen) | All (cross-compiled to Android arm64 in S-05a) | ADR-0005 accepted. Isolated behind repository interfaces. SQLCipher 4.21.0 community built on Windows (S-05b) but is **not validated**. rusqlite has features `sqlcipher`, `bundled-sqlcipher`, `bundled-sqlcipher-vendored-openssl` [VERIFIED from crates.io feature list]. sqlx-sqlite 0.9.1 has only `bundled` and `unbundled` [VERIFIED]. |
| Migrations | Custom runner over numbered `.sql` files, or refinery 0.10.0 | sqlx migrate | All | Proposed. Custom runner keeps checksums and backup-before-migrate under our control. |
| UUID | uuid 1.29.3 (feature `v7`) | ulid 3.0.0 | All | Proposed (UUIDv7) |
| Hash | sha2 0.11.3 | blake3 1.8.9 for non-integrity uses | All | SHA-256 locked. |
| AEAD | aes-gcm 0.11.1 | chacha20poly1305 0.11.0 | All | AES-256-GCM locked. ChaCha20-Poly1305 reserved as an envelope algorithm id. |
| Password KDF | argon2 0.6.0 | – | All | Locked (Argon2id) |
| Key derivation | hkdf 0.13.0 | – | All | Proposed |
| Randomness | rand 0.10.5 / `getrandom` | – | All | Proposed |
| Zeroize | zeroize 1.9.2 | secrecy 0.10.3 (last release 2024-10) | All | zeroize plus small in-house `Secret<T>` wrapper |
| OS key store | keyring 4.2.0 | direct platform APIs | Win OK, Mac/iOS Likely, Lin Likely | **Gap on Android**: needs a JNI/Keystore shim. [UNVERIFIED] Spike S-06. |
| Compression | zstd 0.14.5 | – | Native build needed on each target | Manifest only |
| File watching | notify 9.0.0 | polling | Win/Lin/Mac OK. And/iOS limited | Local Disk change detection uses periodic scan on mobile |
| Cancellation | tokio-util 0.7.20 | – | All | Proposed |
| TDLib wrapper | In-house `pcs-tdjson` over `libtdjson` | `tdlib-rs` 1.4.0 (TDLib 1.8.61, prebuilt only for Linux, macOS, Windows) | See §3 | Proposed (ADR-0004) |
| Property tests | proptest 1.12.0 | – | Host only | Proposed |
| Failpoints | fail 0.5.1 | – | Host only | Proposed |
| Benchmarks | criterion 0.8.2 | – | Host only | Proposed |
| Test runner | cargo-nextest 0.9.154 | cargo test | Host only | Proposed |
| Dependency policy | cargo-deny 0.22.3 (installed) | cargo-vet 0.10.5, cargo-audit 0.23.0 | Host only | Proposed |
| Coverage | cargo-llvm-cov 0.9.1 (installed) | – | Host only | Proposed |
| Fuzzing | cargo-fuzz (installed) | – | Host only (nightly) | Proposed for manifest and envelope parsers |

## 3. TDLib

| Aspect | Finding | Source |
|---|---|---|
| Pinned version | **v1.8.71**, commit `b04fce43724cbbe58646f8a1966bb8fc9c3c2a6d` (approved). `master` is 1.8.72 and is not used. | `native/tdlib/VERSION` [VERIFIED] |
| Windows build | Built with MSVC 19.50, vcpkg OpenSSL 3.6.5 (static), zlib 1.3.2. Loaded from Rust. `getOption` version and commit match the pin. No network used. | [tdlib-windows-validation.md](../evidence/step4/tdlib-windows-validation.md) [VERIFIED] |
| License | Boost Software License 1.0. Compatible with commercial distribution. | TDLib README [VERIFIED] |
| Interfaces | C++, JNI (Java), .NET, and the **JSON interface** (`Td::TdJson`, `Td::TdJsonStatic`) usable from any language that can call C | README [VERIFIED] |
| JSON API stability | "versions with the same major version number are binary and backward compatible, but the underlying TDLib API can be different for different minor and even patch versions" | README [VERIFIED]. Pin the exact version. |
| Build dependencies | C++17 compiler, OpenSSL, zlib, gperf (build only), CMake 3.10+ | README [VERIFIED] |
| Local encryption | "All local data is encrypted using a user-provided encryption key" (`setTdlibParameters.database_encryption_key`) | README, `td_api.tl` [VERIFIED] |
| Key methods present | `preliminaryUploadFile`, `cancelPreliminaryUploadFile`, `downloadFile` (with `offset`, `limit`, `synchronous`), `cancelDownloadFile`, `getFileDownloadedPrefixSize`, `readFilePart`, `deleteFile`, `getRemoteFile`, `getChatHistory`, `searchChatMessages`, `getMessage(s)`, `deleteMessages`, `createNewSupergroupChat(is_channel)`, `getOption`, `getApplicationConfig` | `td_api.tl` master [VERIFIED] |
| Prebuilt binaries | None from Telegram. `tdlib-rs` 1.4.0 downloads prebuilt Linux (x86_64, arm64), macOS (x86_64, arm64), Windows (x86_64, arm64) at TDLib 1.8.61. **No Android or iOS.** | tdlib-rs README [VERIFIED] |

Platform build strategy (details in the [platform matrix](platform-toolchain-matrix.md)):

| Platform | Strategy | Status |
|---|---|---|
| Windows | Build `tdjson.dll` from source with MSVC, CMake and vcpkg (OpenSSL, zlib, gperf) | **Done and validated offline** (S-03 Windows). Reproducibility unverified. |
| Android | Cross-compile with the NDK. Prefer CI on a Linux runner. Output `libtdjson.so` per ABI (arm64-v8a, x86_64, optionally armeabi-v7a). | Spike S-03 |
| Linux | Build in CI against a pinned base image | Later |
| macOS | Build in CI, universal or per-arch | Later |
| iOS | Static build in CI, linked into the Runner | Later [UNVERIFIED] |

## 4. Platform feature compatibility

| Capability | Win | And | Lin | Mac | iOS |
|---|---|---|---|---|---|
| Background transfers with tray or service | Yes (process stays alive) | Foreground service (`dataSync`, 6 h per 24 h on Android 15 targets) or user-initiated data transfer job | Yes | Yes | Very limited [UNVERIFIED] |
| Secure credential store | Credential Manager (DPAPI) | Android Keystore (needs shim) | Secret Service | Keychain | Keychain |
| Filesystem access | Full | Scoped storage, SAF | Full | Sandbox if App Store | Sandbox, security-scoped URLs |
| File change notification | Native | Limited, scan | inotify | FSEvents | Limited |
| SQLCipher | Build with vendored OpenSSL (Perl) or vcpkg OpenSSL | Spike S-05 | Likely | Likely (CommonCrypto) | Likely |
| Flutter desktop or mobile support | Yes | Yes | Yes | Yes | Yes |

## 5. Open compatibility questions

| ID | Question | Resolved by |
|---|---|---|
| C-01 | Does flutter_rust_bridge 2.13.0 build and run with Flutter 3.47.2 on Windows and Android? | S-02 |
| C-02 | Can the `pcs-tdjson` wrapper dynamically load `tdjson` on all targets (naming, search paths, Android `System.loadLibrary` ordering)? | S-03 |
| C-03 | Does SQLCipher with FTS5 build and run on Windows and Android within the performance budget? | S-05 |
| C-04 | Android Keystore access from Rust, through JNI. Which crate or shim? | S-06 |
| C-05 | Does TDLib 1.8.72 work reliably with the chosen `api_id` on test DCs for upload and download of files larger than 1 GB? | S-04 |
| C-06 | Does Visual Studio 2026 (v18) build TDLib and the Flutter Windows runner without extra workloads? | S-01, S-03 |
