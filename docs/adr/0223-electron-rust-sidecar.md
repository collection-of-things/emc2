# ADR 0223: Electron Rust mail sidecar

Status: Accepted

## Decision

Ship the native Rust service outside the Electron archive and serve the unpacked
renderer from IPv4 loopback. Electron still owns the profile lock and credential
handoff. Wait for an authenticated bootstrap before opening the renderer. Use
the sidecar's authenticated, CSRF-protected lifecycle API to hold pending mail,
drain on quit or update, and resume on cancellation. The parent pipe closes the
sidecar after orderly quit or if Electron disappears.

Keep the bundled Node service as an explicit `EMC2_MAIL_SERVICE=node` rollback
on the same encrypted store. Never fall back automatically. Do not change
the browser host, GPUI, signing, or publishing.

## Verification

Use synthetic profiles for the Rust lifecycle tests and the packaged desktop
startup check. Route inventory does not prove MCP tool or desktop event parity.
