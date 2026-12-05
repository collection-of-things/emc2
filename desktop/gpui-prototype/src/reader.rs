use std::{collections::HashMap, io::Cursor, ops::Range, sync::Arc};

use emc2_gpui_prototype::reader_model::{Node, Reader, browser_url};
use gpui::{
    AnyElement, FontStyle, FontWeight, HighlightStyle, InteractiveText, ObjectFit, RenderImage,
    StyledText, UnderlineStyle, div, img, prelude::*, px, relative, rgb,
};
use image::{Frame, ImageFormat, ImageReader, Limits};

use crate::theme::{self, MAIL_BODY_SIZE};
pub type ImageCache = HashMap<String, Arc<RenderImage>>;

pub fn decode_image(mime: &str, bytes: &[u8]) -> Option<Arc<RenderImage>> {
    let format = match mime {
        "image/png" => ImageFormat::Png,
        "image/jpeg" => ImageFormat::Jpeg,
        "image/webp" => ImageFormat::WebP,
        "image/gif" => ImageFormat::Gif,
        "image/bmp" => ImageFormat::Bmp,
        _ => return None,
    };
    let reader = || ImageReader::with_format(Cursor::new(bytes), format);
    let (width, height) = reader().into_dimensions().ok()?;
    if width.min(height) <= 2 || u64::from(width) * u64::from(height) > 2_000_000 {
        return None;
    }
    let mut decoder = reader();
    let mut limits = Limits::default();
    limits.max_image_width = Some(width);
    limits.max_image_height = Some(height);
    limits.max_alloc = Some(32 * 1024 * 1024);
    decoder.limits(limits);
    let mut pixels = decoder.decode().ok()?.into_rgba8();
    for pixel in pixels.pixels_mut() {
        pixel.0.swap(0, 2);
    }
    Some(Arc::new(RenderImage::new([Frame::new(pixels)])))
}

pub fn content(body: &Reader, images: &ImageCache) -> (AnyElement, bool) {
    let mut renderer = ReaderView {
        images,
        next_link: 0,
    };
    let mut blocks = if body.nodes.is_empty() {
        vec![div().child(body.text.clone()).into_any_element()]
    } else {
        renderer.flow(&body.nodes, InlineStyle::default(), false)
    };
    blocks.extend(renderer.flow(&body.images, InlineStyle::default(), false));
    (
        div()
            .flex()
            .flex_col()
            .text_size(px(MAIL_BODY_SIZE))
            .line_height(relative(1.65))
            .text_color(rgb(theme::palette().body_ink))
            .gap(px(13.))
            .children(blocks)
            .into_any_element(),
        !body.nodes.is_empty(),
    )
}

#[derive(Clone, Copy, Default)]
struct InlineStyle<'a> {
    bold: bool,
    italic: bool,
    href: Option<&'a str>,
}

#[derive(Default)]
struct Line {
    text: String,
    styles: Vec<(Range<usize>, HighlightStyle)>,
    links: Vec<(Range<usize>, String)>,
}

impl Line {
    fn append(&mut self, text: &str, style: InlineStyle<'_>, pre: bool) {
        let start = self.text.len();
        if pre {
            self.text.push_str(text);
        } else {
            for c in text.chars() {
                if matches!(c, ' ' | '\t' | '\n' | '\r' | '\u{c}') {
                    if !self.text.is_empty() && !self.text.ends_with(' ') {
                        self.text.push(' ');
                    }
                } else {
                    self.text.push(c);
                }
            }
        }
        let end = self.text.len();
        if end == start {
            return;
        }
        let href = style.href.and_then(browser_url);
        if let Some(url) = &href {
            if let Some((range, existing)) = self.links.last_mut()
                && range.end == start
                && existing == url.as_str()
            {
                range.end = end;
            } else {
                self.links.push((start..end, url.to_string()));
            }
        }
        if style.bold || style.italic || href.is_some() {
            self.styles.push((
                start..end,
                HighlightStyle {
                    font_weight: style.bold.then_some(FontWeight::BOLD),
                    font_style: style.italic.then_some(FontStyle::Italic),
                    color: href.as_ref().map(|_| rgb(theme::palette().accent).into()),
                    underline: href.map(|_| UnderlineStyle {
                        thickness: px(1.),
                        ..Default::default()
                    }),
                    ..Default::default()
                },
            ));
        }
    }
}

struct ReaderView<'a> {
    images: &'a ImageCache,
    next_link: usize,
}

