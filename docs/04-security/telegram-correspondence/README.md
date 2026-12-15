# Telegram Correspondence: Contact-Route Verification (AQ-12, preparation only)

**Nothing has been sent. Nothing will be sent until you approve the final message and the destination.**

## 1. Goal
Find a **verified official** route for third-party client and API policy clarification, and prepare the 10 questions. You asked me not to assume that ordinary user support can make a binding API policy decision.

## 2. Method
I read Telegram's own pages: the API Terms, "Creating your Telegram Application", the Telegram FAQ, the Terms of Service pages and the TDLib page and repository metadata. I also ran a web search for an official policy-contact route. A route counts as **verified** only if an official Telegram page names it for the purpose stated. I cannot see pages behind a login (for example the `my.telegram.org` developer panel), so those are listed as things for you to check.

## 3. Findings

| Route | Source | What the source says it is for | Suitable for API policy questions? | Binding? |
|---|---|---|---|---|
| Developer notices to the phone number that registered the `api_id` | `core.telegram.org/api/obtaining_api_id`: "We will be sending important developer notifications to the phone number that you use in this process" | One-way notifications from Telegram | No (inbound only) | Notices from Telegram are official. They are not a channel for your questions. |
| API Terms §4.1: Telegram "will notify the Telegram account responsible for the app" | `core.telegram.org/api/terms` | Breach notices | No | Official, one-way |
| `recover@telegram.org` | `obtaining_api_id`: for an account banned after using the API, "write to recover@telegram.org explaining what you intend to do with the API" | Unbanning an account | **No.** Wrong purpose. Do not use it for policy questions. | No |
| `abuse@telegram.org`, `dmca@telegram.org`, `security@telegram.org` | Telegram FAQ | Takedowns, copyright, security reports | **No** | No |
| Support form "contact us using this form" | Telegram FAQ, troubleshooting: for registration or login problems | Login support | No | No |
| TDLib GitHub issues (`github.com/tdlib/td`, issues enabled, discussions disabled) | GitHub repository metadata | TDLib bugs and usage | Not for policy. Possibly useful for technical TDLib questions | No |
| Telegram support inside the app (Settings, Ask a Question) | **Not found in the sources I retrieved** | [UNVERIFIED] general user support | Not known | **Not binding** |
| A dedicated address or form for API policy questions | **None found.** The API Terms and `obtaining_api_id` pages name none. | – | – | – |

## 4. Conclusion
**I did not find a verified official route for binding API policy clarification.** The documented channels are one-way notices, unban requests and unrelated reporting addresses. Ordinary support is the only plausible inbound route and should be treated as non-binding.

## 5. Actions for you (I cannot do these; you confirmed you will do the first one personally)
1. After logging in to `my.telegram.org` with the account that will own the `api_id`, open "API development tools" and check whether the page lists a contact address or form for API questions. If it does, tell me the exact text and I will record it here as verified.
2. Decide whether to ask through in-app support as a best-effort, non-binding query, with the understanding in §6.
3. Decide whether to wait for the first official notice from Telegram after registration, which will carry its own reply instructions.

## 6. How I propose to treat answers
| Answer source | Weight |
|---|---|
| Written reply from an address or form that an official Telegram page names for API or developer matters | Strong evidence. Record it under `docs/04-security/telegram-correspondence/received/` with the date and the exact text. |
| Reply from general support | Informational only. Not a basis for gate G-2. |
| No reply | Scenario D in the compliance assessment. You decide on the residual risk. |

The gate decision stays yours either way.

## 7. Files
- [questions-draft.md](questions-draft.md): the final-form message with the 10 questions. **DRAFT, NOT SENT.**
- [../telegram-compliance-assessment.md](../telegram-compliance-assessment.md): the analysis the questions come from.

## 8. Sending checklist (all items needed before anything is sent)
- [ ] You reviewed and approved the final text.
- [ ] You approved the destination (address, form or in-app support).
- [ ] The sender identity is chosen (name, contact email) and contains no secrets.
- [ ] The message contains no `api_hash`, session data or personal Telegram data.
- [ ] A dated record is kept of what was sent and when.
