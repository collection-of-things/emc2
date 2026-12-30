use std::{collections::HashMap, io::Cursor, ops::Range, sync::Arc};

use emc2_gpui_prototype::reader_model::{
    Align, Button, Cell, Column, Filler, MEASURE, NARROWEST, Node, PARAGRAPH_GAP, Reader, Row,
    Spread, Style, Tones, Track, VerticalAlign, Wrapped, abreast, arrange, average_color, blank,
    blank_text, boxed_button, browser_url, button, columns, complete, contains_block,
    contains_paint, data_table, filler, floor, gutter, heading_size, image_size, is_block,
    is_table_part, rows, stack, text_width, unwrap,
};
use gpui::{
    AlignSelf, AnyElement, AvailableSpace, Bounds, Canvas, ContentMask, Corners, Div, FontStyle,
    FontWeight, HighlightStyle, ObjectFit, Pixels, RenderImage, SharedString, Stateful,
    StrikethroughStyle, StyledText, TextAlign, TextLayout, UnderlineStyle, canvas, div, fill, img,
    point, prelude::*, px, relative, rgb, size,
};
use image::{Frame, ImageFormat, ImageReader, Limits};

use crate::theme::{self, MAIL_BODY_SIZE, Palette};
pub type ImageCache = HashMap<String, Arc<RenderImage>>;

pub fn decode_image(mime: &str, bytes: &[u8]) -> Option<Arc<RenderImage>> {
    let format = match mime {
        "image/png" => ImageFormat::Png,
        "image/jpeg" => ImageFormat::Jpeg,
        "image/webp" => ImageFormat::WebP,
        "image/gif" => ImageFormat::Gif,
        "image/bmp" => ImageFormat::Bmp,
        "image/x-icon" | "image/vnd.microsoft.icon" => ImageFormat::Ico,
        _ => return None,
    };
    let make_reader = || {
        ImageReader::new(Cursor::new(bytes))
            .with_guessed_format()
            .ok()
            .filter(|guessed| guessed.format().is_some())
            .unwrap_or_else(|| ImageReader::with_format(Cursor::new(bytes), format))
    };
    let (width, height) = make_reader().into_dimensions().ok()?;
    if width.min(height) <= 2 || u64::from(width) * u64::from(height) > 2_000_000 {
        return None;
    }
    let mut decoder = make_reader();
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

/// Renders the sanitized reader nodes in `palette`, which is the light palette
/// when the reader shows the email on light paper in dark mode.
pub fn content(body: &Reader, images: &ImageCache, palette: Palette) -> (AnyElement, bool) {
    let mut renderer = ReaderView {
        images,
        palette,
        tones: Tones {
            paper: palette.pane,
            ink: palette.body_ink,
        },
        next_link: 0,
        next_button: 0,
        next_table: 0,
    };
    let context = Context {
        ink: palette.body_ink,
        background: palette.pane,
        size: MAIL_BODY_SIZE,
        available: MEASURE,
        narrow: NARROWEST,
        ..Default::default()
    };
    let mut flow = Flow::default();
    if body.nodes.is_empty() {
        flow.push(div().child(body.text.clone()));
    } else {
        renderer.visit(&body.nodes, context, &mut flow);
        renderer.finish_line(&mut flow, &context);
    }
    for image in &body.images {
        flow.space(PARAGRAPH_GAP);
        renderer.visit(std::slice::from_ref(image), context, &mut flow);
        renderer.finish_line(&mut flow, &context);
    }
    (
        div()
            .flex()
            .flex_col()
            .text_size(px(MAIL_BODY_SIZE))
            .line_height(relative(line_height(MAIL_BODY_SIZE)))
            .text_color(rgb(palette.body_ink))
            .children(flow.blocks)
            .into_any_element(),
        !body.nodes.is_empty(),
    )
}

fn line_height(size: f32) -> f32 {
    match size {
        size if size > 24. => 1.25,
        size if size > 16. => 1.35,
        _ => 1.65,
    }
}

/// Inherited presentation while walking the email. `sender` is the sender's
/// text color, `ink` the palette color used without one, and `background` the
/// surface the text really sits on.
#[derive(Clone, Copy, Default)]
struct Context<'a> {
    weight: Option<FontWeight>,
    italic: bool,
    underline: Option<bool>,
    strike: bool,
    href: Option<&'a str>,
    sender: Option<u32>,
    ink: u32,
    background: u32,
    /// `background` is the average color of a picture behind the text.
    picture: bool,
    highlight: Option<u32>,
    size: f32,
    line_height: Option<f32>,
    align: Align,
    align_boxes: bool,
    available: f32,
    /// What `available` becomes in the smallest reader pane.
    narrow: f32,
    /// The width the sender laid the content out in, when it is known. It can
    /// be wider than the measure, which then shrinks the columns in it.
    design: Option<f32>,
    pre: bool,
    list: bool,
}

impl Context<'_> {
    fn with(mut self, style: &Style) -> Self {
        if let Some(align) = style.align {
            self.align = align;
            self.align_boxes = style.align_boxes;
        }
        self.sender = style.color.or(self.sender);
        self.size = style.font_size.unwrap_or(self.size);
        self.line_height = style.line_height.or(self.line_height);
        self.underline = style.underline.or(self.underline);
        self.strike |= style.strike;
        if style.regular {
            self.weight = Some(FontWeight::NORMAL);
        }
        self
    }

    /// Applies merged wrappers, where a table ends an outer `align` attribute.
    fn within(mut self, wrapped: &Wrapped) -> Self {
        if wrapped.realigns && self.align_boxes {
            self.align = Align::Left;
            self.align_boxes = false;
        }
        self.with(&wrapped.style)
    }

    /// Where a box narrower than its parent sits by default.
    fn place(&self) -> Align {
        if self.align_boxes {
            self.align
        } else {
            Align::Left
        }
    }

    fn bold(&self) -> bool {
        self.weight >= Some(FontWeight::SEMIBOLD)
    }

    /// Text that fits the smallest pane never needs to wrap. Saying so keeps
    /// GPUI from reusing a narrower measurement as the text's natural width.
    fn fits(&self, text: &str, size: f32) -> bool {
        !self.pre && text_width(text, size, self.bold()) <= self.narrow
    }

    fn line_height(&self, size: f32) -> f32 {
        self.line_height
            .map_or_else(|| line_height(size), |ratio| ratio.max(1.15))
    }
}

#[derive(Clone, PartialEq)]
struct Run {
    highlight: HighlightStyle,
    size: f32,
    href: Option<String>,
}

/// Text waiting for its line to end, with the images and buttons inside it.
#[derive(Default)]
struct Line {
    text: String,
    runs: Vec<(Range<usize>, Run)>,
    atoms: Vec<(usize, AnyElement)>,
}

