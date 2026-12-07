# ADR 0225 — Batch desktop catch-up mail at fetch completion

Date 2026-12-07

Status Proposed, pending maintainer review.

## Context

On launch or after time away, cached mail is available before provider sync
finishes. Gmail and IMAP save mail in small batches. Notifying Electron after
each batch makes the list grow a few rows at a time, even though users already
have cached mail to read.

## Decision

- Continue committing provider batches as they arrive, so an interrupted
  fetch does not discard earlier successful work.
- Notify the desktop renderer per changed batch only on a first sync into an
  empty received-mail cache. Otherwise, for each account, notify once for
  committed fetch changes when provider fetching and Inbox reconciliation
  settle, even if fetching fails partway through.
- Publish the fetched rows with their local classification; optional AI
  sorting and sync completion status still refresh separately.

## Consequences

- The desktop renderer can show cached mail immediately without doing a
  reload for each catch-up batch. A first import can still show rows as they
  arrive instead of waiting for a potentially long fetch.
- This changes sync-triggered notifications, not cache reads. An unrelated
  refresh may still read committed rows while a sync is in progress.
