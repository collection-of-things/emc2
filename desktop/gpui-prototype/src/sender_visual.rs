use crate::{reader, theme};
use emc2_gpui_prototype::{mail::Account, sender};
use gpui::{Div, ObjectFit, RenderImage, div, img, prelude::*, px, rgb};
use std::sync::{Arc, OnceLock};

/// Rasterize the first frame only. SVGs have a fixed output budget and cannot
/// resolve filesystem paths, external images, embedded images or system fonts.
/// Pattern paint servers are unsupported because their intermediate allocation
/// size is not constrained by the output bitmap.
pub fn decode(mime: &str, bytes: &[u8]) -> Option<Arc<RenderImage>> {
    if mime.split(';').next()?.trim() != "image/svg+xml" {
        let decoded = reader::decode_image(mime.split(';').next()?.trim(), bytes)?;
        let size = decoded.size(0);
        let buffer = image::RgbaImage::from_raw(
            size.width.0 as u32,
            size.height.0 as u32,
            decoded.as_bytes(0)?.to_vec(),
        )?;
        let thumbnail = image::imageops::thumbnail(&buffer, 48, 48);
        return Some(Arc::new(RenderImage::new([image::Frame::new(thumbnail)])));
    }
    rasterize_svg(bytes, 48)
}

fn rasterize_svg(bytes: &[u8], dimension: u32) -> Option<Arc<RenderImage>> {
    let mut options = resvg::usvg::Options::default();
    options.image_href_resolver = resvg::usvg::ImageHrefResolver {
        resolve_data: Box::new(|_, _, _| None),
        resolve_string: Box::new(|_, _| None),
    };
    let tree = resvg::usvg::Tree::from_data(bytes, &options).ok()?;
    // Inspect renderable roots directly: usvg's paint-server inventory misses
    // patterns deeper in linked mask/clip chains followed by resvg.
    if !supported_svg(tree.root(), 0, &mut 4096) {
        return None;
    }
    let size = tree.size();
    let dim = dimension as f32;
    let scale = dim / size.width().max(size.height());
    let mut pixels = resvg::tiny_skia::Pixmap::new(dimension, dimension)?;
    resvg::render(
        &tree,
        resvg::tiny_skia::Transform::from_row(
            scale,
            0.,
            0.,
            scale,
            (dim - size.width() * scale) / 2.,
            (dim - size.height() * scale) / 2.,
        ),
        &mut pixels.as_mut(),
    );
    // tiny-skia is premultiplied RGBA; GPUI expects straight BGRA.
    let mut bytes = pixels.take();
    for pixel in bytes.chunks_exact_mut(4) {
        let alpha = pixel[3] as u32;
        if alpha > 0 {
            for color in &mut pixel[..3] {
                *color = ((*color as u32 * 255 / alpha).min(255)) as u8;
            }
        }
        pixel.swap(0, 2);
    }
    let buffer = image::RgbaImage::from_raw(dimension, dimension, bytes)?;
    Some(Arc::new(RenderImage::new([image::Frame::new(buffer)])))
}

/// resvg's pattern tiles are not bounded by the 48px output. Accept ordinary
/// vector/gradient paint, but reject patterns anywhere the renderer can reach.
/// Bound traversal depth/work as well, including shared linked resources.
fn supported_svg(group: &resvg::usvg::Group, depth: usize, budget: &mut usize) -> bool {
    use resvg::usvg::{Node, Paint, filter::Kind};
    if depth > 32 || *budget == 0 {
        return false;
    }
    *budget -= 1;
    for (index, mask) in std::iter::successors(group.mask(), |mask| mask.mask()).enumerate() {
        if !supported_svg(mask.root(), depth + index + 1, budget) {
            return false;
        }
    }
    for (index, clip) in
        std::iter::successors(group.clip_path(), |clip| clip.clip_path()).enumerate()
    {
        if !supported_svg(clip.root(), depth + index + 1, budget) {
            return false;
        }
    }
    for primitive in group
        .filters()
        .iter()
        .flat_map(|filter| filter.primitives())
    {
        if let Kind::Image(image) = primitive.kind()
            && !supported_svg(image.root(), depth + 1, budget)
        {
            return false;
        }
    }
    group.children().iter().all(|node| {
        let Some(remaining) = budget.checked_sub(1) else {
            return false;
        };
        *budget = remaining;
        match node {
            Node::Group(group) => supported_svg(group, depth + 1, budget),
            Node::Path(path) => {
                !path
                    .fill()
                    .is_some_and(|fill| matches!(fill.paint(), Paint::Pattern(_)))
                    && !path
                        .stroke()
                        .is_some_and(|stroke| matches!(stroke.paint(), Paint::Pattern(_)))
            }
            Node::Text(text) => supported_svg(text.flattened(), depth + 1, budget),
            // Embedded/remote images are disabled by the resolver above.
            Node::Image(_) => false,
        }
    })
}