impl Line {
    fn append(&mut self, text: &str, run: Run, pre: bool) {
        let start = self.text.len();
        if pre {
            self.text.push_str(text);
        } else {
            for c in text.chars() {
                if matches!(c, ' ' | '\t' | '\n' | '\r' | '\u{c}') {
                    let started = !self.text.is_empty() || !self.atoms.is_empty();
                    if started && !self.text.ends_with(' ') {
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
        let after_atom = self.atoms.last().is_some_and(|(at, _)| *at == start);
        match self.runs.last_mut() {
            Some((range, last)) if *last == run && !after_atom => range.end = end,
            _ => self.runs.push((start..end, run)),
        }
    }

    fn blank(&self) -> bool {
        self.atoms.is_empty() && blank_text(&self.text)
    }

    fn trim(&mut self) {
        let atoms = self.atoms.last().map_or(0, |(at, _)| *at);
        let end = self.text.trim_end_matches([' ', '\n']).len().max(atoms);
        self.text.truncate(end);
        self.runs.retain_mut(|(range, _)| {
            range.end = range.end.min(end);
            range.start < range.end
        });
    }
}

/// Blocks stacked top to bottom. Gaps collapse: only the largest one asked for
/// between two blocks is drawn, and none before the first or after the last.
#[derive(Default)]
struct Flow {
    blocks: Vec<AnyElement>,
    lead: f32,
    gap: f32,
    line: Line,
}

impl Flow {
    fn space(&mut self, gap: f32) {
        self.gap = self.gap.max(gap);
    }

    fn push(&mut self, mut block: impl IntoElement + Styled) {
        let gap = std::mem::take(&mut self.gap);
        if self.blocks.is_empty() {
            self.lead = gap;
        } else if gap > 0. {
            self.blocks
                .push(div().flex_none().h(px(gap)).into_any_element());
        }
        // A definite width and minimum height save Taffy two extra measurements
        // of the block, which would multiply with every nested table.
        let style = block.style();
        if style.size.width.is_none() && style.align_self.is_none() {
            style.size.width = Some(relative(1.).into());
        }
        if style.min_size.height.is_none() {
            style.min_size.height = Some(px(0.).into());
        }
        self.blocks.push(block.flex_none().into_any_element());
    }
}

fn justify(row: Div, align: Align) -> Div {
    match align {
        Align::Left => row,
        Align::Center => row.justify_center(),
        Align::Right => row.justify_end(),
    }
}

/// Positions a block narrower than its column. This sets `align-self` rather
/// than adding a row, whose sizing passes would squeeze and re-wrap the text.
/// Give it a width with `w_full` and `max_w`, because Taffy measures the height
/// at a fixed width before a percentage maximum narrows it.
fn placed<T: Styled>(mut block: T, align: Align) -> T {
    block.style().align_self = Some(match align {
        Align::Left => AlignSelf::FlexStart,
        Align::Center => AlignSelf::Center,
        Align::Right => AlignSelf::FlexEnd,
    });
    block.max_w_full()
}

/// The boxes `range` covers in laid out text, one for each line it runs over.
/// GPUI looks up positions as if wrapped text were always left aligned, so this
/// moves every line by the same amount GPUI moves it when it paints.
fn text_boxes(layout: &TextLayout, range: &Range<usize>, align: Align) -> Vec<Bounds<Pixels>> {
    let bounds = layout.bounds();
    let height = layout.line_height();
    let mut boxes = Vec::new();
    let (mut start, mut top) = (0, bounds.top());
    while start < range.end
        && let Some(line) = layout.line_layout_for_index(start)
    {
        let shaped = &line.unwrapped_layout;
        let mut row = (0, px(0.));
        let ends = line.wrap_boundaries.iter().map(|wrap| {
            let glyph = &shaped.runs[wrap.run_ix].glyphs[wrap.glyph_ix];
            (glyph.index, glyph.position.x)
        });
        for end in ends.chain([(shaped.len, shaped.width)]) {
            let from = range.start.max(start + row.0);
            let to = range.end.min(start + end.0);
            if from < to {
                let slack = bounds.size.width - (end.1 - row.1);
                let shift = match align {
                    Align::Left => px(0.),
                    Align::Center => slack / 2.,
                    Align::Right => slack,
                };
                let left = shaped.x_for_index(from - start) - row.1;
                let right = shaped.x_for_index(to - start) - row.1;
                boxes.push(Bounds::new(
                    point(bounds.left() + shift + left, top),
                    size(right - left, height),
                ));
            }
            row = end;
            top += height;
        }
        start += shaped.len + 1;
    }
    boxes
}

/// Paints the lines and backgrounds of `styles` in centered or right-aligned
/// text that wraps. GPUI starts them at the left edge on every line after the
/// first, so remove them from the text and add this before it, in the same
/// relative parent.
fn decorations(
    layout: TextLayout,
    styles: Vec<(Range<usize>, HighlightStyle)>,
    align: Align,
) -> Canvas<()> {
    canvas(
        |_, _, _| (),
        move |_, (), window, _| {
            for (range, style) in &styles {
                let Some(line) = layout.line_layout_for_index(range.start) else {
                    continue;
                };
                let (ascent, descent) =
                    (line.unwrapped_layout.ascent, line.unwrapped_layout.descent);
                let baseline = (layout.line_height() - ascent - descent) / 2. + ascent;
                for area in text_boxes(&layout, range, align) {
                    let at = |y| point(area.left(), area.top() + y);
                    if let Some(color) = style.background_color {
                        window.paint_quad(fill(area, color));
                    }
                    if let Some(mut line) = style.underline {
                        line.color = line.color.or(style.color);
                        window.paint_underline(
                            at(baseline + descent * 0.618),
                            area.size.width,
                            &line,
                        );
                    }
                    if let Some(mut line) = style.strikethrough {
                        line.color = line.color.or(style.color);
                        window.paint_strikethrough(
                            at((ascent * 0.5 + baseline) * 0.5),
                            area.size.width,
                            &line,
                        );
                    }
                }
            }
        },
    )
    .absolute()
    .size_full()
}

/// Invisible click targets over the links in `layout`. Add it after the text in
/// the same relative parent, so the text is laid out first.
fn link_targets(
    first_id: usize,
    layout: TextLayout,
    links: Vec<(Range<usize>, String)>,
    align: Align,
) -> Canvas<Vec<AnyElement>> {
    canvas(
        move |_, window, cx| {
            let mut targets = Vec::new();
            for (link, (range, url)) in links.into_iter().enumerate() {
                for (piece, area) in text_boxes(&layout, &range, align).into_iter().enumerate() {
                    let url = url.clone();
                    let name = SharedString::from(format!("reader-link-{}", first_id + link));
                    let mut target = div()
                        .id((name, piece))
                        .size_full()
                        .cursor_pointer()
                        .on_click(move |_, _, cx| cx.open_url(&url))
                        .into_any_element();
                    let space = area.size.map(AvailableSpace::Definite);
                    target.prepaint_as_root(area.origin, space, window, cx);
                    targets.push(target);
                }
            }
            targets
        },
        |_, targets, window, cx| {
            for mut target in targets {
                target.paint(window, cx);
            }
        },
    )
    .absolute()
    .size_full()
}

/// Limits a box to the sender's width, resolved to `width` at the full measure.
/// A percentage stays relative, so the box narrows with the pane.
fn sized<T: Styled>(element: T, style: &Style, width: f32) -> T {
    match (style.width, style.width_percent) {
        (None, Some(percent)) => {
            let element = element.w(relative(percent / 100.));
            match style.max_width {
                Some(most) => element.max_w(px(most)),
                None => element,
            }
        }
        _ => element.max_w(px(width)),
    }
}

struct ReaderView<'a> {
    images: &'a ImageCache,
    palette: Palette,
    tones: Tones,
    next_link: usize,
    next_button: usize,
    next_table: usize,
}

fn plain_text(nodes: &[Node], out: &mut String) {
    for node in nodes {
        match node {
            Node::Text { text } => out.push_str(text),
            Node::Element { children, .. } => plain_text(children, out),
            Node::Image { .. } => {}
        }
    }
}

/// A block whose only content is one short bold link is a sender's call to
/// action, such as "Review payment"; it reads as a button, not inline text.
fn call_to_action(children: &[Node]) -> Option<(String, String)> {
    let mut content = children
        .iter()
        .filter(|node| !matches!(node, Node::Text { text } if text.trim().is_empty()));
    let (
        Some(Node::Element {
            tag,
            children,
            href: Some(href),
            bold,
            style,
            ..
        }),
        None,
    ) = (content.next(), content.next())
    else {
        return None;
    };
    let strong = *bold
        || children.iter().any(|child| {
            matches!(child, Node::Element { tag, bold, .. } if *bold || matches!(tag.as_str(), "b" | "strong"))
        });
    let url = browser_url(href)?;
    let mut label = String::new();
    plain_text(children, &mut label);
    let label = label.split_whitespace().collect::<Vec<_>>().join(" ");
    (tag == "a"
        && strong
        && !style.painted()
        && !contains_block(children)
        && !label.is_empty()
        && label.chars().count() <= 40)
        .then(|| (label, url.to_string()))
}

/// Text of mixed sizes is laid out word by word up to this many words.
const INLINE_WORDS: usize = 80;

// Every box below is a flex container. Taffy 0.9 lays out the children of a
// block container while probing its size, which leaves flex rows inside it with
// the wrong width or height.

/// Natural image sizes for estimating columns.
fn natural(images: &ImageCache) -> impl Fn(&str) -> Option<(f32, f32)> {
    move |source| {
        let size = images.get(source)?.size(0);
        Some((u32::from(size.width) as f32, u32::from(size.height) as f32))
    }
}

impl ReaderView<'_> {
    fn run(&self, context: &Context) -> Run {
        let href = context.href.and_then(browser_url).map(String::from);
        let background = context.highlight.unwrap_or(context.background);
        let default = if href.is_some() {
            self.palette.link
        } else {
            context.ink
        };
        let color = if context.picture && context.highlight.is_none() {
            self.tones
                .text_on_picture(context.sender, default, background)
        } else {
            self.tones.text(context.sender, default, background)
        };
        Run {
            highlight: HighlightStyle {
                color: Some(rgb(color).into()),
                background_color: context.highlight.map(|color| rgb(color).into()),
                font_weight: context.weight,
                font_style: context.italic.then_some(FontStyle::Italic),
                underline: context
                    .underline
                    .unwrap_or(href.is_some())
                    .then(|| UnderlineStyle {
                        thickness: px(1.),
                        ..Default::default()
                    }),
                strikethrough: context.strike.then(|| StrikethroughStyle {
                    thickness: px(1.),
                    ..Default::default()
                }),
                ..Default::default()
            },
            size: context.size,
            href,
        }
    }

    /// Applies what an element's tag and style mean for everything inside it.
    fn enter<'c>(
        &self,
        mut context: Context<'c>,
        tag: &str,
        bold: bool,
        italic: bool,
        style: &Style,
    ) -> Context<'c> {
        if let Some(size) = heading_size(tag) {
            context.size = size;
            context.weight = Some(FontWeight::SEMIBOLD);
            context.ink = self.palette.ink;
            context.line_height = None;
        }
        match tag {
            "b" | "strong" => context.weight = Some(FontWeight::BOLD),
            "i" | "em" => context.italic = true,
            "u" => context.underline = Some(true),
            "s" | "del" => context.strike = true,
            "center" => {
                context.align = Align::Center;
                context.align_boxes = true;
            }
            _ => {}
        }
        if bold {
            context.weight = Some(FontWeight::BOLD);
        }
        context.italic |= italic;
        context.with(style)
    }

