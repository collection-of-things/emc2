use std::{
    borrow::Cow,
    sync::atomic::{AtomicBool, AtomicUsize, Ordering},
};

use gpui::{
    AssetSource, BoxShadow, Div, Hsla, ParentElement, SharedString, Styled, point, px, rgb, rgba,
    svg,
};

/// Semantic interface palette. Both appearances share geometry and interaction styles.
#[derive(Clone, Copy)]
pub struct Palette {
    pub frame: u32,
    pub pane: u32,
    pub raised: u32,
    pub soft: u32,
    pub ink: u32,
    pub body_ink: u32,
    pub nav_ink: u32,
    pub read_ink: u32,
    pub muted: u32,
    pub rule: u32,
    pub selected: u32,
    /// Neutral selection tint in 0xRRGGBBAA, composited over the native frame.
    pub nav_selected: u32,
    pub accent: u32,
    pub accent_wash: u32,
    pub text_selection: u32,
    pub primary: u32,
    pub primary_hover: u32,
    pub primary_ink: u32,
    pub control_border: u32,
    pub quiet_border: u32,
    pub control_disabled: u32,
    pub control_hover: u32,
    pub category_ink: [u32; 6],
    pub danger: u32,
    pub success: u32,
    pub warning: u32,
}

pub const LIGHT: Palette = Palette {
    frame: 0xf1f2f4,
    pane: 0xffffff,
    raised: 0xffffff,
    soft: 0xf3f4f6,
    ink: 0x18191c,
    body_ink: 0x2d3036,
    nav_ink: 0x26292e,
    read_ink: 0x454a54,
    muted: 0x5c6370,
    rule: 0xe6e8ec,
    selected: 0xe8eef9,
    nav_selected: 0x18191c0e,
    accent: 0x2459ba,
    accent_wash: 0xe8eef9,
    text_selection: 0xdce6f7,
    primary: 0x2459ba,
    primary_hover: 0x1c499c,
    primary_ink: 0xffffff,
    control_border: 0x7a828f,
    quiet_border: 0xe6e8ec,
    control_disabled: 0x676e7a,
    control_hover: 0xedf0f4,
    category_ink: [0x2459ba, 0x5b4db7, 0x8a5812, 0x2f6b55, 0x1d6878, 0xa8324a],
    danger: 0xb4233c,
    success: 0x216a4c,
    warning: 0x8a5812,
};

pub const DARK: Palette = Palette {
    frame: 0x0b0c0e,
    pane: 0x111215,
    raised: 0x181a1f,
    soft: 0x1e2027,
    ink: 0xf5f5f7,
    body_ink: 0xdcdde2,
    nav_ink: 0xe2e3e8,
    read_ink: 0xbec2cc,
    muted: 0x9aa0ad,
    rule: 0x23262d,
    selected: 0x1a263b,
    nav_selected: 0xf5f5f724,
    accent: 0x7aa2ff,
    accent_wash: 0x1a263b,
    text_selection: 0x283e63,
    primary: 0x7aa2ff,
    primary_hover: 0x96b6ff,
    primary_ink: 0x0b0c0e,
    control_border: 0x737a87,
    quiet_border: 0x262932,
    control_disabled: 0x8d93a1,
    control_hover: 0x262933,
    category_ink: [0x7aa2ff, 0xa899ff, 0xe8b974, 0x7fd4a8, 0x6ec9d8, 0xf28b9c],
    danger: 0xf28b9c,
    success: 0x7fd4a8,
    warning: 0xe8b974,
};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum AccentPreset {
    Blue,
    Violet,
    Rose,
    Amber,
    Emerald,
    Slate,
}

impl AccentPreset {
    pub const ALL: [Self; 6] = [
        Self::Blue,
        Self::Violet,
        Self::Rose,
        Self::Amber,
        Self::Emerald,
        Self::Slate,
    ];

    pub const fn index(self) -> usize {
        match self {
            Self::Blue => 0,
            Self::Violet => 1,
            Self::Rose => 2,
            Self::Amber => 3,
            Self::Emerald => 4,
            Self::Slate => 5,
        }
    }

