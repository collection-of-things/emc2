---
name: Emc²
source: desktop/gpui-prototype/src/theme.rs; desktop/gpui-prototype/src/ui.rs
colors:
  light:
    frame: "#f7f7f5"
    pane: "#ffffff"
    raised: "#ffffff"
    soft: "#f1f1ef"
    ink: "#1f1f1e"
    body-ink: "#2c2c2a"
    nav-ink: "#2f2f2d"
    read-ink: "#52524f"
    muted: "#656461"
    rule: "#ebebea"
    selected: "#ebebea"
    accent: "#1864b4"
    primary: "#1864b4"
    primary-hover: "#135194"
    primary-ink: "#ffffff"
    control-border: "#787774"
    control-hover: "#f1f1ef"
    danger: "#b4233c"
    success: "#216a4c"
    warning: "#8a5812"
  dark:
    frame: "#141414"
    pane: "#191919"
    raised: "#202020"
    soft: "#252525"
    ink: "#ededed"
    body-ink: "#e0e0e0"
    nav-ink: "#dcdcdc"
    read-ink: "#b4b4b4"
    muted: "#9c9c9c"
    rule: "#282828"
    selected: "#2a2a2a"
    accent: "#529cca"
    primary: "#529cca"
    primary-hover: "#68aed8"
    primary-ink: "#111111"
    control-border: "#7e7e7e"
    control-hover: "#242424"
    danger: "#f28b9c"
    success: "#7fd4a8"
    warning: "#e8b974"
typography:
  ui:
    windowsAndLinux: "Geist"
    macOS: ".SystemUIFont (SF Pro)"
    meta: "Geist Mono"
    bodySize: "13px"
    mailBodySize: "15px"
    previewSize: "12px"
    metaSize: "11px"
    readerSubjectSize: "20px"
    formTitleSize: "18px"
radii:
  viewport: "12px"
  viewportTab: "4px"
  control: "6px"
  segment: "4px"
  card: "8px"
  primary: "8px"
  dialog: "10px"
  tooltip: "6px"
---

# Emc² Interface Design System

This file is the single canonical UI specification for the shipping GPUI desktop
app (`desktop/gpui-prototype/`). Every color, radius, font, and layout constant
must match [desktop/gpui-prototype/src/theme.rs](desktop/gpui-prototype/src/theme.rs)
and build from the shared primitives in
[desktop/gpui-prototype/src/ui.rs](desktop/gpui-prototype/src/ui.rs).

See [ADR 0235](docs/adr/0235-canonical-gpui-design-system.md). Historical CSS specs in earlier ADRs do not apply to new desktop UI work.

## Core principles

- **Neutral frame, crisp reading surface.** Light mode pairs a warm-neutral
  `#f7f7f5` frame with a `#ffffff` working pane and `#1864b4` blue accent. Dark
  mode uses a pure neutral `#141414` frame, `#191919` pane, `#ededed` primary
  text, and `#529cca` blue accent.
- **Concentric corner geometry.** The inset working pane uses a **12px** outer
  radius with a 1px edge inset and 7px inner padding (`8px` total inset),
  so the first category tab sits concentrically inside it at a **4px** radius
  (`max(0, 12px - 8px)`). Every other radius derives from this same crisp scale:
  controls `6px`, segmented inner pills `4px`, cards and primary actions `8px`,
  dialogs and composer `10px`, tooltips `6px`.
- **Platform-appropriate typography.** Windows and Linux embed variable **Geist**
  (`desktop/gpui-prototype/fonts/Geist.ttf`). macOS uses Apple's native
  **SF Pro** via GPUI's `.SystemUIFont` (`.AppleSystemUIFont`). All platforms
  embed **Geist Mono** for counts, timestamps, keyboard shortcuts, and code.
