# ADR 0217: Encrypted Inbox settings in the Rust mail service

Status: Proposed.

## Context

The standalone Rust service can read the existing profile. Settings are
the first writes that do not depend on provider operations or the outbox.

## Decision

Serve `GET` and `PUT /api/inbox-autopilot` behind the existing desktop
middleware. Validate the same choices as Node and do not apply the setting
to messages yet. Open the existing database without creating a database,
schema or key, and fall back to read-only opening where necessary. Use a fresh
AES-256-GCM nonce and the existing Node record format. Commit the setting
with SQLite full synchronization. A failed write is never reported as
saved. Use the status connection for this write so the unrelated draft
token and mailbox cursor are not invalidated by it.

## Verification

Use a synthetic profile to compare defaults, rejected inputs and saved
responses with Node. Verify the CSRF check, unchanged draft token and mail
cursor, and settings round-tripped across service restarts.
