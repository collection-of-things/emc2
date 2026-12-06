# ADR 0204: Local no-reply reminders

Status: Source candidate; independent review pending.

Keep no-reply reminders separate from Snooze and tracked work. A reminder is
local to a sent message's account and never moves mail or sends a follow-up.
The composer saves the deadline with the draft; the outbox creates the
reminder only when delivery is acknowledged, including Sent-copy warnings.
Use a generated Message-ID on Gmail and SMTP sends so a reply can be matched
before the provider's Sent copy is imported. Outlook can replace that header;
send an identified Graph draft and use its provider-assigned Message-ID instead.

Check only known, account-scoped conversation evidence. Gmail's thread ID or
linked Message-ID headers can qualify a later received message. An unrelated
branch sharing only an ancestor, an outgoing message, a connected account's
own address or a duplicate of evidence preceding the send cannot clear a
reminder. Do not fetch extra mail just to resolve reminders. Retain the
observed reply identity and date so later cache changes do not undo clearing.

Show outstanding reminders in Waiting, mark due reminders there and count
them in the sidebar. Show clearing evidence separately. Report cache, sync
and missing-thread limitations rather than claiming there was no reply in
the provider's mailbox. New dates default to tomorrow at the chosen local
time; when weekdays-only is on, newly picked weekend dates roll to Monday.
Preference changes never rewrite saved deadlines.