- **Quiet controls and focus.** Buttons, icon controls, dropdowns, and shortcut
  hints carry no harsh resting borders and no padded outer focus halo. Secondary
  actions use quiet tonal fills (`soft` -> `control_hover`); only primary actions
  (`New message`, `Send`, `Download`) use the solid `primary` fill. Keyboard
  navigation reveals a 1px `ink` border on the reserved transparent border slot
  so focus never shifts layout; pointer clicks never leave a focus ring.
- **Contrast guaranteed by tests.** Both Light and Dark palettes must pass all
  WCAG AA contrast checks in `theme::tests::canonical_controls_meet_aa_in_both_appearances`,
  including sidebar selection over the opaque frame and all six category inks.

## Typography scale

| Role | Font | Size | Weight |
| --- | --- | --- | --- |
| Interface text & buttons | Geist / SF Pro | 13px | 400 (500 active/buttons) |
| Mail body & message editor | Geist / SF Pro | 15px (1.65 line height) | 400 |
| Reader subject | Geist / SF Pro | 20px | 600 |
| Form & section titles | Geist / SF Pro | 18px | 600 |
| Previews & descriptions | Geist / SF Pro | 12px | 400 |
| Counts, dates, shortcuts | Geist Mono | 11px | 400 |

## Shell and layout geometry

| Token | Value | Purpose |
| --- | --- | --- |
| `SIDEBAR_WIDTH` | `208px` | Collapsible source rail (Workspace, Mail, Accounts) |
| `HEADER_HEIGHT` | `40px` | Single compact top bar with centered search (`480px` max) |
| `FRAME_GAP` | `8px` | Gap around the inset working viewport |
| `VIEWPORT_RADIUS` | `12px` | Outer corner radius of the working pane |
| `VIEWPORT_TAB_RADIUS` | `4px` | Concentric corner radius of category tabs inside the pane (`12px - 8px`) |
| `NAV_HEIGHT` | `28px` | Sidebar navigation row height |
| `FOOTER_HEIGHT` | `42px` | Sidebar footer (sync status + Settings) |
| `LIST_TOOLBAR_HEIGHT` | `38px` | Mail list action/selection bar |
| `COMPACT_ROW_HEIGHT` | `38px` | Full-width single-line mail row |
| `ROW_HEIGHT` | `54px` | Split-pane two-line mail row (`46px` in compact density) |
| `READER_MEASURE` | `620px` | Centered maximum reading measure |
| `SETTINGS_RAIL_WIDTH` | `232px` | Settings section navigation rail |
| `SETTINGS_MEASURE` | `640px` | Settings content column max width |

## Brand marks

Use the approved vector lockups in `public/brand/` (`lockup-mass.svg` on light
frames, `lockup-lumen.svg` on dark frames) inside the sidebar header at
`82px` width, preserving aspect ratio. Desktop icons use the dark icon tile
(`build/icon.ico`, `build/icon.icns`, `build/icon.png`).

## Shared component rules

All GPUI views must import shared controls from `desktop/gpui-prototype/src/ui.rs`
rather than duplicating styles inline:

- `ui::action_button` (`Primary`, `Secondary`, `Ghost`) for form and dialog actions
- `ui::text_button` and `ui::icon_button` for inline and toolbar actions
- `ui::segmented_group` for mutually exclusive options; its pill slides to the active one
- `Inbox::settings_text_box` (`form_input.rs`) for every settings, account and project field
- `ui::skeleton_list`, `ui::skeleton_text` and `ui::skeleton_row` while content loads
- `ui::switch` for boolean toggles
- `ui::card` and `ui::setting_row` for grouped settings and workspace sections
- `ui::empty_state` and `ui::empty_state_with_actions` for full-pane centered empty states
- `ui::count_badge`, `ui::shortcut_hint`, `ui::text_line` for compact text

## Selectable design systems

**Settings → Appearance** lets users pick from five design systems defined in
`desktop/gpui-prototype/src/theme.rs` and `sidebar_layout.rs`, each adjusting
control/card radii, border treatments, and surface shadows while preserving
palette contrast and layout geometry:

