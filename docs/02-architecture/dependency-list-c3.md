# C-3 Dependency List for M2 (for your approval)

Status: **Proposed. Nothing in section 2 or 3 has been added to the workspace.** Metadata was taken from crates.io on 2026-12-15. Transitive impact and Android compatibility were measured in a scratch project in `%TEMP%` (outside the repository) with `cargo tree` and `cargo check` for `x86_64-pc-windows-msvc` and `cargo ndk -t arm64-v8a check` (API 24, NDK 28.2). Both passed.

Principle: add only what M2 needs, with default features off where possible. Everything else waits for the milestone that uses it.

## 1. Already in the workspace (approved earlier or present since M1)

| Crate | Version | Owning crates | Features | License | Note |
|---|---|---|---|---|---|
| `rusqlite` (+ `libsqlite3-sys`) | 0.44.0 | `pcs-infra-sqlite` only | `bundled`, `backup` | MIT | Approved (ADR-0005) |
| `uuid` | 1.29.3 | domain, ports, sqlite (dev) | `std`, `serde`, **`v7` (see 3.1)** | Apache-2.0 OR MIT | |
| `serde` | 1.0.230 | domain, ports | `derive` | MIT OR Apache-2.0 | |
| `thiserror` | 2.0.21 | domain, ports, sqlite | default | MIT OR Apache-2.0 | |
| `zeroize` | 1.9.2 | domain | default | Apache-2.0 OR MIT | |
| `serde_json` | 1.0.157 | `pcs-domain` (dev), `arch-lint` | default | MIT OR Apache-2.0 | |
| `tempfile` | 3.27.0 | `pcs-infra-sqlite` (dev) | default | MIT OR Apache-2.0 | Tests only |

Currently compiled for Windows: 31 external crates. For Android arm64: 32 (adds `libc`).

## 2. New crates requested for M2

| Crate | Version | Purpose | Owning crate | Features | License | New transitive crates | Windows | Android | Essential for M2? |
|---|---|---|---|---|---|---|---|---|---|
| **`sha2`** | **0.11.3** (MSRV 1.88) | SHA-256 for `plaintext_hash` and `payload_hash` (locked by LD-12), import hashing, verification, trash copy verification | `pcs-infra-localdisk` | `default-features = false` (drops `alloc` and `oid`, not needed) | MIT OR Apache-2.0 | 7: `digest 0.11.3`, `block-buffer 0.12.2`, `crypto-common 0.2.2`, `hybrid-array 0.4.16`, `typenum 1.20.1`, `cpufeatures 0.3.2`, plus `sha2`. `cfg-if` and (Android) `libc` already present | Yes (`cargo check` passed) | Yes (`cargo ndk check` passed) | **Yes.** No hash, no integrity verification |
| **`unicode-normalization`** | **0.1.26** (MSRV 1.36) | NFC for logical names (C-4, approved) | `pcs-domain` | `default-features = false, features = ["std"]` | (MIT OR Apache-2.0) **AND Unicode-3.0** (Unicode data tables) | 2: `tinyvec 1.13.3` (Zlib OR Apache-2.0 OR MIT), plus `unicode-normalization` | Yes | Yes | **Yes.** C-4 requires NFC |

Total added for M2: **9 crates**, all pure Rust. Checked in the downloaded sources: no C or assembly files, no build dependencies. Only `cpufeatures` has a `build.rs` (Rust only, target feature detection). No network access at build time.

Domain impact: `unicode-normalization` becomes a new external dependency of `pcs-domain`. It is pure, deterministic, has no I/O, and is the standard implementation of the Unicode algorithm, so it fits the domain's rules. The `arch-lint` allowlist for `pcs-domain` grows by this one crate.

## 3. Changes to existing dependencies requested for M2

