# Installation Review Table: I-01 to I-06

**Status: DECIDED AND EXECUTED (Step 3).** I-01 SKIP. I-02 SKIP. I-03 APPROVED and installed. I-04 APPROVED and installed. I-05 APPROVED (tag v1.8.71) and cloned. I-06 SKIP. Results, differences from this table (four helper ports, tool downloads, binary cache location), disk usage and rollback: [evidence/step4/install-results.md](../evidence/step4/install-results.md). The tables below are the original review and are kept for the record.

Facts below were checked in this session unless marked **[estimate]** (sizes I could not measure before installing) or **[UNVERIFIED]**. Constraint LD-20: existing Flutter, Rust, Android SDK/NDK, LLVM and Visual Studio installations are not modified unless a compatibility issue is demonstrated. None has been demonstrated. Only I-06 would touch an existing toolchain, and it is optional and not recommended now.

## 1. Summary

| ID | Item | Required for Phase 00? | Touches an existing install? | Recommendation |
|---|---|---|---|---|
| I-01 | Permanent user env vars `ANDROID_HOME`, `ANDROID_NDK_HOME` | **No.** Optional | No (user env only) | **Skip.** Use a per-session script. Evidence below. |
| I-02 | Permanent user `PATH` additions (platform-tools, a Ninja directory) | **No.** Optional | No (user env only) | **Skip.** Use a per-session script. |
| I-03 | vcpkg (pinned) | **Yes** for local Windows TDLib build and for OpenSSL needed by SQLCipher (S-03, S-05b) | No | Approve |
| I-04 | vcpkg packages: gperf, OpenSSL, zlib | **Yes**, same reasons | No | Approve |
| I-05 | TDLib source at a pinned commit | **Yes** (S-03) | No | Approve |
| I-06 | Rust target `armv7-linux-androideabi` | **No.** Optional | **Yes** (adds a target to the existing stable toolchain) | **Skip for now** |

## 2. Why I-01 and I-02 are not required

I built the S-05a Android spikes with these variables set **for that process only**:

- `ANDROID_HOME=C:\Users\Dienv\AppData\Local\Android\sdk`
- `ANDROID_NDK_HOME=<sdk>\ndk\28.2.13676358`

`cargo ndk` produced arm64-v8a binaries for both libraries with no permanent change. `flutter doctor -v` already finds the SDK without `ANDROID_HOME`. `adb` works by full path (version 37.0.1). The SDK ships its own Ninja at `<sdk>\cmake\3.22.1\bin\ninja.exe`, and Visual Studio ships another. A small script, `tools/dev-env.ps1` (to be written in Phase 01, not now), can set these for a shell session and print what it changed. This avoids altering your user environment. If you prefer permanent variables anyway, the exact commands are in the table.

## 3. Detail table

