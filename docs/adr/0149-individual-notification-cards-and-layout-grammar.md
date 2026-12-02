# 0149: Individual notification cards and shared layout grammar

Status: proposed, pending maintainer review
Date: 2026-12-02
Amends: the grouped notification presentation and collapsed coverage disclosure in [ADR 0040](0040-customizable-in-app-notifications.md), [ADR 0050](0050-notification-details-and-local-audio.md) and [ADR 0147](0147-quiet-mail-rows-measured-reader-and-settings-grammar.md)

## Context

Arrival and action notices had become dense grouped blocks, while overflow hid information behind summary rows. Empty working states were pinned near the top of otherwise empty panes, explanatory coverage used a row-sized disclosure triangle, and neutral controls picked up unrelated theme tints. Projects, Contacts and Agent review also mixed card borders and row dividers without one visible rule.

## Decision

A notification represents exactly one email or outcome. It is a compact command card with a type icon, one strong primary line, at most one secondary line, a short text action such as Open or Undo, and a separate close control. Cards are never merged into a digest. The newest three remain visible; additional non-error notices collect in a stacked overflow control that expands back into individual cards and offers Dismiss all. Errors stay visible rather than hiding in collapsed overflow.

Coverage keeps a concise factual footer visible at all times. Longer account coverage and Agent review explanation opens from a circular `?` control, not a chevron disclosure row.

Empty working panes center their title, explanation and action within the available pane. Ordinary buttons use neutral surface fills; accent fills stay reserved for primary creation or send actions and selection. Working lists such as Contacts use flush row dividers, while bordered cards remain reserved for assistant setup, individual proposals and tracked work.

## Consequences

Users can scan each notification independently and act on one without reading a digest. Overflow is visual management only, so expanding always restores separate cards. Neutral controls no longer conflict with custom accent themes. The centered empty-state rule applies to working panes, not compact Settings cards.

## Verification

`src/toasts.test.tsx`, `src/mail-actions.test.tsx` and `src/workbench.test.tsx` cover the compact card structure, overflow expansion, persistent error visibility, coverage help control and mounted notification behavior. Full application verification remains `npm test` and `npm run build`; native visual rendering is not proved by these tests.
