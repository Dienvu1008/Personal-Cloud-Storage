# DRAFT: Questions for Telegram (NOT SENT)

Status: **DRAFT for your review. Not sent. Destination not chosen.** Placeholders in `[BRACKETS]` need your input.

---

**Subject:** Question about API Terms of Service for a personal file-management client using TDLib

Hello,

I am developing a cross-platform desktop and mobile application, working title "Personal Cloud Storage" [CONFIRM NAME, it will not contain the word "Telegram"]. It is a personal file manager. It presents one file explorer over several storage providers. Telegram would be one optional provider. The app would use TDLib, with the user's own Telegram account and a registered `api_id` [CONFIRM whether registered yet], and would store files as documents in a private channel that the user creates or selects. It does not read other chats and does not use Telegram data for AI or machine learning.

We want to follow the Telegram API Terms of Service and need to understand whether this product model is acceptable before building it. We would be grateful for answers to the following questions.

1. **Acceptability.** Is a third-party client whose purpose is personal file storage and file management, using the user's own private channel, an acceptable use of the Telegram API?

2. **Basic features (API Terms §1.3).** Does §1.3 require such a client to provide messaging functionality (for example a chat list, reading and sending messages, calls)? If so, what is the minimum expected?

3. **Visibility in official clients and encryption.** Must files uploaded by the app remain viewable in official Telegram clients? Is it acceptable that the user optionally encrypts files on the device before upload, so that they appear as opaque documents in official clients?

4. **Sponsored messages (§3.3).** Does the sponsored-messages requirement apply to a client that only accesses a private channel owned by the user, with a single member? Must the client call and display sponsored messages there?

5. **Account observation and traffic patterns.** The documentation says accounts using unofficial clients are placed under observation. Do storage-style patterns (bulk uploads, large files, many messages in one channel) risk account restrictions? Are there recommended rate or volume limits beyond obeying FLOOD_WAIT?

6. **Limits.** Are there limits on the number of private channels per account, the number of messages in a channel, or total storage per account that such a client should respect? Is there any documented retention or durability policy for files stored in channels?

7. **Commercial distribution.** If the app is distributed commercially (paid or subscription), do any obligations apply beyond those in §3.2 (disclosing monetization in store descriptions)?

8. **Content licensing.** Does a storage client fall within the "legitimate third-party Telegram Client" exception in the Content Licensing terms? Is local indexing of file names and sizes of the user's own files for search within "ordinary, legitimate, and intended use"?

9. **TDLib license and the `api_id` page.** The `api_id` page asks developers to publish their code to comply with the GNU GPL licenses. Does that apply only to apps derived from Telegram's own GPL-licensed applications, and not to an app that uses TDLib under the Boost Software License?

10. **Communication.** How are changes to the Terms communicated, and what is the process if a breach notice with the 10-day remediation period is received?

Please let us know the correct channel if this is not the right place for these questions. We will keep the answers on file and will not describe them as an endorsement unless Telegram says so in writing.

Thank you,
[NAME]
[ORGANIZATION OR "independent developer"]
[CONTACT EMAIL]
[Telegram username or developer-registration phone, ONLY if you choose to include it]

---

## Review notes (not part of the message)

- Question 3 changes the product materially. If Telegram requires files to stay viewable, encryption becomes a user-chosen exception.
- Questions 2 and 4 are the central policy risks (R-01, R-02).
- Do not add `api_hash`, session data, or personal Telegram data.
- Keep the final sent version and the reply under `docs/04-security/telegram-correspondence/` (without personal data).
