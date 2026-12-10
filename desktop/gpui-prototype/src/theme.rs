use std::{
    borrow::Cow,
    sync::atomic::{AtomicBool, Ordering},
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

// The prototype has one native window; resolving at render time also updates
// independently rendered text inputs, icons, tooltips and hover callbacks.
static DARK_MODE: AtomicBool = AtomicBool::new(false);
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
pub fn palette() -> &'static Palette {
    if is_dark() { &DARK } else { &LIGHT }
}

// The frame tint over the Windows acrylic blur; panes stay opaque for reading.
// Dark mode uses a higher alpha so near-black chrome does not wash out over bright windows behind it.
pub const FRAME_ALPHA: u32 = 0xcc;
pub const DARK_FRAME_ALPHA: u32 = 0xeb;

pub fn translucent() -> bool {
    #[cfg(windows)]
    {
        static TRANSLUCENT: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
        *TRANSLUCENT.get_or_init(windows_transparency_enabled)
    }
    #[cfg(not(windows))]
    false
}

// Honors Settings > Personalization > Colors > Transparency effects.
#[cfg(windows)]
fn windows_transparency_enabled() -> bool {
    use windows_sys::Win32::System::Registry::{HKEY_CURRENT_USER, RRF_RT_REG_DWORD, RegGetValueW};
    let key: Vec<u16> = r"Software\Microsoft\Windows\CurrentVersion\Themes\Personalize"
        .encode_utf16()
        .chain([0])
        .collect();
    let name: Vec<u16> = "EnableTransparency".encode_utf16().chain([0]).collect();
    let mut value = 1u32;
    let mut size = std::mem::size_of::<u32>() as u32;
    let status = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            key.as_ptr(),
            name.as_ptr(),
            RRF_RT_REG_DWORD,
            std::ptr::null_mut(),
            (&raw mut value).cast(),
            &mut size,
        )
    };
    status != 0 || value != 0
}

