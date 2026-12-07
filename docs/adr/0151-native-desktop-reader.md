# ADR 0151: Use a validated model for the GPUI mail reader

Status: proposed, pending maintainer review
Date: 2026-12-03
Related: [ADR 0127](0127-default-images-and-flush-mail-list.md)

## Context

The Windows preview reuses the authenticated Node mail service. Its prototype
parsed a narrow fixture HTML subset in Rust. Maintaining a second sender HTML
parser and privacy matcher would let the two readers diverge.

## Decision

An explicitly requested native body view uses the existing desktop token and
the same message/account/content-version binding as the React body endpoint.
The service parses HTML through the shared allowlist and redacts text across
inline boundaries with the shared privacy matcher. Rust renders the small
native model; it does not receive raw HTML or run sender CSS or active content.
When no supported formatting is available, show the plain text body.

Open only validated HTTP(S) links in the system browser. Request remote images
from the existing authenticated, message-scoped proxy without a referrer, and
decode supported bitmaps within native limits. Hide tiny pixels. Images default
on with a preview-local saved preference. Privacy defaults off and starts
each session with images blocked; a session override still suppresses private
URLs and is never saved.

## Consequences

The Electron, web and phone readers keep their existing response and behavior.
Native formatting does not yet implement CSS layout or embedded attachments.
The isolated 5,000-message Windows harness uses the same native model via the
existing body route, with no change to the benchmark invocation.
