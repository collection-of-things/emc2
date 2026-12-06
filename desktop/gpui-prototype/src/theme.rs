use std::{
    borrow::Cow,
    sync::atomic::{AtomicBool, Ordering},
};

use gpui::{
    AssetSource, BoxShadow, Div, Hsla, ParentElement, SharedString, Styled, point, px, rgb, rgba,
    svg,
};

/// Semantic Lumen roles. Both appearances share geometry and interaction styles.
#[derive(Clone, Copy)]
pub struct Palette {
    pub frame: u32,
    pub pane: u32,
    pub viewport_edge: u32,
    pub raised: u32,
    pub soft: u32,
    pub ink: u32,
    pub body_ink: u32,
    pub nav_ink: u32,
    pub read_ink: u32,
    pub muted: u32,
    pub rule: u32,
    pub selected: u32,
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
    frame: 0xfff3f2,
    pane: 0xfffefd,
    viewport_edge: 0xe9e0dd,
    raised: 0xffffff,
    soft: 0xf7f3f1,
    ink: 0x150510,
    body_ink: 0x493a40,
    nav_ink: 0x493a40,
    read_ink: 0x493a40,
    // Slightly deeper than the mockup to keep small metadata AA on active fills.
    muted: 0x716067,
    rule: 0xe9e0dd,
    selected: 0xf7e9e7,
    nav_selected: 0xf2dedf,
    accent: 0xa50685,
    accent_wash: 0xf7e9e7,
    text_selection: 0xf2dedf,
    primary: 0xa50685,
    primary_hover: 0x85056c,
    primary_ink: 0xfff3f2,
    control_border: 0x948088,
    quiet_border: 0xe9e0dd,
    control_disabled: 0x7a696f,
    control_hover: 0xf0eae7,
    category_ink: [0xa50685, 0x63537e, 0x825a20, 0x526443, 0x2e6952, 0xa92b4a],
    danger: 0xa92b4a,
    success: 0x2e6952,
    warning: 0x825a20,
};

pub const DARK: Palette = Palette {
    frame: 0x21191c,
    pane: 0x282326,
    viewport_edge: 0x44383d,
    raised: 0x322c30,
    soft: 0x302a2d,
    ink: 0xfff3f2,
    body_ink: 0xe8dcde,
    nav_ink: 0xe8dcde,
    read_ink: 0xe8dcde,
    muted: 0xc0acb3,
    rule: 0x44383d,
    selected: 0x463039,
    nav_selected: 0x432b35,
    accent: 0xfcaec2,
    accent_wash: 0x463039,
    text_selection: 0x634150,
    primary: 0xfcaec2,
    primary_hover: 0xffc4d0,
    primary_ink: 0x150510,
    control_border: 0x968088,
    quiet_border: 0x44383d,
    control_disabled: 0xc0acb3,
    control_hover: 0x3b3237,
    category_ink: [0xfcaec2, 0xc6b4e6, 0xe6c493, 0xc5d8b4, 0xa7d8bc, 0xffafbb],
    danger: 0xffafbb,
    success: 0xa7d8bc,
    warning: 0xe6c493,
};

// The prototype has one native window; resolving at render time also updates
// independently rendered text inputs, icons, tooltips and hover callbacks.
static DARK_MODE: AtomicBool = AtomicBool::new(false);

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
pub const FRAME_ALPHA: u32 = 0xcc;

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

// The frame colour last applied to the acrylic, marked by whether it took.
#[cfg(windows)]
static ACRYLIC_TINT: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
#[cfg(windows)]
const TINT_APPLIED: u32 = 1 << 24;
#[cfg(windows)]
const TINT_FAILED: u32 = 1 << 25;

// Tints the acrylic itself, so the resize borders outside the client area
// match the frame instead of showing untinted blur.
#[cfg(windows)]
pub fn tint_acrylic(window: &gpui::Window) {
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    if !translucent() {
        return;
    }
    let frame = palette().frame;
    let tint = ACRYLIC_TINT.load(Ordering::Relaxed);
    if tint != 0 && tint & 0xff_ffff == frame {
        return;
    }
    let Ok(handle) = HasWindowHandle::window_handle(window) else {
        return;
    };
    let RawWindowHandle::Win32(handle) = handle.as_raw() else {
        return;
    };
    let applied = set_acrylic_tint(handle.hwnd.get() as _, frame);
    let mark = if applied { TINT_APPLIED } else { TINT_FAILED };
    ACRYLIC_TINT.store(mark | frame, Ordering::Relaxed);
}