| Design system | Control / card radius | Surface treatment |
| --- | --- | --- |
| **Minimal** (default) | `6px` / `8px` | Flat surfaces, `rule` hairline borders, no shadows |
| **Skeuomorphic** | `8px` / `11px` | Subtle highlight and depth shadows with tactile borders |
| **Glass** | `10px` / `14px` | Translucent raised surfaces with soft drop shadows |
| **Brutalist** | `0px` / `0px` | Sharp corners, 2px `ink` borders, hard offset shadows |
| **Soft** | `11px` / `16px` | Generous rounded corners and diffused ambient shadows |

All five design systems work with System, Light, and Dark modes, preset themes,
accent colors, and custom JSON themes.

Views never read the radius constants or draw their own card borders. They use
the `theme.rs` helpers, which follow the chosen design system: `surface` for
cards, `inset` for panels inside cards, `floating_surface` for dialogs and the
composer, `field_frame` for text fields, `button_frame` for filled buttons, and
`control_radius()` / `card_radius()` for everything else.

Hover and press states come from `hover_fill` and `pressed_fill`, which move a
fill toward the ink by the same share in light and dark mode.

## Motion

`desktop/gpui-prototype/src/motion.rs` owns all interface motion. Do not use
GPUI's `with_animation` for interface state: it restarts from zero when it is
interrupted and cannot animate a surface out.

| Spec | Duration | Used for |
| --- | --- | --- |
| `PRESS` | `150ms` | Switches, checks and chips |
| `MOVE` | `200ms` | Segmented pill, tab underline, chevrons |
| `OPEN` / `CLOSE` | `190ms` / `130ms` | Menus, disclosures and inline panels |
| `PANEL_IN` / `PANEL_OUT` | `240ms` / `170ms` | Dialogs, composer, sidebar and toasts |
| `PAGE` | `170ms` | A page or message settling after navigation |

- **Every surface that opens also closes.** Exits are quicker than entrances.
- **Interruptible.** A reversed transition continues from where it is.
- **Keyboard actions are instant.** Shortcuts repeat all day, so only pointer
  actions animate.
- **From the trigger.** Menus drop from the control that opened them and
  sections grow at their measured height. Nothing scales up from zero.
- **Reduced motion** keeps the fades and drops all movement. The Animations
  setting turns motion off entirely.

## Semantics preserved across views

- **Sidebar group order:** Workspace, Mail, Accounts ([ADR 0139](docs/adr/0139-brand-shape-and-color-in-neutral-interface.md)).
- **Inbox categories:** Primary, Social, Promotions, Newsletters, Transactions, Updates ([ADR 0024](docs/adr/0024-inbox-category-tabs.md)). Category inks use `palette().category_ink` with Primary matching the blue accent.
- **Mail rows:** Full width renders a single 38px row (unread dot/checkbox hover swap, sender, subject + quieter preview, date, hover actions). Split view renders a 54px two-line row using the same flat surface, hover fill, and subtle neutral rounded selected-mail highlight (`selected` fill, no left accent bar). Unread rows use heavier sender/subject weight in primary ink; read rows use regular weight in `read_ink`.
- **Privacy & images:** Remote images load by default; the toolbar toggle hides them locally. Privacy mode masks identities/logos and starts with images hidden for that session ([ADR 0127](docs/adr/0127-default-images-and-flush-mail-list.md)).
- **Notifications:** In-app toasts appear in the bottom-right corner as compact cards with a stacked overflow control when more than three are waiting.
- **Window chrome:** The outer frame is opaque (`#f7f7f5` light / `#141414` dark) across Windows, macOS, and Linux so rounded viewport and control corners antialias cleanly without translucent alpha-blending halos. On macOS, window traffic-light buttons sit inline after the Emc² logo in the header.