    fn finish_line(&mut self, out: &mut Flow, context: &Context) {
        let mut line = std::mem::take(&mut out.line);
        if line.blank() {
            if line.text.contains('\u{a0}') {
                out.space(PARAGRAPH_GAP);
            }
            return;
        }
        line.trim();
        let size = line
            .runs
            .iter()
            .max_by_key(|(range, _)| range.len())
            .map_or(context.size, |(_, run)| run.size);
        let mixed = line.runs.iter().any(|(_, run)| run.size != size);
        let inline = !line.atoms.is_empty()
            || !context.pre && mixed && line.text.split_whitespace().count() <= INLINE_WORDS;
        if inline {
            let row = self.inline(line, context);
            out.push(row);
            return;
        }
        let (mut styles, mut links) = (Vec::new(), Vec::<(Range<usize>, String)>::new());
        for (range, run) in line.runs {
            styles.push((range.clone(), run.highlight));
            let Some(url) = run.href else { continue };
            match links.last_mut() {
                Some((last, existing)) if last.end == range.start && *existing == url => {
                    last.end = range.end;
                }
                _ => links.push((range, url)),
            }
        }
        let single = context.fits(&line.text, size);
        let text = SharedString::from(line.text);
        let mut decorated = Vec::new();
        if !single && context.align != Align::Left {
            for (range, style) in &mut styles {
                let marks = HighlightStyle {
                    color: style.color,
                    background_color: style.background_color.take(),
                    underline: style.underline.take(),
                    strikethrough: style.strikethrough.take(),
                    ..Default::default()
                };
                decorated.push((range.clone(), marks));
            }
        }
        let styled = StyledText::new(text.clone()).with_highlights(styles);
        let layout = styled.layout().clone();
        let block = div()
            .debug_selector(|| format!("reader-text:{text}"))
            .when(single, |block| block.whitespace_nowrap())
            .text_size(px(size))
            .line_height(relative(context.line_height(size)))
            .text_align(match context.align {
                Align::Left => TextAlign::Left,
                Align::Center => TextAlign::Center,
                Align::Right => TextAlign::Right,
            });
        let id = self.next_link;
        self.next_link += links.len();
        out.push(
            block
                .relative()
                .when(!decorated.is_empty(), |block| {
                    let marks = decorations(layout.clone(), decorated, context.align);
                    block.child(marks.top_0().left_0())
                })
                .child(styled)
                .when(!links.is_empty(), |block| {
                    let targets = link_targets(id, layout, links, context.align);
                    block.child(targets.top_0().left_0())
                }),
        );
    }

    /// Lays a line out as wrapping pieces, which can mix text sizes, images,
    /// and buttons.
    fn inline(&mut self, line: Line, context: &Context) -> Div {
        let gap = context.size * 0.27;
        let row = justify(div().flex().flex_wrap(), context.align);
        let row = if line.atoms.is_empty() {
            row.items_end()
        } else {
            row.items_center().gap_y(px(4.))
        };
        let mut words = Vec::new();
        let mut word: Vec<AnyElement> = Vec::new();
        let mut atoms = line.atoms.into_iter().peekable();
        let finish_word = |words: &mut Vec<Div>, word: &mut Vec<AnyElement>, gap: f32| {
            if !word.is_empty() {
                let word = div().flex().min_w_0().pr(px(gap)).children(word.drain(..));
                words.push(word);
            }
        };
        for (range, run) in line.runs {
            while let Some((_, atom)) = atoms.next_if(|(at, _)| *at <= range.start) {
                finish_word(&mut words, &mut word, 0.);
                word.push(atom);
                let spaced = line.text[range.start..].starts_with(' ');
                finish_word(&mut words, &mut word, if spaced { 8. } else { 0. });
            }
            let text = &line.text[range];
            let whole =
                run.href.is_some() && text_width(text, run.size, true) <= context.narrow * 0.6;
            let pieces: Vec<&str> = if whole {
                let start = text.len() - text.trim_start_matches(' ').len();
                let end = text.trim_end_matches(' ').len().max(start);
                vec![&text[..start], &text[start..end], &text[end..]]
            } else {
                text.split_inclusive(' ').collect()
            };
            for piece in pieces {
                let content = piece.trim_matches(' ');
                // A long address breaks between short parts instead of overflowing.
                let letters: Vec<char> = content.chars().collect();
                let parts: Vec<String> = if letters.len() > 24 && !whole {
                    letters
                        .chunks(8)
                        .map(|part| part.iter().collect())
                        .collect()
                } else if content.is_empty() {
                    vec![]
                } else {
                    vec![content.to_owned()]
                };
                let broken = parts.len() > 1;
                for part in parts {
                    if broken {
                        finish_word(&mut words, &mut word, 0.);
                    }
                    let length = part.len();
                    let element = div()
                        .flex_none()
                        .whitespace_nowrap()
                        .text_size(px(run.size))
                        .line_height(relative(context.line_height(run.size)))
                        .child(StyledText::new(part).with_highlights([(0..length, run.highlight)]));
                    word.push(match &run.href {
                        Some(url) => self.link(element, url.clone()),
                        None => element.into_any_element(),
                    });
                }
                if piece.ends_with(' ') {
                    finish_word(&mut words, &mut word, gap);
                }
            }
        }
        finish_word(&mut words, &mut word, 0.);
        row.children(words).children(atoms.map(|(_, atom)| atom))
    }

    fn link(&mut self, element: Div, url: String) -> AnyElement {
        let id = self.next_link;
        self.next_link += 1;
        element
            .id(("reader-link", id))
            .cursor_pointer()
            .on_click(move |_, _, cx| cx.open_url(&url))
            .into_any_element()
    }

