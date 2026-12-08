# ADR 0230: Compact native mail presentation

Status: Accepted. Supersedes the spacious list geometry and warm surface colors
in ADR 0163; preserves the mail-pane geometry and interaction rules refined by
ADRs 0165–0170.

## Context

The native inbox showed substantially fewer messages than the Electron app and
omitted sender logos. The requested direction is the compact, familiar treatment
of Gmail and Apple Mail rather than a spacious card interface.

## Decision

- Use 38px full-width rows and 54px split-reader rows, a 208px sidebar with
  30px navigation rows, a 40px header and 28px category tabs.
- Use neutral gray/white surfaces with blue selection and action accents;
  retain corresponding neutral dark surfaces, contrast checks and focus rings.
- Keep the mail pane flat, without a window-sized rounded border. On the
  software-rendered Linux preview, that decoration delayed input processing
  beyond GPUI X11's double-click interval; row rounding and focus rings remain.
- Show 24px sender avatars with unread dots. Use the existing authenticated
  `/api/logo/{domain}` service, never direct sender URLs. Consumer mail hosts
  and missing logos use deterministic initials. Privacy hides identity and
  suppresses new logo requests; Images off also hides logos and stops requests.
- Fetch only rendered domains, at most four at once and 128 per window,
  remembering failed lookups. Cache one 48px bitmap per domain. SVG rasterization
  cannot resolve files, remote resources or embedded images. Pattern-painted
  SVGs fall back to initials: resvg's pattern intermediate allocations are
  independent of the output size, so these paint servers are rejected before
  rendering rather than attempting to duplicate the renderer's size arithmetic.
- Show local Gmail, iCloud and Outlook provider marks in the sidebar; unknown
  providers keep an envelope. Hidden account identity uses the generic icon.
- Full-width row hover exposes existing mail actions without opening the
  message. Preserve target account/message identity, Trash confirmation,
  keyboard shortcuts, checkbox selection and the persistent action toolbar.
  Queued hover listeners reject stale row indices after refresh by comparing
  the current account/message pair with the pair captured during rendering.

## Consequences

More messages fit without scrolling; the split list still has two readable
lines. Logo failures never prevent reading or acting on mail. The server's
existing logo discovery, cache and public-address checks remain unchanged.
Installed builds and platform-specific rendering need separate verification.
