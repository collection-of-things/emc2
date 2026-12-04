use std::borrow::Cow;

use gpui::{AssetSource, Div, Hsla, ParentElement, SharedString, Styled, px, rgb, rgba, svg};

pub const FRAME: u32 = 0x0b0b0c;
pub const PANE: u32 = 0x161618;
pub const VIEWPORT_EDGE: u32 = 0x2d2d2f;
pub const RAISED: u32 = 0x222226;
pub const INK: u32 = 0xf5f5f7;
pub const BODY_INK: u32 = 0xe6e6e9;
pub const NAV_INK: u32 = 0xd6d6d8;
pub const READ_INK: u32 = 0xc8c8ce;
pub const MUTED: u32 = 0xa1a1aa;
pub const RULE: u32 = 0x2d2d2f;
pub const SELECTED: u32 = 0x29292a;
pub const ACCENT: u32 = 0x7aa2ff;
pub const ACCENT_WASH: u32 = 0x27334e;
pub const TEXT_SELECTION: u32 = 0x30456d;
pub const PRIMARY: u32 = 0x2459c2;
pub const PRIMARY_HOVER: u32 = 0x2e62ce;
pub const PRIMARY_INK: u32 = 0xffffff;
pub const CONTROL_BORDER: u32 = 0x858590;
// Decorative outlines are quieter than input boundaries and focus indicators.
pub const QUIET_BORDER: u32 = 0x39393e;
pub const CONTROL_DISABLED: u32 = 0x8c8c96;
pub const CONTROL_HOVER: u32 = 0x29292e;
pub const CATEGORY_INK: [u32; 6] = [ACCENT, 0x6cb6ff, 0xf0a45d, 0xb79cff, 0x5fd08f, 0xf08fb0];

pub const SIDEBAR_WIDTH: f32 = 216.;
pub const HEADER_HEIGHT: f32 = 52.;
pub const FRAME_GAP: f32 = 8.;
pub const VIEWPORT_BORDER: f32 = 1.;
pub const VIEWPORT_RADIUS: f32 = 8.;
pub const HEADER_SEARCH_HEIGHT: f32 = 34.;
pub const BRAND_WIDTH: f32 = 104.;
pub const BRAND_HEIGHT: f32 = BRAND_WIDTH * 82.6 / 323.18;
pub const FOOTER_HEIGHT: f32 = 42.;
pub const NAV_HEIGHT: f32 = 30.;
pub const NAV_HEADING_HEIGHT: f32 = 28.;
pub const CONTROL_HEIGHT: f32 = 28.;
pub const TAB_HEIGHT: f32 = 30.;
pub const CAPTION_WIDTH: f32 = 46.;
#[cfg(windows)]
pub const CAPTION_RESIZE_INSET: f32 = 8.;
#[cfg(any(windows, test))]
pub const CAPTION_INK: u32 = 0xffffff;
#[cfg(any(windows, test))]
pub const CAPTION_CLOSE_HOVER: u32 = 0xc42b1c;
pub const LIST_TOOLBAR_HEIGHT: f32 = 38.;
pub const ROW_MARK_WIDTH: f32 = 2.;
pub const CONTROL_RADIUS: f32 = 8.;
pub const BODY_SIZE: f32 = 14.;
pub const MAIL_BODY_SIZE: f32 = 15.;
pub const LABEL_SIZE: f32 = 13.;
pub const PREVIEW_SIZE: f32 = 12.;
pub const META_SIZE: f32 = 11.;
pub const SUBJECT_SIZE: f32 = 20.;
pub const ROW_HEIGHT: f32 = 54.;
pub const COMPACT_ROW_HEIGHT: f32 = 40.;
pub const COMPACT_AVATAR_SIZE: f32 = 24.;
pub const COMPACT_SENDER_WIDTH: f32 = 208.;
pub const AVATAR_SIZE: f32 = 30.;
pub const READER_AVATAR_SIZE: f32 = 36.;
pub const READER_MEASURE: f32 = 620.;
pub const READER_INSET: f32 = 24.;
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
pub const COMPOSE_WIDTH: f32 = 720.;
pub const COMPOSE_WIDTH_FRACTION: f32 = 0.66;
pub const COMPOSE_HEIGHT_FRACTION: f32 = 0.84;
pub const COMPOSE_HEIGHT: f32 = 700.;
pub const COMPOSE_MARGIN: f32 = 20.;
pub const DIALOG_RADIUS: f32 = 14.;
pub const TRASH_DIALOG_WIDTH: f32 = 520.;
pub const ICON_SIZE: f32 = 16.;
pub const ICON_CELL: f32 = 32.;
pub const DANGER: u32 = 0xffa9b4;
pub const BACKDROP: u32 = 0x000000a6;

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

