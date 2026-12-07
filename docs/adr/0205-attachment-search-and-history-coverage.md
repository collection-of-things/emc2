# ADR 0205: Attachment search and older-mail coverage

Date: 2026-12-06
Status: Implementation decision for issue #326; installed-app and real-provider acceptance remain separate.
Extends: ADR 0081. Its caps, mailbox scope, explicit activation and local re-filtering remain in force.

## Context

Cached search and the account-scoped older-mail search already state their
scope, but neither could filter by attachment, and a capped provider result
gave no sense of how much history it covered.

## Decision

The shared search syntax gains two operators, both supporting `-` exclusion:

- `has:attachment` matches mail with at least one attachment. Any other `has:`
  value is a query error.
- `filename:<text>` matches mail with an attachment whose filename contains the
  text after the same case, Unicode and Latin-accent folding as other fields.

Both read attachment metadata only: `Mail.attachments` and its projection in
`MailSummary`, so summary search resolves them without the body and no
attachment bytes are fetched. Mail without that metadata (`attachments`
undefined) matches neither a term nor its exclusion, so the app never claims
a message has or lacks a file it has not seen. Drafts match their saved
attachment names; a draft with none has no attachments.

Provider mapping:

| Cached term | Gmail | IMAP |
| --- | --- | --- |
| `has:attachment` | `has:attachment` | not sent; named as checked on this device |
| `filename:` | `filename:"…"` | not sent; named as checked on this device |

IMAP SEARCH (RFC 3501) has no attachment or filename key, and matching on
`Content-Disposition` headers would download every part header. An IMAP query
of only attachment terms offers no older-mail search: the search area says
what to add in place of the button (the server also refuses it before
connecting) rather than importing the newest 100 messages of Archive and Sent. Gmail matches filename words, so a
partial word can return fewer older messages than the cached search would; the
imported mail is re-filtered locally as before.

The provider result gains an optional `dates: { oldest, newest }` spanning every
examined match with a known date, cached or new. The coverage line shows it as
UTC days. The line is also reworded in plain language, replacing the ADR 0081
copy, and names device-only filters instead of operator syntax, for example
`Searched older mail in Archive and Sent: the first 100 matches, 4 new, dated 2019-05-02 to 2024-01-09. More remain on the server. Attachment and file name filters were checked on this device.`

## Verification

Synthetic cached-search fixtures for attachments present, absent and unknown,
filename matches and exclusions, combined account/date/text terms and drafts;
provider fixtures for the Gmail query, MIME attachment import and local
re-filtering, IMAP local application and the attachment-only refusal, and
coverage wording with date ranges and caps.
