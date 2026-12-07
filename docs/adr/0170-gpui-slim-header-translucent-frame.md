# ADR 0170: Slim the GPUI header and make the frame translucent

## Status

Accepted. Refines the header height, search centring and window background
after ADR 0169.

## Context

The owner found the header taller than it needs to be and asked for the
freed space to go to the reader. They also asked for a translucent window
background, which GPUI can request from the platform. Search was centred
over the area right of the sidebar, so it read as off centre in the window.

## Decision

- The header is 44px instead of 52px. Search stays 34px tall and header
  controls 30px; the brand lockup and Windows caption buttons follow the
  header height. Header rows (brand, search, controls and caption icons)
  centre between the window top and the mail pane, which sits one 8px frame
  gap below the header, so the space above and below them is equal. The freed height goes to the mail list and reader; the
  reader's 620px text column is unchanged.
- Search centres on the whole window. The title side's basis is the
  trailing side's minus the 228px sidebar, and both grow together. The
  trailing side reserves at least the 104px title plus the sidebar, so search
  stays centred down to the 900px minimum width on Linux; on Windows the
  caption buttons widen the trailing side, and below about 1016px the title
  side shrinks to the title and search moves off centre.
- On Windows the window requests GPUI's blurred background (acrylic blur
  behind the window). The frame around the mail pane (sidebar, header and the
  8px gap) is the Lumen frame colour at 80% opacity, so the desktop shows
  through softly. The mail pane, reader, dialogs and composer stay opaque.
  The caption buttons draw no background of their own. GPUI leaves a resize
  border outside the client area on the left, right and bottom, which would
  show bare acrylic, so a window subclass moves those borders into the client
  area (the frame tint covers them) and keeps them as resize handles. A
  maximised window keeps GPUI's insets.
- The frame stays opaque when Windows' Transparency effects setting is off,
  and on other platforms.

## Consequences

Rail and header text sit over a tinted blur of whatever is behind the window,
so their contrast varies slightly with the desktop. The Transparency effects
setting is read at launch; changing it needs a restart. Native Windows
rendering of the blur remains unverified.
