# ADR 0221: Gmail API and Google OAuth in the opt-in Rust service

- Status: Accepted

## Decision

Use Google's HTTPS endpoints for Gmail Inbox synchronization, label reads,
history polling, remote mail actions, and outbox delivery. Do not follow
redirects or retry requests automatically. An ambiguous Gmail submission
leaves the outbox entry unknown. Reconcile missing Inbox entries only after
the full listing and only if the mailbox history marker is unchanged.

Require desktop authentication and CSRF to start sign-in. The two browser
GET handlers still require the loopback Host and Origin checks. Use
short-lived, bounded, single-use launch and state tickets and require the
matching HttpOnly callback cookie before exchanging a code. Use the
configured app URL for the callback. Store the offline credential and
calendar permission proof in the existing encrypted records after checking
the selected account and connection method.

Node remains the default. Browser-mode and desktop OAuth notifications,
oversize Gmail metadata recovery, Sent and thread retrieval, and remote
attachment recovery are not included.

## Verification

Use only synthetic profiles. Compare the desktop start, browser consent,
and cancelled callback with Node without following the Google redirect.
Test ticket expiry and replay and outbox status classification locally. A
scripted loopback peer exercises Inbox listing, MIME import and label persistence.
No live Google consent, exchange, mailbox, or delivery is verified.
