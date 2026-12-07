# ADR 0224: Add scoped MCP tools and desktop events to the Rust mail service

- Status: Accepted

## Decision

Keep MCP off by default. Match Node's stateless Streamable HTTP transport,
tool inventory and account-scoped grants. The legacy bearer grants discovery
but no account access. Recheck grants in the same transaction as the tool's
reads or writes. Approving a reply only saves a draft, as in ADR 0053.

Publish mail changes, unread arrivals and Google connection results on an
authenticated loopback desktop event stream. Route notification and reply
automation input through the same unread, unhandled arrival filter. The
initial import does not emit arrivals. Keep a bounded arrival history for the
renderer to reconcile with its status polls.
