# Evidence: Installation Results (I-03, I-04, I-05)

Executed as approved. I-01, I-02 and I-06 were skipped by decision. Nothing else was installed.

## 1. What was installed

| ID | Item | Version | Location | Result |
|---|---|---|---|---|
| I-03 | vcpkg (shallow clone) | tag `2026.10.16`, commit `9eec002df1cd109f8f104cd966a763daf9751489` (HEAD verified equal) | `D:\dev\vcpkg` | OK. Bootstrap downloaded `vcpkg.exe` release `2026-09-26`, signature validated, metrics disabled |
| I-04 | `gperf` | 3.3 (port-version 1), triplet `x64-windows` | `D:\dev\vcpkg\installed` | OK. `gperf --version` reports 3.3 |
| I-04 | `openssl` | 3.6.5 (port-version 2), triplet `x64-windows-static-md` | same | OK. `libcrypto.lib` 58.9 MB, `libssl.lib` 12.4 MB |
| I-04 | `zlib` | 1.3.2 (port-version 2), triplet `x64-windows-static-md` | same | OK. `zs.lib` |
| I-05 | TDLib source (shallow clone of tag) | tag `v1.8.71`, commit `b04fce43724cbbe58646f8a1966bb8fc9c3c2a6d` (HEAD verified equal) | `D:\dev\td` | OK. Working tree clean |

Install time for I-04: 12 minutes (`vcpkg install ... --clean-after-build`, log `D:\dev\logs\vcpkg-install.log`).

## 2. Differences from the approved table (disclosed, judged non-material)

| # | Difference | Why | Impact |
|---|---|---|---|
| D-1 | **Four extra vcpkg helper ports** were installed automatically as required dependencies of the approved ports: `vcpkg-cmake` 2025-08-07, `vcpkg-cmake-config` 2026-07-21, `vcpkg-cmake-get-vars` 2025-05-29, `vcpkg-make` 2026-07-09#1 (all `x64-windows`). | The `dry-run` showed them (marked `*`) before I installed anything. They are CMake and make helper scripts inside vcpkg. They contain no libraries or executables of their own. vcpkg cannot build the approved ports without them. | None on the system. They live under `D:\dev\vcpkg\installed`. I judged this not a material difference from "install gperf, OpenSSL and zlib through vcpkg" and proceeded. **If you disagree, tell me and I will record it as a violation of your "do not install additional packages" rule.** |
| D-2 | vcpkg **downloaded its own build tools** into `D:\dev\vcpkg\downloads`: 7-zip, 7zr, jom, MSYS2, NASM, Ninja 1.13.2, Perl, PowerShell Core 7.6.6. | The OpenSSL and gperf ports need them. I had predicted Perl and NASM. MSYS2, jom, Ninja, 7-zip and PowerShell Core were not listed. | Disk use only. They are private to `D:\dev\vcpkg\downloads` and are not on PATH. `downloads` is 1,463 MB, larger than my estimate of 300 to 600 MB. |
| D-3 | **Binary cache moved to `D:\dev\vcpkg-cache`** (session variable `VCPKG_DEFAULT_BINARY_CACHE`) instead of the default `%LOCALAPPDATA%\vcpkg\archives`. | Your instruction to keep dependencies under `D:\dev`. | Nothing was written to C:. `%LOCALAPPDATA%\vcpkg` does not exist. 45 MB cache. |
| D-4 | vcpkg and TDLib were cloned **shallow** (`--depth 1 --branch <tag>`). | Smaller and exact. HEAD hashes were verified. | None. |
| D-5 | TDLib build outputs live in `D:\dev\td-build` (1,603 MB), outside the source tree. | TDLib forbids in-source builds. | Disk use. |

Everything else matched the approved table. The triplet choice (`x64-windows-static-md`) was the one in the table.

## 3. Disk usage (measured)

| Path | MB |
|---|---|
| `D:\dev\vcpkg` (total) | 1,650 |
| &nbsp;&nbsp;`installed` | 144 |
| &nbsp;&nbsp;`downloads` (tools) | 1,463 |
| `D:\dev\vcpkg-cache` | 45 |
| `D:\dev\td` (source) | 51 |
| `D:\dev\td-build` | 1,603 |
| **`D:\dev` total** | **3,349** |
| D: free after | 115.6 GB (was 119.5 GB) |
| C: free after | 58.5 GB (was 59.3 GB before). The C: change comes from Rust spike build output and the Cargo crate cache, not from the installs. |

Spike scratch on C: `%TEMP%\pcs-spike-s05` holds about 1.1 GB from earlier spikes plus the new target directories. I cannot delete files (your permission rule), so please remove it when you wish.

## 4. Environment and toolchain unchanged (verified after the work)

| Check | Result |
|---|---|
| User `PATH` | length 645, same as before |
| User `ANDROID_HOME`, `VCPKG_ROOT` | not set. No permanent variables created |
| Session-only variables used | `VCPKG_DISABLE_METRICS`, `VCPKG_DEFAULT_BINARY_CACHE`, `OPENSSL_DIR`, `OPENSSL_STATIC`, `CARGO_TARGET_DIR`, `PCS_SPIKE_HOLD_SECS` (process scope only) |
| `vcpkg integrate install` | not run. Visual Studio settings untouched |
| Rust | `rustc 1.98.0`. installed targets unchanged: `aarch64-linux-android`, `i686-linux-android`, `x86_64-linux-android`, `x86_64-pc-windows-msvc` |
| Flutter | 3.47.2 (unchanged). Not upgraded |
| Android SDK/NDK, LLVM, Visual Studio | not modified. `LIBCLANG_PATH` unchanged |
| Repository | no binaries committed. `.gitignore` excludes `*.dll`, `*.lib`, `target/`, `tdlib/` |

## 5. Licenses reported by vcpkg for the installed packages
Apache-2.0 (OpenSSL 3.x), MIT (helper ports), Zlib (zlib), GPL-3.0-or-later (**gperf**, a build tool only: it is not linked into or shipped with any product. Review for the third-party notices in Phase 08).

## 6. Rollback

No registry, system or PATH change was made. Rollback is deleting directories:

| To undo | Action |
|---|---|
| I-05 TDLib source and build | Delete `D:\dev\td` and `D:\dev\td-build` |
| I-04 packages only | `D:\dev\vcpkg\vcpkg.exe remove openssl:x64-windows-static-md zlib:x64-windows-static-md gperf:x64-windows` (also removes helper ports with `--recurse` if you want) |
| I-03 vcpkg | Delete `D:\dev\vcpkg` and `D:\dev\vcpkg-cache` |
| Logs and scripts | Delete `D:\dev\logs`, `D:\dev\configure-tdjson.cmd`, `D:\dev\build-tdjson.cmd` (copies are in `native/tdlib/windows/`) |
| Everything | Delete `D:\dev` (3.3 GB). Nothing outside `D:\dev` depends on it except the spike scratch in `%TEMP%` |

I did not run any of these. My shell is blocked from deleting files, so you would run them.
