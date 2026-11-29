# ADR 0141 — Inset working viewport on the window frame

Date 2026-11-29

Status Proposed, pending maintainer review.

## Context

The sidebar, toolbar and working panes sat flush and were divided by
hairlines. A maintainer asked for the shell used by Zen and Arc: navigation
and the toolbar on the window frame, and the content in one rounded viewport
separated from both, on macOS and Windows, without a rendering cost.

## Decision

- The app paints the frame color once. The sidebar and the 52px toolbar sit
  on it with no hairline between them or beneath the toolbar.
- Everything below the toolbar is wrapped in `.app-viewport`: a surface with
  a 1px edge and a uniform 8px gap on every side, so it floats separated from
  both the toolbar and the sidebar. Its radius follows the host platform's
  window-corner language within an application-panel cap: 10px on macOS before
  macOS 26, 14px on newer macOS, 8px on Windows 11, square on older Windows,
  and a neutral 8px fallback on Linux and the browser because Linux has no
  single desktop radius. The larger macOS 26/27 system radii are intentionally
  capped because they are outer-window values and read too strongly on the
  inset working surface. Electron does not expose the compositor's exact radius;
  the native frame still owns the actual outer clipping. The toolbar
  and the strips around the viewport are one continuous frame mat.
- The sidebar, header and mat are one continuous surface in opaque and
  material windows alike; the floating viewport is the only distinct
  surface.
- Appearance offers Inset (the default above) and Flush, which drops only the
  right and bottom window-edge gaps. The choice is stored on the device.
- The viewport clips its panes with `overflow: hidden`. It adds no backdrop
  filter, mask or animated shadow; the only new transition is the left margin
  that follows the existing sidebar spring.
- With an OS material the chrome — sidebar, header and the mat — is the
  transparent part and the viewport stays a solid surface. With Reduce
  transparency everything uses opaque colors.
- The docked composer window rests on the viewport's bottom edge, 16px in
  from its right edge. The expanded composer keeps its centered full-screen backdrop.
- Windows below 760px keep the flush phone layout.
- Sidebar content and group order (Workspace, Mail, Accounts) are unchanged.

This amends the flush, hairline-divided pane treatment in ADRs 0127 and 0136
and the one-tint rule for the working column under glass.

## Consequences

The working area loses 8px on each side and its corners are
rounded, so pane content must not rely on the square window corner. Under
glass the viewport reads more solid than the frame. `--radius-window` carries
the platform-adaptive viewport radius, `--radius-pane` remains the inner pane
token, and `--frame-gap` holds the gap.

## Verification

`src/message-style.test.tsx` checks the viewport rules and import order. The
synthetic suite and strict build must pass. Rendered appearance on macOS and
Windows, native materials and installed builds are unverified.
