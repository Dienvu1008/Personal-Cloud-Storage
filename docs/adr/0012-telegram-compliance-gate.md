# ADR-0012: Telegram compliance gate procedure

Status: Proposed
Locked decisions touched: LD-07 (gate), LD-04, spec §4 (compliance gate), Phase 00 exit gate

## Context
API Terms §1.3 requires basic Telegram functionality to work correctly in third-party clients. Whether a storage-only client satisfies this is unresolved (see the compliance assessment). The spec forbids treating the Telegram provider as approved for commercial distribution without clarification, and the gate blocks the production adapter.

## Decision
1. **Gate G-2** is closed until all of the following are recorded in `docs/04-security/telegram-compliance-assessment.md` §10:
   a. The desk review is complete (done).
   b. The owner decides whether to send the questions in §8 and through which channel (AQ-12).
   c. Telegram's answer is recorded (or "no answer" with the owner's explicit risk decision).
   d. The owner approves one scenario from §7 (A to D).
2. **What is allowed while the gate is closed**: reading documentation, building TDLib, and spikes on **Telegram test data centers** with reserved test numbers (no real accounts, no real data). The spikes live in `spikes/` and are not production code.
3. **What is blocked**: the production `pcs-infra-telegram` implementation, any use of a real Telegram account, any release or distribution build containing the Telegram provider.
4. **Technical enforcement**:
   - `pcs-infra-telegram` is compiled only with the Cargo feature `telegram` (INV-29). CI release builds fail if the feature is on and `docs/.../compliance-approved` is not committed by the owner.
   - A runtime flag `compliance_approved` gates provider activation. Without it, the provider is hidden.
5. **Product design that keeps the gate cheap**: Telegram is one provider among others. Local Disk works without it. The domain has no Telegram types (INV-01). If scenario C or D applies, no domain change is needed.
6. **Re-check**: at the start of Phase 03, at the release readiness review in Phase 08, and whenever Telegram's terms change.
7. **Kill switch**: the ability to disable the provider in an update while keeping local data accessible, to meet the 10-day remediation window in API Terms §4.2.

## Alternatives considered
- Build the production adapter first and ask later: risks wasted work and a breach.
- Skip Telegram: possible, and scenario C leads here. The gate keeps the option open.
- Self-assess as compliant: the spec explicitly asks for clarification.

## Consequences
- Positive: no policy risk from development work. Clear criteria.
- Negative: Phase 03 may wait on a third party. Mitigated by building the provider-independent system first.
- Risk: Telegram may not reply (scenario D).

## Validation
The gate state is part of every phase report. CI enforces the feature gate.

## Open questions
The channel for policy questions (not documented in the sources I retrieved).