    pub const fn from_index(index: usize) -> Self {
        match index {
            1 => Self::Violet,
            2 => Self::Rose,
            3 => Self::Amber,
            4 => Self::Emerald,
            5 => Self::Slate,
            _ => Self::Blue,
        }
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::Blue => "Blue",
            Self::Violet => "Violet",
            Self::Rose => "Rose",
            Self::Amber => "Amber",
            Self::Emerald => "Emerald",
            Self::Slate => "Slate",
        }
    }

    pub const fn swatch(self, dark: bool) -> u32 {
        if dark {
            DARK_PRESETS[self.index()].accent
        } else {
            LIGHT_PRESETS[self.index()].accent
        }
    }
}

const fn with_light_accent(accent: u32, hover: u32, wash: u32) -> Palette {
    Palette {
        accent,
        accent_wash: wash,
        selected: wash,
        text_selection: wash,
        primary: accent,
        primary_hover: hover,
        ..LIGHT
    }
}

const fn with_dark_accent(accent: u32, hover: u32, wash: u32) -> Palette {
    Palette {
        accent,
        accent_wash: wash,
        selected: wash,
        text_selection: wash,
        primary: accent,
        primary_hover: hover,
        ..DARK
    }
}

const LIGHT_PRESETS: [Palette; 6] = [
    LIGHT,
    with_light_accent(0x5b4db7, 0x4b3da1, 0xeeecfa),
    with_light_accent(0xa8324a, 0x8f283d, 0xfaebee),
    with_light_accent(0x8a5812, 0x73470d, 0xf8f0e4),
    with_light_accent(0x216a4c, 0x19573d, 0xe8f3ee),
    with_light_accent(0x3d4452, 0x2e3440, 0xebedf0),
];

const DARK_PRESETS: [Palette; 6] = [
    DARK,
    with_dark_accent(0xa899ff, 0xbdb0ff, 0x231f38),
    with_dark_accent(0xf28b9c, 0xf6a4b2, 0x331d23),
    with_dark_accent(0xe8b974, 0xf0c98e, 0x302619),
    with_dark_accent(0x7fd4a8, 0x99e0bb, 0x192d24),
    with_dark_accent(0xb8c0ce, 0xcbd2de, 0x23262e),
];

// The prototype has one native window; resolving at render time also updates
// independently rendered text inputs, icons, tooltips and hover callbacks.
static DARK_MODE: AtomicBool = AtomicBool::new(false);
static ACCENT_INDEX: AtomicUsize = AtomicUsize::new(0);
// Like appearance, input modality belongs to the single native window. A
// pointer click (including programmatic focus after it) must not draw a halo.
static KEYBOARD_FOCUS: AtomicBool = AtomicBool::new(false);

pub fn set_keyboard_focus(visible: bool) -> bool {
    KEYBOARD_FOCUS.swap(visible, Ordering::Relaxed) != visible
}

/// Observe the window's capture phase without a hitbox. A root Div's mouse
/// listener is skipped beneath occluding composers, dialogs and menus.
pub fn pointer_modality() -> impl gpui::IntoElement {
    gpui::canvas(
        |_, _, _| (),
        |_, (), window, _| {
            window.on_mouse_event(|_: &gpui::MouseDownEvent, phase, _, cx| {
                if phase == gpui::DispatchPhase::Capture && set_keyboard_focus(false) {
                    cx.refresh_windows();
                }
            });
        },
    )
    .absolute()
    .size_full()
}

pub fn is_dark() -> bool {
    DARK_MODE.load(Ordering::Relaxed)
}
pub fn set_dark(dark: bool) {
    DARK_MODE.store(dark, Ordering::Relaxed);
}
pub fn accent_preset() -> AccentPreset {
    AccentPreset::from_index(ACCENT_INDEX.load(Ordering::Relaxed))
}
pub fn set_accent_preset(preset: AccentPreset) {
    ACCENT_INDEX.store(preset.index(), Ordering::Relaxed);
}
pub fn palette() -> &'static Palette {
    let idx = ACCENT_INDEX.load(Ordering::Relaxed).min(5);
    if is_dark() {
        &DARK_PRESETS[idx]
    } else {
        &LIGHT_PRESETS[idx]
    }
}

