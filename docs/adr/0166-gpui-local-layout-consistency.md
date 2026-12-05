# ADR 0166: Correct local compose alignment and initial Reply reveal

## Status

Accepted. Complements ADR 0165 without changing its approved geometry.

## Context

A native light/dark audit found two local layout mismatches. The expanded
From options were offset by the label width but omitted the 8px row gap,
placing them left of the input column. Their 4px vertical gap also left no
clearance beyond the trigger's focus outline. Inline Reply requested its
scroll position while loading, before the footer actions became visible;
the taller final card could clip its bottom corners on initial open.

## Decision

- Share the existing 8px compose field gap between labelled rows and the
  expanded From options' horizontal inset. Leave an 8px vertical option gap.
- Reveal a new inline Reply once its initial draft/Outbox load completes,
  when the final footer participates in layout. Consume the reveal request
  once so later refreshes do not move the reader unexpectedly. Keep the
  existing top-of-card scroll strategy for replies taller than the viewport.
- Leave shell, pane, button, search, dialog and composer radii, padding,
  colors, typography, navigation and mail operations unchanged.

## Consequences

The From selector lines up in both floating and inline compose views, and
short inline replies retain their bottom gutter without manual scrolling.
Long content still needs ordinary scrolling. These corrections do not
imply that independent controls should inherit their container's radius.
Native Windows rendering remains separately unverified.
