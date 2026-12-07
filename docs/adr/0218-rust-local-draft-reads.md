# ADR 0218: Local draft reads in the Rust mail service

Status: Proposed.

## Context

[ADR 0037](0037-encrypted-local-drafts.md) defines the encrypted draft
lifecycle. The read routes recover existing drafts independently of the
state-changing compose and outbox operations.

## Decision

Serve the account-scoped draft list and detail routes through the existing
desktop middleware. Read the account and drafts from one SQLite snapshot.
Sort summaries by descending updated time and then ascending ID, and
return only the summary fields, including Node's 200-UTF-16-unit preview.
Normalize a legacy string recipient to a single-element array in the
response without altering the record. Preserve the draft revision and
uncertain-send marker. Do not add draft mutations or alter the launchers.

## Verification

Compare the routes with Node on synthetic encrypted drafts with legacy
recipients, tied timestamps, a split surrogate at the preview limit,
and an uncertain send. Verify that the list excludes private detail fields
and that detail rejects a draft from another account.
