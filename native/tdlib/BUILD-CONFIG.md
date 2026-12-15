# TDLib Windows x64 Build Configuration (recorded)

Artifact: `tdjson.dll` (JSON interface), Release, x64. Built once, on this development machine. Throwaway location `D:\dev\td-build`.

## Source
| Item | Value |
|---|---|
| Repository | `https://github.com/tdlib/td` |
| Tag | `v1.8.71` |
| Commit | `b04fce43724cbbe58646f8a1966bb8fc9c3c2a6d` |
| Commit date | 2026-12-01T15:17:06+03:00 |
| `CMakeLists.txt` | `project(TDLib VERSION 1.8.71 ...)` |
| Working tree after build | clean (out-of-source build) |
| License | Boost Software License 1.0 |

## Dependencies (vcpkg tag `2026.10.16`, commit `9eec002df1cd109f8f104cd966a763daf9751489`)
| Package | Triplet | Version |
|---|---|---|
| openssl | x64-windows-static-md | 3.6.5 (port-version 2) |
| zlib | x64-windows-static-md | 1.3.2 (port-version 2) |
| gperf (build tool only) | x64-windows | 3.3 (port-version 1) |
| vcpkg tool | – | 2026-09-26 (`51bf87ca6e9bf3e622d84ff323bd202ab1ca0c0b`) |

`x64-windows-static-md` means static libraries with the dynamic C runtime (`/MD`). OpenSSL and zlib are linked **into** `tdjson.dll`.

## Toolchain
| Item | Value |
|---|---|
| Compiler | MSVC `cl.exe` 19.50.35730 (Visual Studio 2026 18.5, MSVC toolset directory `14.50.35717`) |
| CMake | 4.4.4 |
| Generator | Ninja 1.12.1 (Visual Studio's bundled copy, by full path, not on PATH) |
| Environment | `vcvars64.bat` for the build shell only. No global or user PATH changes. |

## CMake configuration (`windows/configure-tdjson.cmd`)
```text
-G Ninja -DCMAKE_BUILD_TYPE=Release
-DCMAKE_TOOLCHAIN_FILE=D:/dev/vcpkg/scripts/buildsystems/vcpkg.cmake
-DVCPKG_TARGET_TRIPLET=x64-windows-static-md
-DGPERF_EXECUTABLE=D:/dev/vcpkg/installed/x64-windows/tools/gperf/gperf.exe
```
Resulting cache values: `CMAKE_CXX_FLAGS_RELEASE=/MD /O2 /Ob2 /DNDEBUG`, `TD_ENABLE_JNI=OFF`, `TD_ENABLE_LTO=OFF`, `TD_INSTALL_SHARED_LIBRARIES=ON`. PHP is not installed and not needed.

## Build (`windows/build-tdjson.cmd`)
`cmake --build D:\dev\td-build --target tdjson -j 6` (645 steps, about 9 minutes, 12 logical CPUs, 15.8 GB RAM).

## Result
| Item | Value |
|---|---|
| Output | `D:\dev\td-build\tdjson.dll`, 34,143,744 bytes (32.6 MB) |
| SHA-256 | `998142DEC6B97DC9F6A5AD2C07A407FAD7DEFCA476ACE599FDF9F501BA7296FB` |
| Exports | `td_create_client_id`, `td_execute`, `td_send`, `td_receive`, `td_json_client_*`, `td_set_log_*` |
| DLL dependencies (dumpbin) | WS2_32, MSWSOCK, CRYPT32, Normaliz, KERNEL32, USER32, ADVAPI32, **MSVCP140, VCRUNTIME140, VCRUNTIME140_1**, UCRT api-ms-win-crt-* |
| OpenSSL dependency | none as a separate DLL (static) |
| Build directory size | 1,603 MB |

Distribution note: this DLL needs the Microsoft Visual C++ 2015-2022 (v14) redistributable at runtime (or an app-local copy).

## Not verified
- Bit-for-bit reproducibility (one build only).
- Debug build, ARM64 Windows, other platforms.
- TDLib behavior against any Telegram server (no network use at all in this validation).