/// Keep the outer window frame opaque on all platforms (Windows, macOS, Linux).
/// GPUI 0.2.2's DirectX11 quad blend uses `DestBlendAlpha = ONE`, which clamps
/// destination alpha to 1.0 along antialiased curves over translucent acrylic
/// frames and creates a dark jagged halo around rounded corners.
pub fn translucent() -> bool {
    false
}

pub fn frame_fill() -> gpui::Rgba {
    rgb(palette().frame)
}

/// Native macOS builds use SF Pro (`.SystemUIFont` -> `.AppleSystemUIFont`);
/// Windows and Linux embed the variable Inter typeface.
#[cfg(target_os = "macos")]
pub const UI_FONT: &str = ".SystemUIFont";
#[cfg(not(target_os = "macos"))]
pub const UI_FONT: &str = "Inter";
pub const META_FONT: &str = "Geist Mono";

pub fn load_fonts(cx: &gpui::App) -> gpui::Result<()> {
    let mut fonts: Vec<Cow<'static, [u8]>> =
        vec![Cow::Borrowed(include_bytes!("../fonts/GeistMono.ttf"))];
    #[cfg(not(target_os = "macos"))]
    fonts.push(Cow::Borrowed(include_bytes!("../fonts/Inter.ttf")));
    cx.text_system().add_fonts(fonts)
}

