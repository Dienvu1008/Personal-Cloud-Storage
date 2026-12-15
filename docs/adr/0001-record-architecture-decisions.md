# ADR-0001: Record architecture decisions and decision states

Status: Proposed
Locked decisions touched: LD-06 (rule: significant decisions need rationale), spec §23 Step 3

## Context
The spec requires an ADR for every significant architectural decision with rationale, alternatives, consequences and status. You also asked for a clear split between Locked and Proposed decisions.

## Decision
- ADRs live in `docs/adr/` and are numbered. Each has a status: `Proposed`, `Accepted`, `Rejected`, `Superseded`.
- `docs/00-governance/decision-register.md` lists Locked decisions (LD-xx), Proposed decisions (PD-xx) and approval questions (AQ-xx).
- Only the owner can move a decision to Accepted. A Locked decision can change only through a new ADR that the owner approves explicitly.
- An ADR is required when a choice affects: the domain model, a public boundary (FFI, provider contract), a security property, a persistent format (database schema, manifest, envelope), a dependency with native code, a platform strategy, or an invariant.

## Alternatives considered
- Wiki or issue tracker: not versioned with the code.
- A single decisions file: gets long, hard to supersede.

## Consequences
Small overhead per decision. Clear history. Decisions are reviewable in Git.

## Validation
A review checklist item in the definition of done: "ADR created or updated if a trigger applies."

## Open questions
None.
