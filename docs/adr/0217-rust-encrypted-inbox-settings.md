# ADR 0217: Encrypted Inbox settings in the Rust mail service

Status: Proposed.

## Context

The standalone Rust service can read the existing profile. Settings are
the first writes that do not depend on provider operations or the outbox.

## Decision

Serve `GET` and `PUT /api/inbox-autopilot` behind the existing desktop
middleware. Validate the same choices as Node and do not apply the setting
to messages yet. Open the status and mailbox connections read-only. Open a
separate write connection for the settings transaction only, without
creating a database, schema or key. Use a fresh
AES-256-GCM nonce and the existing Node record format. Commit the setting
with SQLite full synchronization. A failed write is never reported as
saved. Preserve the unrelated draft token and mailbox cursor when the
settings commit is the only change observed by the status reader.

## Verification

Use a synthetic profile to compare defaults, rejected inputs and saved
responses with Node. Verify the CSRF check, unchanged draft token and mail
cursor, and settings round-tripped across service restarts. Verify that
both read connections reject writes and that an unrelated commit still
invalidates the affected cache.
