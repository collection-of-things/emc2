# ADR 0213: Pair a phone with the active desktop profile

Status: Proposed implementation, pending verification and independent review.

## Decision

Add opt-in desktop hosting to the existing Phone access Settings section.
Electron still owns the encrypted profile, SQLite connection and mail
service. Add a protected phone-only loopback listener at port 32146; forward
admitted browser requests into the same application and write rules. A port
conflict leaves the desktop service running and prevents phone admission.

Reuse Tailscale Serve ownership checks, expiring route proof, matching-code
approval, user-verified WebAuthn and encrypted browser-token hashes. The phone
listener admits only the verified private HTTPS Host, never desktop tokens
or recovery-password sessions. Only the authenticated desktop renderer can
change the route, issue a QR invitation, approve matching codes or revoke
devices. Keep Google OAuth, local configuration, backups and MCP controls on
the desktop. Preserve standalone web hosting, including its separate profile,
recovery password and headless pairing.

Closing the desktop service closes phone ingress. The configured Serve
mapping and approved devices persist; restart re-verifies that exact route
before accepting trusted browsers. Disabling the route revokes admission
immediately, and failed cleanup leaves ownership pending rather than restoring
admission. Neither route loss nor host restart erases approved device trust.

## Proof

Verify synthetic desktop and phone requests share mail data and draft revision
guards, reject the other listener's credentials, and fail closed on expiry,
shutdown and device removal. Installed desktop, live Tailscale and a native
phone passkey need separate synthetic-profile acceptance.
