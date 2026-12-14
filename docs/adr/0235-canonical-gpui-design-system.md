# ADR 0235: Canonical GPUI design system, platform fonts, and shared UI primitives

## Status

Accepted. Supersedes [ADR 0163](0163-gpui-lumen-design-system.md) and earlier
Electron/CSS styling guidance on the shipping GPUI desktop app.

## Context

After moving the shipping desktop app to GPUI ([ADR 0227](0227-gpui-rust-replaces-electron.md)),
four conflicting design sources remained active in the repository: `DESIGN.md`
(Katagami Sans, near-black, contradictory 200px/216px rail widths),
`.impeccable/design.json` (Inter Variable, 52px topbar), ADR 0163 (Lumen warm
rose/plum palette, Host Grotesk, 20px pane radius), and `theme.rs` (neutral
gray/blue with leftover Lumen magenta category ink, 6px pane radius, 28px
subjects, 20px dialogs). At the same time, GPUI views duplicated button, tab,
card, and row builders inline across `main.rs` and `work_pages.rs`, causing
visual drift across automated pull requests.

## Decision

1. **Single source of truth.** `DESIGN.md`, `.impeccable/design.json`,
   `desktop/gpui-prototype/src/theme.rs`, and `desktop/gpui-prototype/src/ui.rs`
   define one canonical GPUI design system and stay locked together by unit tests
   in `theme.rs`.
2. **Concentric 12px/4px corner family.** Lock the inset working pane at `12px`
   outer radius with `8px` total inset (`1px` edge inset + `7px` padding), deriving
   its `4px` inner category-tab radius concentrically. Align the rest of the
   app to this scale: `6px` controls, `4px` segmented inner pills, `8px` cards
   and primary actions, `10px` dialogs and composer, `6px` tooltips.
3. **Platform fonts.** Use native **SF Pro** on macOS via GPUI's `.SystemUIFont`
   (`.AppleSystemUIFont`) and embed variable **Geist** (`fonts/Geist.ttf`,
   SIL OFL) on Windows and Linux. Keep embedded **Geist Mono** on all platforms
   for counts, timestamps, shortcuts, and code. Stop embedding Host Grotesk.
4. **Neutral light + true near-black dark palettes.** Keep the crisp light
   palette (`#f1f2f4` frame, `#ffffff` pane, `#2459ba` blue accent, `#e8eef9`
   selection wash) and move dark mode from mid-gray to near-black (`#0b0c0e`
   frame, `#111215` pane, `#181a1f` raised, `#f5f5f7` primary text, `#7aa2ff`
   accent). Replace the leftover Lumen magenta category ink with a cohesive
   six-color set whose Primary color matches the blue accent. Keep all WCAG AA
   contrast checks passing for both appearances.
5. **Shared GPUI primitives.** Consolidate repeated button, icon button,
   segmented tab, switch, card, settings row, count badge, shortcut hint, and
   ellipsized text builders into `desktop/gpui-prototype/src/ui.rs`.
6. **Direct GPUI + Rust dev workflow and PR CI.** Add `scripts/dev-gpui.mjs`
   as `npm run dev` so desktop development runs GPUI against `server-rs/` on an
   isolated profile instead of legacy Electron or the Node allowlist proxy, and
   run `server-rs/` and GPUI (Linux and Windows) Rust tests in PR CI (`ci.yml`).

## Consequences

- Agents and contributors have one unambiguous UI specification, one primitive
  module (`ui.rs`), and automated Rust CI gates on every PR touching GPUI or
  `server-rs/`.
- Historical ADRs (including ADR 0163) remain unmodified as archive records.
- Removing `legacy/electron/` later is now unblocked from the dev launcher and
  UI specification side once remaining Node-only features are either ported to
  `server-rs/` or retired.
