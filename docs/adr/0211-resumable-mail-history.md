# ADR 0211: Resumable provider history import

Status: Proposed

## Decision

Show the explicit, one-account older-mail search alongside settled cached
results. The provider picker does not change the cached scope.

Sent and All cached link to the relevant account under Settings → Accounts,
where each folder shows its status, imported count, and actions. The public
state includes progress but never private cursors or mailbox paths. Desktop
batches refresh events; browser status refresh ends when no known jobs are
running. Importing older mail never raises new-mail notifications.

Persist one encrypted history checkpoint per account and folder. Commit its
cursor and counters in the same transaction as new mail and attachment bytes.
Leave existing mail intact, including when a later page fails. Provider reads
run outside the serialized mail queue; only the local commit uses it.

Gmail uses Sent and the Archive query. If Gmail rejects a saved page token,
replay from the first page, skipping already cached mail. IMAP uses the existing
Sent resolver and a unique declared Archive (All Mail on Gmail IMAP). Open it
read-only, bind the descending UID cursor to the mailbox path and UIDVALIDITY,
and stop if that identity changes.

Resume running jobs when the service restarts or leaves maintenance. An
explicit stop remains stopped. Disconnecting or replacing account credentials
invalidates the checkpoint; it does not remove already imported mail except
through the ordinary disconnect behavior.
