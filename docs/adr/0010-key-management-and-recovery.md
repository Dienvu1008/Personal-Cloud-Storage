# ADR-0010: Key hierarchy, slots and user-controlled recovery

Status: Proposed. AQ-09 approved with modification: generate a user-controlled recovery key when client-side encryption is enabled, require explicit confirmation that it was stored safely before recovery counts as configured, and never silently enable encryption for all files or assume the key was backed up. This revision implements that.
Locked decisions touched: LD-12 (AES-256-GCM, Argon2id), INV-20, INV-26, spec §15

## Context
Requirements: random per-file keys, Argon2id for password-derived keys, a versioned envelope, a documented recovery mechanism, no assumption that Telegram can recover a lost key, and (your addition) no dependence only on Telegram or a PCS server.

## Decision

### 1. Encryption is opt-in, scoped, and explicit
- **Encryption is off by default.** Nothing is encrypted until the user turns it on.
- The setting is a **policy per destination**: `encryption_policy ∈ { OFF, ON_FOR_NEW_UPLOADS, PER_UPLOAD_PROMPT }`, stored per `StorageProvider`. There is no global switch that retroactively changes existing objects.
- Enabling it affects **new uploads to that provider only**. Existing objects are not touched. Re-encrypting existing objects is a separate, explicit, resumable job that shows its cost (re-upload) and needs confirmation.
- A user can pick "encrypt this upload" per upload when the policy is `PER_UPLOAD_PROMPT`.
- Turning encryption on never happens as a side effect of any other action, update or import. Changing the policy writes an `audit_events` row.
- The UI shows an "Encrypted" mark on each storage object so the user always sees what is and is not encrypted.

### 2. Recovery configuration state machine
`recovery_state` lives in `key_bundle_meta`. It has four values.

| State | Meaning | Allowed |
|---|---|---|
| `NOT_CONFIGURED` | No master key exists. | Encryption cannot be used. |
| `KEY_GENERATED` | A master key and a recovery key were generated. The recovery key has been shown once. The user has **not** confirmed. | Nothing is encrypted yet. The user may cancel and everything is discarded. |
| `CONFIRMED` | The user passed the confirmation step. | Encryption may be used for new uploads (policy permitting). |
| `NEEDS_ATTENTION` | A recovery-related change needs the user (slot revoked, new recovery key generated and not yet confirmed, a failed periodic check). | Existing encrypted objects remain readable on this device. New encrypted uploads are blocked until the user returns to `CONFIRMED`. |

Confirmation step (INV-26):
1. The recovery key is shown once as grouped text and a QR code, with options to print or save to a file the user chooses. The app does not store the recovery key itself. It stores only a key-check value (a derived verifier) so it can later validate what the user types.
2. The user must tick an explicit statement: "I have stored this key somewhere safe. If I lose it and my devices, my encrypted files cannot be recovered. Telegram cannot recover them."
3. The user must **retype** a random selection of groups of the key (for example groups 2, 5 and 7). The app compares against the verifier. Failure does not advance. Skipping is not offered.
4. Only after step 3 passes does the state move to `CONFIRMED`. Confirming the retype proves the user **can** read the key. It does not prove the key is backed up elsewhere. The wording says "confirmed" and the Security screen says "last confirmed on <date>" so the claim stays honest.
5. Optional later reminders: re-verify the recovery key by retyping it (a "recovery drill"), at a user-chosen interval, which updates `last_verified_at`. An unverified period beyond a threshold shows a notice, never blocks reading.

No upload is encrypted, and no encrypted object is created, while the state is not `CONFIRMED`.

### 3. Hierarchy
```text
Recovery Key (RK)   256-bit random, shown once, user keeps it offline
Passphrase (opt.)   user-chosen
   │ HKDF-SHA256       │ Argon2id (salt, m, t, p stored in the key bundle)
   ▼                   ▼
KEK_rk              KEK_pass
   └──── each wraps the same ────▶ Master Key (MK), 256-bit random, identified by key_id
                                    │ wraps (AES-256-GCM, AAD = asset_id | asset_version | key_id)
                                    ▼
                                  per-file DEK (256-bit random)
```
- The **MK is also stored in the OS keystore** on each device for daily use.
- A **key bundle** holds, per slot, the MK wrapped by that slot's KEK, plus slot type, KDF parameters, `key_id`, and a key-check value. It holds no plaintext key.
- The wrapped DEK sits in each file's envelope header, so a file plus the MK is enough to decrypt.