    fn visit<'c>(&mut self, nodes: &'c [Node], context: Context<'c>, out: &mut Flow) {
        let mut index = 0;
        while let Some(node) = nodes.get(index) {
            let design = context.design.unwrap_or(0.).max(context.available);
            let natural = natural(self.images);
            if let Some((lines, taken)) = abreast(&nodes[index..], design, context.size, &natural) {
                self.finish_line(out, &context);
                for line in lines {
                    let columns = columns(&[&line.row], context.size, &natural, false);
                    let spread = line.spread.unwrap_or(Spread::Place(context.align));
                    out.space(line.row.style.margin_top.unwrap_or(0.));
                    self.row(&line.row, &columns, (false, false), spread, context, out);
                    out.space(line.row.style.margin_bottom.unwrap_or(0.));
                }
                index += taken;
                continue;
            }
            index += 1;
            match node {
                Node::Text { text } => {
                    out.line.append(text, self.run(&context), context.pre);
                }
                Node::Image { tiny: true, .. } => {}
                Node::Image {
                    source,
                    alt,
                    width,
                    height,
                    style,
                    ..
                } => self.image(
                    source.as_deref(),
                    alt,
                    (*width, *height),
                    style,
                    context,
                    out,
                ),
                Node::Element {
                    tag,
                    children,
                    href,
                    bold,
                    italic,
                    style,
                } => {
                    let mut next = self.enter(context, tag, *bold, *italic, style);
                    if tag == "a" {
                        next.href = href.as_deref();
                        if href.is_some() {
                            next.sender = style.color;
                        }
                    }
                    match tag.as_str() {
                        "br" => {
                            if out.line.blank() {
                                out.space(PARAGRAPH_GAP);
                            }
                            self.finish_line(out, &context);
                        }
                        "hr" => {
                            self.finish_line(out, &context);
                            out.space(style.margin_top.unwrap_or(PARAGRAPH_GAP));
                            self.rule(None, 1., out);
                            out.space(style.margin_bottom.unwrap_or(PARAGRAPH_GAP));
                        }
                        "ul" | "ol" | "blockquote" | "pre" => {
                            self.finish_line(out, &context);
                            let gap = if context.list { 4. } else { PARAGRAPH_GAP };
                            out.space(style.margin_top.unwrap_or(gap));
                            match tag.as_str() {
                                "blockquote" => self.quote(children, next, out),
                                "pre" => self.preformatted(children, next, out),
                                _ => self.list(tag == "ol", style, children, next, out),
                            }
                            out.space(style.margin_bottom.unwrap_or(gap));
                        }
                        tag if is_block(tag) => {
                            self.block(tag, style, children, next, &context, out);
                        }
                        _ => {
                            let boxed = style.painted() || style.padded();
                            if boxed && contains_block(children) {
                                self.block("div", style, children, next, &context, out);
                            } else if boxed && let Some(button) = button(&Style::default(), node) {
                                let element = self.sender_button(button, &context, false);
                                let at = out.line.text.len();
                                out.line.atoms.push((at, element.into_any_element()));
                            } else {
                                next.highlight = style
                                    .background
                                    .and_then(|color| self.tones.background(color))
                                    .filter(|color| *color != context.background)
                                    .or(context.highlight);
                                self.visit(children, next, out);
                            }
                        }
                    }
                }
            }
        }
    }

    fn rule(&self, color: Option<u32>, height: f32, out: &mut Flow) {
        out.push(
            div()
                .flex_none()
                .h(px(height.max(1.)))
                .bg(rgb(self.tones.line(color, self.palette.rule))),
        );
    }

    fn filler(&self, filler: Filler, out: &mut Flow) {
        out.space(filler.gap);
        if let Some((color, height)) = filler.rule {
            self.rule(Some(color), height, out);
            out.space(filler.gap);
        }
    }

    fn image<'c>(
        &mut self,
        source: Option<&str>,
        alt: &str,
        (width, height): (Option<f32>, Option<f32>),
        style: &Style,
        mut context: Context<'c>,
        out: &mut Flow,
    ) {
        let Some(image) = source.and_then(|url| self.images.get(url)) else {
            if source.is_none() && !blank_text(alt) {
                context.ink = self.palette.muted;
                context.sender = None;
                let run = self.run(&context);
                out.line.append(&format!("{alt} "), run, false);
            }
            return;
        };
        let natural = source.and_then(natural(self.images));
        let (width, height) = image_size(natural, width, height, style, context.available);
        if width < 1. || height < 1. {
            return;
        }
        // The frame keeps the ratio when the pane is narrower than the image.
        let mut frame = match style.width_percent {
            Some(percent) => div()
                .w(relative(percent / 100.))
                .when_some(style.max_width, |frame, most| frame.max_w(px(most))),
            None => div().w(px(width)).max_w_full(),
        }
        .min_w_0();
        frame.style().aspect_ratio = Some(width / height);
        let frame = frame.child(
            img(image.clone())
                .size_full()
                .object_fit(ObjectFit::Contain)
                .when_some(style.radius, |image, radius| image.rounded(px(radius))),
        );
        let url = context.href.and_then(browser_url).map(String::from);
        let link = |view: &mut Self, frame: Div| match url {
            Some(url) => view.link(frame, url),
            None => frame.into_any_element(),
        };
        let (above, below) = (
            style.margin_top.unwrap_or(0.),
            style.margin_bottom.unwrap_or(0.),
        );
        if width <= 200. && height <= 48. {
            let element = link(self, frame);
            let element = div().flex().pt(px(above)).pb(px(below)).child(element);
            let at = out.line.text.len();
            out.line.atoms.push((at, element.into_any_element()));
        } else {
            self.finish_line(out, &context);
            out.space(above);
            let place = style.place.unwrap_or(context.align);
            let element = link(self, frame);
            // A row resolves the frame's width before its height, which the
            // aspect ratio needs.
            out.push(justify(div().flex().items_start(), place).child(element));
            out.space(below);
        }
    }

    /// A link in the sender's button colors, as wide as its label or its parent.
    fn sender_button(&mut self, button: Button, context: &Context, stretch: bool) -> Stateful<Div> {
        let Button {
            label,
            url,
            style,
            bold,
        } = button;
        let fill = style
            .background
            .map(|color| self.tones.background(color).unwrap_or(self.palette.soft));
        let (fill, color) = match fill {
            Some(fill) => {
                let (fill, color) = self.tones.button(fill, style.color, context.ink);
                (Some(fill), color)
            }
            None => {
                let link = self.palette.link;
                (None, self.tones.text(style.color, link, context.background))
            }
        };
        let size = style.font_size.unwrap_or(context.size);
        let single = text_width(&label, size, true) + style.inset().max(28.) <= context.narrow;
        let [top, right, bottom, left] = style.padding;
        let [border_top, border_right, border_bottom, border_left] = style.border;
        let id = self.next_button;
        self.next_button += 1;
        div()
            .id(("reader-button", id))
            .debug_selector(|| format!("reader-button:{label}"))
            .flex()
            .justify_center()
            .min_w_0()
            .max_w_full()
            .when(single, |button| button.whitespace_nowrap())
            .when(stretch, |button| button.w_full())
            .pt(px(top.max(7.)))
            .pb(px(bottom.max(7.)))
            .pl(px(left.max(14.)))
            .pr(px(right.max(14.)))
            .rounded(px(style.radius.unwrap_or(theme::control_radius())))
            .when_some(fill, |button, fill| button.bg(rgb(fill)))
            .border_t(px(border_top))
            .border_r(px(border_right))
            .border_b(px(border_bottom))
            .border_l(px(border_left))
            .border_color(rgb(self.tones.line(style.border_color, self.palette.rule)))
            .text_size(px(size))
            .line_height(relative(1.3))
            .text_color(rgb(color))
            .font_weight(if bold {
                FontWeight::BOLD
            } else {
                FontWeight::MEDIUM
            })
            .cursor_pointer()
            .hover(|button| button.opacity(0.9))
            .child(div().min_w_0().text_center().child(label))
            .on_click(move |_, _, cx| cx.open_url(url.as_str()))
    }

    fn accent_button(&mut self, label: String, url: String) -> Stateful<Div> {
        let id = self.next_button;
        self.next_button += 1;
        div()
            .id(("reader-button", id))
            .px_4()
            .py_2()
            .rounded(px(theme::control_radius()))
            .bg(rgb(self.palette.accent))
            .text_color(rgb(self.palette.primary_ink))
            .font_weight(FontWeight::SEMIBOLD)
            .line_height(relative(1.3))
            .cursor_pointer()
            .hover(|button| button.opacity(0.9))
            .child(label)
            .on_click(move |_, _, cx| cx.open_url(&url))
    }

    /// Draws a block element. `context` already includes its own style and
    /// `outer` is the context around it.
    fn block<'c>(
        &mut self,
        tag: &'c str,
        style: &Style,
        children: &'c [Node],
        context: Context<'c>,
        outer: &Context<'c>,
        out: &mut Flow,
    ) {
        self.finish_line(out, outer);
        if blank(children) && !style.scenic() {
            self.filler(filler(style, children), out);
            return;
        }
        let gap = if tag == "p" || heading_size(tag).is_some() {
            PARAGRAPH_GAP
        } else {
            0.
        };
        out.space(style.margin_top.unwrap_or(gap));
        if matches!(tag, "p" | "div" | "center" | "caption")
            && !style.painted()
            && context.size <= 18.
            && let Some((label, url)) = call_to_action(children)
        {
            let button = self.accent_button(label, url);
            out.push(placed(button, context.align));
        } else {
            let wrapped = unwrap(tag, style, children);
            self.container(&wrapped, context.within(&wrapped), outer, out);
        }
        out.space(style.margin_bottom.unwrap_or(gap));
    }

    /// Draws merged wrappers: straight into `out` when they add nothing, else
    /// as one box with the sender's width, padding, fill and outline.
    fn container<'c>(
        &mut self,
        wrapped: &Wrapped<'c>,
        mut context: Context<'c>,
        outer: &Context<'c>,
        out: &mut Flow,
    ) {
        let style = &wrapped.style;
        let percent = |whole: f32| style.width_percent.map(|percent| whole * percent / 100.);
        let sent = style.width.or_else(|| outer.design.and_then(percent));
        context.design = match (sent.or(outer.design), style.max_width) {
            (Some(width), Some(most)) => Some(width.min(most)),
            (width, most) => width.or(most),
        };
        let available = outer.available;
        let resolve = |available: f32| {
            style
                .width
                .or_else(|| percent(available))
                .unwrap_or(available)
                .min(style.max_width.unwrap_or(available))
                .min(available)
        };
        let width = resolve(available);
        let widths = (width, resolve(outer.narrow));
        let full = width >= available - 1.;
        let hug = wrapped.fit
            && wrapped
                .extent(context.size, context.bold(), &natural(self.images))
                .max
                < available * 0.95;
        let place = style.place.unwrap_or(outer.place());
        out.space(style.margin_top.unwrap_or(0.));
        if style.painted()
            && !style.stage()
            && let Some(button) = boxed_button(style, wrapped.children)
        {
            let element = self.sender_button(button, outer, !wrapped.fit);
            let element = placed(element, place);
            out.push(if wrapped.fit {
                element
            } else {
                sized(element, style, width)
            });
        } else if !style.painted()
            && !style.padded()
            && full
            && !(hug && (place != Align::Left || contains_paint(wrapped.children)))
        {
            self.body(wrapped, context, !hug, out);
            self.finish_line(out, &context);
        } else if let Some((element, lead, trail)) = self.frame(wrapped, context, widths, !hug) {
            out.space(lead);
            out.push(if hug {
                placed(element, place)
            } else if full {
                element
            } else {
                sized(placed(element.w_full(), place), style, width)
            });
            out.space(trail);
        }
        out.space(style.margin_bottom.unwrap_or(0.));
    }

    fn body<'c>(
        &mut self,
        wrapped: &Wrapped<'c>,
        context: Context<'c>,
        fill: bool,
        out: &mut Flow,
    ) {
        if is_table_part(wrapped.tag) {
            self.table(wrapped, context, fill, out);
        } else {
            self.visit(wrapped.children, context, out);
        }
    }

    /// Builds the box for `wrapped` at its full and smallest widths, and returns the gaps its first
    /// and last block want outside it. `None` means nothing was visible.
    fn frame<'c>(
        &mut self,
        wrapped: &Wrapped<'c>,
        mut context: Context<'c>,
        (width, narrow): (f32, f32),
        fill: bool,
    ) -> Option<(Div, f32, f32)> {
        let style = &wrapped.style;
        let background = style
            .background
            .and_then(|color| self.tones.background(color))
            .filter(|color| *color != context.background);
        if background.is_some() {
            context.picture = false;
        }
        context.background = background.unwrap_or(context.background);
        let picture = self.picture(style, context.background);
        if let Some((_, average)) = &picture {
            context.background = *average;
            context.picture = true;
        }
        context.design = context.design.map(|width| (width - style.inset()).max(40.));
        context.available = (width - style.inset()).max(40.);
        context.narrow = (narrow - style.inset()).max(20.);
        let mut flow = Flow::default();
        self.body(wrapped, context, fill, &mut flow);
        self.finish_line(&mut flow, &context);
        if flow.blocks.is_empty() && (picture.is_none() || !style.scenic()) {
            return None;
        }
        let [mut top, right, mut bottom, left] = style.padding;
        let (mut lead, mut trail) = (flow.lead, flow.gap);
        if background.is_some() || picture.is_some() || style.bordered() {
            top = top.max(std::mem::take(&mut lead));
            bottom = bottom.max(std::mem::take(&mut trail));
        }
        let [border_top, border_right, border_bottom, border_left] = style.border;
        let element = div()
            .flex()
            .flex_col()
            .min_w_0()
            .pt(px(top))
            .pr(px(right))
            .pb(px(bottom))
            .pl(px(left))
            .when_some(background, |element, color| element.bg(rgb(color)))
            .when_some(style.radius, |element, radius| element.rounded(px(radius)))
            .when(style.bordered(), |element| {
                element
                    .border_t(px(border_top))
                    .border_r(px(border_right))
                    .border_b(px(border_bottom))
                    .border_l(px(border_left))
                    .border_color(rgb(self.tones.line(style.border_color, self.palette.rule)))
            })
            .when_some(picture, |element, (picture, _)| {
                let element = element
                    .debug_selector(|| "reader-picture".into())
                    .relative()
                    .child(picture.absolute().top_0().left_0().size_full())
                    .when_some(style.height, |element, height| element.min_h(px(height)));
                match style.valign {
                    Some(VerticalAlign::Top) => element,
                    Some(VerticalAlign::Bottom) => element.justify_end(),
                    None if !is_table_part(wrapped.tag) && wrapped.tag != "td" => element,
                    _ => element.justify_center(),
                }
            })
            .children(flow.blocks);
        Some((element, lead, trail))
    }

    /// The background image of `style` once it is loaded, with its average
    /// color over `behind`. Without it the box keeps only its color.
    fn picture(&self, style: &Style, behind: u32) -> Option<(Canvas<()>, u32)> {
        let backdrop = style.background_image.clone()?;
        let image = self.images.get(&backdrop.source)?.clone();
        let average = average_color(image.as_bytes(0)?, behind);
        let natural = natural(self.images)(&backdrop.source)?;
        let radius = style.radius.unwrap_or(0.);
        let paint = move |bounds: Bounds<Pixels>, _: (), window: &mut gpui::Window, _: &mut _| {
            let frame = (f32::from(bounds.size.width), f32::from(bounds.size.height));
            window.with_content_mask(Some(ContentMask { bounds }), |window| {
                for [left, top, width, height] in backdrop.tiles(natural, frame) {
                    let area = Bounds::new(
                        bounds.origin + point(px(left), px(top)),
                        size(px(width), px(height)),
                    );
                    // Only a tile that fills the box can follow its corners.
                    let fills = (width - frame.0).abs() < 1. && (height - frame.1).abs() < 1.;
                    let corners = Corners::all(px(if fills { radius } else { 0. }));
                    window
                        .paint_image(area, corners, image.clone(), 0, false)
                        .ok();
                }
            });
        };
        Some((canvas(|_, _, _| (), paint), average))
    }

    fn table<'c>(
        &mut self,
        wrapped: &Wrapped<'c>,
        context: Context<'c>,
        fill: bool,
        out: &mut Flow,
    ) {
        let mut rows = rows(wrapped.tag, wrapped.children);
        let data = data_table(wrapped.style.grid, &rows);
        if data {
            // Hairlines between rows replace the sender's cell borders.
            let side = if rows.iter().any(|row| row.span > 4) {
                3.
            } else {
                8.
            };
            for cell in rows.iter_mut().flat_map(|row| &mut row.cells) {
                cell.style.border = [0.; 4];
                for (side, least) in [6., side, 6., side].into_iter().enumerate() {
                    cell.style.padding[side] = cell.style.padding[side].max(least);
                }
            }
        }
        if data {
            complete(&mut rows);
        }
        let rows = stack(rows, data);
        let fill = fill || data;
        let parted = || rows.iter().filter(|row| row.parted());
        let span = parted().map(|row| row.span).max().unwrap_or(0);
        let shared: Vec<&Row> = parted().filter(|row| row.span == span).collect();
        let shared = columns(&shared, context.size, &natural(self.images), data);
        let floor = floor(&shared);
        if !data || floor <= context.narrow {
            self.rows(&rows, &shared, (data, fill), context, out);
            return;
        }
        // Rather than break words, a wide table scrolls sideways in its column.
        let inner = Context {
            available: context.available.max(floor),
            narrow: floor,
            ..context
        };
        let mut flow = Flow::default();
        self.rows(&rows, &shared, (data, fill), inner, &mut flow);
        let id = self.next_table;
        self.next_table += 1;
        let mut scroller = div()
            .id(("reader-table", id))
            .debug_selector(|| format!("reader-table:{id}"))
            .flex()
            .overflow_x_scroll()
            .child(
                div()
                    .flex()
                    .flex_col()
                    .flex_none()
                    .w_full()
                    .min_w(px(floor))
                    .children(flow.blocks),
            );
        // The wheel keeps scrolling the email when the pointer is on the table.
        scroller.style().restrict_scroll_to_axis = Some(true);
        out.push(scroller);
    }

    /// Draws rows whose cells line up in the `shared` columns.
    fn rows<'c>(
        &mut self,
        rows: &[Row<'c>],
        shared: &[Column],
        (data, fill): (bool, bool),
        context: Context<'c>,
        out: &mut Flow,
    ) {
        let mut first = true;
        for row in rows {
            if row.visible() == 0 && !row.style.scenic() {
                self.filler(row.filler(), out);
                continue;
            }
            let own;
            let columns = if row.span == shared.len() {
                shared
            } else {
                own = columns(&[row], context.size, &natural(self.images), data);
                &own
            };
            // An empty cell under a filled column still holds its place.
            let holds_place = row
                .cells
                .iter()
                .any(|cell| cell.blank && cell.span() == 1 && !columns[cell.column].empty);
            let row_context = context.with(&row.style);
            if data && !std::mem::take(&mut first) {
                self.rule(None, 1., out);
            }
            if row.parted() || data || holds_place || row.style.background_image.is_some() {
                let spread = Spread::Place(row_context.place());
                self.row(row, columns, (data, fill), spread, row_context, out);
            } else {
                self.single_cell(row, row_context, out);
            }
        }
    }

    fn cell_context<'c>(&self, cell: &Cell, context: Context<'c>, data: bool) -> Context<'c> {
        let mut context = self.enter(context, cell.tag, cell.bold, cell.italic, &cell.style);
        if cell.tag == "th" && !data && cell.style.align.is_none() {
            context.align = Align::Center;
            context.align_boxes = true;
        }
        context
    }

    /// Draws the one visible cell of a row as a block, turning the empty cells
    /// beside it into padding.
    fn single_cell<'c>(&mut self, row: &Row<'c>, context: Context<'c>, out: &mut Flow) {
        let mut padding = [0.; 2];
        let mut found = None;
        for cell in &row.cells {
            if cell.blank {
                padding[usize::from(found.is_some())] +=
                    gutter(cell.style.width, cell.style.width_percent);
            } else {
                found = Some(cell);
            }
        }
        let Some(cell) = found else { return };
        let mut style = Style {
            width: None,
            width_percent: None,
            background: cell.style.background.or(row.style.background),
            ..cell.style.clone()
        };
        style.padding[3] += padding[0];
        style.padding[1] += padding[1];
        let context = self.cell_context(cell, context, false);
        let wrapped = unwrap("td", &style, cell.children);
        self.container(&wrapped, context.within(&wrapped), &context, out);
    }

    /// Draws cells side by side, for a data table or a layout row, which either
    /// fills its box or is as wide as its content.
    fn row<'c>(
        &mut self,
        row: &Row<'c>,
        columns: &[Column],
        (data, fill): (bool, bool),
        spread: Spread,
        mut context: Context<'c>,
        out: &mut Flow,
    ) {
        let spaced = !data
            && !columns.iter().any(|column| column.empty)
            && !row
                .cells
                .iter()
                .any(|cell| cell.style.painted() || cell.style.inset() > 0.);
        let gap = if spaced { 8. } else { 0. };
        let gaps = gap * row.cells.len().saturating_sub(1) as f32;
        let (tracks, wrap) = arrange(
            columns,
            context.available - gaps,
            context.narrow - gaps,
            fill,
            !data,
        );
        let background = row
            .style
            .background
            .and_then(|color| self.tones.background(color))
            .filter(|color| *color != context.background);
        if background.is_some() {
            context.picture = false;
        }
        // Cells of one color meet at fractions of a pixel, so the row paints it
        // under them too. Otherwise a pale seam shows between the cells.
        let shade = row.cells.first().and_then(|cell| cell.style.background);
        let seamless = |cell: &Cell| {
            cell.style.background == shade
                && cell.style.background_image.is_none()
                && cell.style.radius.is_none()
        };
        let under = shade
            .filter(|_| !wrap && row.cells.iter().all(seamless))
            .and_then(|color| self.tones.background(color));
        context.background = background.unwrap_or(context.background);
        let picture = self.picture(&row.style, context.background);
        if let Some((_, average)) = &picture {
            context.background = *average;
            context.picture = true;
        }
        let (mut lead, mut trail) = (0_f32, 0_f32);
        let mut cells = Vec::new();
        for cell in &row.cells {
            let range = cell.column..cell.column + cell.span();
            let empty = columns[range.clone()].iter().all(|column| column.empty);
            let track = Track::join(&tracks[range.clone()]);
            if cell.blank && empty && (wrap || track.width < 1.) {
                continue;
            }
            let style = Style {
                width: None,
                width_percent: None,
                max_width: None,
                ..cell.style.clone()
            };
            let valign = style.valign.or(row.style.valign).unwrap_or_default();
            let mut cell_context = self.cell_context(cell, context, data);
            cell_context.design = context
                .design
                .map(|width| width * track.width / context.available.max(1.));
            let tag = if cell.tag == "th" { "td" } else { cell.tag };
            let wrapped = unwrap(tag, &style, cell.children);
            let mut inset = 0.;
            let mut element = if !cell.rows.is_empty() {
                cell_context.available = track.width;
                cell_context.narrow = track.narrow;
                let mut flow = Flow::default();
                let columns = &columns[range];
                self.rows(&cell.rows, columns, (data, fill), cell_context, &mut flow);
                lead = lead.max(flow.lead);
                trail = trail.max(flow.gap);
                div().flex().flex_col().min_w_0().children(flow.blocks)
            } else if cell.blank {
                div()
            } else if wrapped.style.painted()
                && !wrapped.style.stage()
                && let Some(button) = boxed_button(&wrapped.style, wrapped.children)
            {
                div()
                    .flex()
                    .flex_col()
                    .child(self.sender_button(button, &cell_context, true))
            } else if let Some((element, cell_lead, cell_trail)) = self.frame(
                &wrapped,
                cell_context.within(&wrapped),
                (track.width, track.narrow),
                true,
            ) {
                lead = lead.max(cell_lead);
                trail = trail.max(cell_trail);
                inset = wrapped.style.inset();
                element
            } else {
                div()
            };
            element = match valign {
                VerticalAlign::Top => element,
                VerticalAlign::Middle => element.justify_center(),
                VerticalAlign::Bottom => element.justify_end(),
            }
            .min_w(px(track.min))
            .when_some(track.max, |element, most| element.max_w(px(most)))
            .flex_basis(px(track.basis));
            let flex = element.style();
            flex.flex_grow = Some(track.grow);
            // Flexbox weighs this by the width without padding, and columns have
            // to narrow alike whether or not their cell has any.
            flex.flex_shrink = Some(track.shrink * track.basis / (track.basis - inset).max(1.));
            cells.push(element);
        }
        out.space(lead);
        let element = match spread {
            Spread::Place(align) => justify(div().flex(), align),
            Spread::Between => div().flex().justify_between(),
        };
        out.push(
            element
                .gap_x(px(gap))
                .when(wrap, |row| row.flex_wrap().gap_y(px(12.)))
                .when_some(under.or(background), |row, color| row.bg(rgb(color)))
                .when_some(picture, |element, (picture, _)| {
                    element
                        .debug_selector(|| "reader-picture".into())
                        .relative()
                        .child(picture.absolute().top_0().left_0().size_full())
                        .when_some(row.style.height, |element, height| {
                            element.min_h(px(height))
                        })
                })
                .children(cells),
        );
        out.space(trail);
    }

    fn list<'c>(
        &mut self,
        ordered: bool,
        style: &Style,
        children: &'c [Node],
        mut context: Context<'c>,
        out: &mut Flow,
    ) {
        context.list = true;
        // An empty item counts too, or the steps after it would be renumbered.
        let mut numbers = style.start.unwrap_or(1)..;
        for node in children {
            match node {
                Node::Element {
                    tag,
                    children,
                    bold,
                    italic,
                    style: item,
                    ..
                } if tag == "li" => {
                    let mut item_context = self.enter(context, tag, *bold, *italic, item);
                    let marked = !style.plain && !item.plain;
                    if marked {
                        item_context.available -= 24.;
                        item_context.narrow -= 24.;
                    }
                    let wrapped = Wrapped {
                        tag: "div",
                        style: Style {
                            width: None,
                            width_percent: None,
                            ..item.clone()
                        },
                        children,
                        fit: false,
                        realigns: false,
                    };
                    let widths = (item_context.available, item_context.narrow);
                    let number = numbers.next().unwrap_or_default();
                    let content = self.frame(&wrapped, item_context, widths, true);
                    if content.is_none() && !marked {
                        continue;
                    }
                    let content = content.map_or_else(div, |(content, ..)| content);
                    out.space(item.margin_top.unwrap_or(0.));
                    let marker = marked.then(|| {
                        let run = self.run(&item_context);
                        let marker = if ordered {
                            format!("{number}.")
                        } else {
                            "•".into()
                        };
                        div()
                            .debug_selector(|| format!("reader-marker:{marker}"))
                            .flex_none()
                            .min_w(px(14.))
                            .text_size(px(item_context.size))
                            .line_height(relative(item_context.line_height(item_context.size)))
                            .when_some(run.highlight.color, |marker, color| {
                                marker.text_color(color)
                            })
                            .child(marker)
                    });
                    out.push(
                        div()
                            .flex()
                            .gap_2()
                            .children(marker)
                            .child(content.flex_1()),
                    );
                    out.space(item.margin_bottom.unwrap_or(4.).max(4.));
                }
                node => self.visit(std::slice::from_ref(node), context, out),
            }
        }
        self.finish_line(out, &context);
    }

    fn quote<'c>(&mut self, children: &'c [Node], mut context: Context<'c>, out: &mut Flow) {
        context.ink = self.palette.muted;
        context.available -= 16.;
        context.narrow -= 16.;
        context.list = false;
        let mut flow = Flow::default();
        self.visit(children, context, &mut flow);
        self.finish_line(&mut flow, &context);
        if flow.blocks.is_empty() {
            return;
        }
        out.push(
            div()
                .flex()
                .flex_col()
                .border_l_2()
                .border_color(rgb(theme::mix(
                    self.palette.accent,
                    self.palette.rule,
                    0.45,
                )))
                .pl(px(14.))
                .children(flow.blocks),
        );
    }

    fn preformatted<'c>(&mut self, children: &'c [Node], mut context: Context<'c>, out: &mut Flow) {
        context.pre = true;
        context.size = 13.;
        context.background = self.palette.soft;
        context.available -= 24.;
        context.narrow -= 24.;
        let mut flow = Flow::default();
        self.visit(children, context, &mut flow);
        self.finish_line(&mut flow, &context);
        if flow.blocks.is_empty() {
            return;
        }
        out.push(
            div()
                .flex()
                .flex_col()
                .bg(rgb(self.palette.soft))
                .rounded(px(theme::card_radius()))
                .px_3()
                .py_2()
                .font_family(theme::META_FONT)
                .children(flow.blocks),
        );
    }
}