pub const SIDEBAR_WIDTH: f32 = 208.;
pub const HEADER_HEIGHT: f32 = 40.;
pub const FRAME_GAP: f32 = 8.;
/// Header rows centre between the window top and the mail pane, which sits
/// one frame gap below the header.
pub const HEADER_TOP_INSET: f32 = FRAME_GAP;
pub const VIEWPORT_EDGE_INSET: f32 = 1.;
/// Approved pane outer radius; the inner category tab derives its 4px radius concentrically.
pub const VIEWPORT_RADIUS: f32 = 12.;
pub const VIEWPORT_CONTENT_INSET: f32 = 8.;
pub const VIEWPORT_PADDING: f32 = VIEWPORT_CONTENT_INSET - VIEWPORT_EDGE_INSET;
pub const VIEWPORT_TAB_RADIUS: f32 = inner_radius(VIEWPORT_RADIUS, VIEWPORT_CONTENT_INSET);
pub const HEADER_SEARCH_HEIGHT: f32 = 30.;
pub const HEADER_SEARCH_WIDTH: f32 = 480.;
pub const HEADER_TITLE_WIDTH: f32 = 104.;
const HEADER_TRAILING_WIDTH: f32 = if cfg!(windows) {
    264. + 8. + CAPTION_SPACER
} else {
    264.
};
// Search centres on the window, so the title side is narrower by the rail
// width that sits to its left. Each side keeps room for its own content.
pub const HEADER_SIDE_WIDTH: f32 = if HEADER_TRAILING_WIDTH > HEADER_TITLE_WIDTH + SIDEBAR_WIDTH {
    HEADER_TRAILING_WIDTH
} else {
    HEADER_TITLE_WIDTH + SIDEBAR_WIDTH
};
pub const HEADER_TITLE_SIDE_WIDTH: f32 = HEADER_SIDE_WIDTH - SIDEBAR_WIDTH;
pub const CAPTION_SPACER: f32 = CAPTION_WIDTH * 3. - 16.;
pub const BRAND_WIDTH: f32 = 82.;
pub const BRAND_HEIGHT: f32 = BRAND_WIDTH * 82.6 / 323.18;
pub const FOOTER_HEIGHT: f32 = 42.;
pub const NAV_HEIGHT: f32 = 30.;
pub const NAV_HEADING_HEIGHT: f32 = 26.;
pub const CONTROL_HEIGHT: f32 = 30.;
pub const TAB_HEIGHT: f32 = 28.;
pub const CAPTION_WIDTH: f32 = 46.;
#[cfg(windows)]
pub const CAPTION_RESIZE_INSET: f32 = 8.;
#[cfg(any(windows, test))]
pub const CAPTION_CLOSE_HOVER: u32 = 0xc42b1c;
pub const LIST_TOOLBAR_HEIGHT: f32 = 38.;
pub const ROW_MARK_WIDTH: f32 = 2.;
pub const CONTROL_RADIUS: f32 = 6.;
pub const SEGMENT_RADIUS: f32 = inner_radius(CONTROL_RADIUS, 2.);
pub const CARD_RADIUS: f32 = 8.;
pub const PRIMARY_RADIUS: f32 = 8.;
pub const BODY_SIZE: f32 = 13.;
pub const MAIL_BODY_SIZE: f32 = 15.;
pub const LABEL_SIZE: f32 = 13.;
pub const PREVIEW_SIZE: f32 = 12.;
pub const META_SIZE: f32 = 11.;
pub const SUBJECT_SIZE: f32 = 20.;
pub const ROW_HEIGHT: f32 = 54.;
pub const COMPACT_ROW_HEIGHT: f32 = 38.;
pub const COMPACT_SENDER_WIDTH: f32 = 184.;
pub const READER_AVATAR_SIZE: f32 = 36.;
pub const READER_MEASURE: f32 = 620.;
pub const READER_INSET: f32 = 28.;
pub const READER_TEXT_INDENT: f32 = READER_AVATAR_SIZE + 12.;
pub const READER_MIN: f32 = 300.;
pub const LIST_MIN: f32 = 320.;
pub const LIST_MAX: f32 = 448.;
pub const SPLITTER_WIDTH: f32 = 5.;
pub const ROW_INSET: f32 = 16.;
pub const COMPOSE_BODY_MIN: f32 = 180.;
pub const COMPOSE_QUOTE_BAR: f32 = 2.;
pub const COMPOSE_QUOTE_PADDING: f32 = 12.;
pub const COMPOSE_LIST_GAP: f32 = 6.;
pub const COMPOSE_LIST_MARKER_MIN: f32 = 18.;
pub const COMPOSE_LABEL_WIDTH: f32 = 74.;
pub const COMPOSE_FIELD_GAP: f32 = 8.;
pub const COMPOSE_WIDTH: f32 = 720.;
pub const COMPOSE_WIDTH_FRACTION: f32 = 0.66;
pub const COMPOSE_HEIGHT_FRACTION: f32 = 0.84;
pub const COMPOSE_HEIGHT: f32 = 700.;
pub const COMPOSE_MARGIN: f32 = 20.;
pub const DIALOG_RADIUS: f32 = 10.;
pub const TRASH_DIALOG_WIDTH: f32 = 520.;
pub const ICON_SIZE: f32 = 16.;
pub const ICON_CELL: f32 = 32.;
pub const TOOLTIP_OFFSET: f32 = 20.;
pub const FIELD_HEIGHT: f32 = 36.;
pub const FORM_TITLE_SIZE: f32 = 18.;
pub const ATTACHMENT_NAME_WIDTH: f32 = 220.;
pub const PAPER_INSET: f32 = 28.;
pub const PORT_FIELD_WIDTH: f32 = 96.;
pub const ACCOUNT_FORM_WIDTH: f32 = 440.;
pub const TOOLTIP_RADIUS: f32 = 6.;
pub const SETTINGS_RAIL_WIDTH: f32 = 232.;
pub const SETTINGS_MEASURE: f32 = 640.;
pub const SWITCH_WIDTH: f32 = 34.;
pub const SWITCH_HEIGHT: f32 = 20.;
pub const ACCOUNT_CARD_AVATAR: f32 = 32.;
pub const BACKDROP: u32 = 0x000000a6;

const fn inner_radius(outer: f32, inset: f32) -> f32 {
    if outer > inset { outer - inset } else { 0. }
}

