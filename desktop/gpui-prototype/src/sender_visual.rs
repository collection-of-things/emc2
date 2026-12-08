use crate::{reader, theme};
use emc2_gpui_prototype::{mail::Account, sender};
use gpui::{Div, Image, ImageFormat, ObjectFit, RenderImage, div, img, prelude::*, px, rgb};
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
    let scale = 48. / size.width().max(size.height());
    let mut pixels = resvg::tiny_skia::Pixmap::new(48, 48)?;
    resvg::render(
        &tree,
        resvg::tiny_skia::Transform::from_row(
            scale,
            0.,
            0.,
            scale,
            (48. - size.width() * scale) / 2.,
            (48. - size.height() * scale) / 2.,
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
    let buffer = image::RgbaImage::from_raw(48, 48, bytes)?;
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
        .bg(rgb(palette.soft))
        .text_size(px(12.))
        .font_weight(gpui::FontWeight::MEDIUM)
        .text_color(rgb(if hidden {
            palette.muted
        } else {
            palette.category_ink[sender::tone(address)]
        }))
        .when_some(logo.clone(), |avatar, logo| {
            avatar.child(img(logo).size(px(20.)).object_fit(ObjectFit::Contain))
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
    // Provider is account metadata, not guessed from a company sender domain.
    let provider = if hidden {
        ""
    } else {
        account.provider.as_str()
    };
    static GMAIL: OnceLock<Arc<Image>> = OnceLock::new();
    static ICLOUD: OnceLock<Arc<Image>> = OnceLock::new();
    static OUTLOOK: OnceLock<Arc<Image>> = OnceLock::new();
    let mark = match provider {
        "gmail" | "gmail-imap" => Some(GMAIL.get_or_init(|| svg_image("<path fill='#4285f4' d='M2 5h4v14H2z'/><path fill='#34a853' d='M18 5h4v14h-4z'/><path fill='#ea4335' d='M2 5l10 8L22 5l-3-2-7 6-7-6z'/><path fill='#fbbc04' d='M18 6l4-1v7l-4 3z'/>")).clone()),
        "icloud" => Some(ICLOUD.get_or_init(|| svg_image("<path fill='#369cf4' d='M6 19a5 5 0 1 1 0-10 7 7 0 0 1 13-1 5.5 5.5 0 0 1-1 11z'/>")).clone()),
        "microsoft" => Some(OUTLOOK.get_or_init(|| svg_image("<rect x='9' y='3' width='13' height='17' rx='2' fill='#36a5ed'/><path fill='#0875c5' d='M9 10l7 5 6-5v10H9z'/><rect x='1' y='5' width='13' height='15' rx='1' fill='#0068b8'/><ellipse cx='7.5' cy='12.5' rx='3' ry='4' fill='white'/><ellipse cx='7.5' cy='12.5' rx='1.5' ry='2.5' fill='#0068b8'/>")).clone()),
        _ => None,
    };
    div()
        .size(px(18.))
        .flex_none()
        .flex()
        .items_center()
        .justify_center()
        .when_some(mark.clone(), |cell, mark| {
            cell.child(img(mark).size(px(16.)).object_fit(ObjectFit::Contain))
        })
        .when(mark.is_none(), |cell| {
            cell.child(theme::icon("read").size(px(15.)))
        })
}

fn svg_image(markup: &str) -> Arc<Image> {
    Arc::new(Image::from_bytes(ImageFormat::Svg, format!("<svg xmlns='http://www.w3.org/2000/svg' width='24' height='24' viewBox='0 0 24 24'>{markup}</svg>").into_bytes()))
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
}
