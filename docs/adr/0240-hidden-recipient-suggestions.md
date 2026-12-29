# ADR 0240: Hidden recipient suggestions

Date: 2026-12-29
Status: Proposed
Extends: [ADR 0084](0084-local-contacts.md) and
[ADR 0098](0098-contacts-page-and-imports.md)

## Context

Recipient suggestions can repeat an address the user never wants to pick. The
local service already stores saved contacts and recent recipients in encrypted,
account-scoped records, but deleting the source contact or recent recipient is
not an acceptable hide control: it destroys unrelated address-book data and is
reversed when a later send records the address again.

Issue #258 needs a non-destructive hide that works across saved and recent
sources and across every connected account, without contacting a provider or
expanding backup contents.

## Decision

- Hiding a suggestion writes one encrypted `hiddenSuggestion` record for a
  case-insensitive email address. The record has a UUID key and stores only its
  opaque id, the address and the source account that owned the selected
  suggestion. There is no plaintext address index.
- The owning account is the selected suggestion's source account, which is not
  necessarily the account sending the new message.
- Suppression is global across saved contacts, recent recipients and all
  accounts until the user explicitly restores it or the owning account is
  disconnected. Contact edits and deletion do not remove it. Recent-recipient
  eviction and later sends do not remove it.
- Restoring uses only the hidden record's opaque UUID. Disconnecting the owner
  removes that owner's hidden records in the existing account-removal
  transaction; other accounts' hidden records remain active.
- The hide and restore routes reuse the local mail service, desktop session,
  origin and CSRF protections. They make no provider calls and leave send and
  import behavior unchanged.
- The picker hides without inserting text or changing the composer's draft
  state. Contacts provides the explicit Restore control and privacy mode masks
  or numbers addresses and names.
- Hidden records stay local service data. They do not expand backup contents.

## Consequences

- An address hidden through one account can suppress a different account's
  matching suggestion. This is intentional because the decision is about the
  recipient address, not one source row.
- If the owning account is disconnected, the suppression ends with that
  account's cleanup even when the same address exists elsewhere.
- The encrypted store must scan encrypted hidden values to deduplicate
  case-insensitively because no plaintext index exists. This avoids exposing an
  address index at the cost of decrypting hidden rows during local lookups.
