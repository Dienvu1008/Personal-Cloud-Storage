# Telegram Compliance Assessment (Mandatory Feasibility Gate)

**Status: gate open. The Telegram provider is not approved for production.** This document is a desk review of public texts. It is not legal advice and it is not an approval from Telegram. Technical compatibility is not policy approval.

Labels: **[DOC]** documented in an official source and quoted or closely paraphrased. **[INT]** my interpretation. **[OPEN]** unresolved, needs Telegram's answer.

## 1. Sources (all retrieved during this review)

| Source | URL |
|---|---|
| Telegram API Terms of Service | `core.telegram.org/api/terms` |
| Creating your Telegram Application (api_id) | `core.telegram.org/api/obtaining_api_id` |
| Terms of Service | `telegram.org/tos` |
| Terms of Service for Content Licensing | `telegram.org/tos/content-licensing` |
| Security Guidelines for Client Developers | `core.telegram.org/mtproto/security_guidelines` |
| Sponsored messages | `core.telegram.org/api/sponsored-messages` |
| Login and test accounts | `core.telegram.org/api/auth` |
| Uploading and downloading files | `core.telegram.org/api/files` |
| TDLib page, repository README, `td_api.tl` | `core.telegram.org/tdlib`, `github.com/tdlib/td` |

Dates: the pages carry no revision date. The API Terms say Telegram "reserve[s] the right to expand these terms" and will inform developers by an in-app notification to the accounts connected to the app. The review must be repeated before release (Phase 08).

## 2. What TDLib can technically do [DOC]

| Need | TDLib support | Evidence |
|---|---|---|
| Authenticate a user account | Authorization state machine (`getAuthorizationState`, `setTdlibParameters`, then phone, code, 2FA) | `td_api.tl` |
| Create or use a private channel | `createNewSupergroupChat(is_channel=true)`, chat lookup | `td_api.tl` |
| Upload as a message attachment | `sendMessage` with local file content, `preliminaryUploadFile`, `cancelPreliminaryUploadFile` | `td_api.tl` |
| Download, partial download | `downloadFile(offset, limit, synchronous)`, `getFileDownloadedPrefixSize`, `cancelDownloadFile` | `td_api.tl` |
| Page through history | `getChatHistory`, `searchChatMessages` | `td_api.tl` |
| Delete messages | `deleteMessages` | `td_api.tl` |
| Updates | Ordered update stream ("TDLib guarantees that all updates will be delivered in the right order") | TDLib page |
| Local encryption | `database_encryption_key` | `td_api.tl`, README |
| Sponsored messages | `getChatSponsoredMessages`. `supergroupFullInfo.can_have_sponsored_messages` ("only available to the owner of the chat") | `td_api.tl` |
| Cross-platform | Android, iOS, Windows, macOS, Linux and others | README |
| License | Boost Software License | README |

[OPEN] The authoritative runtime source for the current upload size limit through TDLib. The MTProto documentation names `upload_max_fileparts_default` and `upload_max_fileparts_premium` app-config fields and a maximum part size of 512 KB. `getApplicationConfig` returns JSON and may expose them. Telegram's Terms of Service mention "2 GB file uploads" for the free tier and larger documents for Premium. These numbers are informational. The product must read the limit at runtime (LD-09, rule 11). Resolved by spike S-04.

## 3. Clause review of the API Terms [DOC] with PCS analysis [INT]

