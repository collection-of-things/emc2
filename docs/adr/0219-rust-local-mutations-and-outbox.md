# ADR 0219: Rust local mutations and durable outbox

- Status: Accepted

## Decision

Use the existing encrypted records and short-lived SQLite writers for draft
mutations, local pin, handle and snooze actions, and the outbox. Draft revision,
attachment identity, and outbox locks are checked in the write transaction.
Local undo is tied to the message version and lasts for the service process.

Keep the exact draft and send payload with the outbox record. Commit
`submitting` before calling a delivery provider. Recover pending mail for
review and interrupted submissions as unknown. A successful delivery with a
Sent-copy warning is still sent and is not retried. The authenticated drain
endpoint holds pending entries and waits for active work; resuming does not
clear review flags.

The launcher remains unchanged. The opt-in binary does not dispatch messages
or perform provider actions without a provider adapter. Provider layers own
delivery, remote folder operations, and online detection.

## Verification

The bounded Rust suite uses synthetic Node profiles to check draft mutations,
local undo, and encrypted outbox interoperability. Rust tests cover CSRF on
drain, holding pending mail, recovering an interrupted submission, and
persisting the result of a send without retrying.
