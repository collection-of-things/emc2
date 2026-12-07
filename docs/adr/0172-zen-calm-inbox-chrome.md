# ADR 0172 — Zen-calm inbox chrome and inset row pills

Date 2026-12-02

Status Proposed, pending maintainer review.

## Context

The inset viewport landed in ADR 0141, but the shell still carried a tall 52px
toolbar, multicolored category glyphs and a permanent column of empty row
checkboxes. Rows remained visually flush even
though ADR 0147 had removed their hairlines and unread beds. Maintainer
feedback asked for a calmer Zen/Arc-like inbox without turning the existing
Workspace, Mail and Accounts sidebar into a browser tab tree.

## Decision

- Keep one continuous outer window mat. The sidebar and a 38px toolbar sit on
  it, while `.app-viewport` keeps the existing host-radius caps, 1px rim and
  8px frame gap. The rim and shadow are strengthened in both modes, with a
  darker light-mode mat and subtle inner highlight so the viewport reads as
  embedded rather than flat gray-on-white. Glass and reduced-transparency
  behavior remain as in ADR 0141.
- Centered search becomes a quieter 30px pill inside the slimmer toolbar. The
  sidebar structure and order do not change. New message keeps the existing
  selective brand-motif primary treatment; the calm chrome comes from the
  frame, search and navigation around it rather than restyling the action.
  Sidebar selection is a translucent pill in the same motif shape with a soft
  accent edge; icons remain monochrome. The bottom account summary says
  Accounts when unscoped instead of duplicating the separate All accounts
  filter.
- Inbox category icons are monochrome `currentColor`. Only the active tab's
  soft accent pill carries accent. The category rail compacts to 40px on
  desktop; narrow fallback and selection behavior are unchanged.
- Mail-row checkboxes reserve their column but are hidden at rest on fine
  pointers. Row hover, keyboard focus or any active bulk selection reveals
  them; touch keeps visible controls. Select all remains
  aligned to the same column.
- Hover, keyboard-cursor, open and bulk-selection state paint through an
  8px-rounded pseudo-element inset 8px horizontally and 1px vertically. The
  row button itself remains full width and uses the same measured virtual
  height, preserving click targets, keyboard behavior and list windowing.
- List previews strip bounded HTML comments, markdown heading markers and
  paired strong-emphasis delimiters before whitespace folding, so generated
  snippets do not show raw comment or markdown noise.

This amends the 52px toolbar in ADRs 0136 and 0141, the fixed category hues
in ADR 0139, and the flush row-state treatment in ADR 0147.

## Consequences

The chrome gives more vertical space to mail. Fixed category hue tokens are
removed; custom themes no longer restyle those hues because they no longer
exist. Visual row state is inset even though hit targets are not, so pointing
at the outer 8px strip can select a row while its pill starts inside the row.
This is intentional: the visual pill is affordance, not the hit boundary.

## Verification

`src/message-style.test.tsx` pins the 40px rail, monochrome icons, hidden
resting checkboxes and inset pill geometry. `src/privacy.test.tsx` covers
markdown/comment cleanup. `src/navigation.test.tsx` covers the unscoped
Accounts footer. The synthetic suite, strict typecheck/build and temporary-
profile light/dark inspection are required.
