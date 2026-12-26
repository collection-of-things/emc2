use std::{
    borrow::Cow,
    sync::{
        LazyLock, RwLock,
        atomic::{AtomicBool, AtomicU8, Ordering},
    },
};

use emc2_gpui_prototype::{
    custom_themes::{CustomPalette, CustomTheme, PaletteField, ThemeScheme, contrast_ratio_u32},
    sidebar_layout::{
        AccentColor, AppearancePrefs, DEFAULT_WINDOW_OPACITY, Density, DesignSystem, ThemePreset,
        ViewportEdges, WindowTransparency,
    },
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
    pub link: u32,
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
    frame: 0xf7f7f5,
    pane: 0xffffff,
    raised: 0xffffff,
    soft: 0xf1f1ef,
    ink: 0x1f1f1e,
    body_ink: 0x2c2c2a,
    nav_ink: 0x2f2f2d,
    read_ink: 0x52524f,
    muted: 0x656461,
    rule: 0xebebea,
    selected: 0xebebea,
    nav_selected: 0x1f1f1e0e,
    accent: 0x1864b4,
    link: 0x1864b4,
    accent_wash: 0xebebea,
    text_selection: 0xd8e8fa,
    primary: 0x1864b4,
    primary_hover: 0x135194,
    primary_ink: 0xffffff,
    control_border: 0x787774,
    quiet_border: 0xe6e6e3,
    control_disabled: 0x73726e,
    control_hover: 0xf1f1ef,
    category_ink: [0x1864b4, 0x5b4db7, 0x8a5812, 0x2f6b55, 0x1d6878, 0xa8324a],
    danger: 0xb4233c,
    success: 0x216a4c,
    warning: 0x8a5812,
};

pub const DARK: Palette = Palette {
    frame: 0x141414,
    pane: 0x191919,
    raised: 0x202020,
    soft: 0x252525,
    ink: 0xededed,
    body_ink: 0xe0e0e0,
    nav_ink: 0xdcdcdc,
    read_ink: 0xb4b4b4,
    muted: 0x9c9c9c,
    rule: 0x282828,
    selected: 0x2a2a2a,
    nav_selected: 0xffffff18,
    accent: 0x529cca,
    link: 0x529cca,
    accent_wash: 0x262626,
    text_selection: 0x2d4356,
    primary: 0x529cca,
    primary_hover: 0x68aed8,
    primary_ink: 0x111111,
    control_border: 0x7e7e7e,
    quiet_border: 0x2c2c2c,
    control_disabled: 0x8a8a8a,
    control_hover: 0x242424,
    category_ink: [0x529cca, 0xa899ff, 0xe8b974, 0x7fd4a8, 0x6ec9d8, 0xf28b9c],
    danger: 0xf28b9c,
    success: 0x7fd4a8,
    warning: 0xe8b974,
};

// The prototype has one native window; resolving at render time also updates
// independently rendered text inputs, icons, tooltips and hover callbacks.
static DARK_MODE: AtomicBool = AtomicBool::new(false);
static THEME_PRESET: AtomicU8 = AtomicU8::new(1); // ThemePreset::Graphite
static DESIGN_SYSTEM: AtomicU8 = AtomicU8::new(0); // DesignSystem::Minimal
static ACCENT_COLOR: AtomicU8 = AtomicU8::new(1); // AccentColor::Blue
static TRANSPARENCY: AtomicU8 = AtomicU8::new(0); // WindowTransparency::Off
static WINDOW_OPACITY: AtomicU8 = AtomicU8::new(DEFAULT_WINDOW_OPACITY);
static FLUSH_VIEWPORT: AtomicBool = AtomicBool::new(false);
static COMPACT_DENSITY: AtomicBool = AtomicBool::new(false);
static ANIMATIONS_ENABLED: AtomicBool = AtomicBool::new(true);
/// Linux answers a moment after launch, so nothing moves there until it has.
static REDUCED_MOTION: AtomicBool = AtomicBool::new(cfg!(target_os = "linux"));
// Like appearance, input modality belongs to the single native window. A
// pointer click (including programmatic focus after it) must not draw a halo.
static KEYBOARD_FOCUS: AtomicBool = AtomicBool::new(false);

const LUMEN_LIGHT: Palette = Palette {
    frame: 0xf8e8e8,
    pane: 0xfff7f6,
    raised: 0xfffcfb,
    soft: 0xf5e8e8,
    ink: 0x181016,
    body_ink: 0x2d2028,
    nav_ink: 0x261a22,
    read_ink: 0x4a3a44,
    muted: 0x624e5a,
    rule: 0xeadcde,
    selected: 0xf2e3eb,
    nav_selected: 0x15051010,
    accent: 0x2459ba,
    link: 0x2459ba,
    accent_wash: 0xf2e3eb,
    text_selection: 0xe6d3dd,
    primary: 0x2459ba,
    primary_hover: 0x1c499c,
    primary_ink: 0xffffff,
    control_border: 0x826d79,
    quiet_border: 0xeadcde,
    control_disabled: 0x6b5763,
    control_hover: 0xf2e3e3,
    category_ink: LIGHT.category_ink,
    danger: 0xb4233c,
    success: 0x216a4c,
    warning: 0x8a5812,
};

const LUMEN_DARK: Palette = Palette {
    frame: 0x150510,
    pane: 0x1a0914,
    raised: 0x24121e,
    soft: 0x2c1724,
    ink: 0xfff3f2,
    body_ink: 0xf0dfe2,
    nav_ink: 0xe8d4dc,
    read_ink: 0xc8b2bc,
    muted: 0xa88f9b,
    rule: 0x36202e,
    selected: 0x2b182a,
    nav_selected: 0xfff3f224,
    accent: 0x7aa2ff,
    link: 0x7aa2ff,
    accent_wash: 0x2b182a,
    text_selection: 0x3d243b,
    primary: 0x7aa2ff,
    primary_hover: 0x96b6ff,
    primary_ink: 0x150510,
    control_border: 0x856d79,
    quiet_border: 0x3a2432,
    control_disabled: 0x9b838f,
    control_hover: 0x36202d,
    category_ink: DARK.category_ink,
    danger: 0xf28b9c,
    success: 0x7fd4a8,
    warning: 0xe8b974,
};

const MIDNIGHT_LIGHT: Palette = Palette {
    frame: 0xe1e7f3,
    pane: 0xfdfdff,
    raised: 0xffffff,
    soft: 0xedf1fa,
    ink: 0x141824,
    body_ink: 0x262c3b,
    nav_ink: 0x1f2533,
    read_ink: 0x414859,
    muted: 0x565e70,
    rule: 0xdce2ef,
    selected: 0xe4ecfb,
    nav_selected: 0x10182812,
    accent: 0x2459ba,
    link: 0x2459ba,
    accent_wash: 0xe4ecfb,
    text_selection: 0xd6e2f7,
    primary: 0x2459ba,
    primary_hover: 0x1c499c,
    primary_ink: 0xffffff,
    control_border: 0x737c8f,
    quiet_border: 0xdce2ef,
    control_disabled: 0x626a7d,
    control_hover: 0xe6ecf7,
    category_ink: LIGHT.category_ink,
    danger: 0xb4233c,
    success: 0x216a4c,
    warning: 0x8a5812,
};