#[cfg(windows)]
fn set_acrylic_tint(hwnd: windows_sys::Win32::Foundation::HWND, frame: u32) -> bool {
    use windows_sys::Win32::{
        Foundation::HWND,
        System::LibraryLoader::{GetModuleHandleW, GetProcAddress},
    };
    #[repr(C)]
    struct AccentPolicy {
        state: u32,
        flags: u32,
        gradient: u32,
        animation: u32,
    }
    #[repr(C)]
    struct CompositionData {
        attribute: u32,
        data: *mut std::ffi::c_void,
        size: usize,
    }
    type SetWindowCompositionAttribute =
        unsafe extern "system" fn(HWND, *mut CompositionData) -> i32;
    const ACCENT_ENABLE_ACRYLICBLURBEHIND: u32 = 4;
    const WCA_ACCENT_POLICY: u32 = 0x13;
    let user32: Vec<u16> = "user32.dll".encode_utf16().chain([0]).collect();
    let [_, red, green, blue] = frame.to_be_bytes();
    let mut accent = AccentPolicy {
        state: ACCENT_ENABLE_ACRYLICBLURBEHIND,
        flags: 0,
        gradient: u32::from_le_bytes([red, green, blue, FRAME_ALPHA as u8]),
        animation: 0,
    };
    let mut data = CompositionData {
        attribute: WCA_ACCENT_POLICY,
        data: (&raw mut accent).cast(),
        size: std::mem::size_of::<AccentPolicy>(),
    };
    // SAFETY: user32 is loaded by every GUI process; the undocumented export
    // GPUI also uses takes this window and a policy that outlives the call.
    unsafe {
        let module = GetModuleHandleW(user32.as_ptr());
        if module.is_null() {
            return false;
        }
        let Some(export) = GetProcAddress(module, c"SetWindowCompositionAttribute".as_ptr().cast())
        else {
            return false;
        };
        let set: SetWindowCompositionAttribute = std::mem::transmute(export);
        set(hwnd, &mut data) != 0
    }
}

pub fn frame_fill() -> gpui::Rgba {
    let frame = palette().frame;
    if !translucent() {
        return rgb(frame);
    }
    #[cfg(windows)]
    if ACRYLIC_TINT.load(Ordering::Relaxed) & TINT_APPLIED != 0 {
        return rgba(0);
    }
    rgba(frame << 8 | FRAME_ALPHA)
}

pub const UI_FONT: &str = "Host Grotesk";
pub const META_FONT: &str = "Geist Mono";

pub fn load_fonts(cx: &gpui::App) -> gpui::Result<()> {
    cx.text_system().add_fonts(vec![
        Cow::Borrowed(include_bytes!("../fonts/HostGrotesk.ttf")),
        Cow::Borrowed(include_bytes!("../fonts/GeistMono.ttf")),
    ])
}

