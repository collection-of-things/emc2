use std::borrow::Cow;

use gpui::{AssetSource, Div, Hsla, ParentElement, SharedString, Styled, px, rgb, rgba, svg};

pub const BG: u32 = 0x0c0c0e;
pub const PANE: u32 = 0x161618;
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
pub const PRIMARY: u32 = 0x286cf2;
pub const PRIMARY_HOVER: u32 = 0x407cf4;
pub const PRIMARY_INK: u32 = 0xffffff;
pub const CATEGORY_INK: [u32; 6] = [ACCENT, 0x6cb6ff, 0xf0a45d, 0xb79cff, 0x5fd08f, 0xf08fb0];

pub const SIDEBAR_WIDTH: f32 = 216.;
pub const HEADER_HEIGHT: f32 = 52.;
pub const FOOTER_HEIGHT: f32 = 42.;
pub const NAV_HEIGHT: f32 = 30.;
pub const NAV_HEADING_HEIGHT: f32 = 28.;
pub const CONTROL_HEIGHT: f32 = 28.;
pub const CONTROL_RADIUS: f32 = 8.;
pub const BODY_SIZE: f32 = 14.;
pub const MAIL_BODY_SIZE: f32 = 15.;
pub const LABEL_SIZE: f32 = 13.;
pub const PREVIEW_SIZE: f32 = 12.;
pub const META_SIZE: f32 = 11.;
pub const SUBJECT_SIZE: f32 = 20.;
pub const ROW_HEIGHT: f32 = 74.;
pub const COMPACT_ROW_HEIGHT: f32 = 40.;
pub const COMPACT_AVATAR_SIZE: f32 = 24.;
pub const COMPACT_SENDER_WIDTH: f32 = 208.;
pub const AVATAR_SIZE: f32 = 30.;
pub const READER_AVATAR_SIZE: f32 = 36.;
pub const READER_MEASURE: f32 = 620.;
pub const READER_INSET: f32 = 24.;
pub const READER_MIN: f32 = 300.;
pub const LIST_MIN: f32 = 320.;
pub const LIST_MAX: f32 = 448.;
pub const SPLITTER_WIDTH: f32 = 5.;
pub const ROW_INSET: f32 = 16.;
pub const COMPOSE_BODY_MIN: f32 = 124.;
pub const COMPOSE_LABEL_WIDTH: f32 = 74.;
pub const COMPOSE_WIDTH: f32 = 720.;
pub const COMPOSE_HEIGHT: f32 = 700.;
pub const COMPOSE_MARGIN: f32 = 20.;
pub const DIALOG_RADIUS: f32 = 14.;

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

pub struct Assets;

impl AssetSource for Assets {
    fn load(&self, path: &str) -> gpui::Result<Option<Cow<'static, [u8]>>> {
        Ok((path == BRAND).then(|| {
            Cow::Borrowed(include_bytes!("../../../public/brand/lockup-lumen.svg").as_slice())
        }))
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
    svg().path(BRAND).w(px(94.)).h(px(24.)).text_color(rgb(INK))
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