#[allow(dead_code)]
pub fn avatar(
    name: &str,
    address: &str,
    hidden: bool,
    unread: bool,
    logo: Option<Arc<RenderImage>>,
) -> Div {
    let palette = theme::palette();
    div()
        .relative()
        .size(px(24.))
        .flex_none()
        .flex()
        .items_center()
        .justify_center()
        .rounded_full()
        .bg(rgb(if logo.is_some() {
            0xffffff
        } else {
            palette.soft
        }))
        .when(logo.is_some(), |avatar| {
            avatar.border_1().border_color(rgb(palette.rule))
        })
        .text_size(px(12.))
        .font_weight(gpui::FontWeight::MEDIUM)
        .text_color(rgb(if hidden {
            palette.muted
        } else {
            palette.category_ink[sender::tone(address)]
        }))
        .when_some(logo.clone(), |avatar, logo| {
            avatar.child(
                div()
                    .size(px(18.))
                    .rounded_full()
                    .overflow_hidden()
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(img(logo).size(px(18.)).object_fit(ObjectFit::Contain)),
            )
        })
        .when(logo.is_none(), |avatar| {
            avatar.child(if hidden {
                "·".into()
            } else {
                name.chars()
                    .next()
                    .unwrap_or('?')
                    .to_uppercase()
                    .to_string()
            })
        })
        .when(unread, |avatar| {
            avatar.child(
                div()
                    .absolute()
                    .right(px(-2.))
                    .bottom(px(-1.))
                    .size(px(8.))
                    .rounded_full()
                    .border_1()
                    .border_color(rgb(palette.pane))
                    .bg(rgb(palette.accent)),
            )
        })
}

pub fn provider(account: &Account, hidden: bool) -> Div {
    provider_sized(account, hidden, 15.)
}

pub fn provider_sized(account: &Account, hidden: bool, icon_size: f32) -> Div {
    // Provider is account metadata, not guessed from a company sender domain.
    let provider = if hidden {
        ""
    } else {
        account.provider.as_str()
    };
    let mark = provider_mark(provider);
    let cell_size = icon_size.max(16.);
    div()
        .size(px(cell_size))
        .flex_none()
        .flex()
        .items_center()
        .justify_center()
        .when_some(mark.clone(), |cell, mark| {
            cell.child(img(mark).size(px(icon_size)).object_fit(ObjectFit::Contain))
        })
        .when(mark.is_none(), |cell| {
            cell.child(theme::icon("read").size(px(icon_size.max(12.))))
        })
}

