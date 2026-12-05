# ADR 0168: Match message writing to reading

## Status

Accepted. Refines only the message editor's typography and caret after ADR 0167.

## Context

The message editor inherited compact control text and a solid accent caret,
making writing feel disconnected from the mail reader. The owner approved
matching the reader's typography and using a neutral blinking caret, with no
other interface changes.

## Decision

- Only the multiline Message editor uses the reader's Host Grotesk, 15px text,
  1.65 line height and body-ink color, in light and dark appearances.
- Its caret uses neutral body ink and schedules each visibility toggle with a
  500ms timer while focused. Editing, navigation and clicking reset it to visible. Blur, privacy,
  disabled editing and entity disposal stop its owned blink task.
- Keep the quiet focus border, validation, editor minimum height, padding,
  corners and all other fields and controls unchanged. Text may wrap or occupy
  more lines because it now uses the reader's type metrics.

## Consequences

Reply and New message share reading typography and a quieter writing caret.
Text input, IME, selection, formatting and mail operations retain their existing
paths. Native Windows rendering remains separately unverified.
The timer requests a cadence, not a presentation deadline: native X11 software
capture showed delayed callbacks and presentation, despite fast entity updates.
