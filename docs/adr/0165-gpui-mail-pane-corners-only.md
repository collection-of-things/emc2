# ADR 0165: Limit the corner correction to the inset mail pane

## Status

Accepted. Supersedes the geometry scope of ADR 0164; ADR 0163 otherwise stands.

## Context

The requested correction concerned the inset mail window, not the surrounding
buttons or search bar. ADR 0164 incorrectly spread the correction to shared
controls, dialogs and the composer. Its dialog measurements also did not fix
the unequal top and left spacing inside the mail pane itself.

## Decision

- Keep the inset mail pane at a restrained 12px outer radius and 8px frame gap.
- Give the category rail an equal 8px edge-to-edge top/left inset, including
  the pane's 1px border and 7px rail padding. Derive only the category tab
  radius as `max(0, outer radius - inset)`, giving 4px and concentric top-left
  corners where the first tab aligns with the containing mail pane.
- Keep these tokens local to mail-pane geometry. Restore the original Lumen
  10px buttons/search fields and selected mail rows, 12px primary actions,
  20px dialogs/composer, 16px panel padding and pill-shaped count badges.
- Do not change the sidebar, search, compose behavior, colors, typography,
  mail operations or Electron default as part of this correction.

## Consequences

The corner relationship applies to the actual nested mail surface, rather
than unrelated controls elsewhere. The category rail becomes 6px taller to
provide equal top/bottom clearance; keyboard focus fits within that clearance.
Other controls return to their pre-correction appearance. Native Windows
rendering remains a separate verification requirement.
