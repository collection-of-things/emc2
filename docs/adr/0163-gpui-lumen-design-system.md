# ADR 0163: Lumen design system for the native preview

## Status

Accepted

## Context

The opt-in GPUI preview needs a coherent, warm, reading-first identity without
bringing back persistent outlined toolbar buttons. The existing inset shell,
mail interactions and privacy controls already provide the right foundation.
Electron remains the default desktop application.

## Decision

- Keep the shared semantic palette in `desktop/gpui-prototype/src/theme.rs`.
  Lumen light uses a `#FFF3F2` frame, `#FFFEFD` content and `#A50685` primary;
  dark uses `#21191C`, `#282326` and `#FCAEC2` respectively. Resolve colors at
  render time for controls, reader content, native inputs, icons and popovers.
  Light metadata (`#716067`) and field boundaries (`#948088`) are slightly
  deeper than the concept so they retain contrast over tinted selections
  and hovered inputs. Contrast checks cover both appearances.
- Start with the operating system's appearance; the header's sun/moon control
  switches light/dark for the current preview session. An explicit
  `EMC2_GPUI_APPEARANCE=light|dark` selects the initial mode for reproducible
  native captures. This is not a saved user preference or a new settings screen.
- Bundle Host Grotesk and Geist Mono with their SIL OFL licenses. Interface
  text is 13/19px, mail is 15/24.75px, subjects are 28px medium and metadata
  is 10px mono. Sender formatting does not choose or load fonts.
- Use a 228px rail, 12px inset, 20px content radius, 34px navigation rows and
  66px mail rows in both layouts. Controls use 10px radii; primary actions
  use 12px radii. Reader measure stays at most 620px.
- Keep secondary actions flat, with a soft hover fill. Primary actions are
  filled. Inputs retain functional boundaries and get a 2px accent focus
  ring separated by 2px. Selected tabs and rows have rounded tinted fills;
  unread mail retains stronger sender/subject weight without list avatars.
- Keep semantic categories, navigation order, service/profile behavior,
  composition, privacy and image handling unchanged. Today remains a
  placeholder; no new product screens or data sources are introduced.

## Consequences

The spacious list shows fewer messages than Graphite. Both modes use the same
geometry, keyboard targets and mail behavior. The process-wide appearance is
appropriate for this single-window prototype; multiple independently themed
windows would need per-window theme state. Windows rendering and installed
behavior must be verified separately from Linux development captures.