| § | Documented text (short) | Applies to PCS? | Analysis | Status |
|---|---|---|---|---|
| Intro | Developers may use the API "to create Telegram-like messaging applications". All third-party **client apps** must comply. | Yes, PCS would be a third-party client. | The text frames the API as being for messaging-like clients. Whether a storage manager is in scope is the central question. | [OPEN] |
| 1.1 | Guard users' privacy "with utmost care". Comply with Security Guidelines. | Yes | TDLib implements the MTProto validations listed in the Security Guidelines. PCS must not weaken them and must use TDLib's crypto. | [INT] Compatible |
| 1.2 | Adding new features is allowed if they do not violate the Terms. | Yes | Storage features are an addition, if 1.3 and 1.4 hold. | [INT] |
| 1.3 | "you must make sure that all the basic features of the main Telegram apps function correctly and in an expected way both in your app and when users of your app communicate with other Telegram users." Also forbids forcing users of other clients to download your app to view messages and content sent using your app. | Yes | **Highest risk.** Reading A: this requires a client to provide messaging features (chats, send, receive). A storage-only UI would not. Reading B: it constrains how your app interacts with others and what it must not break (message formats, visibility). A storage UI that exposes no messaging breaks nothing. Under either reading, PCS in **encrypted mode** writes opaque payloads. The user's own private channel is the only place they appear, so no other user is forced to install PCS. Whether the user's own official apps showing opaque files is acceptable is not addressed. | [OPEN] |
| 1.4 | Forbids interfering with basic functionality, including "making actions on behalf of the user without the user's knowledge and consent". Examples listed: preventing self-destruct, ghost mode, typing status. | Yes | PCS acts on the user's account: it creates a channel, uploads, deletes messages. Each must be explicit and consented to in the UI. No background action without the user's setup and an always-visible activity log. PCS does none of the listed examples. | [INT] Compatible if consent is explicit |
| 1.5 | No use of Telegram data "to train, fine-tune or otherwise engage in the development, enhancement or deployment of artificial intelligence, machine learning models". | Yes | PCS has no AI features (LD-10). Any future AI feature must exclude Telegram-sourced content. FTS metadata indexing is local search, not ML. | [INT] Compatible. Confirm FTS indexing is not "indexing" in the sense of the Content Licensing terms. |
| 2.1 | Obtain your own `api_id`. | Yes | One `api_id` per phone number. Process in the platform matrix §5. | [DOC] Required |
| 2.2 | Users must be aware the app uses the Telegram API and is part of the Telegram ecosystem. This "must be featured prominently in the app's description in the app stores and in the in-app intro". | Yes | Requirement for store listings and first-run screen. | [DOC] Required |
| 2.3 | App title must not include "Telegram", unless preceded by "Unofficial". | Yes | The product name "Personal Cloud Storage" is fine. Do not name features or the app "Telegram Drive" and similar. | [DOC] Required |
| 2.4 | No official Telegram logo. | Yes | Use a neutral icon for the provider. | [DOC] Required |
| 3.1 | Monetization allowed. | If commercial | Allowed. | [DOC] |
| 3.2 | All monetization methods must be listed in all app store descriptions. | If commercial | Store-listing duty. | [DOC] Required |
| 3.3 | "If your app allows accessing content from Telegram channels, you must include support for official sponsored messages in Telegram channels and may not interfere with this functionality." | Probably | PCS reads a channel's messages and shows them as files. The sponsored-messages page says `messages.getSponsoredMessages` "must be called" "each time the user opens a channel". TDLib exposes `getChatSponsoredMessages`. A private channel with one member is very unlikely to receive ads: the Premium terms describe ads in channels "that have over 1000 subscribers". Whether the call and display are still required is unclear. `can_have_sponsored_messages` is available to the owner and can tell the app whether the channel is eligible. | [OPEN] |
| 4.1, 4.2 | Telegram notifies the account responsible. If not fixed in **10 days**, API access is discontinued and app stores are contacted about removal. | Yes | Compliance failure after launch has a short remediation window. | [DOC] Operational risk |
| Closing | Terms may be expanded. Developers are informed by in-app notification. | Yes | Monitor. Re-review at each release. | [DOC] |

## 4. Other documented obligations and warnings