pub fn frame_fill() -> gpui::Rgba {
    let frame = palette().frame;
    if translucent() {
        let alpha = if is_dark() {
            DARK_FRAME_ALPHA
        } else {
            FRAME_ALPHA
        };
        rgba(frame << 8 | alpha)
    } else {
        rgb(frame)
    }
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
pub const VIEWPORT_RADIUS: f32 = 6.;
pub const VIEWPORT_CONTENT_INSET: f32 = 2.;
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
pub const BRAND_WIDTH: f32 = 104.;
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
pub const ROW_INSET: f32 = 12.;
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

fn icon_markup(name: &str) -> Option<&'static str> {
    Some(match name {
        "sun" => {
            "<circle cx='12' cy='12' r='4'/><path d='M12 2v2m0 16v2M2 12h2m16 0h2M5 5l1.5 1.5m11 11L19 19M5 19l1.5-1.5m11-11L19 5'/>"
        }
        "moon" => "<path d='M20 14a8 8 0 0 1-10-10 8 8 0 1 0 10 10Z'/>",
        "search" => "<circle cx='10' cy='10' r='6'/><path d='m14.5 14.5 5 5'/>",
        "social" => {
            "<path d='M16 21v-2a4 4 0 0 0-4-4H6a4 4 0 0 0-4 4v2m20 0v-2a4 4 0 0 0-3-3.9M16 3.1a4 4 0 0 1 0 7.8'/><circle cx='9' cy='7' r='4'/>"
        }
        "promotions" => "<path d='m3 9 12-5v16L3 15V9Zm12 0h5v6h-5M5 16l2 5h3l-2-4'/>",
        "newsletters" => {
            "<rect x='4' y='3' width='16' height='18' rx='1'/><path d='M8 7h8m-8 4h8m-8 4h5'/>"
        }
        "transactions" => "<path d='M5 3h14v18l-3-2-4 2-4-2-3 2V3Zm4 4h6m-6 4h6m-6 4h3'/>",
        "updates" => "<path d='M18 8a6 6 0 0 0-12 0c0 7-3 7-3 9h18c0-2-3-2-3-9M10 21h4'/>",
        "more" => "<path d='M5 12h.01m7 0h.01m7 0h.01' stroke-width='3'/>",
        "star" => {
            "<path d='m12 3 2.8 5.7 6.2.9-4.5 4.4 1.1 6.2-5.6-3-5.6 3 1.1-6.2L3 9.6l6.2-.9z'/>"
        }
        "reply" => "<path d='m9 5-6 6 6 6m-6-6h9c5 0 8 3 8 8'/>",
        "prev" => "<path d='m6 15 6-6 6 6'/>",
        "next" => "<path d='m6 9 6 6 6-6'/>",
        "check" => "<path d='m6 12 4 4 8-8'/>",
        "filter" => "<path d='M3 6h18M6 12h12m-9 6h6'/>",
        "forward" => "<path d='m14 5 7 7-7 7m7-7H3'/>",
        "today" => "<path d='m5 12 4 4L19 6'/>",
        "calendar" => {
            "<rect x='3' y='5' width='18' height='16' rx='2'/><path d='M3 10h18M8 3v4m8-4v4'/>"
        }
        "projects" => "<path d='M3 19V6a2 2 0 0 1 2-2h5l2 2h7a2 2 0 0 1 2 2v11z'/>",
        "agents" => "<path d='M12 3c0 6 3 9 9 9-6 0-9 3-9 9 0-6-3-9-9-9 6 0 9-3 9-9Z'/>",
        "contacts" | "accounts" => {
            "<circle cx='12' cy='8' r='3'/><path d='M4 21v-2a4 4 0 0 1 4-4h8a4 4 0 0 1 4 4v2'/>"
        }
        "inbox" | "cached" => "<path d='M4 4h16l2 11v5H2v-5L4 4Zm-2 11h6l1 2h6l1-2h6'/>",
        "drafts" => "<path d='M13 3H5v18h14V9zm0 0v6h6M8 13h8m-8 4h8'/>",
        "done" => "<circle cx='12' cy='12' r='9'/><path d='m8 12 3 3 5-6'/>",
        "archive" => {
            "<rect x='3' y='3' width='18' height='5' rx='1'/><path d='M5 8v13h14V8m-9 4h4'/>"
        }
        "sent" => "<path d='m22 2-7 20-4-9-9-4 20-7ZM22 2 11 13'/>",
        "snooze" => "<circle cx='12' cy='12' r='9'/><path d='M12 7v5l3 2'/>",
        "add" => "<path d='M12 5v14M5 12h14'/>",
        "sync" => {
            "<path d='M20 7v5h-5M4 17v-5h5m-5 0a8 8 0 0 1 14-6l2 2M4 16l2 2a8 8 0 0 0 14-6'/>"
        }
        "eye" => {
            "<path d='M2 12s4-7 10-7 10 7 10 7-4 7-10 7-10-7-10-7Z'/><circle cx='12' cy='12' r='3'/>"
        }
        "image" => {
            "<rect x='3' y='3' width='18' height='18' rx='2'/><circle cx='8' cy='8' r='1.5'/><path d='m21 15-5-5-7 8-3-3-3 3'/>"
        }
        "back" => "<path d='m10 5-7 7 7 7M3 12h18'/>",
        "read" => "<path d='M3 8l9-5 9 5v12H3zm0 1 9 6 9-6'/>",
        "trash" => "<path d='M3 6h18m-16 0 1 15h12l1-15M9 6V3h6v3m-5 4v7m4-7v7'/>",
        "undo" => "<path d='m8 5-5 5 5 5m-5-5h12a5 5 0 0 1 0 10h-3'/>",
        "close" => "<path d='m6 6 12 12M18 6 6 18'/>",
        "chevron" => "<path d='m6 9 6 6 6-6'/>",
        "chevron-right" => "<path d='m9 6 6 6-6 6'/>",
        "settings" => {
            "<circle cx='12' cy='12' r='3'/><path d='M19.4 15a1.7 1.7 0 0 0 .3 1.8l.1.1a2 2 0 1 1-2.8 2.8l-.1-.1a1.7 1.7 0 0 0-1.8-.3 1.7 1.7 0 0 0-1 1.5V21a2 2 0 1 1-4 0v-.1a1.7 1.7 0 0 0-1.1-1.5 1.7 1.7 0 0 0-1.8.3l-.1.1a2 2 0 1 1-2.8-2.8l.1-.1a1.7 1.7 0 0 0 .3-1.8 1.7 1.7 0 0 0-1.5-1H3a2 2 0 1 1 0-4h.1a1.7 1.7 0 0 0 1.5-1.1 1.7 1.7 0 0 0-.3-1.8l-.1-.1a2 2 0 1 1 2.8-2.8l.1.1a1.7 1.7 0 0 0 1.8.3H9a1.7 1.7 0 0 0 1-1.5V3a2 2 0 1 1 4 0v.1a1.7 1.7 0 0 0 1 1.5 1.7 1.7 0 0 0 1.8-.3l.1-.1a2 2 0 1 1 2.8 2.8l-.1.1a1.7 1.7 0 0 0-.3 1.8V9a1.7 1.7 0 0 0 1.5 1H21a2 2 0 1 1 0 4h-.1a1.7 1.7 0 0 0-1.5 1Z'/>"
        }
        "sidebar" => "<rect x='3' y='4' width='18' height='16' rx='2'/><path d='M9 4v16'/>",
        "plug" => "<path d='M9 2v6m6-6v6M6 8h12v4a6 6 0 0 1-12 0zm6 10v4'/>",
        "keyboard" => {
            "<rect x='2' y='6' width='20' height='12' rx='2'/><path d='M6 10h.01M10 10h.01M14 10h.01M18 10h.01M7 14h10'/>"
        }
        "palette" => {
            "<path d='M12 3a9 9 0 0 0 0 18c1.4 0 2-1 2-2 0-1.5-1.5-2-1.5-3.2 0-1 .8-1.8 2-1.8H17a4 4 0 0 0 4-4c0-3.9-4-7-9-7Z'/><path d='M7.5 11h.01M10 7.5h.01M15 7.5h.01'/>"
        }
        "info" => "<circle cx='12' cy='12' r='9'/><path d='M12 11v5m0-8h.01'/>",
        "bold" => "<path d='M6 4h7a4 4 0 0 1 0 8H6zm0 8h8a4 4 0 0 1 0 8H6z'/>",
        "italic" => "<path d='M19 4h-9m4 16H5m10-16L9 20'/>",
        "underline" => "<path d='M6 4v7a6 6 0 0 0 12 0V4M4 21h16'/>",
        "link" => {
            "<path d='M10 13l4-4m-6 7-1 1a4 4 0 0 1-6-6l4-4a4 4 0 0 1 6 0m2 10a4 4 0 0 0 6 0l4-4a4 4 0 0 0-6-6l-1 1'/>"
        }
        "bullets" => "<path d='M4 6h1m-1 6h1m-1 6h1M9 6h11M9 12h11M9 18h11'/>",
        "numbers" => "<path d='M4 4h1v5m-1 4h2l-2 4h2m3-11h11M9 12h11M9 18h11'/>",
        "quote" => "<path d='M10 6c-4 2-5 5-5 9h5v-5H6m13-4c-4 2-5 5-5 9h5v-5h-4'/>",
        "paper" => "<path d='M6 3h9l4 4v14H6z'/><path d='M14 3v5h5M9 13h6m-6 4h6'/>",
        "download" => "<path d='M12 4v11m-5-5 5 5 5-5M5 20h14'/>",
        "paperclip" => {
            "<path d='m20 11-8 8a5 5 0 0 1-7-7l9-9a3 3 0 0 1 4 4l-9 9a1 1 0 0 1-2-2l8-8'/>"
        }
        "expand" => "<path d='M14 4h6v6m0-6-6 6M4 14v6h6m-6 0 6-6'/>",
        "minimize" => "<path d='M5 17h14'/>",
        "caption-minimize" => "<path d='M5 12h14'/>",
        "caption-maximize" => "<path d='M5 5h14v14H5z'/>",
        "caption-restore" => "<path d='M8 6V4h12v12h-2M4 8h12v12H4z'/>",
        "commands" => {
            "<path d='M9 9H6a3 3 0 1 1 3-3zm0 0h6V6a3 3 0 1 1 3 3zm0 0v6h6V9M9 15H6a3 3 0 1 0 3 3zm6 0h3a3 3 0 1 1-3 3z'/>"
        }
        _ => return None,
    })
}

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
            path.strip_prefix("icon/").and_then(icon_markup).map(|markup| Cow::Owned(
                format!("<svg xmlns='http://www.w3.org/2000/svg' viewBox='0 0 24 24' fill='none' stroke='white' stroke-width='1.7' stroke-linecap='round' stroke-linejoin='round'>{markup}</svg>").into_bytes()
            ))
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
        assert_eq!(VIEWPORT_RADIUS, 6.);
        assert_eq!(VIEWPORT_CONTENT_INSET, 2.);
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
            // Selection and its opaque ink must work over the native frame,
            // not just over an opaque copy of the palette's background.
            for backdrop in [0xe52470, 0x133d8d, 0x113c32, 0xffe347] {
                let frame = mix(p.frame, backdrop, FRAME_ALPHA as f32 / 255.);
                let selected = mix(
                    p.nav_selected >> 8,
                    frame,
                    (p.nav_selected & 0xff) as f32 / 255.,
                );
                for ink in [p.ink, p.nav_ink] {
                    assert!(
                        contrast(ink, selected) >= 4.5,
                        "{ink:06x} on {selected:06x}"
                    );
                }
                assert!(contrast(p.muted, selected) >= 3.);
            }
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
