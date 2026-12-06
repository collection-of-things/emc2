# ADR 0206 — IMAP folder browsing and moves

Date 2026-12-06

Status Proposed, pending maintainer review.

## Context

IMAP accounts only showed Inbox, the declared Archive and Sent folders. Mail
filed into other provider folders was unreachable, and the only moves were
Inbox, Archive and Trash. Folder names are localized and user-chosen, so a name
cannot identify a role, and the same leaf name can appear under several parents.

## Decision

- List folders per IMAP account with the exact `LIST` path as identity. Roles
  come only from declared special-use flags; ImapFlow's name-based guesses are
  ignored, and a role claimed by more than one folder is left unassigned.
- Browsing a folder is an explicit, bounded, read-only import of its newest 50
  messages into the existing cache as archived mail bound by `mailbox`
  (path, UIDVALIDITY, UID). No new sync loop or folder watcher is added.
- Folders whose role already has a view (Inbox, Archive, Sent, Drafts, Trash,
  Junk, All mail, Flagged, Important) are not browsed here, and only ordinary
  folders plus Inbox are move destinations.
- A move uses `MOVE` (or IMAP4rev2) after verifying UIDVALIDITY and Message-ID,
  never COPY plus delete. Only a confirmed move changes the cache. A move to
  Inbox stores the email under its new Inbox UID, keeping pin, snooze and
  Handled state.
- Favorites are a local renderer preference per account, shown under the
  account in the Accounts group without changing sidebar group order.

## Consequences

Mail in custom folders can be read and refiled without a second client, while
special-use semantics and existing views stay unchanged. Folder contents are a
snapshot from the last browse; changes made elsewhere appear on the next browse.
Servers without `MOVE` cannot move mail from Emc².
