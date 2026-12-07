# ADR 0216: Local message content in the Rust mail service

Status: Proposed.

## Context

[ADR 0215](0215-read-only-rust-mail-state.md) adds mailbox metadata to the
opt-in Rust service. Opening a message requires its local content, and callers
can request the desktop session's CSRF token independently of bootstrap.

## Decision

Provide authenticated `GET /api/csrf` and `GET /api/messages/:id/body` through
the existing desktop middleware. For a body request, require the account ID
and content version from the metadata response. Read and authenticate a
single encrypted record. Return 404 for an absent or wrong-account record
and 409 if the authenticated content has changed. Hash the same stored JSON
bytes used by the summary version. Do not fetch provider content or
attachments, write to the store, or change either desktop launcher.

## Verification

Compare both endpoints with Node on a synthetic profile, including a
percent-encoded message ID and a body containing an unpaired UTF-16 unit.
Check that stale, missing, and wrong-account requests do not return content.
