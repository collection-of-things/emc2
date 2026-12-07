# ADR 0155: Use GPUI platform text input for the preview composer

Status: proposed, pending maintainer review

The plain-text preview composer uses GPUI's platform input handler for
committed and marked IME text. Editing commands use field-scoped GPUI key
bindings. Selection and caret movement use grapheme boundaries; GPUI's
shaped text maps between positions and byte offsets, and the input handler
converts to UTF-16 at the platform boundary.

Draft save, Outbox delivery, and the read-only state of queued or uncertain
drafts remain governed by ADR 0153. Privacy continues to mask compose text.