| | **I-01** Android env vars | **I-02** PATH additions | **I-03** vcpkg | **I-04** vcpkg packages | **I-05** TDLib source | **I-06** armv7 Rust target |
|---|---|---|---|---|---|---|
| **Package or source** | Existing SDK and NDK paths | Existing `platform-tools` and an existing `ninja.exe` | `github.com/microsoft/vcpkg`, tag `2026.10.16`, commit `9eec002df1cd109f8f104cd966a763daf9751489` (2026-10-17) | Ports from that same tag: `gperf`, `openssl`, `zlib` | `github.com/tdlib/td` (Boost Software License 1.0). Pin options in §4 | rustup component `rust-std` for `armv7-linux-androideabi` |
| **Exact version** | NDK `28.2.13676358` (matches Flutter's pinned default) | adb 37.0.1. SDK Ninja from CMake 3.22.1 bundle | vcpkg tag `2026.10.16`. The `vcpkg.exe` it downloads is the version named in the tag's `scripts/vcpkg-tools.json` | `gperf 3.3` (port-version 1), `openssl 3.6.5` (port-version 2), `zlib 1.3.2` (port-version 2) | Tag `v1.8.71` = `b04fce43724cbbe58646f8a1966bb8fc9c3c2a6d` (CMake says 1.8.71) **or** `master` = `ba53e6aefe05047ca11c476bfad519c5d580e7d5` (CMake says 1.8.72, 2026-12-10) | Rust 1.98.0 stable (already installed) |
| **Purpose** | Let tools find the SDK and NDK without per-command variables | Run `adb` and `ninja` by name | Build system for C and C++ dependencies on Windows | TDLib needs OpenSSL, zlib and (build only) gperf. SQLCipher needs OpenSSL (ADR-0006, S-05b) | The code we build into `tdjson.dll` (S-03) | Build Android 32-bit ARM Rust code |
| **Disk requirement** | 0 | 0 | About 120 MB for a full clone (GitHub reports 120 MB repo size). A shallow clone is smaller **[estimate: 60 to 100 MB]**. Tools vcpkg downloads (7-zip, CMake, Ninja, Perl, NASM and similar, as the ports require) **[estimate: 300 to 600 MB]** | Build trees for OpenSSL during the build **[estimate: up to 1 to 2 GB temporary]**. Installed result **[estimate: 100 to 250 MB]** | Clone 82 MB (GitHub reports 82.5 MB). TDLib build directory with Release `tdjson` **[estimate: 1 to 3 GB]** | **[estimate: 30 to 60 MB]** |
| **Free space check** | n/a | n/a | D: has 119.6 GB free, C: has 61.1 GB free. **Proposed location: `D:\dev\vcpkg`** | Same drive | **`D:\dev\td`** | `~\.rustup` on C: |
| **Network use** | none | none | Clone from GitHub. Bootstrap downloads `vcpkg.exe` from GitHub releases, checked against a SHA-512 in the repository **[UNVERIFIED detail, standard vcpkg behavior]** | Downloads upstream sources, each verified by SHA-512 recorded in the port files **[standard vcpkg behavior]** | Clone from GitHub | Download from static.rust-lang.org |
| **Installation command** | `[Environment]::SetEnvironmentVariable('ANDROID_HOME','C:\Users\Dienv\AppData\Local\Android\sdk','User')`<br>`[Environment]::SetEnvironmentVariable('ANDROID_NDK_HOME','C:\Users\Dienv\AppData\Local\Android\sdk\ndk\28.2.13676358','User')` | Print the old `Path`, then append `C:\Users\Dienv\AppData\Local\Android\sdk\platform-tools` and `C:\Users\Dienv\AppData\Local\Android\sdk\cmake\3.22.1\bin` with `[Environment]::SetEnvironmentVariable('Path', ..., 'User')`. User `Path` is currently 645 characters. | `git clone --depth 1 --branch 2026.10.16 https://github.com/microsoft/vcpkg.git D:\dev\vcpkg`<br>`D:\dev\vcpkg\bootstrap-vcpkg.bat -disableMetrics`<br>Then verify: `git -C D:\dev\vcpkg rev-parse HEAD` equals the commit above | `D:\dev\vcpkg\vcpkg.exe install gperf:x64-windows zlib:x64-windows-static-md openssl:x64-windows-static-md --clean-after-build`<br>**Triplet choice (static libraries with the dynamic C runtime, versus fully dynamic) is a decision for S-03 [UNVERIFIED].** I will confirm before running. | `git clone https://github.com/tdlib/td.git D:\dev\td`<br>`git -C D:\dev\td checkout <pinned-sha>` | `rustup target add armv7-linux-androideabi` |
| **Environment changes** | The two user variables | The user `Path` | **None permanent.** Session-only `VCPKG_ROOT=D:\dev\vcpkg` and `VCPKG_DISABLE_METRICS=1` set by a script. I will **not** run `vcpkg integrate install`, which changes Visual Studio's settings. | None | None | None |
| **What else it writes** | – | – | vcpkg's binary cache at `%LOCALAPPDATA%\vcpkg\archives` (default), outside the vcpkg directory | Same cache | – | – |
| **Verification after install** | `echo $env:ANDROID_HOME` in a new shell | `adb --version`, `ninja --version` in a new shell | `D:\dev\vcpkg\vcpkg.exe version` | `D:\dev\vcpkg\vcpkg.exe list` shows the three ports with the versions above | `git -C D:\dev\td log -1 --format=%H` equals the pinned SHA. `CMakeLists.txt` shows the expected `project(TDLib VERSION ...)` | `rustup target list --installed` |
| **Rollback** | Remove both variables: `[Environment]::SetEnvironmentVariable('ANDROID_HOME',$null,'User')` and the same for `ANDROID_NDK_HOME` | Restore the saved original `Path` string | Delete `D:\dev\vcpkg` and `%LOCALAPPDATA%\vcpkg`. No registry or system change to undo | `vcpkg remove <port>:<triplet>`, or delete the directory as for I-03 | Delete `D:\dev\td` | `rustup target remove armv7-linux-androideabi` |
| **Risk** | Very low | Low. A wrong `Path` edit can hide tools. A backup is taken first. | Low. Large downloads and compile time. Antivirus may slow builds. | Medium for time: OpenSSL builds take a while. Failure leaves no system change. | Low | Low |
| **Required or optional** | Optional | Optional | **Required** (Phase 00) | **Required** (Phase 00) | **Required** (Phase 00) | Optional |

## 4. Open choices inside I-05

| Option | Commit | Notes |
|---|---|---|
| **A (approved, installed)** | Tag `v1.8.71`, `b04fce43724cbbe58646f8a1966bb8fc9c3c2a6d` | A tagged release. The tag exists on the repository. Predictable. Documentation on `core.telegram.org` refers to 1.8.x. |
| B | `master`, `ba53e6aefe05047ca11c476bfad519c5d580e7d5`, 1.8.72 | Newer API. Not a tag. Moves daily, so we would pin the SHA anyway. Its recent commits mention changes such as AWS-LC support. |

The `tdlib-rs` prebuilt binaries (TDLib 1.8.61) are not used for production. They have no Android or iOS builds.

## 5. Interactions and order

1. I-03 before I-04. I-05 is independent.
2. Nothing here modifies Visual Studio, CMake, LLVM, Flutter, Dart, the Android SDK or the NDK.
3. Build tools used from existing installs: MSVC from Visual Studio 2026 (18.5), CMake 4.4.4, Ninja (Visual Studio's or the SDK's, by full path in a session script), LLVM clang 22.1.8 (already used by `flutter_rust_bridge_codegen` through `LIBCLANG_PATH`).
4. vcpkg downloads its own tool copies (for example Perl and NASM for the OpenSSL port) into its own directory. This is why a global Perl install (the old I-20) is no longer needed for the vcpkg route **[standard vcpkg behavior, confirm at install]**.

## 6. Not part of this approval

| Item | Why it is not here |
|---|---|
| Strawberry Perl 5.42.3.1 | Not needed if OpenSSL comes from vcpkg |
| NASM | Same |
| Android emulator and system image | Optional. A physical device works for V3 validation |
| WSL2 Ubuntu | Optional, needs a reboot. CI covers Linux builds |
| `cargo-nextest` 0.9.154, Gitleaks 8.30.1 | Phase 01 tools. I will ask again then |
| Anything for macOS or iOS | Not installable here. Covered by CI and real devices later |

## 7. What I need from you

For each of I-01 to I-06: **approve**, **skip**, or **change** (for example a different install location or TDLib pin). I will install nothing until I have that.