const MIDNIGHT_DARK: Palette = Palette {
    frame: 0x050813,
    pane: 0x0e1017,
    raised: 0x171a24,
    soft: 0x1e2230,
    ink: 0xf2f5fc,
    body_ink: 0xd8deeb,
    nav_ink: 0xdfe4f0,
    read_ink: 0xb9c0d1,
    muted: 0x949db0,
    rule: 0x252a3a,
    selected: 0x1a263e,
    nav_selected: 0xf0f4ff24,
    accent: 0x7aa2ff,
    link: 0x7aa2ff,
    accent_wash: 0x1a263e,
    text_selection: 0x283c63,
    primary: 0x7aa2ff,
    primary_hover: 0x96b6ff,
    primary_ink: 0x050813,
    control_border: 0x6f788c,
    quiet_border: 0x292f40,
    control_disabled: 0x8891a6,
    control_hover: 0x252b3b,
    category_ink: DARK.category_ink,
    danger: 0xf28b9c,
    success: 0x7fd4a8,
    warning: 0xe8b974,
};

const FOREST_LIGHT: Palette = Palette {
    frame: 0xdfeae3,
    pane: 0xfdfefd,
    raised: 0xffffff,
    soft: 0xecf3ee,
    ink: 0x141f18,
    body_ink: 0x26352c,
    nav_ink: 0x1e2c24,
    read_ink: 0x3f5046,
    muted: 0x4d5f54,
    rule: 0xd8e4dc,
    selected: 0xe5efe8,
    nav_selected: 0x0f1f1612,
    accent: 0x2459ba,
    link: 0x2459ba,
    accent_wash: 0xe5efe8,
    text_selection: 0xd6e6dc,
    primary: 0x2459ba,
    primary_hover: 0x1c499c,
    primary_ink: 0xffffff,
    control_border: 0x6e8075,
    quiet_border: 0xd8e4dc,
    control_disabled: 0x5e7065,
    control_hover: 0xe4efe8,
    category_ink: LIGHT.category_ink,
    danger: 0xb4233c,
    success: 0x216a4c,
    warning: 0x8a5812,
};

const FOREST_DARK: Palette = Palette {
    frame: 0x040906,
    pane: 0x0d120f,
    raised: 0x161d19,
    soft: 0x1d2621,
    ink: 0xf2f7f4,
    body_ink: 0xd8e3dc,
    nav_ink: 0xdfe8e2,
    read_ink: 0xb7c7bd,
    muted: 0x91a398,
    rule: 0x243029,
    selected: 0x192a22,
    nav_selected: 0xf0faf324,
    accent: 0x7aa2ff,
    link: 0x7aa2ff,
    accent_wash: 0x192a22,
    text_selection: 0x274034,
    primary: 0x7aa2ff,
    primary_hover: 0x96b6ff,
    primary_ink: 0x040906,
    control_border: 0x6d7f74,
    quiet_border: 0x28362e,
    control_disabled: 0x85978c,
    control_hover: 0x243029,
    category_ink: DARK.category_ink,
    danger: 0xf28b9c,
    success: 0x7fd4a8,
    warning: 0xe8b974,
};

pub fn accent_swatch(accent: AccentColor, dark: bool) -> u32 {
    match (accent, dark) {
        (AccentColor::Energy, false) => 0xa50685,
        (AccentColor::Energy, true) => 0xf078d0,
        (AccentColor::Blue, false) => LIGHT.accent,
        (AccentColor::Blue, true) => DARK.accent,
        (AccentColor::Purple, false) => 0x6d35d4,
        (AccentColor::Purple, true) => 0xb39dff,
        (AccentColor::Pink, false) => 0xb91c63,
        (AccentColor::Pink, true) => 0xf786bf,
        (AccentColor::Orange, false) => 0xb84309,
        (AccentColor::Orange, true) => 0xfb9c52,
        (AccentColor::Green, false) => 0x16793b,
        (AccentColor::Green, true) => 0x5ee08e,
        (AccentColor::Graphite, false) => 0x4e525c,
        (AccentColor::Graphite, true) => 0xb4b8c2,
    }
}

fn base_palette(dark: bool, preset: ThemePreset) -> Palette {
    match (preset, dark) {
        (ThemePreset::Lumen, false) => LUMEN_LIGHT,
        (ThemePreset::Lumen, true) => LUMEN_DARK,
        (ThemePreset::Graphite, false) => LIGHT,
        (ThemePreset::Graphite, true) => DARK,
        (ThemePreset::Midnight, false) => MIDNIGHT_LIGHT,
        (ThemePreset::Midnight, true) => MIDNIGHT_DARK,
        (ThemePreset::Forest, false) => FOREST_LIGHT,
        (ThemePreset::Forest, true) => FOREST_DARK,
    }
}

fn build_palette(dark: bool, preset: ThemePreset, accent: AccentColor) -> Palette {
    if preset == ThemePreset::Graphite && accent == AccentColor::Blue {
        return if dark { DARK } else { LIGHT };
    }
    let mut palette = base_palette(dark, preset);
    let accent_color = accent_swatch(accent, dark);
    let wash = mix(accent_color, palette.pane, if dark { 0.14 } else { 0.09 });
    palette.accent = accent_color;
    palette.link = accent_color;
    palette.primary = accent_color;
    palette.primary_hover = if dark {
        mix(0xffffff, accent_color, 0.20)
    } else {
        mix(0x000000, accent_color, 0.18)
    };
    palette.primary_ink = if dark { palette.frame } else { 0xffffff };
    palette.selected = wash;
    palette.accent_wash = wash;
    palette.text_selection = mix(accent_color, palette.pane, if dark { 0.24 } else { 0.18 });
    palette.category_ink[0] = accent_color;
    palette
}

static PALETTES: LazyLock<[[[Palette; 7]; 4]; 2]> = LazyLock::new(|| {
    std::array::from_fn(|dark_idx| {
        let dark = dark_idx == 1;
        std::array::from_fn(|preset_idx| {
            let preset = ThemePreset::from_index(preset_idx);
            std::array::from_fn(|accent_idx| {
                let accent = AccentColor::from_index(accent_idx);
                build_palette(dark, preset, accent)
            })
        })
    })
});

#[derive(Default)]
struct CustomPaletteState {
    active: Option<(Palette, Palette)>,
    preview: Option<(bool, Palette)>,
}

static CUSTOM_PALETTE: LazyLock<RwLock<CustomPaletteState>> =
    LazyLock::new(|| RwLock::new(CustomPaletteState::default()));

