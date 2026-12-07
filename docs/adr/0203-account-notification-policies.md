# ADR 0203: Account notification policies

Status: Accepted

## Decision

Keep per-account eligibility in the mail service and store policies in the
encrypted profile. The existing post-sync arrival path filters once before
publishing to the renderer or Electron, so a hidden window follows the same
policy as a visible one. The policy controls alerts, not mailbox state.

For an otherwise eligible new unread arrival, apply the account's Off setting
first. Otherwise a case-insensitive exact sender address or matching
conversation exception allows the arrival regardless of quiet hours or
attention mode. Without an exception, suppress it during quiet hours or, in
Needs attention, when it is outside Primary. Quiet hours use the selected time
zone's wall clock, include the start and exclude the end, and can span midnight.
The normal global channel toggles and privacy redaction still apply after
account filtering. Non-arrival notices and settings previews bypass the policy.

Conversation exceptions use Gmail's thread identifier or an IMAP Message-ID
from the cached conversation. Future IMAP replies must carry that ID as a
message ID, parent or reference; subjects alone never match. Exceptions and
quiet hours are optional and unset for existing accounts. Disconnect removes
the account policy.

## Verification

`server/notifications.test.ts` exercises the shared arrival path with two
synthetic accounts, a fake clock, an encrypted-store reopen, and cached unread
mail. Renderer and desktop notice suites cover privacy, delivery and existing
error and send-status notices. Native system notification delivery is separate.
