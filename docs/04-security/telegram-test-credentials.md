# Telegram Test Credentials: Obtaining and Storing (AQ-13)

**Status: decisions recorded (Step 3). You will use a dedicated phone number for the PCS developer account, separate from your personal Telegram account. You personally register the API credentials and inspect `my.telegram.org` for a developer contact route. I do not log in, request OTPs, handle credentials or create sessions on your behalf. No credentials exist yet and nothing has been registered or used.** The decision in section 2 is therefore settled as option B. AQ-13 limits the spike: Telegram test servers and reserved test numbers only. No personal account, no production session, no real personal data. No credential may enter Git or logs.

## 1. What credentials a test-server spike needs

| Credential | Source | Notes |
|---|---|---|
| `api_id` and `api_hash` | Registered at `my.telegram.org` ("API development tools") | **There is no separate test `api_id`.** The same `api_id` works on production and on test servers. [Documentation: test data-center addresses "are available in API development tools panel after api_id was obtained".] |
| Test account phone number | Self-chosen reserved number `99966XYYYY` (X is the data-center number 1 to 3, YYYY random) | Only on test DCs. The login code is the digit X repeated five times. Test accounts are wiped periodically. Anyone can use that simplified authorization, so nothing private belongs in them. [verified from `core.telegram.org/api/auth`] |
| TDLib `database_encryption_key` | Generated locally, random 256-bit | Protects the local TDLib database. Not a Telegram credential. |
| Test-account 2FA password | Self-chosen, if the spike tests 2FA | Test-only value. Never reuse a real password. |

## 2. The unavoidable step that involves a real account
Registering an `api_id` requires logging in to `my.telegram.org` with a **real** Telegram account's phone number. That is not a test account. Facts from the official page:

- Sign up with an official app, then log in at `my.telegram.org`, open "API development tools" and fill out the form.
- Each phone number can have **one** `api_id`.
- Telegram sends important developer notifications to that phone number.
- The same number is where Telegram will send any API Terms breach notices.

I could not confirm whether test-DC numbers can log in to `my.telegram.org` [UNVERIFIED]. Assume they cannot.

### Decision: whose number registers the `api_id`? (decided: option B, a dedicated number)

| Option | Pros | Cons |
|---|---|---|
| A. Your personal number | Simple | Your personal account becomes the owner of record for the app. Notices and any breach processing go there. The account falls under the "observation" of unofficial clients only if it **logs in** with the app, and the spike will not do that. Registering by itself is a website login. |
| B. A dedicated number or SIM for the project | Separates the product from your personal identity and personal chats. Better for a commercial product. | Needs a spare number. Telegram requires a real phone number for sign-up. |
| C. Wait until the compliance questions are answered | No registration yet | Delays the test-server spike |

My recommendation: **B**, because the registering number receives official notices for the life of the product. This is your decision. Your instruction (do not use your personal account) is respected under any option because the spike itself never logs in with a personal account, but option A does put your personal number on the registration.

## 3. Obtaining the credentials (procedure, for you to carry out)
1. Choose the registering number (section 2). Sign in to Telegram with an official app on that number.
2. Open `https://my.telegram.org` and log in.
3. Open "API development tools". Fill in the app title and short name. The title must not contain "Telegram" unless preceded by "Unofficial" (API Terms §2.3). Do not use the Telegram logo (§2.4).
4. Copy `api_id` (integer) and `api_hash` (32 hexadecimal characters). Do not paste them into chat, email, issues, commits or documents.
5. Check the page for any contact address or form for API questions, and tell me what it says (see the correspondence README).

## 4. Storing the credentials (no Git, no logs)

### 4.1 Rules
1. Credentials live **outside the repository**, under `%LOCALAPPDATA%\pcs\secrets\` (not inside `D:\Workspace\Personal Cloud Storage`).
2. They are stored encrypted for your Windows user with DPAPI, using only built-in PowerShell. No new software.
3. The spike reads them into **process-scoped environment variables** at start (`PCS_TG_API_ID`, `PCS_TG_API_HASH`, `PCS_TG_DB_KEY`). They are never written back to disk in plaintext, never printed and never passed on a command line.
4. The repository `.gitignore` already excludes `.env*`, `*api_hash*`, `*api_id*`, `telegram-credentials*`, `secrets/`, `tdlib/`, `*.binlog`, `*.db`. A secret scanner (Gitleaks, in the Phase 01 tool list) and a pre-commit hook will be added later. Until then I run a pattern scan before every commit.
5. Test data directories (TDLib database, files) live under `%LOCALAPPDATA%\pcs\spike\` and are deleted after the spike.

### 4.2 Storing a value with DPAPI (you run this, nothing is echoed)
```powershell
# One time per secret. The value is typed into a masked prompt, never put on the command line.
$dir = Join-Path $env:LOCALAPPDATA 'pcs\secrets'
New-Item -ItemType Directory -Force $dir | Out-Null
$s = Read-Host -AsSecureString 'api_hash'
$s | ConvertFrom-SecureString | Set-Content (Join-Path $dir 'tg-api-hash.dpapi')
```
`ConvertFrom-SecureString` without a key uses DPAPI and the file can be decrypted only by the same Windows user on the same machine. Repeat for `tg-api-id.dpapi`. For the TDLib database key, generate 32 random bytes and store them the same way. The spike harness (when approved) will load them like this:

```powershell
function Get-PcsSecret($name) {
  $f = Join-Path $env:LOCALAPPDATA "pcs\secrets\$name.dpapi"
  $ss = Get-Content $f | ConvertTo-SecureString
  [Runtime.InteropServices.Marshal]::PtrToStringBSTR([Runtime.InteropServices.Marshal]::SecureStringToBSTR($ss))
}
```
Limit of this approach: any process running as your Windows user can decrypt the file. That is acceptable for throwaway test credentials and is not the production design (production uses the OS keystore through `pcs-infra-keystore`).

### 4.3 What must never contain credentials
Git history and the working tree, issue text, ADRs and documentation, logs and traces, crash reports, benchmark output, screenshots, shell history (`Read-Host -AsSecureString` avoids it), and CI variables except as masked secrets in a dedicated secret store (CI is not used for Telegram tests until the gate allows it).

### 4.4 TDLib logging
- Set TDLib's log verbosity low (`setLogVerbosityLevel` at 1 or lower) and write TDLib logs to a file under the spike data directory, not to the console.
- Treat TDLib log files as sensitive. They are deleted after the spike and are never attached to issues or sent anywhere.
- The harness redacts anything matching the `api_hash` pattern or the phone pattern from its own logs. A canary test confirms this.

## 5. Spike rules (when it is later approved to run)
- `use_test_dc = true` in `setTdlibParameters`. A guard in the harness refuses to start if it is false.
- The phone number must match `^99966[1-3][0-9]{4}$`. Any other number aborts the run.
- No real files. Generated random data only.
- 2FA tests use a throwaway password.
- Everything created (channels, files) is on the test DC and is wiped by Telegram periodically. The harness also deletes what it creates.
- The harness never enables auto-login. Each run asks for the test number and the code explicitly.

## 6. Prerequisites before the spike can run
| Prerequisite | State |
|---|---|
| You decide whose number registers the `api_id` | Waiting for you |
| `api_id` and `api_hash` obtained and stored per section 4 | Not done |
| TDLib built (I-03, I-04, I-05 approved and executed, S-03 passed) | Not approved |
| You approve the spike harness design | Not yet written |