/// Converts a user-defined 12-color custom palette into a full GPUI semantic palette,
/// enforcing a minimum 3:1 control-border edge against the pane surface.
pub fn palette_from_custom(custom: &CustomPalette, dark: bool) -> Palette {
    let base = if dark { DARK } else { LIGHT };
    let canvas = custom.color_u32(PaletteField::Canvas);
    let surface = custom.color_u32(PaletteField::Surface);
    let raised = custom.color_u32(PaletteField::Raised);
    let text = custom.color_u32(PaletteField::Text);
    let secondary_text = custom.color_u32(PaletteField::SecondaryText);
    let muted_text = custom.color_u32(PaletteField::MutedText);
    let accent = custom.color_u32(PaletteField::Accent);
    let link = custom.color_u32(PaletteField::Link);
    let border = custom.color_u32(PaletteField::Border);
    let danger = custom.color_u32(PaletteField::Danger);
    let reason = custom.color_u32(PaletteField::Reason);

    let edge = if contrast_ratio_u32(border, surface) >= contrast_ratio_u32(muted_text, surface) {
        border
    } else {
        muted_text
    };
    let control_border = if contrast_ratio_u32(edge, surface) >= 3.0 {
        edge
    } else {
        text
    };

    let primary_ink = if contrast_ratio_u32(0xffffff, accent) >= contrast_ratio_u32(0x0b0c0e, accent)
    {
        0xffffff
    } else {
        0x0b0c0e
    };
    let primary_hover = if dark {
        mix(0xffffff, accent, 0.20)
    } else {
        mix(0x000000, accent, 0.18)
    };
    let wash = mix(accent, surface, if dark { 0.14 } else { 0.09 });
    let soft = mix(text, surface, if dark { 0.06 } else { 0.035 });
    let control_hover = mix(text, surface, if dark { 0.08 } else { 0.05 });
    let nav_ink = if contrast_ratio_u32(secondary_text, canvas) >= 4.5 {
        secondary_text
    } else if contrast_ratio_u32(text, canvas) >= 4.5 {
        text
    } else if contrast_ratio_u32(0xffffff, canvas) >= contrast_ratio_u32(0x1d1d1f, canvas) {
        0xffffff
    } else {
        0x1d1d1f
    };
    let nav_alpha: u32 = if contrast_ratio_u32(0xffffff, canvas)
        >= contrast_ratio_u32(0x1d1d1f, canvas)
    {
        0x24
    } else {
        0x10
    };
    let mut category_ink = base.category_ink;
    category_ink[0] = link;
    category_ink[5] = reason;

    Palette {
        frame: canvas,
        pane: surface,
        raised,
        soft,
        ink: text,
        body_ink: text,
        nav_ink,
        read_ink: secondary_text,
        muted: muted_text,
        rule: border,
        selected: wash,
        nav_selected: (nav_ink << 8) | nav_alpha,
        accent,
        link,
        accent_wash: wash,
        text_selection: mix(accent, surface, if dark { 0.24 } else { 0.18 }),
        primary: accent,
        primary_hover,
        primary_ink,
        control_border,
        quiet_border: border,
        control_disabled: muted_text,
        control_hover,
        category_ink,
        danger,
        success: base.success,
        warning: base.warning,
    }
}

pub fn set_custom_theme(theme: Option<&CustomTheme>) {
    if let Ok(mut state) = CUSTOM_PALETTE.write() {
        state.active = theme.map(|t| {
            (
                palette_from_custom(&t.palettes.dark, true),
                palette_from_custom(&t.palettes.light, false),
            )
        });
    }
}

pub fn set_preview_palette(preview: Option<(ThemeScheme, &CustomPalette)>) {
    if let Ok(mut state) = CUSTOM_PALETTE.write() {
        state.preview = preview.map(|(scheme, custom)| {
            let dark = scheme.is_dark();
            (dark, palette_from_custom(custom, dark))
        });
    }
}

pub fn clear_preview() {
    if let Ok(mut state) = CUSTOM_PALETTE.write() {
        state.preview = None;
    }
}

/// Whether the last input was a key press rather than the pointer.
pub fn keyboard_focus() -> bool {
    KEYBOARD_FOCUS.load(Ordering::Relaxed)
}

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
    if let Ok(state) = CUSTOM_PALETTE.read()
        && let Some((preview_dark, _)) = state.preview
    {
        return preview_dark;
    }
    DARK_MODE.load(Ordering::Relaxed)
}
pub fn set_dark(dark: bool) {
    DARK_MODE.store(dark, Ordering::Relaxed);
}
pub fn preset() -> ThemePreset {
    ThemePreset::from_index(THEME_PRESET.load(Ordering::Relaxed) as usize)
}
pub fn set_preset(preset: ThemePreset) {
    THEME_PRESET.store(preset.index() as u8, Ordering::Relaxed);
}
pub fn design_system() -> DesignSystem {
    DesignSystem::from_index(DESIGN_SYSTEM.load(Ordering::Relaxed) as usize)
}
pub fn set_design_system(system: DesignSystem) {
    DESIGN_SYSTEM.store(system.index() as u8, Ordering::Relaxed);
}
/// Corner radius of buttons, fields, rows and other controls.
pub fn control_radius() -> f32 {
    match design_system() {
        DesignSystem::Minimal => CONTROL_RADIUS,
        DesignSystem::Skeuomorphic => 8.,
        DesignSystem::Glass => 10.,
        DesignSystem::Brutalist => 0.,
        DesignSystem::Soft => 11.,
    }
}
/// Corner radius of cards and menus.
pub fn card_radius() -> f32 {
    match design_system() {
        DesignSystem::Minimal => CARD_RADIUS,
        DesignSystem::Skeuomorphic => 11.,
        DesignSystem::Glass => 14.,
        DesignSystem::Brutalist => 0.,
        DesignSystem::Soft => 16.,
    }
}
/// Corner radius of the filled primary action.
pub fn primary_radius() -> f32 {
    match design_system() {
        DesignSystem::Minimal => PRIMARY_RADIUS,
        _ => control_radius(),
    }
}
/// Corner radius of dialogs and the composer.
pub fn dialog_radius() -> f32 {
    match design_system() {
        DesignSystem::Minimal => DIALOG_RADIUS,
        DesignSystem::Skeuomorphic => 13.,
        DesignSystem::Glass => 16.,
        DesignSystem::Brutalist => 0.,
        DesignSystem::Soft => 18.,
    }
}
/// Corner radius of tooltips.
pub fn tooltip_radius() -> f32 {
    TOOLTIP_RADIUS.min(control_radius())
}
/// Corner radius of the pane that holds mail, Settings and work pages.
pub fn viewport_radius() -> f32 {
    match design_system() {
        DesignSystem::Minimal | DesignSystem::Skeuomorphic => VIEWPORT_RADIUS,
        DesignSystem::Glass => 16.,
        DesignSystem::Brutalist => 0.,
        DesignSystem::Soft => 18.,
    }
}
/// Corner radius of the category tabs, concentric with [`viewport_radius`].
pub fn viewport_tab_radius() -> f32 {
    inner_radius(viewport_radius(), VIEWPORT_CONTENT_INSET)
}
/// Corner radius of an item nested inside a control or menu.
pub fn segment_radius() -> f32 {
    inner_radius(control_radius(), 2.)
}
pub fn surface_border(palette: Palette) -> Hsla {
    match design_system() {
        DesignSystem::Minimal => rgb(palette.rule).into(),
        DesignSystem::Skeuomorphic => ink_alpha(palette, 0x26),
        DesignSystem::Glass => ink_alpha(palette, 0x1c),
        DesignSystem::Brutalist => rgb(palette.ink).into(),
        DesignSystem::Soft => ink_alpha(palette, 0x10),
    }
}