fn icon_markup(name: &str) -> Option<&'static str> {
    Some(match name {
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
        .text_color(rgb(MUTED))
}

pub struct Assets;

impl AssetSource for Assets {
    fn load(&self, path: &str) -> gpui::Result<Option<Cow<'static, [u8]>>> {
        Ok(if path == BRAND {
            Some(Cow::Borrowed(
                include_bytes!("../../../public/brand/lockup-lumen.svg").as_slice(),
            ))
        } else {
            path.strip_prefix("icon/").and_then(icon_markup).map(|markup| Cow::Owned(
                format!("<svg xmlns='http://www.w3.org/2000/svg' viewBox='0 0 24 24' fill='none' stroke='white' stroke-width='1.7' stroke-linecap='round' stroke-linejoin='round'>{markup}</svg>").into_bytes()
            ))
        })
    }

    fn list(&self, path: &str) -> gpui::Result<Vec<SharedString>> {
        Ok(if path == "brand" {
            vec![BRAND.into()]
        } else {
            vec![]
        })
    }
}

pub fn brand() -> gpui::Svg {
    svg()
        .path(BRAND)
        .w(px(BRAND_WIDTH))
        .h(px(BRAND_HEIGHT))
        .flex_none()
        .text_color(rgb(INK))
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
    fn graphite_controls_meet_aa_contrast() {
        let contrast = |fg, bg| {
            let (fg, bg) = (luminance(fg), luminance(bg));
            (fg.max(bg) + 0.05) / (fg.min(bg) + 0.05)
        };
        for (fg, bg) in [
            (PRIMARY_INK, PRIMARY),
            (PRIMARY_INK, PRIMARY_HOVER),
            (INK, RAISED),
            (INK, PANE),
            (INK, CONTROL_HOVER),
            (INK, ACCENT_WASH),
            (CONTROL_DISABLED, RAISED),
            (CONTROL_DISABLED, PANE),
            (MUTED, RAISED),
            (MUTED, CONTROL_HOVER),
            (MUTED, PANE),
            (MUTED, SELECTED),
            (MUTED, ACCENT_WASH),
            (READ_INK, PANE),
            (READ_INK, SELECTED),
            (READ_INK, ACCENT_WASH),
            (INK, SELECTED),
            (INK, ACCENT_WASH),
            (ACCENT, ACCENT_WASH),
            (CAPTION_INK, CAPTION_CLOSE_HOVER),
            (CAPTION_INK, FRAME),
            (NAV_INK, FRAME),
            (MUTED, FRAME),
            (INK, FRAME),
            (CAPTION_INK, CONTROL_HOVER),
        ] {
            assert!(contrast(fg, bg) >= 4.5, "{fg:06x} on {bg:06x}");
        }
        for (fg, bg) in [
            (CONTROL_BORDER, PANE),
            (CONTROL_BORDER, RAISED),
            (CONTROL_BORDER, CONTROL_HOVER),
            (CONTROL_BORDER, ACCENT_WASH),
            (ACCENT, PANE),
            (ACCENT, CONTROL_HOVER),
            (ACCENT, RAISED),
            (ACCENT, PANE),
            (ACCENT, SELECTED),
        ] {
            assert!(contrast(fg, bg) >= 3., "{fg:06x} on {bg:06x}");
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
    mark_corners(element, 3., 10.)
}

pub fn hover() -> Hsla {
    rgba(0xffffff0f).into()
}

pub fn avatar(label: String, index: usize, size: f32) -> Div {
    let (fill, ink) = [
        (0x1d2f4f, 0x9cc0ff),
        (0x33264f, 0xc9b5ff),
        (0x4a3216, 0xf3c184),
        (0x17392f, 0x8fdcbd),
    ][index % 4];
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
