# ADR 0164: Restrained, concentric corners in the native preview

## Status

Accepted. Supersedes only the geometry choices in ADR 0163.

## Context

The first Lumen preview used 20px pane/dialog corners and independently
chosen 10–12px controls. This made the interface too rounded and did not
relate closely nested controls to the containing surface's inset.

## Decision

- Cap working-pane and dialog corner radii at 12px and use an 8px frame gap.
- Derive controls from the surface: `inner = max(0, outer − inset)`, giving
  4px buttons, inputs, tabs and selected rows. Filled primary actions use
  the same restrained control geometry rather than larger corners.
- Measure a nested control's inset from the parent's outer edge. Dialogs,
  the composer and command palette use a 1px border plus 7px padding,
  giving an 8px inset and concentric 12px/4px corners where edges align.
  A 2px focus ring with a 2px gap fits within this inset.
- Keep small noninteractive count badges at 2px. Preserve circular status
  dots and the account avatar's brand silhouette: those are not nested
  surface corners. Do not apply the concentric formula to unrelated
  controls simply because they share an ancestor.
- Keep the palette, fonts, target heights, mail-row heights, keyboard and
  mail behavior, and Electron default from ADR 0163 unchanged.

## Consequences

The inset shell remains, with tighter, squarer controls and less unused
space. Shared tokens keep light and dark geometry identical. Changing a
surface radius or its inset also updates the derived control radius;
insets at least as large as the radius yield square, not negative, corners.
Native Windows rendering still requires separate verification.
