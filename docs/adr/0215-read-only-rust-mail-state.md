# ADR 0215: Read-only Rust mail state

Status: Proposed.

## Context

[ADR 0214](0214-opt-in-laravel-rust-mail-service.md) established a separate,
opt-in Laravel for Rust status service. The first metadata snapshot is a
separate cost on large mailboxes and must not move onto the bootstrap path.

## Decision

Add `GET /api/state` behind the same authenticated desktop middleware.
Use a separate read-only SQLite connection for the cold scan so bootstrap
can read status during it. Return the status and summaries only if the SQLite
data version remained unchanged across both reads. Validate encrypted
summary companions by format version, source ciphertext digest, rule digest
and message ID. Rebuild missing or stale summaries from authenticated source
records without persisting repairs or returning message bodies. Retain only
the serialized summaries in memory until the SQLite data version changes.

Use a process-local cursor with revision zero. A matching cursor returns an
empty delta. A different process or external SQLite commit invalidates the
generation and requires a full snapshot, as in Node's external-write path.
There are no in-process writers or provider arrival events in this service.

Send identity-encoded JSON. There is no generic response compressor for this
route: Node uses a separate compression dictionary for message data so the
status envelope's CSRF token is not compressed with attacker-influenced text.
Neither default launcher changes.

## Verification

Compare against the Node service using Node-generated synthetic fixtures with
valid, missing, and stale summary companions. Verify cursor behavior, external
commit invalidation, and unchanged database bytes. Separately time a cold
HTTP snapshot with 34,000 synthetic messages.