pub const SIDEBAR_WIDTH: f32 = 228.;
pub const HEADER_HEIGHT: f32 = 44.;
pub const FRAME_GAP: f32 = 8.;
pub const VIEWPORT_BORDER: f32 = 1.;
pub const VIEWPORT_RADIUS: f32 = 12.;
// Only the mail pane's category rail nests against its rounded outer edge.
// Include the border when measuring the first tab's equal top/left inset.
// Buttons, search fields and dialogs keep their independent Lumen geometry.
pub const VIEWPORT_CONTENT_INSET: f32 = 8.;
pub const VIEWPORT_PADDING: f32 = VIEWPORT_CONTENT_INSET - VIEWPORT_BORDER;
pub const VIEWPORT_TAB_RADIUS: f32 = inner_radius(VIEWPORT_RADIUS, VIEWPORT_CONTENT_INSET);
pub const HEADER_SEARCH_HEIGHT: f32 = 34.;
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
pub const NAV_HEIGHT: f32 = 34.;
pub const NAV_HEADING_HEIGHT: f32 = 28.;
pub const CONTROL_HEIGHT: f32 = 30.;
pub const TAB_HEIGHT: f32 = 34.;
pub const CAPTION_WIDTH: f32 = 46.;
#[cfg(windows)]
pub const CAPTION_RESIZE_INSET: f32 = 8.;
#[cfg(any(windows, test))]
pub const CAPTION_CLOSE_HOVER: u32 = 0xc42b1c;
pub const LIST_TOOLBAR_HEIGHT: f32 = 38.;
pub const ROW_MARK_WIDTH: f32 = 2.;
pub const CONTROL_RADIUS: f32 = 10.;
pub const PRIMARY_RADIUS: f32 = 12.;
pub const BODY_SIZE: f32 = 13.;
pub const MAIL_BODY_SIZE: f32 = 15.;
pub const LABEL_SIZE: f32 = 13.;
pub const PREVIEW_SIZE: f32 = 12.;
pub const META_SIZE: f32 = 10.;
pub const SUBJECT_SIZE: f32 = 28.;
pub const ROW_HEIGHT: f32 = 66.;
pub const COMPACT_ROW_HEIGHT: f32 = 66.;
pub const COMPACT_SENDER_WIDTH: f32 = 208.;
pub const READER_AVATAR_SIZE: f32 = 36.;
pub const READER_MEASURE: f32 = 620.;
pub const READER_INSET: f32 = 28.;
pub const READER_TEXT_INDENT: f32 = READER_AVATAR_SIZE + 12.;
pub const READER_MIN: f32 = 300.;
pub const LIST_MIN: f32 = 320.;
pub const LIST_MAX: f32 = 448.;
pub const SPLITTER_WIDTH: f32 = 5.;
pub const ROW_INSET: f32 = 20.;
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
pub const DIALOG_RADIUS: f32 = 20.;
pub const TRASH_DIALOG_WIDTH: f32 = 520.;
pub const ICON_SIZE: f32 = 16.;
pub const ICON_CELL: f32 = 32.;
pub const BACKDROP: u32 = 0x000000a6;

const fn inner_radius(outer: f32, inset: f32) -> f32 {
    if outer > inset { outer - inset } else { 0. }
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
        "bold" => "<path d='M6 4h7a4 4 0 0 1 0 8H6zm0 8h8a4 4 0 0 1 0 8H6z'/>",
        "italic" => "<path d='M19 4h-9m4 16H5m10-16L9 20'/>",
        "underline" => "<path d='M6 4v7a6 6 0 0 0 12 0V4M4 21h16'/>",
        "link" => {
            "<path d='M10 13l4-4m-6 7-1 1a4 4 0 0 1-6-6l4-4a4 4 0 0 1 6 0m2 10a4 4 0 0 0 6 0l4-4a4 4 0 0 0-6-6l-1 1'/>"
        }
        "bullets" => "<path d='M4 6h1m-1 6h1m-1 6h1M9 6h11M9 12h11M9 18h11'/>",
        "numbers" => "<path d='M4 4h1v5m-1 4h2l-2 4h2m3-11h11M9 12h11M9 18h11'/>",
        "quote" => "<path d='M10 6c-4 2-5 5-5 9h5v-5H6m13-4c-4 2-5 5-5 9h5v-5h-4'/>",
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
    fn lumen_controls_meet_aa_in_both_appearances() {
        let contrast = |fg, bg| {
            let (fg, bg) = (luminance(fg), luminance(bg));
            (fg.max(bg) + 0.05) / (fg.min(bg) + 0.05)
        };
        for p in [LIGHT, DARK] {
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
                (p.muted, p.nav_selected),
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
            ] {
                assert!(contrast(fg, bg) >= 3., "{fg:06x} on {bg:06x}");
            }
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

/// A two-pixel focus ring separated from a control by a two-pixel surface gap.
/// Shadows do not change layout or the virtual list's measured row height.
pub fn focus_ring<T: Styled>(element: T) -> T {
    // GPUI 0.2.2's shadow shader divides by the blur radius. A zero-radius
    // shadow produces no pixels on native renderers, so keep a subpixel blur.
    element.shadow(vec![
        BoxShadow {
            color: rgb(palette().accent).into(),
            offset: point(px(0.), px(0.)),
            blur_radius: px(0.25),
            spread_radius: px(4.),
        },
        BoxShadow {
            color: rgb(palette().pane).into(),
            offset: point(px(0.), px(0.)),
            blur_radius: px(0.25),
            spread_radius: px(2.),
        },
    ])
}

pub fn menu_shadow<T: Styled>(element: T) -> T {
    element.shadow(vec![BoxShadow {
        color: rgba(0x15051024).into(),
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
