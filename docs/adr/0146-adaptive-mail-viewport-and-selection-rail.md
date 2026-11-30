# 0146: Adaptive mail viewport and aligned selection rail

Status: proposed, pending maintainer review
Date: 2026-11-30
Amends: the passive split-reader placeholder behavior described in [ADR 0025](0025-light-mode-and-reading-pane.md) and the bulk-selection rail layout in [ADR 0089](0089-bulk-mail-selection.md)

## Context

The side-by-side reading layout reserved a reader column before any message was open. That left a passive placeholder dominating the viewport while the usable mail list stayed compressed against the left and empty states were pinned near the top. Sent and All cached selections also added a second action strip below the summary row, and row checkboxes sat far away from the select-all control. Inactive Inbox category names depended on the presence of the reserved split workspace, so they collapsed when the reader no longer existed before opening mail.

## Decision

Side by side gives the full workspace width to the mail list until a message is opened. The reader pane appears only when there is a reader, and closing the reader returns the list to full width. Empty mail states use the full pane height and sit close to optical center. Stateful bulk-selection wrappers do not participate in layout, so they cannot compress those states.

Select-all and row checkboxes share one persistent left selection rail. Sent and All cached render selection status and actions in the existing summary row instead of adding another strip; when selected, the duplicate cached-count text hides and the row may grow vertically rather than overlapping or scrolling horizontally. Inbox category names stay readable whenever the category bar has room, independent of whether a reader is open, with inactive names collapsing only when the named bar container is too narrow.

## Consequences

The populated list has the full viewport when browsing, empty views are centered instead of top-pinned, and selection controls line up spatially. Opening mail still changes the list into a compact card column beside the reader. Narrow widths retain wrapping and accessible action labels. Only operations useful to the current selection appear: read/unread, inbox/archive and pin/unpin choices follow the selected messages' states. The provider-archive operation uses one context-appropriate label, Done in Inbox and Archive elsewhere, instead of duplicate controls. Near the minimum desktop width the operations become compact icon buttons with accessible names and tooltips, so a selection wraps in organized rows instead of hiding operations behind horizontal scrolling.

## Verification

Focused renderer tests cover the adaptive split behavior, selection-rail geometry, wrapping actions and readable category names. Synthetic desktop inspection verified full-width browsing, opening and closing the reader, checkbox alignment, empty-state centering, selection wrapping and the absence of overlap or horizontal overflow at desktop width. Native Windows and Linux rendering remain unverified.
