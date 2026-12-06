# ADR 0170: Slim the GPUI header and make the frame translucent

## Status

Accepted. Refines only the header height and window background after
ADR 0169.

## Context

The owner found the header taller than it needs to be and asked for the
freed space to go to the reader. They also asked for a translucent window
background, which GPUI can request from the platform.

## Decision

- The header is 44px instead of 52px. Search stays 34px tall and header
  controls 30px; the brand lockup and Windows caption buttons follow the
  header height. The freed height goes to the mail list and reader; the
  reader's 620px text column is unchanged.
- On Windows the window requests GPUI's blurred background (acrylic blur
  behind the window). The frame around the mail pane (sidebar, header and the
  8px gap) is the Lumen frame colour at 80% opacity, so the desktop shows
  through softly. The mail pane, reader, dialogs and composer stay opaque.
- The frame stays opaque when Windows' Transparency effects setting is off,
  and on other platforms.

## Consequences

Rail and header text sit over a tinted blur of whatever is behind the window,
so their contrast varies slightly with the desktop. The Transparency effects
setting is read at launch; changing it needs a restart. Native Windows
rendering of the blur remains unverified.