impl ReaderView<'_> {
    fn finish_line(&mut self, output: &mut Vec<AnyElement>, line: &mut Line) {
        let Line {
            text,
            styles,
            links,
        } = std::mem::take(line);
        if text.is_empty() {
            return;
        }
        let styled = StyledText::new(text).with_highlights(styles);
        if links.is_empty() {
            output.push(div().child(styled).into_any_element());
        } else {
            let (ranges, destinations): (Vec<_>, Vec<_>) = links.into_iter().unzip();
            let id = self.next_link;
            self.next_link += 1;
            output.push(
                div()
                    .child(
                        InteractiveText::new(("reader-link", id), styled)
                            .on_click(ranges, move |index, _, cx| {
                                cx.open_url(&destinations[index])
                            }),
                    )
                    .into_any_element(),
            );
        }
    }

    fn flow(&mut self, nodes: &[Node], style: InlineStyle<'_>, pre: bool) -> Vec<AnyElement> {
        let mut output = Vec::new();
        let mut line = Line::default();
        self.visit(nodes, style, pre, &mut output, &mut line);
        self.finish_line(&mut output, &mut line);
        output
    }

    fn visit(
        &mut self,
        nodes: &[Node],
        style: InlineStyle<'_>,
        pre: bool,
        output: &mut Vec<AnyElement>,
        line: &mut Line,
    ) {
        for node in nodes {
            match node {
                Node::Text { text } => line.append(text, style, pre),
                Node::Image { tiny: true, .. } => {}
                Node::Image {
                    source,
                    alt,
                    width,
                    height,
                    ..
                } => {
                    self.finish_line(output, line);
                    if let Some(image) = source.as_ref().and_then(|url| self.images.get(url)) {
                        let natural = image.size(0);
                        let natural_width = u32::from(natural.width) as f32;
                        let ratio = natural_width / u32::from(natural.height) as f32;
                        let width = width
                            .or_else(|| height.map(|height| height * ratio))
                            .unwrap_or(natural_width)
                            .min(620.);
                        let height = (width / ratio).min(500.);
                        output.push(
                            img(image.clone())
                                .w(px(width))
                                .max_w_full()
                                .h(px(height))
                                .object_fit(ObjectFit::Contain)
                                .into_any_element(),
                        );
                    } else if source.is_none() && !alt.is_empty() {
                        output.push(
                            div()
                                .text_color(rgb(theme::palette().muted))
                                .child(alt.clone())
                                .into_any_element(),
                        );
                    }
                }
                Node::Element {
                    tag,
                    children,
                    href,
                    bold,
                    italic,
                } => {
                    let style = InlineStyle {
                        bold: style.bold || *bold || matches!(tag.as_str(), "b" | "strong"),
                        italic: style.italic || *italic || matches!(tag.as_str(), "i" | "em"),
                        href: if tag == "a" {
                            href.as_deref()
                        } else {
                            style.href
                        },
                    };
                    let block =
                        match tag.as_str() {
                            "br" => {
                                if line.text.is_empty() {
                                    output.push(div().h(px(13.)).into_any_element());
                                }
                                self.finish_line(output, line);
                                continue;
                            }
                            "hr" => div().h(px(1.)).bg(rgb(theme::palette().rule)),
                            "h1" | "h2" | "h3" | "h4" | "h5" | "h6" => div()
                                .text_size(px(17.))
                                .font_weight(FontWeight::SEMIBOLD)
                                .children(self.flow(children, style, pre)),
                            "p" | "div" | "center" | "li" | "caption" => {
                                div().children(self.flow(children, style, pre))
                            }
                            "blockquote" => div()
                                .border_l_2()
                                .border_color(rgb(theme::palette().rule))
                                .pl_3()
                                .children(self.flow(children, style, pre)),
                            "pre" => div()
                                .bg(rgb(theme::palette().raised))
                                .p_2()
                                .font_family(theme::META_FONT)
                                .children(self.flow(children, style, true)),
                            "ul" | "ol" => {
                                let mut index = 0;
                                div().flex().flex_col().gap_2().children(
                                    children.iter().filter_map(|node| match node {
                                        Node::Element {
                                            tag: item,
                                            children,
                                            ..
                                        } if item == "li" => {
                                            index += 1;
                                            Some(
                                                div()
                                                    .flex()
                                                    .gap_2()
                                                    .child(if tag == "ol" {
                                                        format!("{index}.")
                                                    } else {
                                                        "•".into()
                                                    })
                                                    .child(
                                                        div().min_w_0().children(
                                                            self.flow(children, style, pre),
                                                        ),
                                                    ),
                                            )
                                        }
                                        _ => None,
                                    }),
                                )
                            }
                            "table" => div()
                                .border_1()
                                .border_color(rgb(theme::palette().rule))
                                .rounded_md()
                                .children(self.flow(children, style, pre)),
                            "thead" | "tbody" | "tfoot" => {
                                div().children(self.flow(children, style, pre))
                            }
                            "tr" => div()
                                .flex()
                                .border_b_1()
                                .border_color(rgb(theme::palette().rule))
                                .children(children.iter().filter_map(|node| {
                                    match node {
                                        Node::Element { tag, children, .. }
                                            if matches!(tag.as_str(), "td" | "th") =>
                                        {
                                            Some(
                                                div()
                                                    .flex_1()
                                                    .min_w_0()
                                                    .px_3()
                                                    .py_2()
                                                    .when(tag == "th", |cell| {
                                                        cell.bg(rgb(theme::palette().raised))
                                                            .font_weight(FontWeight::SEMIBOLD)
                                                    })
                                                    .children(self.flow(children, style, pre)),
                                            )
                                        }
                                        _ => None,
                                    }
                                })),
                            _ => {
                                self.visit(children, style, pre, output, line);
                                continue;
                            }
                        };
                    self.finish_line(output, line);
                    output.push(block.into_any_element());
                }
            }
        }
    }
}
