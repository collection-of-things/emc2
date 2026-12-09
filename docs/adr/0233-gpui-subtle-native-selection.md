# ADR 0233: Subtle native selection and compact concentric corners

Status: Accepted. Supersedes the viewport dimensions in ADR 0232 and the
opaque sidebar selection from ADR 0163.

## Context

The opaque blue sidebar highlight did not harmonize with the native blurred
frame. The mail viewport's 12px radius and 8px category inset were too large
for the compact layout.

## Decision

- Composite the active navigation fill over its surface: neutral ink at
  14/255 alpha in light mode and 26/255 in dark mode. Preserve opaque text
  and icons; the native frame remains visible through the selection.
- Use a 4px selected-category radius, exactly 2px from the viewport edge,
  inside a 6px outer radius. Include the existing 1px content edge in that
  spacing, so both the top and left edges are concentric.
  Anchor the absolute background at the viewport's top-left, not the padded
  content's static position, so that edge does not inset the background too.
- Retain the three non-overlapping flat strips and four rounded corner tiles.
  The smaller radius reduces each corner tile from 24px to 12px; do not add
  a full-window rounded shader or change double-click timing.

## Consequences

Native Windows captures must verify selection readability against both
controlled backdrops, in light and dark mode, plus the tab/viewport spacing.
Mail content remains opaque and the OS transparency preference is unchanged.