/// Lays real emails out, because Taffy can size nested boxes wrongly in ways
/// that no test of the layout decisions would show.
#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::*;
    use gpui::{Modifiers, TestAppContext, VisualTestContext, Window};
    use serde_json::{Value, json};

    struct Page {
        body: Reader,
        images: ImageCache,
        width: f32,
    }

    impl Render for Page {
        fn render(&mut self, _: &mut Window, _: &mut gpui::Context<Self>) -> impl IntoElement {
            div()
                .w(px(self.width))
                .flex()
                .flex_col()
                .child(content(&self.body, &self.images, theme::LIGHT).0)
        }
    }

    fn text(value: &str) -> Value {
        json!({"kind":"text","text":value})
    }

    fn element(tag: &str, style: Value, children: Vec<Value>) -> Value {
        json!({"kind":"element","tag":tag,"style":style,"children":children})
    }

    fn link(label: &str, url: &str) -> Value {
        json!({"kind":"element","tag":"a","href":url,"children":[text(label)]})
    }

    fn row(cells: &[(&str, Value)]) -> Value {
        let cells = cells
            .iter()
            .map(|(label, style)| element("td", style.clone(), vec![text(label)]))
            .collect();
        element("tr", json!({}), cells)
    }

    fn open<'a>(
        cx: &'a mut TestAppContext,
        nodes: Value,
        images: ImageCache,
        width: f32,
    ) -> &'a mut VisualTestContext {
        let body = serde_json::from_value(json!({
            "subject":"","sender":"","address":"","text":"","images":[],"nodes":nodes
        }))
        .unwrap();
        let (_, cx) = cx.add_window_view(|_, _| Page {
            body,
            images,
            width,
        });
        cx.simulate_resize(size(px(800.), px(1200.)));
        cx.run_until_parked();
        cx
    }

    /// Left, top, right and bottom of the painted element named `selector`.
    fn edges(cx: &mut VisualTestContext, selector: &str) -> [f32; 4] {
        let bounds = cx
            .debug_bounds(selector.to_owned().leak())
            .unwrap_or_else(|| panic!("{selector} was not painted"));
        [bounds.left(), bounds.top(), bounds.right(), bounds.bottom()].map(f32::from)
    }

    fn line(cx: &mut VisualTestContext, label: &str) -> [f32; 4] {
        edges(cx, &format!("reader-text:{label}"))
    }

    fn picture(width: u32, height: u32) -> Arc<RenderImage> {
        let pixels = image::RgbaImage::from_pixel(width, height, image::Rgba([40, 30, 20, 255]));
        Arc::new(RenderImage::new([Frame::new(pixels)]))
    }

    #[gpui::test]
    fn inline_columns_share_a_line_until_the_pane_is_narrow(cx: &mut TestAppContext) {
        let column = |label: &str| {
            let style = json!({"side":"inline","width":290});
            element(
                "div",
                style,
                vec![element("p", json!({}), vec![text(label)])],
            )
        };
        let nodes = || {
            json!([element(
                "td",
                json!({}),
                vec![column("First"), column("Second")]
            )])
        };
        let wide = open(cx, nodes(), ImageCache::new(), 620.);
        let (first, second) = (line(wide, "First"), line(wide, "Second"));
        assert_eq!(first[1], second[1]);
        assert!(
            second[0] >= first[0] + 289. && second[2] <= 620.5,
            "{second:?}"
        );
        // A little too narrow for the sender's widths, so both give way.
        let snug = open(cx, nodes(), ImageCache::new(), 540.);
        let (first, second) = (line(snug, "First"), line(snug, "Second"));
        assert_eq!(first[1], second[1]);
        assert!(second[2] <= 540.5, "{second:?}");
        let narrow = open(cx, nodes(), ImageCache::new(), 300.);
        let (first, second) = (line(narrow, "First"), line(narrow, "Second"));
        assert_eq!(first[0], second[0]);
        assert!(second[1] >= first[3] && second[2] <= 300.5, "{second:?}");
    }

    #[gpui::test]
    fn spanned_cells_stand_beside_their_rows(cx: &mut TestAppContext) {
        let plain = || json!({});
        let table = || {
            element(
                "table",
                json!({"widthPercent":100,"grid":true}),
                vec![
                    row(&[
                        ("Region", plain()),
                        ("Quarter", plain()),
                        ("Sales", plain()),
                    ]),
                    row(&[
                        ("North", json!({"rowspan":2})),
                        ("Q1", plain()),
                        ("ten", plain()),
                    ]),
                    row(&[("Q2", plain()), ("twenty", plain())]),
                ],
            )
        };
        for pane in [620., 440.] {
            let cx = open(cx, json!([table()]), ImageCache::new(), pane);
            let [region, quarter, sales] =
                ["Region", "Quarter", "Sales"].map(|label| line(cx, label));
            let [north, q1, ten] = ["North", "Q1", "ten"].map(|label| line(cx, label));
            let [q2, twenty] = ["Q2", "twenty"].map(|label| line(cx, label));
            assert!((region[0] - north[0]).abs() < 1.);
            for (head, cells) in [(quarter, [q1, q2]), (sales, [ten, twenty])] {
                for cell in cells {
                    assert!((head[0] - cell[0]).abs() < 1., "{pane}: {head:?} {cell:?}");
                }
            }
            assert_eq!(q1[1], ten[1]);
            assert!(q2[1] >= q1[3] && q2[1] == twenty[1]);
            assert!(north[1] >= q1[1] && north[3] <= q2[3]);
        }
    }

    #[gpui::test]
    fn wide_tables_scroll_instead_of_breaking_words(cx: &mut TestAppContext) {
        let labels = [
            "Order-2024-01",
            "Quantity",
            "Delivered",
            "Discounted",
            "Amount",
        ];
        let cells: Vec<_> = labels.iter().map(|label| (*label, json!({}))).collect();
        let table = element(
            "table",
            json!({"grid":true}),
            vec![row(&cells), row(&cells)],
        );
        let cx = open(cx, json!([table]), ImageCache::new(), 300.);
        let frame = edges(cx, "reader-table:0");
        assert!(frame[2] <= 300.5, "{frame:?}");
        let mut end = 0.;
        for label in labels {
            let cell = line(cx, label);
            assert!(cell[3] - cell[1] < 30., "{label} wrapped: {cell:?}");
            assert!(cell[0] >= end, "{label} overlaps: {cell:?}");
            end = cell[2];
        }
        assert!(end > 300.);
    }

    #[gpui::test]
    fn rows_without_their_last_cells_scroll_and_stay_aligned(cx: &mut TestAppContext) {
        let plain = || json!({});
        let long = ["Reference-2024-0001", "Tracking-0098-1277"];
        let table = element(
            "table",
            json!({"grid":true}),
            vec![
                row(&[("One", plain()), ("Two", plain()), ("Three", plain())]),
                row(&[(long[0], plain()), (long[1], plain())]),
            ],
        );
        let cx = open(cx, json!([table]), ImageCache::new(), 300.);
        edges(cx, "reader-table:0");
        let [one, two] = ["One", "Two"].map(|label| line(cx, label));
        let [first, second] = long.map(|label| line(cx, label));
        assert!(first[3] - first[1] < 30. && second[3] - second[1] < 30.);
        assert!((one[0] - first[0]).abs() < 1. && (two[0] - second[0]).abs() < 1.);
    }

    #[gpui::test]
    fn a_row_shows_its_background_image(cx: &mut TestAppContext) {
        let source = "https://images.example.org/row";
        let mut banner = row(&[("Welcome", json!({})), ("Shop", json!({}))]);
        banner["style"] = json!({"backgroundImage":{"source":source,"fit":"cover"}});
        let table = element(
            "table",
            json!({"widthPercent":100}),
            vec![banner, row(&[("Left", json!({})), ("Right", json!({}))])],
        );
        let loaded = ImageCache::from([(source.to_owned(), picture(400, 200))]);
        let cx = open(cx, json!([table]), loaded, 620.);
        let frame = edges(cx, "reader-picture");
        let [shop, left] = ["Shop", "Left"].map(|label| line(cx, label));
        assert!(frame[2] - frame[0] > 619. && frame[3] <= left[1] + 0.5);
        assert!(shop[1] >= frame[1] && shop[3] <= frame[3]);
    }

    #[gpui::test]
    fn centered_links_open_where_they_are_drawn(cx: &mut TestAppContext) {
        // Clicks along the short last line of a long link, until one opens it.
        let mut first_hit = |url: &str, steps: &mut dyn Iterator<Item = usize>| {
            let label = "word ".repeat(97) + "end";
            let paragraph = element("p", json!({"align":"center"}), vec![link(&label, url)]);
            let cx = open(cx, json!([paragraph]), ImageCache::new(), 620.);
            let [left, _, right, bottom] = line(cx, &label);
            assert_eq!((left, right), (0., 620.));
            steps
                .map(|x| x as f32 + 0.5)
                .find(|x| {
                    let position = point(px(*x), px(bottom - 8.));
                    cx.simulate_click(position, Modifiers::default());
                    cx.run_until_parked();
                    cx.cx.opened_url().as_deref() == Some(url)
                })
                .expect("the last line opens its link")
        };
        let left = first_hit("https://example.com/left", &mut (0..620));
        let right = first_hit("https://example.com/right", &mut (0..620).rev());
        assert!(left > 40. && right - left > 20., "{left} to {right}");
        assert!((left + right - 620.).abs() <= 2., "{left} to {right}");
    }

    #[gpui::test]
    fn background_images_give_their_box_its_height(cx: &mut TestAppContext) {
        let source = "https://images.example.org/hero";
        let hero = || {
            let cell = json!({
                "background":0x112233,"color":0xffffff,"height":240,"padding":[20,20,20,20],
                "backgroundImage":{"source":source,"fit":"cover","position":[50,50],"repeat":"none"}
            });
            json!([element(
                "table",
                json!({"widthPercent":100}),
                vec![row(&[("Welcome", cell)])]
            )])
        };
        let loaded = ImageCache::from([(source.to_owned(), picture(400, 200))]);
        let shown = open(cx, hero(), loaded, 620.);
        let frame = edges(shown, "reader-picture");
        assert_eq!((frame[2] - frame[0], frame[3] - frame[1]), (620., 240.));
        let title = line(shown, "Welcome");
        let middle = (title[1] + title[3]) / 2.;
        assert!(
            (middle - (frame[1] + frame[3]) / 2.).abs() < 2.,
            "{title:?}"
        );
        // Until it loads, or if it never does, the text and color remain.
        let missing = open(cx, hero(), ImageCache::new(), 620.);
        assert!(missing.debug_bounds("reader-picture").is_none());
        line(missing, "Welcome");
    }

    #[gpui::test]
    fn percentage_boxes_narrow_with_the_pane(cx: &mut TestAppContext) {
        let half = |label: &str, most: Value| {
            let style = json!({"widthPercent":50,"maxWidth":most,"background":0xfff3c4});
            element("div", style, vec![text(label)])
        };
        let button = json!({
            "kind":"element","tag":"a","href":"https://example.com/go",
            "style":{"background":0x1a73e8,"color":0xffffff},"children":[text("Go")]
        });
        let button = element(
            "table",
            json!({"widthPercent":50,"background":0x1a73e8}),
            vec![element(
                "tr",
                json!({}),
                vec![element("td", json!({}), vec![button])],
            )],
        );
        let page = || {
            json!([
                half("Half", Value::Null),
                half("Capped", json!(200)),
                button.clone()
            ])
        };
        for (pane, half, capped) in [(620., 310., 200.), (300., 150., 150.)] {
            let cx = open(cx, page(), ImageCache::new(), pane);
            let width = |[left, _, right, _]: [f32; 4]| right - left;
            assert_eq!(width(line(cx, "Half")), half, "{pane}");
            assert_eq!(width(line(cx, "Capped")), capped, "{pane}");
            assert_eq!(width(edges(cx, "reader-button:Go")), half, "{pane}");
        }
    }

    #[gpui::test]
    fn empty_list_items_keep_their_number(cx: &mut TestAppContext) {
        let item = |children| element("li", json!({}), children);
        let list = element(
            "ol",
            json!({"start":4}),
            vec![
                item(vec![text("First")]),
                item(vec![]),
                item(vec![text("Third")]),
            ],
        );
        let cx = open(cx, json!([list]), ImageCache::new(), 620.);
        let [first, empty, third] =
            ["4.", "5.", "6."].map(|label| edges(cx, &format!("reader-marker:{label}")));
        assert!(first[1] < empty[1] && empty[1] < third[1]);
        assert_eq!(line(cx, "Third")[1], third[1]);
    }
}
