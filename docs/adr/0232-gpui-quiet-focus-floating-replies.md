# ADR 0232: Quiet focus, floating replies and concentric mail corners

Status: Accepted. Supersedes inline replies from ADR 0153, the shared blue
focus halo from ADR 0163, and the square-pane choice in ADR 0230.

## Context

Mouse presses and automatically focused dialog buttons exposed a blue outer
halo. Replies also used a different composer inside the split reader. The
requested native interface has one composer style and curved mail-pane corners,
without restoring the large rounded rendering pass that delayed double-clicks.

## Decision

- Pointer input suppresses the shared focus decoration. Keyboard input restores
  a neutral one-pixel border; controls reserve that border before focus. Do not
  use a shadow: GPUI paints it under transparent controls as a solid fill.
- Replies, forwards, drafts and new messages use the same floating composer.
  Expanding a reply changes its geometry, not its reply identity or metadata.
- Keep Workspace and Mail in the main sidebar scroller. Give Accounts a bounded
  scroller below it, with its heading and Add account outside the scroll clip,
  above the fixed account summary. Preserve the existing group order and folds.
- Calendar's selected day uses a neutral surface; only today's number has the
  blue date badge. Moving months may still select the first day for its agenda.
- Paint the opaque mail surface with three non-overlapping flat strips and four
  small rounded corner tiles, not a window-sized rounded or bordered quad. Avoid
  filling the large center twice on software renderers. Keep the 12px outer
  radius, 8px content inset and 4px tab radius concentric. Transparent corner
  cutouts reveal the native frame; do not cover corners with opaque frame paint.
- Preserve the OS transparency preference and native blurred frame, keeping
  mail content opaque. Do not change double-click timing thresholds.

## Consequences

The mail viewport remains rectangular for layout and scroll clipping, with
content inset away from its rounded background. Native input and screenshots
must verify pointer and keyboard focus, sidebar clipping, reply state, corner
edges and repeated double-clicks; unit tests alone do not prove native rendering.
