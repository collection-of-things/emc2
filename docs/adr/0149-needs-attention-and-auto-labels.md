# ADR 0149: Needs attention and Auto Labels

Status: Proposed.

## Context

The Inbox has categories and Teach rules. Users also need one opening view
for mail that likely needs them, a quick way to correct a message's tab, and
named rules that can classify mail across senders.

## Decision

- Open Needs attention by default. It shows unread, important, pinned and
  explicitly promoted Primary mail from the active Inbox. Handled, snoozed,
  archived and sent mail are outside this view. Today remains available for
  tracked work.
- Move to tab stores an account-bound override on one cached message. An
  optional future-only sender rule uses the existing Teach store. The
  message override takes priority, then sender rules, protected mail and
  Auto Label routing.
- An Auto Label belongs to one account and uses either the local search
  matcher or a plain-language choice question sent to the configured Jev
  sorter. AI receives only the sender, subject and up to 220 characters of
  preview. Each label may route its matches to one Inbox tab. The oldest
  matching routing label wins. Known correspondents and protected mail
  remain in Primary under automatic routing.
- Users preview a recent sample before saving. A single-use receipt binds
  the definition and exact sample. Users may apply the label to the
  displayed matches. Future incoming mail is checked at sync. A failed AI
  check retries while the same rule revision is active. Inbox autopilot
  waits for pending Auto Label routing instead of guessing whether to
  handle the message. A filter or prompt edit clears older matches, while
  a name or tab edit retains them.

## Consequences

Tab overrides, Auto Label rules and assignments are local to this encrypted
profile. They are excluded from workspace backup. They do not change the
provider's labels or archive state. Attention is an estimate based on the
local cache and sorting, and the full Inbox stays available.