fn provider_mark(provider: &str) -> Option<Arc<RenderImage>> {
    static GMAIL: OnceLock<Arc<RenderImage>> = OnceLock::new();
    static ICLOUD: OnceLock<Arc<RenderImage>> = OnceLock::new();
    static OUTLOOK: OnceLock<Arc<RenderImage>> = OnceLock::new();
    static FASTMAIL: OnceLock<Arc<RenderImage>> = OnceLock::new();
    static YAHOO: OnceLock<Arc<RenderImage>> = OnceLock::new();
    match provider {
        "gmail" | "gmail-imap" => Some(
            GMAIL
                .get_or_init(|| {
                    provider_svg(
                        "-4 -4 96 74",
                        "<path fill='#4285F4' d='M6 66h14V32L0 17v43c0 3.32 2.69 6 6 6'/>\
                         <path fill='#34A853' d='M68 66h14c3.32 0 6-2.69 6-6V17L68 32'/>\
                         <path fill='#FBBC04' d='M68 6v26l20-15V9c0-7.42-8.47-11.65-14.4-7.2'/>\
                         <path fill='#EA4335' d='M20 32V6l24 18L68 6v26L44 50'/>\
                         <path fill='#C5221F' d='M0 9v8l20 15V6l-5.6-4.2C8.46-2.65 0 1.58 0 9'/>",
                    )
                })
                .clone(),
        ),
        "icloud" => Some(
            ICLOUD
                .get_or_init(|| {
                    provider_svg(
                        "0 0 24 24",
                        "<path fill='#369CF4' d='M6.5 19H18.2C20.3 19 22 17.3 22 15.2C22 13.26 20.54 11.66 18.66 11.43C18.06 7.82 14.95 5 11.18 5C7 5 3.62 8.38 3.62 12.56C3.62 12.78 3.63 13 3.66 13.21C2.65 13.78 2 14.87 2 16.11C2 17.71 3.29 19 4.89 19H6.5Z'/>",
                    )
                })
                .clone(),
        ),
        "microsoft" => Some(
            OUTLOOK
                .get_or_init(|| {
                    provider_svg(
                        "0 0 24 24",
                        "<rect x='8' y='4' width='14' height='16' rx='2' fill='#28A8EA'/>\
                         <path fill='#0078D4' d='M8 9.8L15 14.2L22 9.8V18C22 19.1 21.1 20 20 20H10C8.9 20 8 19.1 8 18V9.8Z'/>\
                         <rect x='1.5' y='5.5' width='12' height='13' rx='2' fill='#0364B8'/>\
                         <ellipse cx='7.5' cy='12' rx='3' ry='3.5' fill='none' stroke='#FFFFFF' stroke-width='1.9'/>",
                    )
                })
                .clone(),
        ),
        "fastmail" => Some(
            FASTMAIL
                .get_or_init(|| {
                    provider_svg(
                        "0 0 24 24",
                        "<rect x='2' y='4' width='20' height='16' rx='3' fill='#2854C5'/>\
                         <path fill='#F5B700' d='M2 7c0-1.66 1.34-3 3-3h14c1.66 0 3 1.34 3 3v.5L12 13.6 2 7.5V7z'/>\
                         <path fill='#1A3B8F' d='M2 17V9l10 6 10-6v8c0 1.66-1.34 3-3 3H5c-1.66 0-3-1.34-3-3z'/>",
                    )
                })
                .clone(),
        ),
        "yahoo" => Some(
            YAHOO
                .get_or_init(|| {
                    provider_svg(
                        "0 0 24 24",
                        "<rect x='2' y='2' width='20' height='20' rx='5' fill='#6001D2'/>\
                         <path fill='#FFFFFF' d='M5.5 7.5h3.1l2.1 4.9 2.2-4.9h2.9l-4.5 9.6H8.5l1.1-2.3-4.1-7.3zm11.2-.8h2.5l-.8 6.4h-1.8l.1-6.4zm-.2 8.1a1.4 1.4 0 1 1 2.8 0 1.4 1.4 0 0 1-2.8 0z'/>",
                    )
                })
                .clone(),
        ),
        _ => None,
    }
}