/// The palette ink at `alpha`. Borders built from it read the same way over
/// light and dark surfaces, unlike separate black and white hairlines.
fn ink_alpha(palette: Palette, alpha: u32) -> Hsla {
    rgba((palette.ink << 8) | alpha).into()
}

/// The fill of a control or raised surface in the active design system: glass
/// lets the frame through, skeuomorphic catches light along its top edge.
pub fn fill(base: u32) -> gpui::Background {
    match design_system() {
        DesignSystem::Glass => glass_fill(base, 0xc8).into(),
        DesignSystem::Skeuomorphic => gpui::linear_gradient(
            180.,
            gpui::linear_color_stop(rgb(mix(0xffffff, base, 0.08)), 0.),
            gpui::linear_color_stop(rgb(mix(0x000000, base, 0.05)), 1.),
        ),
        _ => rgb(base).into(),
    }
}

/// One soft drop shadow. Only the strength changes between modes: the offset
/// and blur stay the same, and dark mode never swaps the shadow for a glow.
fn drop_shadow(light: u32, dark: u32, y: f32, blur: f32) -> BoxShadow {
    BoxShadow {
        color: rgba(if is_dark() { dark } else { light }).into(),
        offset: point(px(0.), px(y)),
        blur_radius: px(blur),
        spread_radius: px(0.),
    }
}

/// A crisp shadow edge. GPUI paints nothing at all for a blur of zero.
pub const HARD_SHADOW_BLUR: f32 = 0.5;

fn hard_shadow(palette: Palette, offset: f32) -> BoxShadow {
    BoxShadow {
        color: rgb(palette.ink).into(),
        offset: point(px(offset), px(offset)),
        blur_radius: px(HARD_SHADOW_BLUR),
        spread_radius: px(0.),
    }
}

/// Resting shadow of cards and raised panels.
pub fn surface_shadows(palette: Palette) -> Vec<BoxShadow> {
    match design_system() {
        DesignSystem::Minimal => Vec::new(),
        DesignSystem::Skeuomorphic => vec![drop_shadow(0x0000002a, 0x00000080, 3., 7.)],
        DesignSystem::Glass => vec![drop_shadow(0x0000001c, 0x00000060, 6., 18.)],
        DesignSystem::Brutalist => vec![hard_shadow(palette, 3.)],
        DesignSystem::Soft => vec![drop_shadow(0x0000001a, 0x0000005c, 6., 16.)],
    }
}

/// Resting shadow of buttons and the active segment.
pub fn button_shadows(palette: Palette) -> Vec<BoxShadow> {
    match design_system() {
        DesignSystem::Minimal => Vec::new(),
        DesignSystem::Skeuomorphic => vec![drop_shadow(0x00000033, 0x00000080, 1., 3.)],
        DesignSystem::Glass => vec![drop_shadow(0x00000014, 0x00000048, 2., 8.)],
        DesignSystem::Brutalist => vec![hard_shadow(palette, 2.)],
        DesignSystem::Soft => vec![drop_shadow(0x00000014, 0x00000048, 3., 10.)],
    }
}

/// Applies the design system's border width and color.
pub fn outline<E: Styled>(element: E) -> E {
    let element = if design_system() == DesignSystem::Brutalist {
        element.border_2()
    } else {
        element.border_1()
    };
    element.border_color(surface_border(palette()))
}

/// Border and resting shadow of a filled button. Minimal keeps only a clear
/// border, so keyboard focus changes its color and not the layout.
pub fn button_frame<E: Styled>(element: E) -> E {
    if design_system() == DesignSystem::Minimal {
        element.border_1().border_color(gpui::transparent_black())
    } else {
        outline(element).shadow(button_shadows(palette()))
    }
}

/// Dresses a card-like panel: radius, border, fill and resting shadow. Every
/// raised surface in the app goes through this, so a design system change
/// reaches all of them.
pub fn surface<E: Styled>(element: E) -> E {
    let palette = palette();
    let fill: Hsla = if design_system() == DesignSystem::Glass {
        glass_fill(palette.raised, 0xc8)
    } else {
        rgb(palette.raised).into()
    };
    outline(element)
        .rounded(px(card_radius()))
        .bg(fill)
        .shadow(surface_shadows(palette))
}

/// Dresses a quiet panel nested inside a card, such as inline help.
pub fn inset<E: Styled>(element: E) -> E {
    outline(element)
        .rounded(px(control_radius()))
        .bg(rgb(palette().soft))
}

/// Dresses a dialog or the composer: a [`surface`] that floats above others.
pub fn floating_surface<E: Styled>(element: E) -> E {
    let palette = palette();
    menu_shadow(outline(element))
        .rounded(px(dialog_radius()))
        .bg(rgb(palette.raised))
}

