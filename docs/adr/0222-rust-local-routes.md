# ADR 0222: Add local routes to the opt-in Rust mail service

- Status: Accepted

## Decision

Keep local metadata and edits in the existing encrypted records. Search
reads mail and drafts in one read-only snapshot and returns result identities
and content versions rather than message bodies. Saved view, contact and
calendar edits check revisions in their write transactions. Work sessions
preserve terminal states and replay protection. Calendar operation reads
omit internal request fields; changes to selected calendars invalidate the
cached windows.

Serve cached attachment bytes only after checking message and attachment
ownership in the same snapshot, with download-only headers. Removing an
account removes its private cached records and attachment chunks in one
transaction and is blocked while its send is submitting.

Workspace and proposal reads use the same snapshot as their source checks.
Conversation membership is account-scoped and keeps provider thread IDs
separate from Message-ID references.

Keep MCP off by default. Use separate bearer credentials and loopback
checks for stateless Streamable HTTP POST with JSON responses, matching the
Node transport mode. Only discovery and account listing are implemented;
the general MCP credential does not grant account access.

Sender logos use a bounded cache. BIMI fetches require HTTPS and a validated
public address. Sorting can use the configured decision provider with mail
summaries; outbound mail behavior is unchanged.

This does not switch Electron or GPUI. Account creation and reconnect,
attachment uploads and remote recovery, provider search, Google Calendar
synchronization and remote writes, workspace mutations and invitation routes, and the
remaining MCP tools still need parity work.

## Verification

Run the Rust compatibility suite with synthetic Node profiles. Cover
boundary checks and persisted state without real accounts or providers.
