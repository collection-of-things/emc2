# ADR 0202: Explain and correct Inbox decisions

Status: Proposed.

## Context

Inbox tabs combine user rules, correspondent protection, Auto Labels, Gmail
categories and built-in sorting. Users need to see which input won, correct a
single message, and review the scope of applying a rule to cached mail.

## Decision

- Compute the tab and explanation together. Retain that decision in encrypted
  summaries so a Teach rule that depends on the body is explained correctly
  without loading the body. The Inbox and reader both apply the same final
  correspondent protection.
- Keep a tab correction or Auto Label removal on the message. Teaching a
  future sender rule is opt-in, and Auto Label rules can also exclude a
  sender or any other match expressible as a mail search filter.
- Scope priority to each account. Reordering affects existing and future
  routing; the first matching routing label wins. Pausing stops future
  evaluation without removing existing assignments.
- Bulk apply adds only the new assignments in the confirmed, bounded preview.
  A single-use receipt binds the rule order, exact sample and message versions.
  A local run record identifies the assignments added by that run. Undo removes
  those assignments without reverting later message changes or other rules.

## Consequences

Rules, corrections and run records are local to the encrypted profile.
No rule or undo operation archives, deletes, reads or labels mail at the
provider. Existing Inbox autopilot protections and correspondent protection
still apply. Cached bulk apply does not run Inbox autopilot.