/// Blends two `0xRRGGBB` colors; `amount` is the share of `a`.
pub fn mix(a: u32, b: u32, amount: f32) -> u32 {
    let channel = |shift: u32| {
        let (a, b) = (((a >> shift) & 0xff) as f32, ((b >> shift) & 0xff) as f32);
        ((a * amount + b * (1. - amount)).round() as u32) << shift
    };
    channel(16) | channel(8) | channel(0)
}

/// Formats a byte count the way the attachment list shows it.
pub fn file_size(bytes: u64) -> String {
    const UNITS: [&str; 3] = ["KB", "MB", "GB"];
    if bytes < 1024 {
        return format!("{bytes} B");
    }
    let mut value = bytes as f64 / 1024.;
    let mut unit = 0;
    while value >= 1024. && unit + 1 < UNITS.len() {
        value /= 1024.;
        unit += 1;
    }
    if value < 10. {
        format!("{value:.1} {}", UNITS[unit])
    } else {
        format!("{value:.0} {}", UNITS[unit])
    }
}

pub fn relative_date(date: u64, now: u64) -> String {
    let minutes = now.saturating_sub(date) / 60_000;
    match minutes {
        0 => "now".into(),
        1..60 => format!("{minutes}m"),
        60..1440 => format!("{}h", minutes / 60),
        _ => format!("{}d", minutes / 1440),
    }
}

const BRAND: &str = "brand/lockup-lumen.svg";
const BRAND_LIGHT: &str = "brand/lockup-mass.svg";

pub fn icon(name: &'static str) -> gpui::Svg {
    // Svg needs its own ink in GPUI; parent text color is not inherited.
    svg()
        .path(SharedString::from(format!("icon/{name}")))
        .size(px(ICON_SIZE))
        .flex_none()
        .text_color(rgb(palette().muted))
}

pub struct Assets;

impl AssetSource for Assets {
    fn load(&self, path: &str) -> gpui::Result<Option<Cow<'static, [u8]>>> {
        Ok(if path == BRAND {
            Some(Cow::Borrowed(
                include_bytes!("../../../public/brand/lockup-lumen.svg").as_slice(),
            ))
        } else if path == BRAND_LIGHT {
            Some(Cow::Borrowed(
                include_bytes!("../../../public/brand/lockup-mass.svg").as_slice(),
            ))
        } else {
            path.strip_prefix("icon/")
                .and_then(crate::icons::svg_bytes)
                .map(Cow::Owned)
        })
    }

    fn list(&self, path: &str) -> gpui::Result<Vec<SharedString>> {
        Ok(if path == "brand" {
            vec![BRAND.into(), BRAND_LIGHT.into()]
        } else {
            vec![]
        })
    }
}

pub fn brand() -> gpui::Svg {
    svg()
        .path(if is_dark() { BRAND } else { BRAND_LIGHT })
        .w(px(BRAND_WIDTH))
        .h(px(BRAND_HEIGHT))
        .flex_none()
        .text_color(rgb(palette().ink))
}