### 4. Slots
| Slot | Default | Strength | Remote upload |
|---|---|---|---|
| `RECOVERY_KEY` | Created when encryption is first enabled (mandatory) | 256-bit entropy | Only with explicit consent. |
| `PASSPHRASE` | Optional | User dependent | **No** by default. Only with explicit opt-in and a strength check. |
| Future `HARDWARE_KEY`, `SHAMIR_SHARES` | Deferred | | |

### 5. Recovery key presentation
256 random bits plus a checksum, as grouped Base32 text and a QR code. A BIP-39 word list is an alternative that is easier to handwrite. **Format pending your preference.**

### 6. Recovery flows
| Scenario | Flow |
|---|---|
| New device, same user | Provide the manifest or key bundle (file or provider copy), enter the RK or passphrase. The MK is unwrapped and saved in the new device's keystore. |
| Lost device, bundle and manifest on a provider | Reconnect the provider, find the encrypted manifest and bundle by marker, enter the RK. |
| Forgot passphrase, have RK | Unwrap with the RK. Add a new passphrase slot. |
| Lost RK, device still unlocked | Generate a new RK slot from the keystore MK. State becomes `NEEDS_ATTENTION` until the user confirms the new key. The old RK is revoked locally. |
| Lost RK and lost device keystore | Encrypted files are **unrecoverable**. The UI says so when encryption is enabled and again at the confirmation step. |

### 7. Where bundles live (all optional, any combination)
1. Local export file the user places (exported with the manifest).
2. Next to the manifest on a provider, containing only the `RECOVERY_KEY` slot, with consent.
3. Printed or stored by the user.

None is required to be Telegram. With a local copy and the printed key the system works, so recovery depends on neither Telegram nor a PCS server.

### 8. Parameters (to be set by benchmark)
Argon2id starting point: `m = 64 MiB`, `t = 3`, `p = 1`, calibrated on the weakest supported device for about 0.5 to 1 s per unwrap, and never below current OWASP minimum guidance [verify value at implementation]. Parameters are stored per slot so they can increase. Algorithm ids in the bundle and envelope allow future change.

### 9. Rotation and revocation
- **Slot change**: re-wrap the MK. Files are untouched.
- **MK rotation**: new `key_id` for new files. Old files stay under the old MK, which remains in the bundle. Re-encryption is the explicit job in section 1.
- Revoking a slot is local. It cannot revoke copies of an earlier bundle. The UI says so.

## Alternatives considered
| Option | Verdict |
|---|---|
| Passphrase only | Rejected as the only slot. |
| Recovery key only | Default slot. |
| Server escrow | Rejected: violates your requirement. |
| Keys in Telegram unwrapped | Rejected (INV-20). |
| OS cloud keychain sync | Allowed later as a convenience, not as the recovery mechanism. |
| Shamir shares | Deferred. |
| Deterministic per-file keys from the MK | Rejected. Random DEKs as in the spec. |
| Encrypt everything by default | Rejected by you. |

## Consequences
- Positive: user-controlled, offline-capable, no server, no surprise encryption. A clear, testable state machine for recovery readiness.
- Negative: friction at enablement by design. "Confirmed" cannot prove an off-device backup exists.
- Risks: R-07. Mitigated by the confirmation, honest wording and optional drills.

## Validation
- State machine tests for `recovery_state` including interruption between `KEY_GENERATED` and `CONFIRMED` (restart, crash).
- Test: encrypted upload is refused unless `CONFIRMED` (INV-26).
- Test: enabling the policy for provider A does not change objects or policy of provider B.
- Slot add, remove and re-wrap, wrong key, bundle tamper, KDF parameter upgrade.
- Fresh-install recovery with each slot type.
- Test that no passphrase slot or plaintext key leaves the device by default (INV-20).
- Argon2id benchmark on the lowest-spec Android test device.

## Open questions
- Recovery key encoding (Base32 groups or BIP-39 words).
- Recovery drill interval default.
- Android Keystore behavior on lock-screen changes (S-06).
- Linux without a keystore: require the passphrase slot to unlock the MK.
