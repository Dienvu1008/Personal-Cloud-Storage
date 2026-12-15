# Evidence: TDLib v1.8.71 Windows Build and Technical Validation (S-03, Windows only)

Build record: `native/tdlib/` (`VERSION`, `BUILD-CONFIG.md`, `CHECKSUMS.txt`, `windows/*.cmd`).
Spike source: `spikes/s03-tdjson-load/` (throwaway, no third-party crates).

## What was validated

| # | Check | Result |
|---|---|---|
| 1 | Source is the approved tag, commit `b04fce43724cbbe58646f8a1966bb8fc9c3c2a6d`, tree clean | Pass |
| 2 | CMake finds vcpkg OpenSSL 3.6.5 and zlib 1.3.2 (`x64-windows-static-md`) and gperf 3.3 | Pass (configure log) |
| 3 | `tdjson` target builds with MSVC 19.50 in Release | Pass. 645 steps, about 9 minutes, `tdjson.dll` 32.6 MB |
| 4 | DLL exports the JSON interface (`td_create_client_id`, `td_send`, `td_receive`, `td_execute`) | Pass |
| 5 | OpenSSL and zlib are statically linked. No `libssl` or `libcrypto` DLL dependency | Pass (dumpbin) |
| 6 | A Rust program (std only, `LoadLibraryExW` and `GetProcAddress`) loads the DLL by full path without changing PATH | Pass |
| 7 | `td_execute getOption("version")` returns `1.8.71` | Pass |
| 8 | `td_execute getOption("commit_hash")` returns `b04fce43724cbbe58646f8a1966bb8fc9c3c2a6d` | Pass. Matches the pin exactly |
| 9 | `td_create_client_id` plus `td_send getAuthorizationState` returns `authorizationStateWaitTdlibParameters` with the matching `@extra` | Pass |
| 10 | **No network use**: sampled the process 5 s into the run, **0 TCP connections and 0 UDP endpoints** | Pass |
| 11 | Clean shutdown through `close` reaches `authorizationStateClosed` | Pass (after fixing a bug in my test parser, which looked at the wrong `@type`) |

## What was deliberately not done
- `setTdlibParameters` was never sent. TDLib therefore had no `api_id`, no database directory and no reason to connect. No test server, production server or Telegram account was contacted.
- No login, OTP, session or credential was created or handled.

## Findings and risks

| # | Finding | Consequence |
|---|---|---|
| T-1 | `getOption("version")` and `getOption("commit_hash")` are documented as callable synchronously through `td_execute`, and worked before any client existed. | The pinned-version check (ADR-0004 point 3) can run offline at startup. Use both values. |
| T-2 | The DLL depends on `MSVCP140.dll`, `VCRUNTIME140.dll`, `VCRUNTIME140_1.dll` and the UCRT. | The Windows installer must ship or require the Visual C++ v14 redistributable. |
| T-3 | `td_create_client_id` emits `updateOption` and `updateAuthorizationState` messages before the first response. | The wrapper must correlate by `@extra` and tolerate unrelated updates. |
| T-4 | The 32.6 MB DLL contains OpenSSL. | OpenSSL's license notice is needed in the product's third-party notices. |
| T-5 | One build only. Reproducibility is unverified. | Do a second build from scratch and compare checksums before relying on the pin in CI. |
| T-6 | Android, Linux, macOS and iOS TDLib builds are untested. Android needs OpenSSL built for Android, which is outside the approved installs. | See DF-17. The Android second-priority platform has no TDLib validation yet. |
| T-7 | Upload and download behavior, cross-restart resume, marker search, size-limit discovery, and FLOOD_WAIT behavior (S-04) need a login. | Not attempted. They need credentials you provide and your explicit authorization. |

## Reproduce
`native/tdlib/windows/configure-tdjson.cmd`, then `build-tdjson.cmd`, then `spike-s03-tdjson-load <tdjson.dll> 1.8.71 b04fce43724cbbe58646f8a1966bb8fc9c3c2a6d`.