| Source | Statement [DOC] | Consequence for PCS |
|---|---|---|
| `obtaining_api_id` | "all API client libraries are strictly monitored to prevent abuse". Flooding, spamming, faking counters leads to a permanent ban. | Obey FLOOD_WAIT. Low concurrency. No bulk behavior that looks like flooding. |
| `obtaining_api_id` | "all accounts that log in using unofficial Telegram API clients are automatically put under observation" | Account-ban risk is a user-facing risk. Disclose it. Recommend a dedicated account. Contact for unban: `recover@telegram.org` (explain intended API use). |
| `obtaining_api_id` | The sample `api_id` shipped with open-source apps is for testing and gives `API_ID_PUBLISHED_FLOOD`. | Must use a registered `api_id`. |
| `obtaining_api_id` | "publish your code as well in order to comply with the GNU GPL licenses" | Applies to using Telegram's GPL-licensed app source. TDLib is Boost-licensed, so [INT] this clause does not oblige PCS to be open source. Confirm in question Q-9. |
| Content Licensing | Access to user content for any purpose other than "ordinary, legitimate, and intended use" is prohibited. A "limited exception" permits data needed to operate a "legitimate third-party Telegram Client" that complies with all Telegram terms. The licence is "retractable". | The legitimacy of PCS as a "Telegram Client" is the same open question as §1.3. The licence can be withdrawn. |
| Content Licensing | No scraping, indexing, aggregation or use to train or validate AI/ML. | No AI. Local metadata search of the user's own files is [INT] ordinary use. |
| `telegram.org/tos` | Basic ToS prohibits spam, scams, violence promotion, illegal content and illegal activity. The page also states Telegram offers "unlimited cloud storage, 2 GB file uploads". | No clause I found prohibits an individual from storing personal files in their own private channel. The "unlimited cloud storage" sentence is a feature statement. I found no documented retention or durability guarantee. PCS must not describe Telegram as a guaranteed backup (FR-REC-04). |
| `security_guidelines` | "All Telegram clients are required to comply." | Satisfied by using TDLib unmodified. Do not implement MTProto by hand (LD-03). |

## 5. Answers to the five questions you asked

### 5.1 TDLib's technical capabilities
Sufficient for the provider: authentication, private channel creation, upload and download of files as messages, history paging, search, deletion and ordered updates. Unproven here: cross-restart upload resume, marker search reliability, the runtime size-limit source, and Android and iOS builds. These are spikes S-03 and S-04. [DOC for the API surface, OPEN for behavior.]

### 5.2 API Terms and third-party client requirements
Clause-by-clause analysis is in §3. The enforceable duties that clearly apply: own `api_id`, disclosure in store description and in-app intro, no "Telegram" in the title, no Telegram logo, monetization disclosure, privacy and security guidelines, consent for actions on the user's behalf, no AI use. A 10-day remediation clock applies after notice.

### 5.3 Is a specialized personal file-management application permitted?
**Not established.** The Terms never say a client must be a messenger, and the ToS contain no prohibition on personal storage. But the Terms are written for "Telegram-like messaging applications" and §1.3 demands that "all the basic features of the main Telegram apps function correctly" in your app. The sentence has two plausible readings (§3, §1.3). I cannot resolve this from public text. Telegram must answer. [OPEN]

### 5.4 Does commercial distribution change obligations?
Documented additions are §3.1 (allowed) and §3.2 (list every monetization method in all store descriptions). App-store removal is the stated consequence of unresolved violations (§4.2). The Content Licensing licence for client access is "retractable", and commercial dependence on a revocable licence is a business risk. Whether Telegram treats a paid storage product differently is [OPEN]. Spec: "Obtain clarification from Telegram before treating this provider model as approved for commercial distribution."

### 5.5 Must basic messaging functionality remain accessible?
**[OPEN], and the cautious reading is "yes, possibly".** §1.3 can be read to require that the basic features of the main apps work in the third-party app. If so, PCS would need to be a fuller client, or Telegram would need to grant an exception. This would change the product materially. See the options in §7.

## 6. What is and is not decided

| Question | Answer now |
|---|---|
| May PCS read and write a user's own private channel through TDLib technically? | Yes, per documentation. |
| Is that a Terms-compliant product? | Unknown. |
| Does PCS violate the Terms today? | No code exists. Design intent: explicit consent, disclosure, no AI, no logo, no "Telegram" in the title. |
| Safe to build the Telegram adapter now? | Spikes on test DCs only. No production adapter. |

## 7. Scenarios and design response