| # | Change | Why | Impact |
|---|---|---|---|
| 3.1 | Remove the `v7` feature from the workspace `uuid` entry. Crates that generate UUIDv7 (the id generator, M3) enable it locally | `v7` pulls `getrandom` into `pcs-domain`, which never generates ids. Reduces the domain's capability surface. M2 tests use deterministic ids from `pcs-testkit` | `getrandom` disappears from the domain's closure until M3 |
| 3.2 | `serde_json` becomes a normal dependency of `pcs-infra-localdisk` | Sidecar and trash `meta.json` files | No new crate (already compiled) |
| 3.3 | `tempfile` becomes a dev dependency of `pcs-infra-localdisk`, `pcs-application` and `pcs-testkit` | Test directories | No new crate |

## 4. Deferred (declared in the workspace, not compiled, not requested now)

| Crate | Version | Milestone | Why deferred |
|---|---|---|---|
| `tracing`, `tracing-subscriber` | 0.1.45, 0.3.24 | M3 | Providers return structured errors. Logging policy and redaction belong to orchestration |
| `hkdf`, `aes-gcm` | 0.13.0, 0.11.1 | M4 | Cryptography |
| `getrandom` (direct) | 0.4.4 | M3/M4 | Id generation, keys, nonces |

I propose removing these from `[workspace.dependencies]` until they are approved, so the workspace manifest lists only approved crates. Your call.

## 5. Not requested (considered and rejected for M2)

| Crate | Reason |
|---|---|
| `tokio`, `async-std`, `smol`, `futures`, `async-trait` | C-1: no runtime in domain, ports or infrastructure. The std library covers futures, wakers and a test `block_on` |
| `walkdir`, `ignore` | `std::fs::read_dir` with an explicit queue is enough and keeps link handling explicit |
| `trash` | C-5 uses a provider-owned trash |
| `notify` | No change watching in M2 |
| `fs2`, `sysinfo` (free space) | Free-space checks use the error from the write itself (`InsufficientSpace`) in M2. A pre-check needs platform APIs (`unsafe`) or a crate; proposed for M6 if needed |
| `blake3` | SHA-256 is locked |

## 6. cargo-deny policy (new, for approval)

**Finding:** `cargo-deny` 0.22.3 is installed, but the repository has **no `deny.toml`**. There were no checks to retain. I propose adding this file with the M2 dependency change:

```toml
[graph]
all-features = false

[licenses]
# Every crate must be available under at least one of these.
allow = ["MIT", "Apache-2.0", "Zlib", "Unicode-3.0", "Unlicense"]
confidence-threshold = 0.9
# PCS crates have no license declared yet (product decision, see below).
private = { ignore = true }

[bans]
multiple-versions = "warn"
wildcards = "deny"
deny = [
  { name = "tokio" }, { name = "async-std" }, { name = "smol" },   # C-1
  { name = "tdlib" }, { name = "tdlib-rs" }, { name = "tdjson" },  # Telegram gate (LD-07)
  { name = "openssl" }, { name = "openssl-sys" },                  # not used; SQLCipher is a separate decision (ADR-0006)
]

[sources]
unknown-registry = "deny"
unknown-git = "deny"
allow-registry = ["https://github.com/rust-lang/crates.io-index"]

[advisories]
# Needs the RustSec advisory database, which cargo-deny downloads as a git clone into ~/.cargo (size not measured).
# Not run until you approve that download.
```

Notes:
- `r-efi` (via `getrandom`, UEFI targets only) offers `MIT OR Apache-2.0 OR LGPL-2.1-or-later`. It is satisfied by MIT and is never compiled for our targets.
- `memchr` is `Unlicense OR MIT`.
- **The PCS crates have no license.** Choosing one (proprietary, or an open-source license) is a product decision for you. Until then the policy ignores private crates, and `publish = false` is set workspace-wide.
- The `advisories` check needs a download of the RustSec database. **I ask separately for approval of that download.** Licenses, bans and sources run offline.

## 7. What I need from you

1. Approve or reject `sha2 0.11.3` and `unicode-normalization 0.1.26` with the features above.
2. Approve or reject changes 3.1 to 3.3.
3. Decide whether to remove the deferred crates from `[workspace.dependencies]` (section 4).
4. Approve the `deny.toml` policy (license allowlist, bans, sources).
5. Approve or defer the RustSec advisory database download.
