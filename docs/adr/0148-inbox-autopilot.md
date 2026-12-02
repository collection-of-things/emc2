# ADR 0148 — Inbox autopilot for low-value mail

Date 2026-12-02

Status Proposed, pending maintainer review.

## Context

Modern mail clients increasingly triage low-value mail before the user opens
the inbox. Emc² already classifies mail locally or through Jev, routes it into
Inbox tabs and has a reversible local Handled state (ADR 0137), but every
newsletter or promotion still waits for manual handling. Provider-side automatic
archiving or read-marking would be hard to undo and differs across Gmail and
IMAP, while automatic deletion is outside the product's safety constraints.

## Decision

- Add encrypted local Inbox autopilot settings, off by default. When enabled,
  newsletters and promotions are selected by default; social, transactions and
  updates are explicit opt-ins. Primary is never eligible.
- After a subsequent sync classifies newly arrived mail (with Jev when
  configured, otherwise local sorting), autopilot marks eligible mail handled
  with `by: "autopilot"` and a category reason. The first mailbox import is
  never bulk-handled.
- Eligibility is conservative: the message must be received, unread, in the
  Inbox, category `other` and relevance 1. Pinned, already handled, archived,
  sent, primary, security and correspondent mail never qualifies. A sender
  matching any Teach or assistant rule is excluded because that rule is a
  sorting preference, not permission to hide the sender automatically.
- Handling remains local to Emc². Provider read and archive state is unchanged,
  the mail appears in Handled with its reason, and Return to inbox restores it.
  Autopilot-handled mail does not create arrival notifications or automatic
  reply work.

## Consequences

- Users can keep low-value clutter out of the Inbox without giving an agent
  broad mailbox authority or making irreversible provider changes.
- Existing cached mail is untouched when the feature is enabled; only later
  arrivals are affected.
- Correspondent protection is bounded by cached Sent evidence, as in ADR 0137.
- False positives can return from Handled individually, but the feature has no
  per-sender autopilot exception yet; Teach rules already exclude a sender.
- Provider-side auto-read, auto-archive, thread summaries, natural-language
  search, compose rewriting, follow-up prediction and semantic bundles remain
  separate feature decisions.
