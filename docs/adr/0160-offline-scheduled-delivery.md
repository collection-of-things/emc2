# ADR 0160: Scheduled delivery while the Emc² host is offline

Date: 2026-12-06
Status: Proposed; no runtime change or live provider verification.
Issue: [#331](https://github.com/collection-of-things/emc2/issues/331).
Builds on [ADR 0092](0092-encrypted-outbox-undo-send.md),
[ADR 0093](0093-local-scheduled-send.md) and
[#216](https://github.com/collection-of-things/emc2/issues/216).

## Decision

Keep Send Later local for all current account types. Do not build a hosted
sender now. If offline sending warrants further work, qualify a provider-owned
path first: Fastmail over a **new JMAP integration**, not the existing Fastmail
SMTP preset. The standard exposes a release time and cancellation state;
account limits, restart reconciliation and cancellation races still need proof.
No account gets an offline promise from this proposal.

Today, the encrypted outbox freezes the exact draft and queues an absolute
time. The Emc² host must remain running and online; closing a browser client is
not the same as stopping its host. Restart, sleep and quit/update hold pending
mail for review; observed offline at the due time also holds it. A past-due
held schedule is **Missed**, with a content-free notice. Reconnection does not
send it automatically. The scheduler records submission before calling the
provider. A lost result is **Unknown**, not **Missed**; it is never retried
automatically. A Sent-copy failure after acceptance is a warning, not a reason
to resend. See the [current behavior](../KB.md#scheduled-send).

## Provider-owned scheduling

| Account or route | Documented capability and fit |
| --- | --- |
| Gmail API (`gmail`, including Google Workspace accounts connected this way) | [Gmail's own clients](https://support.google.com/mail/answer/9214606?hl=en) can schedule and cancel. The [public Gmail REST API](https://developers.google.com/workspace/gmail/api/reference/rest) has draft and message send operations, but no documented schedule, schedule lookup or cancel contract. The current [messages.send](https://developers.google.com/workspace/gmail/api/reference/rest/v1/users.messages/send) path is not scheduled submission. Do not automate the Gmail UI or use private endpoints. |
| Gmail IMAP, iCloud, Fastmail, Yahoo and custom IMAP/SMTP (`gmail-imap`, `icloud`, `fastmail`, `yahoo`, `imap`) | Emc² uses ordinary SMTP to submit and IMAP for mailbox access; IMAP folder writes such as [APPEND](https://www.rfc-editor.org/rfc/rfc9051.html#section-6.3.12) do not schedule sends. SMTP [RFC 4865](https://www.rfc-editor.org/rfc/rfc4865.html) describes `FUTURERELEASE`: if advertised by the submission server in EHLO, `HOLDFOR` or `HOLDUNTIL` requests holding until release within advertised limits. The standard does not provide schedule lookup, idempotency or cancellation. No preset is qualified for it, and Emc² does not negotiate it. |
| Fastmail JMAP (candidate; not connected by Emc² today) | Fastmail documents [Scheduled Send](https://www.fastmail.help/hc/en-us/articles/4686576659727-Scheduled-Send) in its product and provides [JMAP access](https://www.fastmail.com/dev/). [JMAP Mail](https://www.rfc-editor.org/rfc/rfc8621.html#section-7) specifies `EmailSubmission`, a server-set `sendAt` and an `undoStatus` that can be changed from `pending` to `canceled` before release. [Account capabilities](https://www.rfc-editor.org/rfc/rfc8621.html#section-1.3.2) include `maxDelayedSend` (zero means no delay). These are grounds to evaluate the route, not evidence that any Fastmail account meets Emc²'s requirements. |
| Microsoft / Exchange (no Graph connector in Emc²) | [Outlook schedule and delay options](https://support.microsoft.com/en-us/office/delay-or-schedule-sending-email-messages-in-outlook-026af69f-c287-490a-a72f-6c65793744ba) vary by client and account. Outlook's [MAPI deferred-delivery property](https://learn.microsoft.com/en-us/office/vba/api/outlook.mailitem.deferreddeliverytime) is not a documented scheduling contract for [Graph v1.0 sendMail](https://learn.microsoft.com/en-us/graph/api/user-sendmail?view=graph-rest-1.0). Graph's `202 Accepted` acknowledges a request, not finished processing or delivery. Connecting a Microsoft account over custom IMAP/SMTP does not add Graph capabilities. |

The provider receives the recipients (including Bcc), message and attachment
bytes before the due time, potentially earlier than the user expects. Make that
clear before handoff. No Emc²-operated sender or credential vault is needed;
the provider keeps the content under its own retention policy. Emc² still pays
the integration and support cost: authentication, account capability discovery,
limits and quotas, reconciliation and provider changes. Provider release to its
transport queue is not a guarantee of delivery to an inbox or of an exact minute.

## Separate hosted sender

[Spark](https://sparkmailapp.com/help/sending-emails/schedule-an-email-to-send-later)
documents storing scheduled mail encrypted on its servers and sending after the
app closes. An Emc² service could instead accept the frozen message as a durable
job and use the current immediate-send transports at the due time. Potential
coverage: Gmail API accounts that grant offline OAuth access, and SMTP presets
and custom accounts whose provider, credentials and network policy permit
authenticated submission from the service. A private or unreachable SMTP
endpoint, expired grant or provider-blocked account is not supported. This does
not add a Graph account type. The service confirms only **scheduled**, not
provider acceptance, and is the sole submitter once it owns the job.

The service would have to obtain and protect revocable sending credentials
(OAuth refresh grants or SMTP credentials) and store the recipient envelope,
body and attachments; it must be able to decrypt these to send. Encryption in
transit and at rest does not preserve today's local-only storage boundary.
Require opt-in per account, least-privilege credentials, short payload retention
with documented deletion and backup limits, content-free logs, and a way to
revoke access and see which jobs are still outstanding. This adds recurring
compute, storage, bandwidth and credential-management costs, plus monitoring,
incident response, operation during outages, provider quotas and abuse controls.
The local baseline has no additional service cost or pre-due upload, but cannot
send without the running, connected host.

## Ownership, edits and recovery for any future remote route

- Freeze the draft revision, account and due instant under one durable attempt
  ID before handoff. A local transaction marks it **Confirming schedule** and
  makes it ineligible for local dispatch *before* sending the handoff. An
  acknowledged, durably queued job with a stable remote ID and matching release
  time has exactly one owner: the remote provider or hosted sender. Show
  “Scheduled with [owner]. Emc² can be closed” only after that confirmation.
  Shutdown, reconnect and reinstalling a client with the restored record do not
  turn that job into a local send.
- A timed-out handoff is still fenced locally. On restart, reconcile via an
  authoritative lookup using the persisted attempt mapping. A hosted queue
  must create-or-return the same job for the same ID and payload, reject a
  mismatched replay, and reserve that ID even after cancellation or completion.
  For a provider without documented idempotent creation, issue no second create
  after a lost response. A missing Sent item, a MIME Message-ID or an expired
  lookup is not proof of non-acceptance. Only definitive rejection, confirmed
  absence without an in-flight creation, or confirmed cancellation allows a
  new decision. Never silently fall back to local sending.
- Local pending Edit, Cancel schedule and Reschedule are unchanged. For a
  remote job, Cancel requests an owner-side transition that wins only before
  release/submission. A hosted worker must claim the job durably in the same
  state machine that arbitrates cancel, so only one can win. Edit or change
  time cancels first; once cancellation is confirmed, restore the exact draft
  and require explicit scheduling of a new revision/attempt. If release wins,
  show that cancellation was too late. A lost cancellation reply stays
  **Cancellation unconfirmed**; reconcile with the owner and block any
  replacement until cancellation is confirmed.
- For a hosted immediate-send worker, commit `submitting` before calling the
  provider and never reclaim that state for another send, even after a crash.
  An adapter must not automatically replay a write whose acceptance is uncertain.
  Expired access tokens may be refreshed before submission; an expired/revoked
  refresh grant or unambiguous authentication rejection before acceptance
  requires review and explicit action after reconnecting the account. If a
  timeout or disconnect leaves provider acceptance uncertain, show **Send
  status unknown**. A confirmed remote schedule does not depend on the desktop token
  remaining valid; losing account access can prevent reading or canceling it.
- Promise one automatic submission per attempt, not exactly-once recipient
  delivery. An uncertain result intentionally trades automatic recovery for
  avoiding duplicates. Keep read-only reconciliation available, point the
  user to the provider's Scheduled/Sent views when available, and retain the
  exact draft for explicit recovery. For an unknown submission outcome,
  sending again without definitive proof requires explicit duplicate-risk
  confirmation; it is a new attempt, not a retry. This recovery does not
  override an unconfirmed cancellation. Discarding or dismissing a local copy
  never cancels or recalls remote mail.

Scheduled retains the original time (shown in local time), last known owner
and status, without exposing mail content in notices. Keep local waiting,
held and Missed rows and their existing review actions. A remote row stays
visible while confirming, queued, awaiting a cancel result or awaiting
submission evidence, including after its due time. If the app cannot look up
status, show the last confirmed state as stale and say that the message may
still go out or already have gone out; never label it Missed just because time
passed. Show confirmed cancellation, known rejection or provider acceptance
as outcomes; keep receipts until explicit dismissal. Provider acceptance is
not recipient delivery, and Sent-copy or partial-recipient warnings must not
offer resend. Unresolved outcomes retain a content-free review notice.

## Verification

Synthetic walkthrough, with separate messages and a nominal 10:00 due time.
These are design checks, not live delivery results.

| Time and event | Expected owner, state and allowed action |
| --- | --- |
| 09:00 local schedule; host shuts down at 09:55 and reopens at 10:15 | Local only, no call while stopped. The row is held and Missed on return. Reconnection submits nothing; the user can review, edit, cancel, reschedule or explicitly send now. |
| 09:00 remote handoff commits and confirms a job due at 10:00; host shuts down at 09:55 | The remote owner releases/submits independently. On restart, the desktop looks up the same job and shows the evidence it has, not a local replay. If the handoff reply was lost before shutdown, the fenced row stays Confirming schedule until lookup proves a result. With no proof, it stays unconfirmed even after 10:00. |
| 09:50 desktop OAuth access expires after remote confirmation; separately, hosted OAuth refresh fails at 10:00 | An already provider-owned queue can proceed; the desktop may need reauthorization to see or cancel it. In the hosted case, a definitive pre-send auth failure leaves a visible not-sent result for explicit review. If auth or transport failure does not prove non-acceptance, show Unknown instead. |
| 09:59 edit/cancel races with 10:00 release | If cancel wins and is confirmed, restore the draft and allow explicit rescheduling. If release wins, show too late. If the cancel result is lost, show Cancellation unconfirmed and reconcile; only confirmed cancellation allows a replacement. |
| 10:00 provider times out after possibly accepting a hosted send; worker restarts before recording a receipt | The durable submission claim prevents another provider call. Scheduled retains Unknown and offers evidence lookup and explicit recovery, not auto-retry, even if Sent is empty. |
| 10:00 duplicate job requests, two workers or a restarted client try the same attempt | Idempotent queue admission returns one hosted job, and one atomic claim can submit it. A provider route with no idempotent create must fence repeat creation and use read-only lookup. The client never competes with the remote owner. |

Before selecting Fastmail JMAP for implementation, run a separately authorized
check using a dedicated synthetic account and controlled recipient: inspect
submission capabilities and limits; verify confirmed hold and release while
the host is shut down, lookup after a lost create reply, confirmed cancel
versus release, and reauthorization with a queued job. Reject the route for an
offline promise if the saved identifiers cannot reconcile uncertain acceptance
or cancellation, the account cannot verify the requested hold time, or the
adapter can silently submit twice. No provider account was connected or mail
sent for this proposal.