pub fn toolbar_group() -> Div {
    gpui::div().flex_none().flex().items_center().gap_0p5()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pointer_focus_has_no_outer_halo() {
        set_keyboard_focus(false);
        let mut control = focus_ring(gpui::div());
        assert!(
            control
                .style()
                .box_shadow
                .as_ref()
                .is_none_or(Vec::is_empty)
        );

        set_keyboard_focus(true);
        // Message checkboxes already have a muted border before focus.
        // Keyboard focus must visibly change it, not reapply the same color.
        let mut base = gpui::div().border_1().border_color(rgb(palette().muted));
        let unfocused_border = base.style().border_color;
        let mut control = focus_ring(base);
        assert!(
            control
                .style()
                .box_shadow
                .as_ref()
                .is_none_or(Vec::is_empty)
        );
        assert!(control.style().background.is_none());
        assert!(control.style().border_color.is_some());
        assert_ne!(control.style().border_color, unfocused_border);

        set_keyboard_focus(false);
        let mut control = focus_ring(gpui::div());
        assert!(
            control
                .style()
                .box_shadow
                .as_ref()
                .is_none_or(Vec::is_empty)
        );
    }

    fn luminance(color: u32) -> f64 {
        let linear = |shift| {
            let s = f64::from((color >> shift) & 0xffu32) / 255.;
            if s <= 0.04045 {
                s / 12.92
            } else {
                ((s + 0.055) / 1.055).powf(2.4)
            }
        };
        0.2126 * linear(16) + 0.7152 * linear(8) + 0.0722 * linear(0)
    }

    #[test]
    fn canonical_geometry_and_platform_fonts_stay_locked() {
        assert_eq!(VIEWPORT_RADIUS, 12.);
        assert_eq!(VIEWPORT_CONTENT_INSET, 8.);
        assert_eq!(VIEWPORT_TAB_RADIUS, 4.);
        assert_eq!(CONTROL_RADIUS, 6.);
        assert_eq!(SEGMENT_RADIUS, 4.);
        assert_eq!(CARD_RADIUS, 8.);
        assert_eq!(PRIMARY_RADIUS, 8.);
        assert_eq!(DIALOG_RADIUS, 10.);
        assert_eq!(TOOLTIP_RADIUS, 6.);
        assert_eq!(SUBJECT_SIZE, 20.);
        #[cfg(target_os = "macos")]
        assert_eq!(UI_FONT, ".SystemUIFont");
        #[cfg(not(target_os = "macos"))]
        assert_eq!(UI_FONT, "Inter");

        let spec: serde_json::Value =
            serde_json::from_str(include_str!("../../../.impeccable/design.json")).unwrap();
        let radii = &spec["radii"];
        assert_eq!(radii["viewport"].as_f64(), Some(VIEWPORT_RADIUS as f64));
        assert_eq!(
            radii["viewportTab"].as_f64(),
            Some(VIEWPORT_TAB_RADIUS as f64)
        );
        assert_eq!(radii["control"].as_f64(), Some(CONTROL_RADIUS as f64));
        assert_eq!(radii["segment"].as_f64(), Some(SEGMENT_RADIUS as f64));
        assert_eq!(radii["card"].as_f64(), Some(CARD_RADIUS as f64));
        assert_eq!(radii["primary"].as_f64(), Some(PRIMARY_RADIUS as f64));
        assert_eq!(radii["dialog"].as_f64(), Some(DIALOG_RADIUS as f64));
        assert_eq!(radii["tooltip"].as_f64(), Some(TOOLTIP_RADIUS as f64));

        assert_eq!(spec["typography"]["uiWindowsLinux"].as_str(), Some("Inter"));
        assert_eq!(spec["typography"]["mono"].as_str(), Some(META_FONT));

        let hex = |c: u32| format!("#{c:06x}");
        for (name, p) in [("light", LIGHT), ("dark", DARK)] {
            let colors = &spec["colors"][name];
            assert_eq!(colors["frame"].as_str(), Some(hex(p.frame).as_str()));
            assert_eq!(colors["pane"].as_str(), Some(hex(p.pane).as_str()));
            assert_eq!(colors["raised"].as_str(), Some(hex(p.raised).as_str()));
            assert_eq!(colors["soft"].as_str(), Some(hex(p.soft).as_str()));
            assert_eq!(colors["text"].as_str(), Some(hex(p.ink).as_str()));
            assert_eq!(colors["bodyText"].as_str(), Some(hex(p.body_ink).as_str()));
            assert_eq!(colors["textMuted"].as_str(), Some(hex(p.muted).as_str()));
            assert_eq!(colors["separator"].as_str(), Some(hex(p.rule).as_str()));
            assert_eq!(colors["selectedRow"].as_str(), Some(hex(p.selected).as_str()));
            assert_eq!(colors["accent"].as_str(), Some(hex(p.accent).as_str()));
            assert_eq!(
                colors["controlBorder"].as_str(),
                Some(hex(p.control_border).as_str())
            );
            assert_eq!(
                colors["controlHover"].as_str(),
                Some(hex(p.control_hover).as_str())
            );
        }

        let design_md = include_str!("../../../DESIGN.md");
        for token in [
            "#f1f2f4",
            "#0b0c0e",
            "#111215",
            "#2459ba",
            "#7aa2ff",
            "Inter",
            "Geist Mono",
            ".SystemUIFont",
        ] {
            assert!(
                design_md.contains(token),
                "DESIGN.md missing canonical token {token}"
            );
        }
    }

    #[test]
    fn accent_presets_meet_aa_in_both_appearances() {
        let contrast = |fg, bg| {
            let (fg, bg) = (luminance(fg), luminance(bg));
            (fg.max(bg) + 0.05) / (fg.min(bg) + 0.05)
        };
        for p in LIGHT_PRESETS.into_iter().chain(DARK_PRESETS) {
            assert!(
                contrast(p.primary_ink, p.primary) >= 4.5,
                "primary {:06x} on {:06x}",
                p.primary_ink,
                p.primary
            );
            assert!(
                contrast(p.primary_ink, p.primary_hover) >= 4.5,
                "primary_hover {:06x} on {:06x}",
                p.primary_ink,
                p.primary_hover
            );
            assert!(
                contrast(p.accent, p.pane) >= 4.5,
                "accent {:06x} on {:06x}",
                p.accent,
                p.pane
            );
            assert!(
                contrast(p.accent, p.accent_wash) >= 4.5,
                "accent {:06x} on wash {:06x}",
                p.accent,
                p.accent_wash
            );
        }
    }

    #[test]
    fn canonical_controls_meet_aa_in_both_appearances() {
        let contrast = |fg, bg| {
            let (fg, bg) = (luminance(fg), luminance(bg));
            (fg.max(bg) + 0.05) / (fg.min(bg) + 0.05)
        };
        for p in [LIGHT, DARK] {
            for ink in p.category_ink {
                assert!(contrast(ink, p.pane) >= 4.5, "category {ink:06x} on {:06x}", p.pane);
                assert!(contrast(ink, p.soft) >= 4.5, "category {ink:06x} on {:06x}", p.soft);
            }
            let selected = mix(
                p.nav_selected >> 8,
                p.frame,
                (p.nav_selected & 0xff) as f32 / 255.,
            );
            for ink in [p.ink, p.nav_ink] {
                assert!(
                    contrast(ink, selected) >= 4.5,
                    "{ink:06x} on {selected:06x}"
                );
            }
            assert!(contrast(p.muted, selected) >= 3.);
            for (fg, bg) in [
                (p.primary_ink, p.primary),
                (p.primary_ink, p.primary_hover),
                (p.ink, p.raised),
                (p.ink, p.pane),
                (p.ink, p.control_hover),
                (p.ink, p.accent_wash),
                (p.control_disabled, p.raised),
                (p.control_disabled, p.pane),
                (p.muted, p.raised),
                (p.muted, p.control_hover),
                (p.muted, p.pane),
                (p.muted, p.selected),
                (p.muted, p.accent_wash),
                (p.read_ink, p.pane),
                (p.read_ink, p.selected),
                (p.read_ink, p.accent_wash),
                (p.ink, p.selected),
                (p.ink, p.accent_wash),
                (p.accent, p.accent_wash),
                (0xffffff, CAPTION_CLOSE_HOVER),
                (p.ink, p.frame),
                (p.nav_ink, p.frame),
                (p.muted, p.frame),
                (
                    p.muted,
                    mix(
                        p.nav_selected >> 8,
                        p.frame,
                        (p.nav_selected & 0xff) as f32 / 255.,
                    ),
                ),
                (p.ink, p.control_hover),
                (p.body_ink, p.pane),
                (p.danger, p.pane),
                (p.success, p.pane),
                (p.warning, p.pane),
            ] {
                assert!(contrast(fg, bg) >= 4.5, "{fg:06x} on {bg:06x}");
            }
            for (fg, bg) in [
                (p.control_border, p.pane),
                (p.control_border, p.raised),
                (p.control_border, p.control_hover),
                (p.control_border, p.accent_wash),
                (p.accent, p.pane),
                (p.accent, p.control_hover),
                (p.accent, p.raised),
                (p.accent, p.pane),
                (p.accent, p.selected),
                (p.primary_ink, p.primary),
                (p.pane, p.control_border),
            ] {
                assert!(contrast(fg, bg) >= 3., "{fg:06x} on {bg:06x}");
            }
            // Segmented control active pill must stay lighter than its track in both themes.
            assert!(
                luminance(LIGHT.raised) > luminance(LIGHT.soft),
                "light active segment must lift above soft track"
            );
            assert!(
                luminance(DARK.soft) > luminance(DARK.pane),
                "dark active segment must lift above recessed pane track"
            );
        }
    }
}

