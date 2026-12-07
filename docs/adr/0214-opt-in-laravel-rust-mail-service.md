# ADR 0214: Opt-in Laravel for Rust mail service

Status: Proposed.

## Context

The Node mail service runs inside Electron and as a separate process in the
GPUI preview. TypeScript module loading added measurable startup time in the
preview. An encrypted mailbox's first full metadata snapshot is a separate
cost; the status-only bootstrap intentionally does not load that snapshot.

## Decision

Add a standalone, opt-in service in `server-rs/` on the pinned Laravel for
Rust 0.2.0 beta. It listens on IPv4 loopback and serves the desktop
`GET /api/bootstrap` contract. Keep the Node service and both launchers
unchanged. Do not ship or select the new service in desktop packages yet.

Use Laravel routing and application middleware, not its browser session or
CORS defaults. Enforce the existing desktop Host, Origin, per-launch token,
and mutation CSRF rules. The service has no provider, OAuth, or mail mutation
routes.

Require an explicit existing mail directory and the original `MAIL_DATA_KEY`.
Allow Node's raw 32-byte `key` file only when `key.protected` is absent.
Open SQLite read-only and decrypt the existing
base64 AES-256-GCM records without changing the schema, keys, or journal
policy. Never use a framework-generated key to read mail. Read status from
encrypted configuration and launch overrides, without importing legacy
plaintext settings. Keep storage migrations in Node.

Defer `/api/state`: equivalent snapshots require validation of cached
summaries, fallback projection for missing or stale companions, rule evaluation
and a cursor/delta contract. Do not substitute a partial snapshot or serve
stale companions just to measure a faster scan.

## Verification

Use Node-generated disposable profiles to compare HTTP response bytes after
normalizing the independently generated CSRF and draft tokens. Verify desktop
request refusals, database/key absence and invalid keys, and unchanged database
bytes. Compare prebuilt Node and release Rust against the same profile on Linux;
these measurements are for status readiness only, not mail-list readiness,
packaged startup, or live-account performance.
