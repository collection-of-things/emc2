# ADR 0220: IMAP and SMTP in the opt-in Rust service

- Status: Accepted

## Decision

Use bounded TLS IMAP for Inbox sync, IDLE, and remote actions for the existing
IMAP account families. Fetch Inbox UID, flags, and sizes before fetching new
sources. Keep the existing encrypted record ID when it differs from the
current provider identity after an Inbox restore. Do not reconcile missing
records after an incomplete listing or when the account identity changes.

Use UID validity and, for bound archive records, Message-ID to confirm identity
before mutation. Do not emulate MOVE with COPY, deletion and expunge. Gmail
IMAP uses COPY to restore Inbox membership. An Inbox restore needs confirmed
destination identifiers before changing the cache.

Dispatch the durable outbox with implicit TLS on port 465 and STARTTLS on
other ports. Record explicit SMTP rejections as failed and ambiguous
submissions as unknown. Once SMTP accepts a message, a partial recipient
rejection or failed Sent append is a warning, never a reason to retry.
Gmail IMAP relies on its provider to file the Sent copy.

This layer does not switch the default launcher. It assumes existing
IMAP accounts and does not include account setup, Sent retrieval, remote
attachment recovery, calendar invitations, or desktop notifications.

## Verification

Use synthetic profiles and local scripted protocol peers only. The bounded
Rust suite checks the authenticated sync endpoint, encrypted reconciliation,
IMAP identity and response bounds, and SMTP outcomes. The Node comparison
covers the empty sync endpoint and shared guards, not full transport parity.
Native TLS, STARTTLS, authentication and Sent APPEND are not exercised
end to end. Gmail API and OAuth are separate.
