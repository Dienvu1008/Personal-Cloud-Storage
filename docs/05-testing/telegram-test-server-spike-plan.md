# Telegram Test-Server Spike Plan (S-04): Prepared, NOT Authorized

**Nothing in this plan has been run, and no login will start until you (1) provide approved test credentials and (2) explicitly authorize that test.** I never log in, request OTPs, handle credentials or create sessions for you (LD-22). The compliance gate stays closed (LD-21). No personal Telegram account, no production session, no real user data.

Related: [telegram-test-credentials.md](../04-security/telegram-test-credentials.md), [ADR-0011](../adr/0011-transfer-state-machine-and-background-execution.md), [ADR-0013](../adr/0013-telegram-storage-layout-and-remote-mapping.md), [TDLib validation](../evidence/step4/tdlib-windows-validation.md).

## 1. Purpose
Answer the technical questions that decide the Telegram adapter design, using Telegram **test data centers** only, with disposable test accounts (`99966XYYYY`) and generated random data. This is feasibility evidence. It is not an approval of the product model.

## 2. Preconditions (all must hold before the first login)
| # | Precondition | State |
|---|---|---|
| P-1 | You registered the `api_id` and `api_hash` with the dedicated developer number, and stored them per the credentials document | Yours to do. Not started. |
| P-2 | You provide the credentials to the harness yourself, through the local DPAPI store. I do not see or handle them. | Not started |
| P-3 | You tell me explicitly: "authorize the S-04 test run" for a named scenario set | Not given |
| P-4 | TDLib v1.8.71 `tdjson.dll` built (done) and loadable (done) | Done |
| P-5 | The harness guards in section 3 are implemented and reviewed by you | Not written |
| P-6 | A throwaway data directory under `%LOCALAPPDATA%\pcs\spike\` is created for the run | Per run |

## 3. Harness guards (to be implemented before any run; each is a test)
1. `use_test_dc` must be `true`. The harness refuses to start otherwise.
2. The phone number must match `^99966[1-3][0-9]{4}$`. Any other number aborts before `setAuthenticationPhoneNumber` is sent.
3. Credentials are read only from the local DPAPI files into process memory. They are never printed, logged, put on a command line, written to the repository or to the TDLib log.
4. TDLib logging is `setLogVerbosityLevel(1)` and writes to a file in the spike directory, deleted after the run.
5. A canary test: the harness logs are scanned for the `api_hash`, the phone number and the login code, and the run fails if found.
6. No auto-login, no stored session reuse across runs unless you authorize it. Each run starts from an empty directory and ends with `logOut` and `destroy`.
7. All payloads are generated random bytes. No real files are uploaded.
8. The login code (always `XXXXX` for the test DC, X repeated five times) and any test 2FA password are supplied interactively by you, never hard-coded.
9. A hard stop on `authorizationStateWaitPremiumPurchase`, `authorizationStateWaitEmailAddress`, `authorizationStateWaitEmailCode` and `authorizationStateWaitOtherDeviceConfirmation`: the harness aborts and reports. It does not try to satisfy them.
10. A run budget: maximum files, bytes and duration per run, to avoid anything resembling flooding (R-03).

## 4. Authentication sequence (from `td_api.tl` v1.8.71)
```text
getAuthorizationState                  -> authorizationStateWaitTdlibParameters   (verified offline, no network)
setTdlibParameters { use_test_dc:true, database_directory, files_directory, database_encryption_key (random, base64),
                     use_file_database, use_chat_info_database, use_message_database, use_secret_chats:false,
                     api_id, api_hash, system_language_code, device_model, system_version, application_version }
                                       -> authorizationStateWaitPhoneNumber       (first network contact: test DC)
setAuthenticationPhoneNumber { 99966XYYYY }
                                       -> authorizationStateWaitCode
checkAuthenticationCode { XXXXX }
                                       -> authorizationStateWaitRegistration  (new test account)  -> registerUser { names }
                                       or authorizationStateWaitPassword      (if 2FA tested)     -> checkAuthenticationPassword
                                       -> authorizationStateReady
getMe, then scenarios, then logOut, then close
```
`setTdlibParameters` is the first request that gives TDLib an `api_id` and lets it connect. It is the point where a human-authorized run begins.

## 5. Scenario set (what each answers)

| ID | Scenario | Question answered | Informs |
|---|---|---|---|
| T-01 | Authentication state machine including registration and 2FA, wrong code, flood on repeated tries | Can the wrapper drive the auth flow and map errors? | Adapter auth code, error classes |
| T-02 | Create a private channel, select an existing one | Channel creation permissions and ids | ADR-0013 |
| T-03 | Upload a 1 MB, 100 MB and 1 GB random file as a document with a caption marker | Behavior, progress updates, time, content unchanged after download | ADR-0013, ADR-0008 |
| T-04 | Download the same file, compare SHA-256, resume after cancel | Partial download and resume | Download safety (INV-09) |
| T-05 | Kill the process mid-upload, restart, search by marker | Cross-restart resume (AS-02), marker reliability (AS-03), duplicates | ADR-0011 reconcile |
| T-06 | Find the runtime upload-size limit (`getApplicationConfig`, options, account state) and upload just over it | Source of the limit (LD-09) | ADR-0008 |
| T-07 | Page `getChatHistory` over a few hundred messages, kill and resume paging | Initial indexing | ADR-0016 |
| T-08 | Delete a message, see the update, run a range reconcile | Deletion detection | ADR-0016 |
| T-09 | Clear TDLib's file cache and re-resolve a file from chat id and message id | Locator re-resolution | ADR-0013 |
| T-10 | Observe FLOOD_WAIT behavior at conservative rates (never provoked on purpose) | Rate-limit mapping | R-03 |
| T-11 | Cancel an in-flight upload (`cancelPreliminaryUploadFile`) and inspect the outcome | Whether suspension can avoid `IN_FLIGHT` | ADR-0011 |
| T-12 | Disk-use cost of an encrypted upload (ciphertext temp file) and an `inputFileGenerated` test | F-13 | ADR-0004 |
| T-13 | Send as document and confirm no transformation of an image-like file | Document vs photo handling | ADR-0013 |

## 6. Outputs
A report under `docs/evidence/step5/` (or the next step number) with scenario results, timings, TDLib versions, and an answer to each open question in ADR-0004, ADR-0008, ADR-0011, ADR-0013 and ADR-0016. No credentials, phone numbers, codes or session data appear in it.

## 7. What this spike cannot tell us
It cannot decide policy compliance. Test data centers may differ from production in limits and behavior. Test accounts are wiped. Results do not authorize any production Telegram use.

## 8. Cleanup after each run
Call `logOut` and `destroy`, then remove the spike directory (you run the deletion, since my shell cannot delete). Revoke nothing else: test accounts are disposable.
