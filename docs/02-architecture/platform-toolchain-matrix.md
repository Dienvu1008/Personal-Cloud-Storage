# Platform and Toolchain Dependency Matrix and Install Plan

**Updated after Step 3.** Installed and used: vcpkg `2026.10.16` and the packages `gperf 3.3`, `openssl 3.6.5`, `zlib 1.3.2` under `D:\dev`, and the TDLib `v1.8.71` source. See [evidence/step4/install-results.md](../evidence/step4/install-results.md). I-01, I-02 and I-06 were skipped. No PATH or environment change was made.

## 0. Correction to the earlier assessment

My first report said Ninja, LLVM and the Android SDK were missing. That was wrong. They are installed but were not on `PATH`, so a plain `--version` call failed. The machine is in better shape than I reported. The table below comes from `flutter doctor -v`, `rustup show`, `vswhere`, and SDK directory listings.

## 1. Verified current state (Windows 11, this machine)

| Tool | Found | Status for this project |
|---|---|---|
| OS | Windows 11 26H2 (10.0.26300) | OK |
| Rust | rustc/cargo 1.98.0 stable. Also 1.85, nightly, nightly-2026-10-31. rustup 1.29.3 | OK |
| Rust targets | `x86_64-pc-windows-msvc`, `aarch64-linux-android`, `x86_64-linux-android`, `i686-linux-android` | `armv7-linux-androideabi` missing (optional) |
| Cargo tools | cargo-deny 0.22.3, cargo-llvm-cov 0.9.1, cargo-fuzz, cargo-ndk 4.1.2, cargo-make, cargo-expand, cargo-public-api, flutter_rust_bridge_codegen 2.13.0 | OK. `cargo-nextest` missing (optional). |
| Flutter / Dart | 3.47.2 stable / 3.13.2, `C:\flutter` | OK. `flutter doctor`: no issues. |
| Visual Studio | Community 2026 18.5, C++ tools present, Windows SDK 10.0.26100 | OK |
| Ninja | Bundled with VS at `...\Common7\IDE\CommonExtensions\Microsoft\CMake\Ninja\ninja.exe`. Not on PATH. | OK, PATH only |
| CMake | 4.4.4 on PATH. SDK also has 3.22.1. | OK |
| LLVM | `C:\Program Files\LLVM`, clang 22.1.8. `LIBCLANG_PATH` is set. | OK (needed by FRB codegen) |
| Android SDK | `C:\Users\Dienv\AppData\Local\Android\sdk`. Platforms 31, 33, 34, 35, 36, 37.0-37.2. Build-tools 34, 35, 36. cmdline-tools `latest`. | OK. `ANDROID_HOME` not set as an env var. |
| Android NDK | 28.2.13676358 and 30.0.16138531 | OK. 28.2 equals Flutter's default `ndkVersion`. |
| `adb` | In `platform-tools`, not on PATH | PATH only |
| Android emulator and system images | **Not installed** | Optional. A physical device also works. |
| JDK | Android Studio JBR 21.0.10 (used by Flutter) | OK for Gradle |
| Git | 2.54.0 (repo initialized, branch `main`, no commits) | OK |
| winget | 1.30.320 | OK |
| gperf, vcpkg, OpenSSL dev libs, zlib dev libs | **Installed under `D:\dev\vcpkg` in Step 3** (not on PATH) | Used to build TDLib and SQLCipher on Windows |
| Perl | Not checked on PATH | Needed only if OpenSSL is built from source |
| Node, Python | v24.15.0, 3.14.6 | Not required |

## 2. Required toolchain by phase