/// A resting fill nudged toward the ink. Light fills darken and dark fills
/// lighten by the same share, so states read equally in both modes.
pub fn state_fill(base: u32, amount: f32) -> u32 {
    mix(palette().ink, base, amount)
}
/// Fill of a tonal control under the pointer.
pub fn hover_fill(base: u32) -> u32 {
    state_fill(base, 0.07)
}
/// Fill of a tonal control while pressed.
pub fn pressed_fill(base: u32) -> u32 {
    state_fill(base, 0.13)
}
/// Fill of a text field, visible against cards and the pane without a border.
pub fn field_fill() -> u32 {
    let palette = palette();
    mix(palette.ink, palette.raised, 0.07)
}
/// Shape of a text field. Its border slot stays reserved, so the accent line of
/// the active field never moves anything. Set the border color after this.
pub fn field_frame<T: Styled>(element: T) -> T {
    let element = if design_system() == DesignSystem::Minimal {
        element.border_1().border_color(gpui::transparent_black())
    } else {
        outline(element)
    };
    element.rounded(px(control_radius()))
}
/// Trough of segmented controls.
pub fn segment_track() -> u32 {
    let palette = palette();
    mix(palette.ink, palette.raised, 0.07)
}
/// Active segment: always the lighter tone, raised out of its trough.
pub fn segment_pill() -> u32 {
    let palette = palette();
    if is_dark() {
        mix(palette.ink, palette.raised, 0.2)
    } else {
        palette.raised
    }
}
pub fn glass_fill(base: u32, alpha: u32) -> Hsla {
    rgba((base << 8) | (alpha & 0xff)).into()
}
pub fn accent() -> AccentColor {
    AccentColor::from_index(ACCENT_COLOR.load(Ordering::Relaxed) as usize)
}
pub fn set_accent(accent: AccentColor) {
    ACCENT_COLOR.store(accent.index() as u8, Ordering::Relaxed);
}
pub fn transparency() -> WindowTransparency {
    WindowTransparency::from_index(TRANSPARENCY.load(Ordering::Relaxed) as usize)
}
pub fn set_transparency(value: WindowTransparency) {
    TRANSPARENCY.store(value.index() as u8, Ordering::Relaxed);
}
pub fn window_opacity() -> u8 {
    WINDOW_OPACITY.load(Ordering::Relaxed).min(100)
}
pub fn set_window_opacity(opacity: u8) {
    WINDOW_OPACITY.store(opacity.min(100), Ordering::Relaxed);
}
pub fn flush_viewport() -> bool {
    FLUSH_VIEWPORT.load(Ordering::Relaxed)
}
pub fn set_viewport_edges(edges: ViewportEdges) {
    FLUSH_VIEWPORT.store(edges == ViewportEdges::Flush, Ordering::Relaxed);
}
pub fn compact_density() -> bool {
    COMPACT_DENSITY.load(Ordering::Relaxed)
}
pub fn set_density(density: Density) {
    COMPACT_DENSITY.store(density == Density::Compact, Ordering::Relaxed);
}
pub fn animations_enabled() -> bool {
    ANIMATIONS_ENABLED.load(Ordering::Relaxed)
}
pub fn set_animations_enabled(enabled: bool) {
    ANIMATIONS_ENABLED.store(enabled, Ordering::Relaxed);
}
/// Whether the system asks for less movement. Fades stay; travel is dropped.
pub fn reduced_motion() -> bool {
    REDUCED_MOTION.load(Ordering::Relaxed)
}
/// Rereads the system motion preference, at launch and when the window is
/// activated again after a visit to system settings.
pub fn refresh_reduced_motion() {
    #[cfg(windows)]
    {
        use windows_sys::Win32::UI::WindowsAndMessaging::{
            SPI_GETCLIENTAREAANIMATION, SystemParametersInfoW,
        };
        let mut animate: i32 = 1;
        // SAFETY: this action writes one BOOL to the supplied pointer.
        let read = unsafe {
            SystemParametersInfoW(
                SPI_GETCLIENTAREAANIMATION,
                0,
                (&raw mut animate).cast(),
                0,
            )
        };
        REDUCED_MOTION.store(read != 0 && animate == 0, Ordering::Relaxed);
    }
    #[cfg(target_os = "macos")]
    {
        use objc::{
            class, msg_send,
            runtime::{BOOL, NO, Object},
            sel, sel_impl,
        };
        // SAFETY: called on the main thread; AppKit has both since macOS 10.12.
        let reduce: BOOL = unsafe {
            let workspace: *mut Object = msg_send![class!(NSWorkspace), sharedWorkspace];
            msg_send![workspace, accessibilityDisplayShouldReduceMotion]
        };
        REDUCED_MOTION.store(reduce != NO, Ordering::Relaxed);
    }
    // Asking a desktop for its setting starts a program, so it must not hold
    // up the window.
    #[cfg(target_os = "linux")]
    std::thread::spawn(|| {
        let ask = |program: &str, args: &[&str]| {
            let answer = std::process::Command::new(program).args(args).output();
            let answer = answer.map(|answer| answer.stdout).unwrap_or_default();
            String::from_utf8_lossy(&answer).trim().to_owned()
        };
        let plasma = std::env::var("XDG_CURRENT_DESKTOP").is_ok_and(|name| name.contains("KDE"));
        let reduce = if plasma {
            // Animation speed "Instant" is a duration factor of zero.
            ["kreadconfig6", "kreadconfig5"].iter().any(|program| {
                ask(program, &["--group", "KDE", "--key", "AnimationDurationFactor"])
                    .parse::<f32>()
                    .is_ok_and(|factor| factor == 0.)
            })
        } else {
            ask("gsettings", &["get", "org.gnome.desktop.interface", "enable-animations"])
                == "false"
        };
        REDUCED_MOTION.store(reduce, Ordering::Relaxed);
    });
}
pub fn apply_appearance(prefs: AppearancePrefs, system_dark: bool) {
    set_dark(prefs.mode.resolve_dark(system_dark));
    set_preset(prefs.theme);
    set_design_system(prefs.design_system);
    set_accent(prefs.accent);
    set_transparency(prefs.transparency);
    set_window_opacity(prefs.window_opacity);
    set_viewport_edges(prefs.viewport_edges);
    set_density(prefs.density);
    set_animations_enabled(prefs.animations);
}
pub fn palette_for(dark: bool, preset: ThemePreset, accent: AccentColor) -> &'static Palette {
    &PALETTES[dark as usize][preset.index()][accent.index()]
}
pub fn palette() -> Palette {
    if let Ok(state) = CUSTOM_PALETTE.read() {
        if let Some((_, preview)) = state.preview {
            return preview;
        }
        if let Some((dark_pal, light_pal)) = state.active {
            return if DARK_MODE.load(Ordering::Relaxed) {
                dark_pal
            } else {
                light_pal
            };
        }
    }
    *palette_for(DARK_MODE.load(Ordering::Relaxed), preset(), accent())
}

/// Keep the outer window frame opaque by default on all platforms (Windows,
/// macOS, Linux). GPUI 0.2.2's DirectX11 quad blend uses `DestBlendAlpha = ONE`,
/// which clamps destination alpha to 1.0 along antialiased curves over
/// translucent acrylic frames and creates a dark jagged halo around rounded
/// corners.
pub fn translucent() -> bool {
    transparency() != WindowTransparency::Off
}

pub fn frame_fill_alpha(transparency: WindowTransparency, opacity: u8) -> u8 {
    let pct = opacity.min(100) as u32;
    match transparency {
        WindowTransparency::Off => 0xff,
        WindowTransparency::Subtle => (0xb0 + (pct * (0xff - 0xb0) + 50) / 100) as u8,
        WindowTransparency::Glass => (0x66 + (pct * (0xff - 0x66) + 50) / 100) as u8,
    }
}

pub fn frame_fill() -> gpui::Rgba {
    let alpha = frame_fill_alpha(transparency(), window_opacity());
    if alpha == 0xff {
        rgb(palette().frame)
    } else {
        rgba((palette().frame << 8) | u32::from(alpha))
    }
}