pub fn mark_corners<T: Styled>(element: T, small: f32, large: f32) -> T {
    element
        .rounded_tl(px(small))
        .rounded_tr(px(large))
        .rounded_br(px(small))
        .rounded_bl(px(large))
}

pub fn mark<T: Styled>(element: T) -> T {
    element.rounded(px(PRIMARY_RADIUS))
}

pub fn hover() -> Hsla {
    rgb(palette().control_hover).into()
}

/// A quiet neutral indicator for keyboard navigation only. Pointer presses
/// and auto-focused dialog controls do not acquire the old blue outer halo.
/// Callers reserve a border in their base style, so focus changes only color,
/// never geometry. Unlike a shadow, a border cannot fill transparent controls.
pub fn focus_ring<T: Styled>(element: T) -> T {
    if !KEYBOARD_FOCUS.load(Ordering::Relaxed) {
        return element;
    }
    element.border_color(rgb(palette().ink))
}

/// Paint the rounded pane without a window-sized rounded/bordered quad. Only
/// four 12px corner tiles use the SDF shader's curved-edge work. The three
/// flat strips do not overlap, avoiding a second full-center fill on software
/// renderers.
/// No corner-cover overlays: the real native frame shows through the cutouts.
pub fn viewport_surface() -> impl gpui::IntoElement {
    gpui::canvas(
        |_, _, _| (),
        |bounds, (), window, _| {
            use gpui::{Bounds, fill, size};
            let r = px(VIEWPORT_RADIUS)
                .min(bounds.size.width / 2.)
                .min(bounds.size.height / 2.);
            let color = rgb(palette().pane);
            window.paint_quad(fill(
                Bounds::new(
                    bounds.origin + point(r, px(0.)),
                    size(bounds.size.width - r * 2., bounds.size.height),
                ),
                color,
            ));
            for x in [bounds.left(), bounds.right() - r] {
                window.paint_quad(fill(
                    Bounds::new(
                        point(x, bounds.top() + r),
                        size(r, bounds.size.height - r * 2.),
                    ),
                    color,
                ));
            }
            for x in [bounds.left(), bounds.right() - r * 2.] {
                for y in [bounds.top(), bounds.bottom() - r * 2.] {
                    window.paint_quad(
                        fill(Bounds::new(point(x, y), size(r * 2., r * 2.)), color).corner_radii(r),
                    );
                }
            }
        },
    )
    .absolute()
    // Anchor to the viewport, not its padded content's static position.
    // Otherwise the 1px content edge also insets this background canvas.
    .top_0()
    .left_0()
    .size_full()
}

pub fn menu_shadow<T: Styled>(element: T) -> T {
    element.shadow(vec![BoxShadow {
        color: rgba(if is_dark() { 0x00000080 } else { 0x15051024 }).into(),
        offset: point(px(0.), px(8.)),
        blur_radius: px(28.),
        spread_radius: px(0.),
    }])
}

pub fn avatar(label: String, index: usize, size: f32) -> Div {
    let (fill, ink) = (palette().soft, palette().category_ink[index % 6]);
    mark_corners(gpui::div(), size * 0.18, size * 0.46)
        .size(px(size))
        .flex_none()
        .flex()
        .items_center()
        .justify_center()
        .bg(rgb(fill))
        .text_color(rgb(ink))
        .text_size(px(LABEL_SIZE))
        .child(label)
}