| Scenario | Telegram answer | Consequence |
|---|---|---|
| A. Approved as is | Storage-only client is acceptable | Proceed to Phase 03 with the §9 checklist. Keep Telegram behind the feature flag. |
| B. Approved with conditions | For example: must support sponsored messages, must show a minimal chat view, or must keep unencrypted files visible in official apps | Add the conditions as requirements. Re-plan Phase 03. Possibly make "unencrypted, visible in Telegram" the default mode and encryption an opt-in. |
| C. Not approved | A storage-only client is not allowed | The Telegram provider is dropped or limited to personal, non-distributed use [INT: even personal use must comply]. Ship Local Disk and the first alternative provider. The domain model needs no change, which is the purpose of P-01. |
| D. No answer | Telegram does not reply | The owner decides on the residual risk. Recommended default is "do not ship Telegram commercially". Personal-use builds are a separate decision. |

## 8. Questions to submit to Telegram (AQ-12: prepared, not sent)

Contact route: **no verified official route for binding API policy answers was found.** The documented routes are one-way developer notices, `recover@telegram.org` (account bans only) and unrelated reporting addresses. Details and your action items: [telegram-correspondence/README.md](telegram-correspondence/README.md). The final-form message is in [telegram-correspondence/questions-draft.md](telegram-correspondence/questions-draft.md) and is **DRAFT, NOT SENT** (AQ-12: preparation only).

| # | Question |
|---|---|
| Q-1 | Is a third-party client whose purpose is personal file storage and file management, using the user's own private channel, an acceptable use of the Telegram API? |
| Q-2 | Does API Terms §1.3 require such a client to implement messaging functionality (chat list, reading and sending messages, calls)? If yes, what is the minimum? |
| Q-3 | If the client is allowed, do uploaded files need to remain viewable and usable in official Telegram clients? Is it acceptable for the user to choose client-side encryption so that files appear as opaque documents in official clients? |
| Q-4 | Does §3.3 (sponsored messages) apply to a client that only reads the user's own private channel with one member? Must `getChatSponsoredMessages` be called and shown? |
| Q-5 | Does the "observation" of accounts using unofficial clients restrict storage-style traffic patterns (bulk uploads, large files, many messages)? Are there recommended rate limits? |
| Q-6 | Are there limits on the number of private channels, messages per channel, or total storage per account that a storage client should respect? Is there any documented retention policy for files in channels? |
| Q-7 | Does commercial distribution (paid app, subscription) change any obligation beyond §3.2? |
| Q-8 | Is the "limited exception" in the Content Licensing terms for "legitimate third-party Telegram Clients" satisfied by a storage client? Does local metadata indexing (filenames, sizes) of the user's own files fall inside "ordinary, legitimate, and intended use"? |
| Q-9 | Confirm that TDLib's Boost license means no GPL obligation on PCS, and that the GPL remark on the `api_id` page refers only to Telegram's own open-source apps. |
| Q-10 | How are changes to the Terms communicated, and what is the process when a 10-day notice is received? |

Keep a dated record of questions and answers under `docs/04-security/telegram-correspondence/` (without personal data).

## 9. Compliance checklist if the gate is passed

1. Registered `api_id` for each distribution, not the sample.
2. Store listing and first-run screen state that the app uses the Telegram API and is part of the Telegram ecosystem.
3. Title and icons: no "Telegram", no Telegram logo.
4. Monetization methods listed in every store description.
5. Explicit user consent for: login, channel creation or selection, each class of background action. An activity log is always visible.
6. No AI or ML on Telegram-sourced data.
7. Sponsored-message handling as Telegram requires (Q-4).
8. FLOOD_WAIT obeyed. Concurrency conservative.
9. TDLib unmodified, current, pinned.
10. Re-read the Terms before every release and record the check.
11. A process to meet the 10-day remediation window: owner contact registered with Telegram, a kill switch (`compliance_approved` runtime flag) that disables the provider by remote-free means (a shipped update) and keeps local data accessible.

## 10. Gate review record

| Item | State |
|---|---|
| Desk review of public texts | Done (this document) |
| Questions prepared | Done (draft). **Not sent.** You must approve the final text and the destination |
| Verified official route | **None found** (see telegram-correspondence/README.md) |
| Telegram's written answer | None |
| Owner decision | Pending |
| Gate G-2 | **Closed** |