pub fn frame_gap() -> f32 {
    if flush_viewport() { 0. } else { FRAME_GAP }
}

pub fn viewport_edge_inset() -> f32 {
    if flush_viewport() {
        0.
    } else {
        VIEWPORT_EDGE_INSET
    }
}

pub fn row_height(split: bool) -> f32 {
    if compact_density() {
        if split { 46. } else { 32. }
    } else if split {
        ROW_HEIGHT
    } else {
        COMPACT_ROW_HEIGHT
    }
}

pub fn nav_height() -> f32 {
    if compact_density() { 24. } else { NAV_HEIGHT }
}

pub fn row_inset() -> f32 {
    if compact_density() { 12. } else { ROW_INSET }
}

/// Native macOS builds use SF Pro (`.SystemUIFont` -> `.AppleSystemUIFont`);
/// Windows and Linux embed the variable Geist typeface alongside Geist Mono.
#[cfg(target_os = "macos")]
pub const UI_FONT: &str = ".SystemUIFont";
#[cfg(not(target_os = "macos"))]
pub const UI_FONT: &str = "Geist";
pub const META_FONT: &str = "Geist Mono";

pub fn load_fonts(cx: &gpui::App) -> gpui::Result<()> {
    let mut fonts: Vec<Cow<'static, [u8]>> =
        vec![Cow::Borrowed(include_bytes!("../fonts/GeistMono.ttf"))];
    #[cfg(not(target_os = "macos"))]
    fonts.push(Cow::Borrowed(include_bytes!("../fonts/Geist.ttf")));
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
#[cfg(test)]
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
pub const NAV_HEIGHT: f32 = 28.;
pub const NAV_HEADING_HEIGHT: f32 = 24.;
pub const CONTROL_HEIGHT: f32 = 30.;
pub const TAB_HEIGHT: f32 = 28.;
pub const CAPTION_WIDTH: f32 = 46.;
#[cfg(windows)]
pub const CAPTION_RESIZE_INSET: f32 = 8.;
#[cfg(any(windows, test))]
pub const CAPTION_CLOSE_HOVER: u32 = 0xc42b1c;
#[cfg(not(target_os = "macos"))]
pub const TRAFFIC_CLOSE: u32 = 0xff5f57;
#[cfg(not(target_os = "macos"))]
pub const TRAFFIC_MIN: u32 = 0xfebc2e;
#[cfg(not(target_os = "macos"))]
pub const TRAFFIC_MAX: u32 = 0x28c840;
#[cfg(not(target_os = "macos"))]
pub const TRAFFIC_CLOSE_INK: u32 = 0x4d0000;
#[cfg(not(target_os = "macos"))]
pub const TRAFFIC_MIN_INK: u32 = 0x995700;
#[cfg(not(target_os = "macos"))]
pub const TRAFFIC_MAX_INK: u32 = 0x006500;
/// Narrowest reader that still shows the contact rail beside the message.
pub const SENDER_RAIL_MIN_READER: f32 = 580.;
pub const SENDER_RAIL_WIDTH: f32 = 228.;
/// Diameter of a Mac window button, and the wider column that takes its clicks.
pub const TRAFFIC_LIGHT_SIZE: f32 = 12.;
pub const TRAFFIC_LIGHT_HIT: f32 = 20.;
pub const TRAFFIC_CONTROLS_WIDTH: f32 = 76.;
pub const LIST_TOOLBAR_HEIGHT: f32 = 38.;
pub const CONTROL_RADIUS: f32 = 6.;
#[cfg(test)]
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
#[allow(dead_code)]
pub const READER_AVATAR_SIZE: f32 = 36.;
pub const READER_MEASURE: f32 = 620.;
pub const READER_INSET: f32 = 28.;
#[allow(dead_code)]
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
pub const COMPOSE_MINIMIZED_HEIGHT: f32 = 65.;
pub const DIALOG_RADIUS: f32 = 10.;
pub const TRASH_DIALOG_WIDTH: f32 = 520.;
pub const ICON_SIZE: f32 = 16.;
pub const ICON_CELL: f32 = 32.;
pub const TOOLTIP_OFFSET: f32 = 20.;
pub const FIELD_HEIGHT: f32 = 36.;
pub const ATTACHMENT_NAME_WIDTH: f32 = 220.;
pub const PAPER_INSET: f32 = 28.;
pub const PORT_FIELD_WIDTH: f32 = 96.;
pub const ACCOUNT_FORM_WIDTH: f32 = 440.;
pub const TOOLTIP_RADIUS: f32 = 6.;
pub const SETTINGS_RAIL_WIDTH: f32 = 232.;
pub const SETTINGS_MEASURE: f32 = 640.;
pub const SWITCH_WIDTH: f32 = 34.;
pub const SWITCH_HEIGHT: f32 = 20.;
#[allow(dead_code)]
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

    /// Serializes tests that change the process-wide appearance.
    static APPEARANCE: std::sync::Mutex<()> = std::sync::Mutex::new(());

    #[test]
    fn state_fills_and_shadows_are_built_the_same_way_in_both_modes() {
        let _guard = APPEARANCE.lock().unwrap_or_else(|lock| lock.into_inner());
        let shape = |shadows: Vec<BoxShadow>| {
            shadows
                .into_iter()
                .map(|s| (s.offset, s.blur_radius, s.spread_radius))
                .collect::<Vec<_>>()
        };
        for system in DesignSystem::ALL {
            set_design_system(system);
            let mut shapes = Vec::new();
            for dark in [false, true] {
                set_dark(dark);
                let palette = palette();
                for shadow in surface_shadows(palette).iter().chain(&button_shadows(palette)) {
                    let expected: Hsla = rgb(palette.ink).into();
                    assert!(
                        shadow.color.l == 0. || shadow.color == expected,
                        "{system:?} draws a glow instead of a shadow"
                    );
                }
                shapes.push((
                    shape(surface_shadows(palette)),
                    shape(button_shadows(palette)),
                ));
            }
            assert_eq!(shapes[0], shapes[1], "{system:?} shadows change shape with the mode");
        }
        set_design_system(DesignSystem::Minimal);
        for preset in ThemePreset::ALL {
            set_preset(preset);
            for dark in [false, true] {
                set_dark(dark);
                let p = palette();
                assert!(
                    luminance(segment_pill()) > luminance(segment_track()),
                    "{preset:?} active segment must be the raised, lighter tone"
                );
                assert!(contrast_ratio_u32(p.ink, segment_pill()) >= 4.5);
                assert!(contrast_ratio_u32(p.muted, segment_track()) >= 4.5, "{preset:?} {dark}");
                assert!(contrast_ratio_u32(p.muted, field_fill()) >= 4.5, "{preset:?} {dark}");
                let toward_ink = |from: u32, to: u32| {
                    contrast_ratio_u32(p.ink, to) < contrast_ratio_u32(p.ink, from)
                };
                assert!(toward_ink(p.soft, hover_fill(p.soft)), "hover must be visible");
                assert!(toward_ink(hover_fill(p.soft), pressed_fill(p.soft)));
            }
        }
        set_preset(ThemePreset::Graphite);
        set_dark(false);
    }

    #[test]
    fn every_design_system_changes_shape_across_surfaces() {
        let _guard = APPEARANCE.lock().unwrap_or_else(|lock| lock.into_inner());
        let mut seen = Vec::new();
        for system in DesignSystem::ALL {
            set_design_system(system);
            let shape = [
                control_radius(),
                card_radius(),
                primary_radius(),
                dialog_radius(),
                viewport_radius(),
            ];
            assert!(!seen.contains(&shape), "{system:?} looks like another system");
            assert!(segment_radius() <= control_radius());
            assert!(viewport_tab_radius() <= viewport_radius());
            seen.push(shape);
        }
        set_design_system(DesignSystem::Minimal);
        assert_eq!(control_radius(), CONTROL_RADIUS);
        assert_eq!(viewport_tab_radius(), VIEWPORT_TAB_RADIUS);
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
        assert_eq!(UI_FONT, "Geist");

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

        assert_eq!(spec["typography"]["uiWindowsLinux"].as_str(), Some("Geist"));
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

        let design_md = include_str!("../../../DESIGN.md").replace("\r\n", "\n");
        let frontmatter = design_md
            .strip_prefix("---\n")
            .and_then(|rest| rest.split("\n---\n").next())
            .expect("DESIGN.md YAML frontmatter");
        for (mode, p) in [("light", LIGHT), ("dark", DARK)] {
            let section = frontmatter
                .split(&format!("\n  {mode}:\n"))
                .nth(1)
                .expect("DESIGN.md palette section");
            let block = section
                .split("\n  dark:\n")
                .next()
                .unwrap_or(section)
                .split("\nlayout:\n")
                .next()
                .unwrap_or(section);
            for (field, value) in [
                ("frame", p.frame),
                ("pane", p.pane),
                ("raised", p.raised),
                ("soft", p.soft),
                ("ink", p.ink),
                ("body-ink", p.body_ink),
                ("nav-ink", p.nav_ink),
                ("read-ink", p.read_ink),
                ("muted", p.muted),
                ("rule", p.rule),
                ("selected", p.selected),
                ("accent", p.accent),
                ("primary", p.primary),
                ("primary-hover", p.primary_hover),
                ("primary-ink", p.primary_ink),
                ("control-border", p.control_border),
                ("control-hover", p.control_hover),
                ("danger", p.danger),
                ("success", p.success),
                ("warning", p.warning),
            ] {
                let expected = format!("    {field}: \"{}\"", hex(value));
                assert!(
                    block.lines().any(|line| line.trim_end() == expected),
                    "DESIGN.md frontmatter ({mode}) missing {expected}"
                );
            }
        }
        for token in ["Geist", "Geist Mono", ".SystemUIFont"] {
            assert!(
                design_md.contains(token),
                "DESIGN.md missing canonical token {token}"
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

    #[test]
    fn default_graphite_blue_matches_canonical_palettes() {
        let light = palette_for(false, ThemePreset::Graphite, AccentColor::Blue);
        assert_eq!(light.frame, LIGHT.frame);
        assert_eq!(light.pane, LIGHT.pane);
        assert_eq!(light.accent, LIGHT.accent);
        assert_eq!(light.primary, LIGHT.primary);
        assert_eq!(light.primary_hover, LIGHT.primary_hover);
        assert_eq!(light.selected, LIGHT.selected);

        let dark = palette_for(true, ThemePreset::Graphite, AccentColor::Blue);
        assert_eq!(dark.frame, DARK.frame);
        assert_eq!(dark.pane, DARK.pane);
        assert_eq!(dark.accent, DARK.accent);
        assert_eq!(dark.primary, DARK.primary);
        assert_eq!(dark.primary_hover, DARK.primary_hover);
        assert_eq!(dark.selected, DARK.selected);
    }

    #[test]
    fn all_preset_and_accent_palettes_meet_aa() {
        let contrast = |fg, bg| {
            let (fg, bg) = (luminance(fg), luminance(bg));
            (fg.max(bg) + 0.05) / (fg.min(bg) + 0.05)
        };
        for dark in [false, true] {
            for preset in ThemePreset::ALL {
                for accent in AccentColor::ALL {
                    let p = palette_for(dark, preset, accent);
                    let tag = format!("dark={dark} preset={preset:?} accent={accent:?}");
                    for ink in p.category_ink {
                        assert!(
                            contrast(ink, p.pane) >= 4.5,
                            "{tag}: category {ink:06x} on pane {:06x} ({:.2})",
                            p.pane,
                            contrast(ink, p.pane)
                        );
                        assert!(
                            contrast(ink, p.soft) >= 4.5,
                            "{tag}: category {ink:06x} on soft {:06x} ({:.2})",
                            p.soft,
                            contrast(ink, p.soft)
                        );
                    }
                    let nav_selected = mix(
                        p.nav_selected >> 8,
                        p.frame,
                        (p.nav_selected & 0xff) as f32 / 255.,
                    );
                    for (name, fg, bg) in [
                        ("primary_ink/primary", p.primary_ink, p.primary),
                        ("primary_ink/primary_hover", p.primary_ink, p.primary_hover),
                        ("ink/raised", p.ink, p.raised),
                        ("ink/pane", p.ink, p.pane),
                        ("ink/control_hover", p.ink, p.control_hover),
                        ("ink/accent_wash", p.ink, p.accent_wash),
                        ("ink/selected", p.ink, p.selected),
                        ("ink/frame", p.ink, p.frame),
                        ("ink/nav_selected", p.ink, nav_selected),
                        ("nav_ink/frame", p.nav_ink, p.frame),
                        ("nav_ink/nav_selected", p.nav_ink, nav_selected),
                        ("control_disabled/raised", p.control_disabled, p.raised),
                        ("control_disabled/pane", p.control_disabled, p.pane),
                        ("muted/raised", p.muted, p.raised),
                        ("muted/control_hover", p.muted, p.control_hover),
                        ("muted/pane", p.muted, p.pane),
                        ("muted/selected", p.muted, p.selected),
                        ("muted/accent_wash", p.muted, p.accent_wash),
                        ("muted/frame", p.muted, p.frame),
                        ("muted/nav_selected", p.muted, nav_selected),
                        ("read_ink/pane", p.read_ink, p.pane),
                        ("read_ink/selected", p.read_ink, p.selected),
                        ("read_ink/accent_wash", p.read_ink, p.accent_wash),
                        ("accent/accent_wash", p.accent, p.accent_wash),
                        ("body_ink/pane", p.body_ink, p.pane),
                        ("danger/pane", p.danger, p.pane),
                        ("success/pane", p.success, p.pane),
                        ("warning/pane", p.warning, p.pane),
                    ] {
                        assert!(
                            contrast(fg, bg) >= 4.5,
                            "{tag}: {name} {fg:06x} on {bg:06x} ({:.2})",
                            contrast(fg, bg)
                        );
                    }
                    for (name, fg, bg) in [
                        ("control_border/pane", p.control_border, p.pane),
                        ("control_border/raised", p.control_border, p.raised),
                        (
                            "control_border/control_hover",
                            p.control_border,
                            p.control_hover,
                        ),
                        (
                            "control_border/accent_wash",
                            p.control_border,
                            p.accent_wash,
                        ),
                        ("accent/pane", p.accent, p.pane),
                        ("accent/control_hover", p.accent, p.control_hover),
                        ("accent/raised", p.accent, p.raised),
                        ("accent/selected", p.accent, p.selected),
                        ("pane/control_border", p.pane, p.control_border),
                    ] {
                        assert!(
                            contrast(fg, bg) >= 3.0,
                            "{tag}: {name} {fg:06x} on {bg:06x} ({:.2})",
                            contrast(fg, bg)
                        );
                    }
                    if dark {
                        assert!(
                            luminance(p.soft) > luminance(p.pane),
                            "{tag}: dark active segment must lift above pane"
                        );
                    } else {
                        assert!(
                            luminance(p.raised) > luminance(p.soft),
                            "{tag}: light active segment must lift above soft track"
                        );
                    }
                }
            }
        }
    }
    #[test]
    fn frame_fill_alpha_scales_with_transparency_and_opacity() {
        assert_eq!(frame_fill_alpha(WindowTransparency::Off, 0), 0xff);
        assert_eq!(frame_fill_alpha(WindowTransparency::Off, 50), 0xff);
        assert_eq!(frame_fill_alpha(WindowTransparency::Subtle, 100), 0xff);
        assert_eq!(frame_fill_alpha(WindowTransparency::Glass, 100), 0xff);
        let subtle_50 = frame_fill_alpha(WindowTransparency::Subtle, 50);
        let glass_50 = frame_fill_alpha(WindowTransparency::Glass, 50);
        assert!(subtle_50 > glass_50);
        assert!(subtle_50 < 0xff);
        assert!(glass_50 > 0);
        assert_eq!(
            frame_fill_alpha(WindowTransparency::Glass, 200),
            frame_fill_alpha(WindowTransparency::Glass, 100)
        );
    }

    #[test]
    fn pale_custom_palette_falls_back_to_text_for_control_border() {
        let mut pale = emc2_gpui_prototype::custom_themes::generate_palette(
            "#eef0f8",
            "#3456bc",
            ThemeScheme::Light,
        )
        .unwrap();
        pale.surface = "#fff3f2".to_owned();
        pale.border = "#efe2e5".to_owned();
        pale.muted_text = "#ece4e6".to_owned();
        let resolved = palette_from_custom(&pale, false);
        assert!(contrast_ratio_u32(resolved.control_border, resolved.pane) >= 3.0);
        assert_eq!(resolved.control_border, resolved.ink);
    }

    #[test]
    fn custom_theme_preview_overrides_active_palette_and_clears() {
        let _guard = APPEARANCE.lock().unwrap_or_else(|lock| lock.into_inner());
        let custom = emc2_gpui_prototype::custom_themes::generate_palette(
            "#1a1b26",
            "#7aa2f7",
            ThemeScheme::Dark,
        )
        .unwrap();
        set_preview_palette(Some((ThemeScheme::Dark, &custom)));
        assert!(is_dark());
        assert_eq!(palette().frame, 0x1a1b26);
        assert_eq!(palette().accent, 0x7aa2f7);
        clear_preview();
    }

    #[test]
    fn black_light_canvas_keeps_sidebar_nav_ink_readable() {
        let custom = emc2_gpui_prototype::custom_themes::generate_palette(
            "#000000",
            "#3456bc",
            ThemeScheme::Light,
        )
        .unwrap();
        let resolved = palette_from_custom(&custom, false);
        assert!(
            contrast_ratio_u32(resolved.nav_ink, resolved.frame) >= 4.5,
            "sidebar nav_ink must stay readable on a black Light-mode frame"
        );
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
    element.rounded(px(primary_radius()))
}

pub fn hover() -> Hsla {
    rgb(palette().control_hover).into()
}

/// A quiet neutral indicator for keyboard navigation only. Pointer presses
/// and auto-focused dialog controls do not acquire the old blue outer halo.
/// Callers reserve a border in their base style, so focus changes only color,
/// never geometry. Unlike a shadow, a border cannot fill transparent controls.
/// In Brutalist mode, unfocused surfaces already use `palette.ink`, so keyboard
/// focus uses `palette.accent` to stay clearly distinguishable.
pub fn focus_ring_color(palette: Palette) -> Hsla {
    if design_system() == DesignSystem::Brutalist {
        rgb(palette.accent).into()
    } else {
        rgb(palette.ink).into()
    }
}

pub fn focus_ring<T: Styled>(element: T) -> T {
    if !KEYBOARD_FOCUS.load(Ordering::Relaxed) {
        return element;
    }
    element.border_color(focus_ring_color(palette()))
}

/// Paint the rounded pane without a window-sized rounded/bordered quad. Only
/// four 12px corner tiles use the SDF shader's curved-edge work. The three
/// flat strips do not overlap, avoiding a second full-center fill on software
/// renderers.
/// No corner-cover overlays: the real native frame shows through the cutouts.
pub fn viewport_surface() -> impl gpui::IntoElement {
    let flush = flush_viewport();
    gpui::canvas(
        |_, _, _| (),
        move |bounds, (), window, _| {
            use gpui::{Bounds, fill, size};
            let color = rgb(palette().pane);
            if flush {
                window.paint_quad(fill(bounds, color));
                return;
            }
            let r = px(viewport_radius())
                .min(bounds.size.width / 2.)
                .min(bounds.size.height / 2.);
            if design_system() == DesignSystem::Brutalist {
                let ink = rgb(palette().ink);
                window.paint_quad(fill(bounds, ink));
                window.paint_quad(fill(bounds.inset(px(2.)), color));
                return;
            }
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

/// Elevation of tooltips: a tight shadow, in scale with one line of text.
pub fn tooltip_shadow<T: Styled>(element: T) -> T {
    element.shadow(match design_system() {
        DesignSystem::Brutalist => vec![hard_shadow(palette(), 2.)],
        _ => vec![drop_shadow(0x0000001a, 0x00000066, 2., 6.)],
    })
}

/// Elevation of menus and dialogs above the page.
pub fn menu_shadow<T: Styled>(element: T) -> T {
    element.shadow(match design_system() {
        DesignSystem::Brutalist => vec![hard_shadow(palette(), 4.)],
        _ => vec![drop_shadow(0x00000024, 0x00000080, 8., 28.)],
    })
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