/// Rasterizes built-in provider SVGs through `resvg` into straight BGRA
/// `RenderImage`s so GPUI preserves brand colors without RGBA/BGRA channel swap.
fn provider_svg(view_box: &str, markup: &str) -> Arc<RenderImage> {
    let svg = format!(
        "<svg xmlns='http://www.w3.org/2000/svg' width='64' height='64' viewBox='{view_box}'>{markup}</svg>"
    );
    rasterize_svg(svg.as_bytes(), 64).expect("built-in provider SVG should rasterize")
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn svg_falls_back_for_excessive_layers_or_render_work() {
        let deep = format!(
            "<svg xmlns='http://www.w3.org/2000/svg' width='1' height='1'>{}<rect width='1' height='1'/>{}</svg>",
            "<g opacity='.9'>".repeat(40),
            "</g>".repeat(40),
        );
        assert!(decode("image/svg+xml", deep.as_bytes()).is_none());
        let wide = format!(
            "<svg xmlns='http://www.w3.org/2000/svg' width='1' height='1'>{}</svg>",
            "<rect width='1' height='1'/>".repeat(5000),
        );
        assert!(decode("image/svg+xml", wide.as_bytes()).is_none());
    }

    #[test]
    fn svg_rejects_pattern_in_full_linked_mask_chain() {
        let svg = b"<svg xmlns='http://www.w3.org/2000/svg' width='1' height='1'><defs><pattern id='p' patternUnits='userSpaceOnUse' width='2' height='2'><rect width='2' height='2' fill='red'/></pattern><mask id='deep'><rect width='1' height='1' fill='url(#p)'/></mask><mask id='middle' mask='url(#deep)'><rect width='1' height='1' fill='white'/></mask><mask id='outer' mask='url(#middle)'><rect width='1' height='1' fill='white'/></mask></defs><rect width='1' height='1' fill='red' mask='url(#outer)'/></svg>";
        assert!(decode("image/svg+xml", svg).is_none());
        let ordinary = std::str::from_utf8(svg)
            .unwrap()
            .replace("fill='url(#p)'", "fill='white'");
        assert!(decode("image/svg+xml", ordinary.as_bytes()).is_some());
        let large = std::str::from_utf8(svg).unwrap().replace("'2'", "'100000'");
        assert!(decode("image/svg+xml", large.as_bytes()).is_none());
    }

    #[test]
    fn svg_pattern_paint_is_rejected_before_rasterization() {
        // Small tile: safely reproduces the extra allocation without exhausting
        // memory in the regression test before the guard is installed.
        let svg = b"<svg xmlns='http://www.w3.org/2000/svg' width='1' height='1'><defs><pattern id='tile' patternUnits='userSpaceOnUse' width='2' height='2'><rect width='2' height='2' fill='red'/></pattern></defs><rect width='1' height='1' fill='url(#tile)'/></svg>";
        assert!(decode("image/svg+xml", svg).is_none());
        let svg = std::str::from_utf8(svg).unwrap();
        // These must be rejected before resvg can allocate huge tile buffers.
        for dimensions in ["1000", "100000"] {
            let oversized = svg.replace("'2'", &format!("'{dimensions}'"));
            assert!(decode("image/svg+xml", oversized.as_bytes()).is_none());
        }
        let stroke = svg.replace("fill='url(#tile)'", "fill='none' stroke='url(#tile)'");
        assert!(decode("image/svg+xml", stroke.as_bytes()).is_none());
        let masked = svg.replace(
            "<rect width='1' height='1' fill='url(#tile)'/>",
            "<mask id='m'><rect width='1' height='1' fill='url(#tile)'/></mask><rect width='1' height='1' mask='url(#m)'/>",
        );
        assert!(decode("image/svg+xml", masked.as_bytes()).is_none());

        let gradient = b"<svg xmlns='http://www.w3.org/2000/svg' width='24' height='24'><defs><linearGradient id='g'><stop stop-color='red'/><stop offset='1' stop-color='blue'/></linearGradient></defs><rect width='24' height='24' fill='url(#g)'/></svg>";
        assert!(decode("image/svg+xml", gradient).is_some());
    }

    #[test]
    fn ico_favicons_decode_for_service_mime_types() {
        use image::{ExtendedColorType, ImageEncoder, codecs::ico::IcoEncoder};
        let mut bytes = Vec::new();
        IcoEncoder::new(&mut bytes)
            .write_image(
                &[255, 0, 0, 255].repeat(16 * 16),
                16,
                16,
                ExtendedColorType::Rgba8,
            )
            .unwrap();
        for mime in ["image/x-icon", "image/vnd.microsoft.icon"] {
            let logo = decode(mime, &bytes)
                .expect("service favicon should render, not fall back to initials");
            assert_eq!(&logo.as_bytes(0).unwrap()[..4], &[0, 0, 255, 255]);
        }
    }

    #[test]
    fn svg_logo_has_fixed_raster_budget_and_rejects_invalid_data() {
        let logo = decode("image/svg+xml", b"<svg xmlns='http://www.w3.org/2000/svg' width='100000' height='100000'><rect width='100000' height='100000' fill='red'/></svg>").unwrap();
        assert_eq!(logo.as_bytes(0).unwrap().len(), 48 * 48 * 4);
        assert!(decode("image/svg+xml", b"not an svg").is_none());
        assert!(decode("text/html", b"<script/>").is_none());
    }

    #[test]
    fn provider_logos_rasterize_in_straight_bgra_without_channel_swap() {
        for id in ["gmail", "gmail-imap", "icloud", "microsoft", "fastmail", "yahoo"] {
            let mark = provider_mark(id).expect("known provider should have a brand mark");
            assert_eq!(mark.as_bytes(0).unwrap().len(), 64 * 64 * 4);
        }
        assert!(provider_mark("imap").is_none());
        assert!(provider_mark("").is_none());

        // Verify Gmail brand pixels are stored as BGRA (blue left leg has B > R,
        // red center V has R > B), preventing the RGBA/BGRA swap bug.
        let gmail = provider_mark("gmail").unwrap();
        let bytes = gmail.as_bytes(0).unwrap();
        let has_bgra = |target: [u8; 3]| {
            bytes.chunks_exact(4).any(|px| {
                px[3] == 255
                    && px[0].abs_diff(target[0]) <= 2
                    && px[1].abs_diff(target[1]) <= 2
                    && px[2].abs_diff(target[2]) <= 2
            })
        };
        assert!(has_bgra([0xf4, 0x85, 0x42]), "Gmail #4285F4 blue missing");
        assert!(has_bgra([0x35, 0x43, 0xea]), "Gmail #EA4335 red missing");
        assert!(has_bgra([0x53, 0xa8, 0x34]), "Gmail #34A853 green missing");
        assert!(has_bgra([0x04, 0xbc, 0xfb]), "Gmail #FBBC04 yellow missing");
    }
}
