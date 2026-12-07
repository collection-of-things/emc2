# 0157. Reuse the mail service for native preview controls

## Context

The Graphite Windows preview has the layout of the Electron renderer but
does not expose all the same mail controls.

## Decision

Keep Electron as the default and leave the React renderer and Node service
unchanged. Use the preview's authenticated loopback connection for cached
mail search, batch mutations, pin/unpin, draft and Outbox operations, and
raw attachment uploads. Forward through the existing server endpoint so
it can preserve eligible cached attachments without injecting sender HTML.
Keep the reader's existing Privacy, image and external-navigation rules.

## Consequences

The native search is mail-only; filters use the cached read, relevance and
pin fields. Select all uses the Electron limit of 200 visible messages.
The native composer uses selection-based formatting rather than a browser
rich-text editor. Its presets simplify scheduled sends and rescheduling.
The desktop preview remains opt-in and is verified against synthetic mail
only; a cross-build does not verify native Windows interactions.