| Phase | Needs |
|---|---|
| 00 S-01 baseline | Nothing new |
| 00 S-02 FRB spike | Nothing new (installed: Flutter, FRB codegen, LLVM, VS, NDK) |
| 00 S-03 TDLib build | vcpkg, gperf, OpenSSL, zlib. TDLib source at a pinned commit. Android: NDK, plus a Linux CI runner or WSL/MSYS for the OpenSSL-for-Android step. |
| 00 S-04 Telegram spike | TDLib binary from S-03, an `api_id`/`api_hash` (see §5), test-DC accounts |
| 00 S-05 SQLCipher spike | Windows: vendored OpenSSL needs Perl and NASM [UNVERIFIED], or vcpkg OpenSSL. Android: the same through NDK. |
| 01+ | Test tooling (`cargo-nextest`, `gitleaks`) |
| 08 | Code signing certificates (Windows), Play Console, Apple developer account (iOS, macOS) |

## 3. Install plan

**Superseded by the detailed review table: [install-review-I01-I06.md](install-review-I01-I06.md).** Nothing is installed. AQ-11 is not approved yet. The table gives exact packages, versions, purpose, disk needs, commands, environment changes and rollback for I-01 to I-06, and separates required from optional items.

Changes since the first plan, found during this review:
- I-01 and I-02 (permanent environment changes) are not needed. The Android spikes built with process-scoped variables.
- Install location moves from `C:\dev` to `D:\dev` (D: has 119.6 GB free, C: has 61.1 GB).
- vcpkg is pinned to tag `2026.10.16` and fetches its own Perl and NASM for the OpenSSL port, so a global Perl install is dropped from the plan.
- I-06 (armv7 Rust target) is optional and would modify an existing toolchain, so it is not recommended now.
- The conditional items (Perl, NASM, emulator, WSL) are out of the current approval scope.

## 4. Native build dependency matrix

| Native component | Win | Android | Linux | macOS | iOS |
|---|---|---|---|---|---|
| TDLib (`libtdjson`) | MSVC + CMake + vcpkg (OpenSSL, zlib, gperf) | NDK 28.2 + CMake + OpenSSL for Android + gperf (host) | GCC or Clang + OpenSSL + zlib + gperf | Clang + OpenSSL + zlib + gperf | Xcode, static build, OpenSSL for iOS |
| SQLite or SQLCipher | `libsqlite3-sys` bundled build (C compiler: MSVC) | NDK clang through cargo-ndk | cc | cc | Xcode clang |
| OpenSSL (if SQLCipher uses it) | vcpkg or vendored (Perl) | vendored (Perl, NDK) | system or vendored | CommonCrypto used by SQLCipher | CommonCrypto |
| zstd | built by the `zstd-sys` crate (cc) | same | same | same | same |
| FRB bridge | LLVM (libclang) for codegen only. Compile uses the Rust toolchain. | `cargo-ndk` | cargo | cargo | cargo + Xcode |
| Flutter embedder | VS C++ workload | Gradle, JDK 21 | clang, GTK dev packages | Xcode | Xcode |

## 5. Telegram credentials (for later, not now; full procedure in [telegram-test-credentials.md](../04-security/telegram-test-credentials.md))

You approved proceeding without credentials. When the Phase 00 authentication spike starts, these steps apply (from `core.telegram.org/api/obtaining_api_id`):

1. Sign up for Telegram with an official app.
2. Log in at `https://my.telegram.org`, open "API development tools", and fill out the form.
3. Record `api_id` and `api_hash`. Each phone number can have one `api_id`. Developer notices are sent to that number.
4. Keep them out of Git. Store them in the OS credential store or in a gitignored `.env.local` file read at runtime. A secret scanner blocks commits.
5. For the spike, use **test data centers** with reserved numbers `99966XYYYY` (X = DC 1 to 3). The login code is the digit X repeated five times. Test accounts are wiped periodically, so no real data goes there. [VERIFIED from `core.telegram.org/api/auth`]
6. Do not use the sample `api_id` shipped with Telegram's open-source apps for anything but testing. It produces `API_ID_PUBLISHED_FLOOD` for users.

An `api_hash` embedded in a distributed client is extractable. Treat it as an application identifier, not a secret that protects users. User sessions, TDLib databases and the TDLib database key are the real secrets.

## 6. Approval status

AQ-11 is **not approved**. See [install-review-I01-I06.md](install-review-I01-I06.md).
