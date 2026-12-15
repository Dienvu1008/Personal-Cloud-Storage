# ADR-0010: Key hierarchy, slots and user-controlled recovery

Status: Proposed (AQ-09)
Locked decisions touched: LD-12 (AES-256-GCM, Argon2id), INV-20, INV-26 (proposed), spec §15

## Context
Requirements: random per-file keys, Argon2id for password-derived keys, a versioned envelope, a documented recovery mechanism, and no silent assumption that Telegram can recover a lost key. You added: the key must not depend exclusively on the Telegram account or on a server controlled by PCS.

## Decision

### Hierarchy
```text
Recovery Key (RK)   256-bit random, shown once, user keeps it offline
Passphrase (opt.)   user-chosen
   │ HKDF-SHA256       │ Argon2id (salt, m, t, p stored in key_bundle)
   ▼                   ▼
KEK_rk              KEK_pass
   └──── each wraps the same ────▶ Master Key (MK), 256-bit random, identified by key_id
                                    │ wraps (AES-256-GCM, AAD = asset_id | asset_version | key_id)
                                    ▼
                                  per-file DEK (256-bit random)
```

- The **MK is also stored in the OS keystore** on each device for daily use, so the user is not asked for the recovery key at every start.
- A **key bundle** holds, for each slot, the MK wrapped by that slot's KEK, plus slot type, KDF parameters, `key_id` and a key-check value. It holds no plaintext key.
- The wrapped DEK sits in each file's envelope header. It stays with the data, so a file plus the MK is enough to decrypt.

### Slots
| Slot | Default | Strength | Remote upload allowed |
|---|---|---|---|
| `RECOVERY_KEY` | Mandatory when encryption is enabled | 256-bit entropy | Only with consent. Safe to store remotely because guessing is infeasible. |
| `PASSPHRASE` | Optional | User dependent | **No** by default. An offline attacker could guess it. Only an explicit opt-in with a strength check. |
| Future: `HARDWARE_KEY`, `SHAMIR_SHARES` | Not in MVP | – | – |

### Recovery key presentation
256 random bits plus a checksum, grouped Base32 text (for example `XXXXX-XXXXX-...`) and a QR code for printing. A BIP-39 word list is an alternative for easier handwriting. **Format pending your preference.** Before the first encrypted upload the user must pass a **confirmation step** that retypes selected groups (INV-26). The app offers: print, save to a file the user places somewhere safe, and copy to a password manager. The app never stores the RK itself after the confirmation.

### Recovery flows
| Scenario | Flow |
|---|---|
| New device, same user | Install, point at a manifest or key bundle, enter RK (or passphrase). The MK is unwrapped and saved in the new device's keystore. |
| Lost device, manifest and key bundle on Telegram | Install, connect the Telegram account (fresh session), find the encrypted manifest and bundle by marker, enter RK. |
| Forgot passphrase, have RK | Unwrap with the RK. Set a new passphrase slot. |
| Lost RK, device still unlocked | Generate a new RK slot (re-wrap the MK from the keystore). Old RK is revoked. |
| Lost RK and lost device keystore | Encrypted files are **unrecoverable**. The UI says this before encryption is enabled and again at the confirmation step. |

### Where bundles live (all optional, any combination)
1. Local export file (user-chosen location), exported together with the manifest.
2. Alongside the manifest on a provider, containing only the `RECOVERY_KEY` slot, with consent.
3. Printed or stored by the user.

None of these is required to be Telegram. The system works with only a local copy and the printed key, so key recovery does not depend on Telegram or a PCS server.

### Parameters (to be set by benchmark)
- Argon2id starting point: `m = 64 MiB`, `t = 3`, `p = 1`, calibrated on the weakest supported device so that unwrap takes about 0.5 to 1 s. The floor never goes below the OWASP minimum guidance [UNVERIFIED value; confirm at implementation]. Parameters are stored per slot so they can increase.
- Algorithms are identified by id in the bundle and the envelope, so they can change with a version bump.

### Rotation and revocation
- **Slot change** (new passphrase, new RK): re-wrap the MK. Files are untouched.
- **MK rotation**: creates a new `key_id`, used for new files. Old files stay under the old MK, which stays available through the bundle. **Re-encryption** of old files is an explicit job that re-uploads them (needed only after a suspected compromise).
- Revoking a slot is local. It cannot revoke a copy of the bundle that has already been copied elsewhere. The UI says so.

## Alternatives considered
| Option | Pros | Cons | Verdict |
|---|---|---|---|
| Passphrase only | Familiar | Forgotten or weak passphrase means loss or exposure. Offline guessing if the bundle leaks. | Rejected as the only slot |
| Recovery key only | Strong | Harder for users to keep | Default |
| Escrow with a PCS server | Easy recovery | Needs a server, a trust relationship, and violates your requirement | Rejected |
| Keys in Telegram | Convenient | Dependent on the Telegram account, and INV-20 | Rejected unless wrapped by an independent secret |
| OS cloud keychain sync (iCloud Keychain, Google) as a convenience | Good UX | Platform specific, not under our control | Allowed later as an additional convenience, not as the recovery mechanism |
| Shamir secret sharing | Resilient | Complex UX | Deferred |
| Derive per-file keys from the MK deterministically (HKDF by asset id) | No wrapped DEK needed | A leaked DEK exposes less, but versioned re-encryption is harder, and deterministic derivation reduces flexibility | Rejected. Random DEKs as in the spec. |

## Consequences
- Positive: user-controlled, offline-capable, no server, rotation of slots is cheap.
- Negative: users must manage a recovery key. The UI must make the stakes clear. A confirmation step adds friction by design.
- Risks: R-07 (key loss). Mitigated by forced confirmation, honest wording and optional redundancy.

## Validation
- Unit and integration: slot add, remove and re-wrap, unwrap with wrong key, bundle tamper, parameter upgrade.
- Fresh-install recovery with each slot type.
- Test that the uploaded bundle never contains a passphrase slot by default and no plaintext key (INV-20).
- Benchmark Argon2id on the lowest-spec Android test device.

## Open questions
- Recovery key encoding (Base32 groups or BIP-39 words).
- Android Keystore behavior when the user changes the lock screen (S-06).
- Linux without a keystore: require the passphrase slot to unlock the MK at start.
