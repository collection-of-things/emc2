# 0160. Refine the GPUI mail list and reader

## Context

The opt-in Graphite preview had separate selection and action bars, and a
full accent outline around the highlighted message. The split list and reader
needed a clearer distinction between primary text, metadata, and actions.

## Decision

Keep the virtualized, date-grouped list and the existing workspace order.
Show sender, subject, snippet, and date in a single line at full width; stack
message text in split view. Keep unread dots and use weight and contrast to
distinguish unread mail. Use an accent underline for the active inbox category
and a left-edge accent for highlighted and open messages without recoloring
the separators.

Put Select all and related actions on one list toolbar. Keep bulk selection
separate from the highlighted or open message. Give the reader a stronger
subject hierarchy and a single action row with a Reply to sender… prompt and a
bordered Forward button. The prompt uses the same privacy-masked sender as the
reader and calls the existing inline-reply action.

On Windows, put the minimize, maximize/restore, and close controls in the app
header instead of a separate title bar. The brand and empty header space are
draggable. Native hit testing handles the caption buttons, and Close posts
WM_CLOSE so the platform's close path still applies.

Follow [ADR 0141](0141-inset-working-viewport.md) for the Graphite shell:
the sidebar and 52px header share one continuous frame, and the mail panes
sit in a single clipped viewport with an 8px gap and a 1px edge. Use an 8px
radius on all GPUI platforms; this preview has no Flush setting, viewport
shadows, or viewport animations.

## Consequences

Privacy masking, remote image behavior, mail routes, and keyboard shortcuts
are unchanged. The preview remains opt-in; Electron, web, and phone clients
are unchanged.
