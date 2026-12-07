# ADR 0153: Use encrypted draft revisions and the Outbox in native compose

Status: proposed, pending maintainer review

The synthetic GPUI preview provides explicit plain-text draft saves. It
loads saved drafts through the existing account routes, refuses to
rewrite unsupported draft content, and sends only a confirmed saved revision.
The service owns dispatch and delivery state. The native client does not
retry unconfirmed writes or offer another send for an uncertain draft.
Delivered messages with Sent-copy warnings remain delivered. The preview
service substitutes synthetic outcomes without opening an SMTP connection.
