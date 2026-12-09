# ADR 0234: Borderless shortcut hints and a rounded Windows shell

Status: Accepted.

## Context

The sidebar's shortcut hints still looked outlined under native transparency.
Rounding the mail viewport alone left the app's outer window square, notably
on Windows versions without automatic compositor rounding.

## Decision

- Keep shortcut labels and their layout, without keycap borders or backgrounds.
- Request native Windows rounded corners for the outer app window. On systems
  without that compositor API, use an 8-DIP rounded native window region,
  scaled with the window DPI and refreshed on resize/DPI changes. Remove the
  fallback region while maximized and restore it when returning to windowed.
- Reuse the existing native frame subclass and resize hit testing. Do not add
  a full-window GPUI rounded shader. Preserve the mail pane's 4px/2px/6px
  concentric geometry and click timing.

## Verification

Exercise the fallback's actual Win32 region through resize and maximize/restore
with a hidden synthetic window, then verify the visible native app's four
corners, transparency, sidebar hints, resize and caption controls on Windows.
