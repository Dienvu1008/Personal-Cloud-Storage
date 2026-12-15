# Platform and Toolchain Dependency Matrix and Install Plan

**Nothing in this document has been executed. No installation will happen until you approve it.**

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
| gperf, vcpkg, OpenSSL dev libs, zlib dev libs | **Not found** | Needed to build TDLib |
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

## 3. Install plan (awaiting your approval)

Items are split by necessity. Each lists the exact command, version, install scope and rollback. All commands are PowerShell.

### 3.1 Required for Phase 00 (recommended approval set)

| # | Item | Version | Command | Scope | Rollback |
|---|---|---|---|---|---|
| I-01 | Environment variables | – | `[Environment]::SetEnvironmentVariable('ANDROID_HOME','C:\Users\Dienv\AppData\Local\Android\sdk','User')` and `[Environment]::SetEnvironmentVariable('ANDROID_NDK_HOME','C:\Users\Dienv\AppData\Local\Android\sdk\ndk\28.2.13676358','User')` | User env | Remove the variables |
| I-02 | PATH additions (user) | – | Append `...\sdk\platform-tools` and the VS Ninja directory to the user `Path`. Done by a small script that shows the old value first. | User env | Restore the saved old value |
| I-03 | vcpkg | Pin to a baseline commit chosen at install time | `git clone https://github.com/microsoft/vcpkg.git C:\dev\vcpkg; cd C:\dev\vcpkg; git checkout <baseline-sha>; .\bootstrap-vcpkg.bat -disableMetrics` | `C:\dev\vcpkg` only | Delete the directory |
| I-04 | TDLib build dependencies | Versions come from the vcpkg baseline | `C:\dev\vcpkg\vcpkg.exe install gperf:x64-windows openssl:x64-windows zlib:x64-windows` (triplet choice, static vs dynamic, decided in S-03) | Inside vcpkg | `vcpkg remove` |
| I-05 | TDLib source | Latest `master` commit whose `CMakeLists.txt` says 1.8.72. SHA recorded in `/native/tdlib/VERSION`. | `git clone https://github.com/tdlib/td.git C:\dev\td; git -C C:\dev\td checkout <sha>` | Outside the repo | Delete the directory |
| I-06 | Rust target (Android armv7) | – | `rustup target add armv7-linux-androideabi` | rustup | `rustup target remove` |

I-03 to I-05 are cloned outside the project workspace and are not committed. The pinned SHAs and checksums are committed.

### 3.2 Recommended for Phase 01 (not needed yet)

| # | Item | Version | Command |
|---|---|---|---|
| I-10 | cargo-nextest | 0.9.154 | `cargo install cargo-nextest --locked --version 0.9.154` |
| I-11 | Gitleaks | 8.30.1 | `winget install --id Gitleaks.Gitleaks --version 8.30.1 --exact` |
| I-12 | `rust-toolchain.toml` | 1.98.0 | Committed file, no install (toolchain already present) |

### 3.3 Conditional (only if the ADR outcome requires it)

| # | Item | Version | Condition | Command |
|---|---|---|---|---|
| I-20 | Strawberry Perl | 5.42.3.1 | SQLCipher with vendored OpenSSL, or building OpenSSL from source | `winget install --id StrawberryPerl.StrawberryPerl --version 5.42.3.1 --exact` |
| I-21 | NASM | [UNVERIFIED] | Same as I-20, if OpenSSL assembly is wanted | Decide in S-05 |
| I-22 | Android emulator and image | Package id from `sdkmanager --list` [UNVERIFIED] | If no physical Android device is available and virtualization (WHPX/Hyper-V) is enabled | `sdkmanager "emulator" "system-images;android-36;google_apis;x86_64"` (id to confirm) |
| I-23 | WSL2 with Ubuntu | – | Only if CI is not used for Android TDLib and OpenSSL builds | `wsl --install -d Ubuntu` (needs reboot) |

### 3.4 Not installed on this machine, by design

| Platform | How it is validated (LD-08, ADR-0015) |
|---|---|
| Linux | GitHub Actions `ubuntu` runner. Optionally WSL2. |
| macOS | GitHub Actions `macos` runner. Needs Xcode, so no local build. |
| iOS | GitHub Actions `macos` runner for build. A physical device or TestFlight for runtime tests. Needs an Apple developer account. |

## 4. Native build dependency matrix

| Native component | Win | Android | Linux | macOS | iOS |
|---|---|---|---|---|---|
| TDLib (`libtdjson`) | MSVC + CMake + vcpkg (OpenSSL, zlib, gperf) | NDK 28.2 + CMake + OpenSSL for Android + gperf (host) | GCC or Clang + OpenSSL + zlib + gperf | Clang + OpenSSL + zlib + gperf | Xcode, static build, OpenSSL for iOS |
| SQLite or SQLCipher | `libsqlite3-sys` bundled build (C compiler: MSVC) | NDK clang through cargo-ndk | cc | cc | Xcode clang |
| OpenSSL (if SQLCipher uses it) | vcpkg or vendored (Perl) | vendored (Perl, NDK) | system or vendored | CommonCrypto used by SQLCipher | CommonCrypto |
| zstd | built by the `zstd-sys` crate (cc) | same | same | same | same |
| FRB bridge | LLVM (libclang) for codegen only. Compile uses the Rust toolchain. | `cargo-ndk` | cargo | cargo | cargo + Xcode |
| Flutter embedder | VS C++ workload | Gradle, JDK 21 | clang, GTK dev packages | Xcode | Xcode |

## 5. Telegram credentials (for later, not now)

You approved proceeding without credentials. When the Phase 00 authentication spike starts, these steps apply (from `core.telegram.org/api/obtaining_api_id`):

1. Sign up for Telegram with an official app.
2. Log in at `https://my.telegram.org`, open "API development tools", and fill out the form.
3. Record `api_id` and `api_hash`. Each phone number can have one `api_id`. Developer notices are sent to that number.
4. Keep them out of Git. Store them in the OS credential store or in a gitignored `.env.local` file read at runtime. A secret scanner blocks commits.
5. For the spike, use **test data centers** with reserved numbers `99966XYYYY` (X = DC 1 to 3). The login code is the digit X repeated five times. Test accounts are wiped periodically, so no real data goes there. [VERIFIED from `core.telegram.org/api/auth`]
6. Do not use the sample `api_id` shipped with Telegram's open-source apps for anything but testing. It produces `API_ID_PUBLISHED_FLOOD` for users.

An `api_hash` embedded in a distributed client is extractable. Treat it as an application identifier, not a secret that protects users. User sessions, TDLib databases and the TDLib database key are the real secrets.

## 6. Approval requested

Please reply with the item IDs you approve (for example "I-01 to I-06"), or "none yet".
