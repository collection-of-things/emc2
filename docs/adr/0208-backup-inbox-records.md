# ADR 0208: Restore inbox preferences from encrypted backups

Status: Implemented in source.

## Decision

Extend [ADR 0100](0100-encrypted-workspace-backup.md) with two record kinds:
Auto Label definitions and one-message Inbox tab corrections. A definition
contains its account, ID, revision, name, filter or AI prompt, optional
routing tab and creation time. A correction contains only its mail ID,
account ID, provider message ID and chosen tab. Neither carries cached Auto
Label matches, pending AI work, mail headers, bodies, attachments or credentials.

Keep the authenticated version 1 envelope. An older manifest may omit both
inbox counts if it contains neither kind of record. Authenticate and validate
the entire file, including record identities and declared counts, before any
write. Older apps cannot import backups containing the new records.

## Restore policy

- Require a unique match in both directions between source and target accounts
  by email and provider. For custom IMAP, additionally require the same
  fingerprint of the IMAP host, port and login identity, stored only in the
  encrypted payload. Never use a bare local account ID as a fallback. Unmapped
  inbox records are skipped. Missing mappings for other workspace records
  still block import as before.
- Apply a correction only to one cached message in that account with the
  exact provider message ID, independent of the local row ID. For IMAP, the
  provider ID includes UIDVALIDITY and UID. Skip missing or ambiguous
  matches. Do not guess by subject, sender or other headers, queue a
  missing correction, or write anything to the provider.
- Keep the destination's existing tab override, including an explicit reset
  to sorting rules. A reset is not itself exported as a correction. For Auto
  Labels, an existing ID or case-insensitive name in the matched account
  wins; skip additions over the existing per-account limit. Deleted labels
  and evicted mail are not retained as edit history.
- Restore definitions only: do not run filters or AI, reclassify cached mail,
  sync, send or make provider calls during import. Normal inbox processing can
  use restored definitions for future mail.
- Keep or rebind an Auto Label filter's `account:` terms only when the
  source alias is the rule owner's saved account ID or email address. Skip a
  rule with any unresolved alias, including display names, rather than
  changing what it matches or excludes.

Preview shows the numbers of additions and skips for each kind without
exposing rule text or message details. Import recalculates the same policy
under the write transaction. Existing local records remain intact if
authentication or validation fails.
