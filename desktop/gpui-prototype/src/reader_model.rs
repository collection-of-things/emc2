use serde::Deserialize;
use url::Url;

use crate::custom_themes::{contrast_ratio_u32, luminance_u32};

#[derive(Deserialize)]
pub struct Reader {
    pub subject: String,
    pub sender: String,
    pub address: String,
    pub text: String,
    pub nodes: Vec<Node>,
    pub images: Vec<Node>,
}

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "lowercase")]
pub enum Node {
    Text {
        text: String,
    },
    Element {
        tag: String,
        children: Vec<Node>,
        href: Option<String>,
        #[serde(default)]
        bold: bool,
        #[serde(default)]
        italic: bool,
        #[serde(default)]
        style: Style,
    },
    Image {
        source: Option<String>,
        alt: String,
        width: Option<f32>,
        height: Option<f32>,
        tiny: bool,
        #[serde(default)]
        style: Style,
    },
}

#[derive(Clone, Copy, Debug, Default, Deserialize, PartialEq)]
#[serde(rename_all = "lowercase")]
pub enum Align {
    #[default]
    Left,
    Center,
    Right,
}

#[derive(Clone, Copy, Debug, Default, Deserialize, PartialEq)]
#[serde(rename_all = "lowercase")]
pub enum VerticalAlign {
    Top,
    #[default]
    Middle,
    Bottom,
}

/// Presentation the mail service read from a sender element. Every value is
/// typed and clamped there; sides are top, right, bottom, left in pixels and
/// colors are `0xRRGGBB`.
#[derive(Clone, Debug, Default, Deserialize, PartialEq)]
#[serde(default, rename_all = "camelCase")]
pub struct Style {
    /// Text alignment inside the box.
    pub align: Option<Align>,
    /// `align` came from the HTML attribute, which also places narrower boxes
    /// and, unlike CSS, stops at the next table.
    pub align_boxes: bool,
    /// Where the box itself sits when it is narrower than its parent.
    pub place: Option<Align>,
    pub valign: Option<VerticalAlign>,
    pub width: Option<f32>,
    pub width_percent: Option<f32>,
    pub max_width: Option<f32>,
    pub height: Option<f32>,
    pub padding: [f32; 4],
    pub margin_top: Option<f32>,
    pub margin_bottom: Option<f32>,
    pub background: Option<u32>,
    pub color: Option<u32>,
    pub font_size: Option<f32>,
    pub line_height: Option<f32>,
    pub border: [f32; 4],
    pub border_color: Option<u32>,
    pub radius: Option<f32>,
    pub underline: Option<bool>,
    pub strike: bool,
    /// The sender asked for normal weight where the element would be bold.
    pub regular: bool,
    pub start: Option<usize>,
    /// A list the sender shows without markers.
    pub plain: bool,
    pub colspan: Option<usize>,
    /// A table with a non-zero `border` attribute.
    pub grid: bool,
}

impl Style {
    pub fn bordered(&self) -> bool {
        self.border.iter().any(|width| *width > 0.)
    }

    pub fn painted(&self) -> bool {
        self.background.is_some() || self.bordered()
    }

    pub fn padded(&self) -> bool {
        self.padding.iter().any(|width| *width > 0.)
    }

    /// Horizontal space the box takes from its content.
    pub fn inset(&self) -> f32 {
        self.padding[1] + self.padding[3] + self.border[1] + self.border[3]
    }

    pub fn has_width(&self) -> bool {
        self.width.is_some() || self.width_percent.is_some() || self.max_width.is_some()
    }

    fn narrow(&self) -> bool {
        self.width.is_some()
            || self.max_width.is_some()
            || self.width_percent.is_some_and(|percent| percent < 100.)
    }
}

impl Reader {
    pub fn quote_text(&self) -> String {
        fn collect(nodes: &[Node], out: &mut String) {
            for node in nodes {
                match node {
                    Node::Text { text } => out.push_str(text),
                    Node::Element { tag, children, .. } => {
                        let block = matches!(
                            tag.as_str(),
                            "div"
                                | "p"
                                | "h1"
                                | "h2"
                                | "h3"
                                | "h4"
                                | "h5"
                                | "h6"
                                | "pre"
                                | "blockquote"
                                | "li"
                                | "tr"
                                | "hr"
                        );
                        if block && !out.is_empty() && !out.ends_with('\n') {
                            out.push('\n');
                        }
                        collect(children, out);
                        if tag == "br" || block && !out.ends_with('\n') {
                            out.push('\n');
                        }
                    }
                    Node::Image { .. } => {}
                }
            }
        }
        if self.nodes.is_empty() {
            return self.text.clone();
        }
        let mut out = String::new();
        collect(&self.nodes, &mut out);
        out.trim().to_owned()
    }

    pub fn image_sources(&self) -> Vec<String> {
        fn collect(nodes: &[Node], sources: &mut Vec<String>) {
            for node in nodes {
                match node {
                    Node::Element { children, .. } => collect(children, sources),
                    Node::Image {
                        source: Some(source),
                        tiny: false,
                        ..
                    } if sources.len() < 32 && !sources.contains(source) => {
                        sources.push(source.clone())
                    }
                    _ => {}
                }
            }
        }
        let mut sources = Vec::new();
        collect(&self.nodes, &mut sources);
        collect(&self.images, &mut sources);
        sources
    }
}

/// The reading measure, and the width of the smallest reader pane.
pub const MEASURE: f32 = 620.;
pub const NARROWEST: f32 = 300.;
/// Columns up to this width hold an icon and never stretch or shrink.
const ICON: f32 = 64.;
/// Text narrower than this is hard to read, so its row stacks instead.
const READABLE: f32 = 160.;
const SPACER_MAX: f32 = 32.;
const GUTTER_MAX: f32 = 32.;
const PADDING_MAX: f32 = 64.;
/// One blank line, which also separates paragraphs.
pub const PARAGRAPH_GAP: f32 = 13.;

fn invisible(c: char) -> bool {
    c.is_whitespace()
        || matches!(
            c,
            '\u{34f}' | '\u{ad}' | '\u{200b}'..='\u{200f}' | '\u{2060}' | '\u{feff}'
        )
}

fn larger(a: Option<f32>, b: Option<f32>) -> Option<f32> {
    a.into_iter().chain(b).reduce(f32::max)
}

pub fn blank_text(text: &str) -> bool {
    text.chars().all(invisible)
}

/// True when nothing in `nodes` would be visible: no text, image or rule.
pub fn blank(nodes: &[Node]) -> bool {
    nodes.iter().all(|node| match node {
        Node::Text { text } => blank_text(text),
        Node::Image { tiny: true, .. } => true,
        Node::Image {
            source: None, alt, ..
        } => blank_text(alt),
        Node::Image { .. } => false,
        Node::Element { tag, children, .. } => tag != "hr" && blank(children),
    })
}

/// What an empty element still contributes: one clamped gap, and a line when
/// the sender drew a divider with a thin background or a single border.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Filler {
    pub gap: f32,
    pub rule: Option<(u32, f32)>,
}

impl Filler {
    fn merge(self, other: Self) -> Self {
        Self {
            gap: self.gap.max(other.gap),
            rule: self.rule.or(other.rule),
        }
    }
}

pub fn filler(style: &Style, children: &[Node]) -> Filler {
    let [top, right, bottom, left] = style.border;
    let height = style.height.unwrap_or(0.);
    let bar = style
        .background
        .filter(|_| height > 0. && height <= 8.)
        .map(|color| (color, height));
    let border = (right + left == 0. && top + bottom > 0.)
        .then(|| (style.border_color.unwrap_or(0xcccccc), top.max(bottom)));
    let own = Filler {
        gap: if bar.is_some() { 0. } else { height }
            .max(style.padding[0] + style.padding[2])
            .min(SPACER_MAX),
        rule: bar.or(border),
    };
    children.iter().fold(own, |all, node| {
        all.merge(match node {
            Node::Text { text } if text.contains('\u{a0}') && style.height.is_none() => Filler {
                gap: PARAGRAPH_GAP,
                rule: None,
            },
            Node::Element {
                tag,
                style,
                children,
                ..
            } => filler(style, children).merge(Filler {
                gap: if tag == "br" { PARAGRAPH_GAP } else { 0. },
                rule: None,
            }),
            _ => Filler::default(),
        })
    })
}

/// True for the elements `rows` reads, whose children are not plain flow.
pub fn is_table_part(tag: &str) -> bool {
    matches!(tag, "table" | "thead" | "tbody" | "tfoot" | "tr")
}

fn wrapper(tag: &str) -> bool {
    is_table_part(tag) || matches!(tag, "td" | "div" | "center")
}

/// A run of single-child wrappers merged into one box, so a nested layout
/// table costs no extra depth or spacing. `tag` is the innermost wrapper.
pub struct Wrapped<'a> {
    pub tag: &'a str,
    pub style: Style,
    pub children: &'a [Node],
    /// A table without a width, which is only as wide as its content.
    pub fit: bool,
    /// The chain holds a table that ends an outer `align` attribute.
    pub realigns: bool,
}

fn only_child(nodes: &[Node]) -> Option<&Node> {
    let mut significant = nodes.iter().filter(|node| match node {
        Node::Element {
            tag,
            style,
            children,
            ..
        } => {
            tag == "hr"
                || !blank(children)
                || filler(style, children) != Filler::default()
                || matches!(tag.as_str(), "td" | "th") && style.has_width()
        }
        node => !blank(std::slice::from_ref(node)),
    });
    significant.next().filter(|_| significant.next().is_none())
}

/// Merges `tag` with the wrappers below it for as long as each level holds
/// one child and the two boxes can be drawn as one.
pub fn unwrap<'a>(tag: &'a str, style: &Style, children: &'a [Node]) -> Wrapped<'a> {
    let mut wrapped = Wrapped {
        tag,
        style: style.clone(),
        children,
        fit: tag == "table" && !style.has_width(),
        realigns: tag == "table",
    };
    while wrapper(wrapped.tag)
        && let Some(Node::Element {
            tag,
            children,
            href: None,
            bold: false,
            italic: false,
            style,
        }) = only_child(wrapped.children)
        && wrapper(tag)
        && wrapped.absorb(tag, style)
    {
        wrapped.tag = tag;
        wrapped.children = children;
    }
    wrapped
}

impl Wrapped<'_> {
    pub fn extent(&self, size: f32, bold: bool, natural: NaturalSize) -> Extent {
        if is_table_part(self.tag) {
            table_extent(&rows(self.tag, self.children), size, natural)
        } else {
            extent(self.children, size, bold, natural)
        }
        .boxed(&self.style)
    }

    /// Merges a child box into this one, or leaves both alone and returns
    /// false when they need separate widths, fills or outlines.
    fn absorb(&mut self, tag: &str, inner: &Style) -> bool {
        let outer = &self.style;
        let part = !matches!(tag, "table" | "div" | "center");
        let narrow = !part && (inner.narrow() || tag == "table" && !inner.has_width());
        let open = !outer.painted() && !outer.padded();
        let framed = outer.background.is_none() && !outer.padded() && !inner.bordered();
        if inner.painted() && !open && !framed || narrow && (!open || outer.has_width() || self.fit)
        {
            return false;
        }
        let mut merged = outer.clone();
        if narrow {
            merged.width = inner.width;
            merged.width_percent = inner.width_percent;
            merged.max_width = inner.max_width;
            merged.place = inner
                .place
                .or(outer.align.filter(|_| outer.align_boxes))
                .or(outer.place);
            self.fit = !inner.has_width();
        } else if self.fit && inner.has_width() {
            merged.width = inner.width.map(|width| width + inner.inset());
            merged.width_percent = inner.width_percent;
            self.fit = false;
        }
        for (side, width) in inner.padding.iter().enumerate() {
            merged.padding[side] += width;
        }
        if open {
            merged.margin_top = larger(outer.margin_top, inner.margin_top);
            merged.margin_bottom = larger(outer.margin_bottom, inner.margin_bottom);
        } else {
            merged.padding[0] += inner.margin_top.unwrap_or(0.);
            merged.padding[2] += inner.margin_bottom.unwrap_or(0.);
        }
        merged.padding = merged.padding.map(|width| width.min(PADDING_MAX));
        if inner.bordered() {
            merged.border = inner.border;
            merged.border_color = inner.border_color;
        }
        if tag == "table" {
            self.realigns |= outer.align.is_none();
            if outer.align_boxes {
                merged.align = Some(Align::Left);
                merged.align_boxes = false;
            }
        }
        if inner.align.is_some() {
            merged.align = inner.align;
            merged.align_boxes = inner.align_boxes;
        }
        merged.background = inner.background.or(outer.background);
        merged.color = inner.color.or(outer.color);
        merged.font_size = inner.font_size.or(outer.font_size);
        merged.line_height = inner.line_height.or(outer.line_height);
        merged.radius = larger(outer.radius, inner.radius);
        merged.underline = inner.underline.or(outer.underline);
        merged.strike |= inner.strike;
        merged.regular |= inner.regular;
        merged.grid = inner.grid || part && outer.grid;
        self.style = merged;
        true
    }
}

pub struct Cell<'a> {
    pub tag: &'a str,
    pub style: Style,
    pub children: &'a [Node],
    pub bold: bool,
    pub italic: bool,
    pub blank: bool,
}

impl Cell<'_> {
    pub fn span(&self) -> usize {
        self.style.colspan.unwrap_or(1)
    }
}

pub struct Row<'a> {
    pub style: Style,
    pub cells: Vec<Cell<'a>>,
}

impl Row<'_> {
    pub fn span(&self) -> usize {
        self.cells.iter().map(Cell::span).sum()
    }

    pub fn visible(&self) -> usize {
        self.cells.iter().filter(|cell| !cell.blank).count()
    }

    pub fn filler(&self) -> Filler {
        self.cells
            .iter()
            .fold(filler(&self.style, &[]), |all, cell| {
                all.merge(filler(&cell.style, cell.children))
            })
    }
}

/// Reads the rows of a table, a table section or one `tr`. Content outside a
/// row or cell becomes a cell of its own so it is never lost.
pub fn rows<'a>(tag: &str, nodes: &'a [Node]) -> Vec<Row<'a>> {
    fn stray(node: &Node, bold: bool, italic: bool) -> Option<Cell<'_>> {
        let children = std::slice::from_ref(node);
        (!blank(children)).then(|| Cell {
            tag: "td",
            style: Style::default(),
            children,
            bold,
            italic,
            blank: false,
        })
    }
    fn cell(node: &Node, row_bold: bool, row_italic: bool) -> Option<Cell<'_>> {
        match node {
            Node::Element {
                tag,
                children,
                bold,
                italic,
                style,
                ..
            } if matches!(tag.as_str(), "td" | "th") => Some(Cell {
                tag,
                style: style.clone(),
                children,
                bold: !style.regular && (row_bold || *bold || tag == "th"),
                italic: row_italic || *italic,
                blank: blank(children),
            }),
            node => stray(node, row_bold, row_italic),
        }
    }
    let loose = |cells| Row {
        style: Style::default(),
        cells,
    };
    if tag == "tr" {
        return vec![loose(
            nodes
                .iter()
                .filter_map(|node| cell(node, false, false))
                .collect(),
        )];
    }
    let mut result: Vec<Row> = Vec::new();
    for node in nodes {
        match node {
            Node::Element {
                tag,
                children,
                bold,
                italic,
                style,
                ..
            } if tag == "tr" => result.push(Row {
                style: style.clone(),
                cells: children
                    .iter()
                    .filter_map(|node| cell(node, *bold, *italic))
                    .collect(),
            }),
            Node::Element { tag, children, .. }
                if matches!(tag.as_str(), "thead" | "tbody" | "tfoot") =>
            {
                result.extend(rows(tag, children));
            }
            Node::Element { tag, .. } if matches!(tag.as_str(), "td" | "th") => {
                let cell = cell(node, false, false);
                match result.last_mut() {
                    Some(row) => row.cells.extend(cell),
                    None => result.push(loose(cell.into_iter().collect())),
                }
            }
            node => result.extend(stray(node, false, false).map(|cell| loose(vec![cell]))),
        }
    }
    result
}

fn any(nodes: &[Node], test: &dyn Fn(&Node) -> bool) -> bool {
    nodes.iter().any(|node| {
        test(node) || matches!(node, Node::Element { children, .. } if any(children, test))
    })
}

/// True when `nodes` hold an element that starts its own line.
pub fn contains_block(nodes: &[Node]) -> bool {
    any(
        nodes,
        &|node| matches!(node, Node::Element { tag, .. } if is_block(tag)),
    )
}

/// True when some box in `nodes` has its own fill or outline.
pub fn contains_paint(nodes: &[Node]) -> bool {
    any(
        nodes,
        &|node| matches!(node, Node::Element { style, .. } if style.painted()),
    )
}

/// Tells tabular data from a layout table: it needs header cells or visible
/// cell borders, and at least two rows with two columns of plain content.
pub fn data_table(grid: bool, rows: &[Row]) -> bool {
    let text = |cell: &&Cell| {
        any(
            cell.children,
            &|node| matches!(node, Node::Text { text } if !blank_text(text)),
        )
    };
    let nested = |cell: &Cell| {
        any(
            cell.children,
            &|node| matches!(node, Node::Element { tag, .. } if tag == "table"),
        )
    };
    let cells = || rows.iter().flat_map(|row| &row.cells);
    // Some newsletter templates use `th` for every layout cell.
    let headed = cells().any(|cell| cell.tag == "th") && cells().any(|cell| cell.tag == "td");
    (grid || headed || cells().any(|cell| cell.style.bordered()))
        && !cells().any(nested)
        && rows
            .iter()
            .filter(|row| row.cells.iter().filter(text).count() >= 2)
            .count()
            >= 2
}

/// Estimated narrowest and unwrapped widths of some content.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Extent {
    pub min: f32,
    pub max: f32,
}

impl Extent {
    fn wider(self, other: Self) -> Self {
        Self {
            min: self.min.max(other.min),
            max: self.max.max(other.max),
        }
    }

    fn boxed(self, style: &Style) -> Self {
        let max = self.max + style.inset();
        let max = style
            .width
            .unwrap_or(max.min(style.max_width.unwrap_or(max)));
        Self {
            min: (self.min + style.inset()).min(max),
            max,
        }
    }
}

/// Looks up the natural size of a loaded image by its source.
pub type NaturalSize<'a> = &'a dyn Fn(&str) -> Option<(f32, f32)>;

/// Width and height an image is drawn at inside `available`, keeping its
/// aspect ratio. Sender sizes win over the natural size.
pub fn image_size(
    natural: Option<(f32, f32)>,
    width: Option<f32>,
    height: Option<f32>,
    style: &Style,
    available: f32,
) -> (f32, f32) {
    let ratio = match (natural, width, height) {
        (Some((width, height)), ..) if width > 0. && height > 0. => width / height,
        (_, Some(width), Some(height)) => width / height,
        _ => 1.,
    };
    let width = width
        .or_else(|| {
            style
                .width_percent
                .map(|percent| available * percent / 100.)
        })
        .or_else(|| height.map(|height| height * ratio))
        .or(natural.map(|(width, _)| width))
        .unwrap_or(0.)
        .min(style.max_width.unwrap_or(f32::MAX))
        .min(available)
        .min(1600. * ratio);
    (width, width / ratio)
}

fn glyph_width(c: char) -> f32 {
    match c {
        'i' | 'j' | 'l' | 'I' | '.' | ',' | ':' | ';' | '\'' | '|' | '!' | ' ' | '\u{a0}' => 0.3,
        'f' | 'r' | 't' | '(' | ')' | '-' | '"' | '/' => 0.42,
        'm' | 'w' | 'M' | 'W' | '@' | '%' => 0.9,
        'A'..='Z' | '0'..='9' | '$' | '€' | '£' => 0.68,
        c if invisible(c) => 0.,
        c if c as u32 >= 0x1100 => 1.,
        _ => 0.58,
    }
}

/// Estimates run slightly wide, because text too narrow by a pixel wraps.
const SLACK: f32 = 1.06;

/// Estimated width of `text` on one line.
pub fn text_width(text: &str, size: f32, bold: bool) -> f32 {
    text.chars().map(glyph_width).sum::<f32>() * size * SLACK * if bold { 1.08 } else { 1. }
}

struct Pen<'a> {
    natural: NaturalSize<'a>,
    line: f32,
    word: f32,
    extent: Extent,
}

impl Pen<'_> {
    fn advance(&mut self, width: f32) {
        self.word += width;
        self.line += width;
        self.extent.min = self.extent.min.max(self.word.min(READABLE));
    }

    fn finish_line(&mut self) {
        self.extent.max = self.extent.max.max(self.line).max(self.extent.min);
        self.line = 0.;
        self.word = 0.;
    }

    fn text(&mut self, text: &str, size: f32) {
        for c in text.chars() {
            if c.is_whitespace() && c != '\u{a0}' {
                if self.word > 0. {
                    self.line += glyph_width(' ') * size;
                }
                self.word = 0.;
            } else {
                self.advance(glyph_width(c) * size * SLACK);
            }
        }
    }

    fn visit(&mut self, nodes: &[Node], size: f32, bold: bool) {
        for node in nodes {
            match node {
                Node::Text { text } => self.text(text, size * if bold { 1.08 } else { 1. }),
                Node::Image { tiny: true, .. } => {}
                Node::Image {
                    source,
                    width,
                    height,
                    style,
                    ..
                } => {
                    let natural = source.as_ref().and_then(|source| (self.natural)(source));
                    let (width, _) = image_size(natural, *width, *height, style, MEASURE);
                    self.line += width;
                    self.extent.min = self.extent.min.max(width.min(ICON));
                }
                Node::Element {
                    tag,
                    children,
                    style,
                    bold: own_bold,
                    ..
                } => {
                    let heading = heading_size(tag);
                    let size = style.font_size.or(heading).unwrap_or(size);
                    let bold = !style.regular
                        && (bold
                            || *own_bold
                            || heading.is_some()
                            || matches!(tag.as_str(), "b" | "strong"));
                    if tag == "br" {
                        self.finish_line();
                    } else if is_block(tag) {
                        self.finish_line();
                        let inner = if is_table_part(tag) {
                            table_extent(&rows(tag, children), size, self.natural)
                        } else {
                            extent(children, size, bold, self.natural)
                        };
                        self.extent = self.extent.wider(inner.boxed(style));
                    } else {
                        self.advance(style.inset());
                        self.visit(children, size, bold);
                    }
                }
            }
        }
    }
}

/// Estimates how wide `nodes` would like to be before any font is measured.
pub fn extent(nodes: &[Node], size: f32, bold: bool, natural: NaturalSize) -> Extent {
    let mut pen = Pen {
        natural,
        line: 0.,
        word: 0.,
        extent: Extent::default(),
    };
    pen.visit(nodes, size, bold);
    pen.finish_line();
    pen.extent
}

fn table_extent(rows: &[Row], size: f32, natural: NaturalSize) -> Extent {
    rows.iter()
        .map(|row| {
            row.cells.iter().fold(Extent::default(), |sum, cell| {
                let cell = cell_extent(cell, size, natural);
                Extent {
                    min: sum.min + cell.min,
                    max: sum.max + cell.max,
                }
            })
        })
        .fold(Extent::default(), Extent::wider)
}

fn cell_extent(cell: &Cell, size: f32, natural: NaturalSize) -> Extent {
    let size = cell.style.font_size.unwrap_or(size);
    let inner = extent(cell.children, size, cell.bold, natural);
    let inset = cell.style.inset();
    let min = inner.min + inset;
    Extent {
        min,
        max: cell
            .style
            .width
            .map_or(inner.max + inset, |width| (width + inset).max(min)),
    }
}

pub fn heading_size(tag: &str) -> Option<f32> {
    match tag {
        "h1" => Some(22.),
        "h2" => Some(19.),
        "h3" => Some(17.),
        "h4" | "h5" | "h6" => Some(15.),
        _ => None,
    }
}

pub fn is_block(tag: &str) -> bool {
    wrapper(tag)
        || heading_size(tag).is_some()
        || matches!(
            tag,
            "p" | "caption" | "blockquote" | "pre" | "ul" | "ol" | "li" | "hr" | "th"
        )
}

/// One table column: the sender's width, if any, and what its content needs.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Column {
    pub px: Option<f32>,
    pub percent: Option<f32>,
    pub min: f32,
    pub max: f32,
    /// No row shows content here.
    pub empty: bool,
}

impl Column {
    fn open(&self) -> bool {
        self.px.is_none() && self.percent.is_none()
    }

    fn icon(&self) -> bool {
        self.px.is_some_and(|px| px.max(self.min) <= ICON)
            || self.open() && self.max <= ICON && self.max - self.min < 1.
    }
}

/// Collects the columns `rows` share. An empty column becomes a gutter when it
/// has a width and disappears otherwise.
pub fn columns(rows: &[&Row], size: f32, natural: NaturalSize) -> Vec<Column> {
    let count = rows.iter().map(|row| row.span()).max().unwrap_or(0);
    let mut columns = vec![
        Column {
            empty: true,
            ..Default::default()
        };
        count
    ];
    for row in rows {
        let mut index = 0;
        for cell in &row.cells {
            let column = &mut columns[index];
            index += cell.span();
            if cell.span() > 1 {
                continue;
            }
            column.empty &= cell.blank;
            let inset = cell.style.inset();
            column.px = larger(column.px, cell.style.width.map(|width| width + inset));
            column.percent = larger(column.percent, cell.style.width_percent);
            if !cell.blank {
                let extent = cell_extent(cell, size, natural);
                column.min = column.min.max(extent.min);
                column.max = column.max.max(extent.max);
            }
        }
    }
    for column in columns.iter_mut().filter(|column| column.empty) {
        column.px = Some(gutter(column.px, column.percent));
        column.percent = None;
    }
    columns
}

/// Width kept for an empty cell that only spaces its neighbors.
pub fn gutter(px: Option<f32>, percent: Option<f32>) -> f32 {
    px.or_else(|| percent.map(|percent| MEASURE * percent / 100.))
        .unwrap_or(0.)
        .min(GUTTER_MAX)
}

/// Splits `available` between columns the way a browser lays out a table:
/// sender widths first, then unsized columns by content. Icon columns keep
/// their size, everything else shrinks in proportion, and the result never
/// exceeds `available`. `fill` spreads what is left over.
pub fn solve_columns(columns: &[Column], available: f32, fill: bool) -> Vec<f32> {
    let available = available.max(0.);
    let claim = |column: &Column| {
        column
            .px
            .or_else(|| column.percent.map(|percent| available * percent / 100.))
            .map_or(0., |width| width.max(column.min))
    };
    let sum = |pick: &dyn Fn(&Column) -> f32, of: &dyn Fn(&Column) -> bool| {
        columns
            .iter()
            .filter(|column| of(column))
            .map(pick)
            .sum::<f32>()
    };
    let floor = sum(&|column| column.min, &Column::open);
    let wanted = sum(&|column| column.max, &Column::open);
    let icons = sum(&claim, &|column| !column.open() && column.icon());
    let sized = sum(&claim, &|column| !column.open() && !column.icon());
    let scale = ((available - floor - icons).max(0.) / sized.max(1.)).min(1.);
    let rest = (available - icons - sized * scale).max(0.);
    let mut widths: Vec<f32> = columns
        .iter()
        .map(|column| {
            if !column.open() {
                claim(column) * if column.icon() { 1. } else { scale }
            } else if wanted <= rest {
                column.max
            } else if floor >= rest {
                column.min * rest / floor
            } else {
                column.min + (rest - floor) * (column.max - column.min) / (wanted - floor)
            }
        })
        .collect();
    let total: f32 = widths.iter().sum();
    if total > available {
        widths
            .iter_mut()
            .for_each(|width| *width *= available / total);
    } else if fill {
        let tests: [&dyn Fn(&Column) -> bool; 3] = [
            &|column| column.open() && !column.icon(),
            &|column| !column.icon(),
            &|column| !column.empty,
        ];
        if let Some(takes) = tests.iter().find(|test| columns.iter().any(|c| test(c))) {
            let share: f32 = columns
                .iter()
                .zip(&widths)
                .filter(|(column, _)| takes(column))
                .map(|(_, width)| width)
                .sum();
            for (column, width) in columns.iter().zip(&mut widths) {
                if takes(column) && share > 0. {
                    *width += (available - total) * *width / share;
                }
            }
        }
    }
    widths
}

/// How one column behaves when the pane is narrower than the measure.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Track {
    pub width: f32,
    /// Width in the smallest pane.
    pub narrow: f32,
    pub basis: f32,
    pub grow: f32,
    pub shrink: f32,
    pub min: f32,
}

/// Turns solved widths into flex tracks for a row that is `available` wide at
/// the full measure and `narrow` in the smallest pane. The second value says the row wraps,
/// because its columns would be unreadable side by side in the smallest pane.
pub fn arrange(
    columns: &[Column],
    available: f32,
    narrow: f32,
    fill: bool,
    may_wrap: bool,
) -> (Vec<Track>, bool) {
    let widths = solve_columns(columns, available, fill);
    let sized = || columns.iter().zip(widths.iter().copied());
    let readable = |(column, width): (&Column, f32)| {
        if column.icon() {
            width
        } else {
            column.max.min(READABLE).max(column.min).min(width)
        }
    };
    let wrap = may_wrap && sized().map(readable).sum::<f32>() > narrow;
    let crowded = sized()
        .map(|(column, width)| if column.icon() { width } else { column.min })
        .sum::<f32>()
        > narrow;
    let scale = if wrap && fill {
        sized()
            .filter(|(_, width)| *width > 0.)
            .map(|(column, width)| readable((column, width)) / width)
            .fold(0., f32::max)
            .min(0.98)
    } else {
        1.
    };
    let tracks = sized()
        .zip(solve_columns(columns, narrow, fill))
        .map(|((column, width), shrunk)| Track {
            width,
            narrow: if wrap { narrow.min(width) } else { shrunk },
            basis: width * scale,
            grow: if fill && !column.icon() { width } else { 0. },
            shrink: if column.icon() && !wrap && !crowded {
                0.
            } else {
                1.
            },
            min: if wrap || crowded {
                0.
            } else {
                column.min.min(width)
            },
        })
        .collect();
    (tracks, wrap)
}

/// Fits sender colors to the paper the email is shown on.
#[derive(Clone, Copy)]
pub struct Tones {
    pub paper: u32,
    pub ink: u32,
}

/// The WCAG contrast ratio body text must reach.
const READABLE_CONTRAST: f64 = 4.5;

impl Tones {
    pub fn dark(&self) -> bool {
        luminance_u32(self.ink) > luminance_u32(self.paper)
    }

    /// The background to paint for a sender color, or `None` to leave what is
    /// behind it. Dark paper drops white and grey panels and dims pale tints.
    pub fn background(&self, sender: u32) -> Option<u32> {
        let channels = |color: u32| [16, 8, 0].map(|shift| color >> shift & 0xff);
        let [red, green, blue] = channels(sender);
        let chroma = red.max(green).max(blue) - red.min(green).min(blue);
        if self.dark() && luminance_u32(sender) > 0.5 {
            (chroma >= 48).then(|| {
                channels(sender)
                    .into_iter()
                    .zip(channels(self.paper))
                    .fold(0, |color, (sender, paper)| {
                        color << 8 | (sender * 18 + paper * 82) / 100
                    })
            })
        } else {
            Some(sender)
        }
    }

    /// The first readable choice on `background`: the sender's color, the
    /// default for this text, the paper's ink, then black or white.
    pub fn text(&self, sender: Option<u32>, default: u32, background: u32) -> u32 {
        sender
            .into_iter()
            .chain([default, self.ink, 0xffffff])
            .find(|color| contrast_ratio_u32(*color, background) >= READABLE_CONTRAST)
            .unwrap_or(0x000000)
    }

    /// Fill and label for a button. A light label the sender put on a mid-tone
    /// keeps its color and the fill is deepened instead, up to a quarter.
    pub fn button(&self, fill: u32, label: Option<u32>, default: u32) -> (u32, u32) {
        let darker = |step: u32| {
            [16, 8, 0].iter().fold(0, |color, shift| {
                color << 8 | (fill >> shift & 0xff) * (100 - step) / 100
            })
        };
        label
            .filter(|label| luminance_u32(*label) > luminance_u32(fill))
            .and_then(|label| {
                (0..=25)
                    .map(darker)
                    .find(|fill| contrast_ratio_u32(label, *fill) >= READABLE_CONTRAST)
                    .map(|fill| (fill, label))
            })
            .unwrap_or_else(|| (fill, self.text(label, default, fill)))
    }

    /// A sender border, or `rule` where a pale line would glare on dark paper.
    pub fn line(&self, sender: Option<u32>, rule: u32) -> u32 {
        sender
            .filter(|color| !self.dark() || luminance_u32(*color) < 0.4)
            .unwrap_or(rule)
    }
}

/// A link the sender drew as a button. `style` is the whole button, including
/// the box around the link.
pub struct Button {
    pub label: String,
    pub url: Url,
    pub style: Style,
    pub bold: bool,
}

/// Collects the text of `nodes`, or returns false when they show anything else.
fn text_only(nodes: &[Node], out: &mut String) -> bool {
    nodes.iter().all(|node| match node {
        Node::Text { text } => {
            out.push_str(text);
            true
        }
        Node::Element { tag, children, .. } => {
            if tag == "br" || is_block(tag) {
                out.push(' ');
            }
            tag != "hr" && text_only(children, out)
        }
        Node::Image { tiny, .. } => *tiny,
    })
}

/// Reads `node`, or the only link inside it, as a button when the link or the
/// box around it has a fill or an outline. `outer` styles that box.
pub fn button(outer: &Style, node: &Node) -> Option<Button> {
    let mut style = outer.clone();
    let mut bold = false;
    let mut link = None;
    let mut own_fill = false;
    let mut label = String::new();
    let mut current = Some(node);
    while let Some(Node::Element {
        tag,
        children,
        href,
        bold: own_bold,
        style: inner,
        ..
    }) = current
    {
        if matches!(tag.as_str(), "li" | "pre" | "ul" | "ol" | "blockquote") {
            return None;
        }
        let nested = inner.background.is_some() && inner.background != style.background;
        if style.painted() && nested {
            // A button inside a panel, not a panel that is one.
            return None;
        }
        if let Some(href) = href {
            link = Some(browser_url(href)?);
            text_only(children, &mut label).then_some(())?;
            // A link does not inherit the text color of the box around it.
            style.color = None;
        }
        own_fill |= link.is_some() && inner.background.is_some();
        bold = !inner.regular && (bold || *own_bold || matches!(tag.as_str(), "b" | "strong"));
        for (side, width) in inner.padding.iter().enumerate() {
            style.padding[side] = (style.padding[side] + width).min(PADDING_MAX);
        }
        if inner.bordered() {
            style.border = inner.border;
            style.border_color = inner.border_color;
        }
        style.background = inner.background.or(style.background);
        style.color = inner.color.or(style.color);
        style.font_size = inner.font_size.or(style.font_size);
        style.radius = larger(style.radius, inner.radius);
        current = only_child(children);
    }
    let label = label.split_whitespace().collect::<Vec<_>>().join(" ");
    let filled = style
        .background
        .is_some_and(|color| own_fill || luminance_u32(color) < 0.7);
    let outlined = style.border.iter().all(|width| *width > 0.) && style.padded();
    ((filled || outlined) && !blank_text(&label) && label.chars().count() <= 60).then_some(Button {
        label,
        url: link?,
        style,
        bold,
    })
}

/// The only visible child of `nodes`, read as a button inside `outer`.
pub fn boxed_button(outer: &Style, nodes: &[Node]) -> Option<Button> {
    button(outer, only_child(nodes)?)
}

pub fn browser_url(value: &str) -> Option<Url> {
    if value.len() > 2048
        || value
            .chars()
            .any(|c| c.is_control() || c.is_whitespace() || c == '\\')
    {
        return None;
    }
    let (scheme, _) = value.split_once("://")?;
    let url = Url::parse(value).ok()?;
    (matches!(url.scheme(), "http" | "https")
        && scheme.eq_ignore_ascii_case(url.scheme())
        && url.has_host()
        && url.username().is_empty()
        && url.password().is_none())
    .then_some(url)
}

pub struct ReaderSettings {
    pub privacy: bool,
    saved_images: bool,
    session_images: bool,
}

impl ReaderSettings {
    pub fn new(saved_images: bool) -> Self {
        Self {
            privacy: false,
            saved_images,
            session_images: false,
        }
    }

    pub fn images(&self) -> bool {
        if self.privacy {
            self.session_images
        } else {
            self.saved_images
        }
    }

    pub fn toggle_privacy(&mut self) {
        self.privacy = !self.privacy;
        self.session_images = false;
    }

    pub fn toggle_images(&mut self) -> Option<bool> {
        if self.privacy {
            self.session_images = !self.session_images;
            None
        } else {
            self.saved_images = !self.saved_images;
            Some(self.saved_images)
        }
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn reply_quotes_formatted_reader_text() {
        let reader: super::Reader = serde_json::from_str(
            r#"{
            "subject":"","sender":"","address":"","text":"","images":[],
            "nodes":[{"kind":"element","tag":"p","children":[{"kind":"text","text":"First"},
            {"kind":"element","tag":"br","children":[]},{"kind":"text","text":"Second"}]}]
        }"#,
        )
        .unwrap();
        assert_eq!(reader.quote_text(), "First\nSecond");
    }
    use super::*;

    #[test]
    fn preview_image_options_do_not_persist_the_privacy_override() {
        let mut settings = ReaderSettings::new(true);
        assert!(!settings.privacy);
        assert!(settings.images());
        assert_eq!(settings.toggle_images(), Some(false));
        settings.toggle_privacy();
        assert!(!settings.images());
        assert_eq!(settings.toggle_images(), None);
        assert!(settings.images());
        settings.toggle_privacy();
        assert!(!settings.images());
        settings.toggle_privacy();
        assert!(!settings.images());
    }

    #[test]
    fn native_fixture_uses_only_non_tiny_enabled_image_sources() {
        let reader: Reader = serde_json::from_str(r#"{
          "subject":"Fixture", "sender":"••••••••", "address":"••••••••", "text":"",
          "nodes":[{"kind":"element","tag":"p","children":[
            {"kind":"text","text":"Town hall"},
            {"kind":"image","source":"https://images.example.org/pixel","alt":"","tiny":true},
            {"kind":"image","alt":"Blocked","tiny":false},
            {"kind":"image","source":"https://images.example.org/banner","alt":"Banner","tiny":false}
          ]}],
          "images":[{"kind":"image","source":"https://images.example.org/banner","alt":"Repeated","tiny":false}]
        }"#).unwrap();
        assert_eq!(
            reader.image_sources(),
            ["https://images.example.org/banner"]
        );
        assert!(reader.text.is_empty());
        assert!(browser_url("https://example.org/article").is_some());
        assert!(browser_url("http://example.org").is_some());
        for blocked in [
            "javascript:alert(1)",
            "file:///a",
            "//example.org",
            "http:example.org",
            "https://user@example.org",
        ] {
            assert!(browser_url(blocked).is_none(), "{blocked}");
        }
    }

    fn nodes(json: serde_json::Value) -> Vec<Node> {
        serde_json::from_value(json).unwrap()
    }

    fn text(value: &str) -> serde_json::Value {
        serde_json::json!({"kind":"text","text":value})
    }

    fn element(
        tag: &str,
        style: serde_json::Value,
        children: Vec<serde_json::Value>,
    ) -> serde_json::Value {
        serde_json::json!({"kind":"element","tag":tag,"style":style,"children":children})
    }

    fn table(cells: &[&[&str]], tag: &str, style: serde_json::Value) -> Vec<Node> {
        let rows = cells
            .iter()
            .map(|row| {
                element(
                    "tr",
                    serde_json::json!({}),
                    row.iter()
                        .map(|cell| element(tag, style.clone(), vec![text(cell)]))
                        .collect(),
                )
            })
            .collect();
        nodes(serde_json::json!([element(
            "tbody",
            serde_json::json!({}),
            rows
        )]))
    }

    const NO_IMAGES: NaturalSize = &|_| None;

    #[test]
    fn payloads_without_style_still_load() {
        let nodes = nodes(serde_json::json!([
            {"kind":"element","tag":"p","children":[],"bold":true},
            {"kind":"image","alt":"","tiny":false,"width":24}
        ]));
        let Node::Element { style, .. } = &nodes[0] else {
            panic!("element")
        };
        assert_eq!(*style, Style::default());
    }

    #[test]
    fn icon_columns_keep_their_size_beside_text() {
        let columns = [
            Column {
                px: Some(24.),
                min: 24.,
                max: 24.,
                ..Default::default()
            },
            Column {
                min: 60.,
                max: 900.,
                ..Default::default()
            },
        ];
        assert_eq!(solve_columns(&columns, 620., true), [24., 596.]);
        assert_eq!(solve_columns(&columns, 300., true), [24., 276.]);
        let (tracks, wrap) = arrange(&columns, 620., 300., true, true);
        assert!(!wrap);
        assert_eq!((tracks[0].shrink, tracks[0].grow), (0., 0.));
        assert_eq!((tracks[1].shrink, tracks[1].min), (1., 60.));
        // A loaded icon without a sender width behaves the same.
        let unsized_icon = Column {
            min: 24.,
            max: 24.,
            ..Default::default()
        };
        assert_eq!(
            solve_columns(&[unsized_icon, columns[1]], 620., true),
            [24., 596.]
        );
    }

    #[test]
    fn columns_never_exceed_the_measure() {
        let wide = |px| Column {
            px: Some(px),
            min: 40.,
            max: px,
            ..Default::default()
        };
        assert_eq!(
            solve_columns(&[wide(600.), wide(300.)], 300., true),
            [200., 100.]
        );
        let half = Column {
            percent: Some(50.),
            min: 40.,
            max: 200.,
            ..Default::default()
        };
        assert_eq!(solve_columns(&[half, half], 620., true), [310., 310.]);
        let full = Column {
            percent: Some(100.),
            ..half
        };
        let icon = Column {
            px: Some(24.),
            min: 24.,
            max: 24.,
            ..Default::default()
        };
        assert_eq!(solve_columns(&[icon, full], 620., true), [24., 596.]);
        let open = Column {
            min: 200.,
            max: 900.,
            ..Default::default()
        };
        for available in [0., 80., 300., 620.] {
            for columns in [&[open; 5][..], &[wide(700.), open, half, icon]] {
                for fill in [false, true] {
                    let total: f32 = solve_columns(columns, available, fill).iter().sum();
                    assert!(total <= available + 0.1, "{total} > {available}");
                }
            }
        }
    }

    #[test]
    fn unsized_columns_share_by_content_and_only_fill_on_request() {
        let label = Column {
            min: 40.,
            max: 80.,
            ..Default::default()
        };
        let body = Column {
            min: 60.,
            max: 400.,
            ..Default::default()
        };
        assert_eq!(solve_columns(&[label, body], 620., false), [80., 400.]);
        let filled = solve_columns(&[label, body], 620., true);
        assert!(filled[0] > 80. && filled[1] > filled[0]);
        assert!((filled.iter().sum::<f32>() - 620.).abs() < 0.1);
        let tight = solve_columns(&[label, body], 300., true);
        assert!(tight[0] >= 40. && tight[1] >= 60.);
    }

    #[test]
    fn unreadable_rows_wrap_and_readable_rows_do_not() {
        let text = Column {
            min: 60.,
            max: 500.,
            ..Default::default()
        };
        let (tracks, wrap) = arrange(&[text; 3], 620., 300., true, true);
        assert!(wrap);
        assert!(tracks.iter().map(|track| track.basis).sum::<f32>() <= 620.);
        assert!(tracks[0].basis >= 159.);
        assert!(!arrange(&[text; 3], 620., 300., true, false).1);
        let amount = Column {
            min: 50.,
            max: 50.,
            ..Default::default()
        };
        assert!(!arrange(&[text, amount], 620., 300., true, true).1);
    }

    #[test]
    fn columns_come_from_cells_and_empty_ones_become_gutters() {
        let nodes = nodes(serde_json::json!([element(
            "tr",
            serde_json::json!({}),
            vec![
                element(
                    "td",
                    serde_json::json!({"width":24,"padding":[0,16,0,0]}),
                    vec![text("A")]
                ),
                element("td", serde_json::json!({"width":90}), vec![text("\u{a0}")]),
                element("td", serde_json::json!({}), vec![]),
                element(
                    "td",
                    serde_json::json!({"widthPercent":50}),
                    vec![text("Some text")]
                ),
            ]
        )]));
        let rows = rows("table", &nodes);
        let columns = columns(&rows.iter().collect::<Vec<_>>(), 15., NO_IMAGES);
        assert_eq!(columns[0].px, Some(40.));
        assert_eq!((columns[1].px, columns[1].empty), (Some(32.), true));
        assert_eq!((columns[2].px, columns[2].empty), (Some(0.), true));
        assert_eq!((columns[3].px, columns[3].percent), (None, Some(50.)));
    }

    #[test]
    fn only_tabular_content_is_a_data_table() {
        let plain = serde_json::json!({});
        let ruled = serde_json::json!({"border":[0,0,1,0],"borderColor":0xeeeeee});
        let cells: &[&[&str]] = &[&["Item", "Price"], &["Book", "$5"]];
        assert!(!data_table(
            false,
            &rows("table", &table(cells, "td", plain.clone()))
        ));
        assert!(data_table(
            true,
            &rows("table", &table(cells, "td", plain.clone()))
        ));
        assert!(data_table(
            false,
            &rows("table", &table(cells, "td", ruled.clone()))
        ));
        // Newsletter templates that lay out with `th` alone are not data.
        assert!(!data_table(
            false,
            &rows("table", &table(cells, "th", plain.clone()))
        ));
        assert!(!data_table(
            true,
            &rows("table", &table(&[&["Only", "row"]], "td", plain.clone()))
        ));
        assert!(!data_table(
            true,
            &rows("table", &table(&[&["One"], &["column"]], "td", ruled))
        ));

        let mut headed = table(&[&["Item", "Price"]], "th", plain.clone());
        headed.extend(table(&[&["Book", "$5"]], "td", plain.clone()));
        assert!(data_table(false, &rows("table", &headed)));

        let nested = nodes(serde_json::json!([
            element(
                "tr",
                plain.clone(),
                vec![
                    element(
                        "td",
                        plain.clone(),
                        vec![element("table", plain.clone(), vec![])]
                    ),
                    element("td", plain.clone(), vec![text("a")]),
                    element("td", plain.clone(), vec![text("b")]),
                ]
            ),
            element(
                "tr",
                plain.clone(),
                vec![
                    element("td", plain.clone(), vec![text("a")]),
                    element("td", plain.clone(), vec![text("b")]),
                ]
            ),
        ]));
        assert!(!data_table(true, &rows("table", &nested)));
    }

    #[test]
    fn wrapper_chains_collapse_into_one_box() {
        let plain = || serde_json::json!({});
        let cell = |style, children| {
            element(
                "table",
                serde_json::json!({"widthPercent":100}),
                vec![element(
                    "tbody",
                    plain(),
                    vec![element("tr", plain(), vec![element("td", style, children)])],
                )],
            )
        };
        let tree = nodes(serde_json::json!([cell(
            serde_json::json!({"padding":[10,0,10,0],"align":"center"}),
            vec![
                text("\n  "),
                cell(
                    serde_json::json!({"padding":[5,8,5,8],"color":0x202124}),
                    vec![cell(plain(), vec![text("Hello")])],
                )
            ],
        )]));
        let wrapped = unwrap("div", &Style::default(), &tree);
        assert_eq!(wrapped.tag, "td");
        assert!(matches!(wrapped.children, [Node::Text { text }] if text == "Hello"));
        assert_eq!(wrapped.style.padding, [15., 8., 15., 8.]);
        assert_eq!(wrapped.style.align, Some(Align::Center));
        assert_eq!(wrapped.style.color, Some(0x202124));
        assert!(!wrapped.fit);
    }

    #[test]
    fn wrappers_with_their_own_box_stay_separate() {
        let card = nodes(serde_json::json!([element(
            "table",
            serde_json::json!({"width":400,"background":0xffffff}),
            vec![text("Card")],
        )]));
        let page = Style {
            background: Some(0xf4f4f4),
            padding: [20.; 4],
            ..Default::default()
        };
        assert_eq!(unwrap("div", &page, &card).tag, "div");
        // An unpainted parent passes its alignment on as the card's position.
        let centered = Style {
            align: Some(Align::Center),
            align_boxes: true,
            ..Default::default()
        };
        let wrapped = unwrap("div", &centered, &card);
        assert_eq!((wrapped.tag, wrapped.style.width), ("table", Some(400.)));
        assert_eq!(wrapped.style.place, Some(Align::Center));
        assert_eq!(wrapped.style.align, Some(Align::Left));
        // CSS text alignment does the opposite: text inherits, boxes stay.
        let css = Style {
            align_boxes: false,
            ..centered
        };
        let wrapped = unwrap("div", &css, &card);
        assert_eq!(wrapped.style.place, None);
        assert_eq!(wrapped.style.align, Some(Align::Center));

        let two = nodes(serde_json::json!([
            element("div", serde_json::json!({}), vec![text("One")]),
            element("div", serde_json::json!({}), vec![text("Two")]),
        ]));
        assert_eq!(unwrap("div", &Style::default(), &two).children.len(), 2);
    }

    #[test]
    fn empty_elements_leave_one_clamped_gap_or_a_rule() {
        let style = |json| serde_json::from_value::<Style>(json).unwrap();
        let gap = |gap| Filler { gap, rule: None };
        let spacer = style(serde_json::json!({"height":90}));
        assert_eq!(filler(&spacer, &[]), gap(32.));
        assert_eq!(filler(&Style::default(), &[]), Filler::default());
        let divider = style(serde_json::json!({"height":1,"background":0xdadce0}));
        assert_eq!(filler(&divider, &[]).rule, Some((0xdadce0, 1.)));
        let line = style(serde_json::json!({"border":[1,0,0,0],"borderColor":0xeeeeee}));
        assert_eq!(filler(&line, &[]).rule, Some((0xeeeeee, 1.)));
        let breaks = nodes(serde_json::json!([
            element("br", serde_json::json!({}), vec![]),
            element("br", serde_json::json!({}), vec![]),
            text("\u{a0}"),
        ]));
        assert!(blank(&breaks));
        assert_eq!(filler(&Style::default(), &breaks), gap(PARAGRAPH_GAP));
    }

    #[test]
    fn sender_colors_stay_readable_on_both_papers() {
        let light = Tones {
            paper: 0xffffff,
            ink: 0x2c2c2a,
        };
        let dark = Tones {
            paper: 0x191919,
            ink: 0xe0e0e0,
        };
        assert!(!light.dark() && dark.dark());
        assert_eq!(light.background(0xf4f4f4), Some(0xf4f4f4));
        assert_eq!(light.background(0xffffff), Some(0xffffff));
        for panel in [0xffffff, 0xf4f4f4, 0xe8eaed] {
            assert_eq!(dark.background(panel), None);
        }
        assert_eq!(dark.background(0x1a73e8), Some(0x1a73e8));
        assert!(luminance_u32(dark.background(0xfff3c4).unwrap()) < 0.1);

        assert_eq!(light.text(Some(0x202124), light.ink, 0xffffff), 0x202124);
        assert_eq!(light.text(Some(0xcccccc), light.ink, 0xffffff), light.ink);
        assert_eq!(dark.text(Some(0x202124), dark.ink, dark.paper), dark.ink);
        assert_eq!(light.text(None, light.ink, 0x101010), 0xffffff);
        for tones in [light, dark] {
            for background in [
                tones.paper,
                0x1a73e8,
                0x777777,
                0xfbbc04,
                0xea4335,
                0x000000,
            ] {
                for sender in [None, Some(0x000000), Some(0xffffff), Some(0x808080)] {
                    let color = tones.text(sender, tones.ink, background);
                    assert!(contrast_ratio_u32(color, background) >= 4.5);
                }
            }
        }
        for tones in [light, dark] {
            let (fill, label) = tones.button(0x4184f3, Some(0xffffff), tones.ink);
            assert_eq!(label, 0xffffff);
            assert!(contrast_ratio_u32(fill, label) >= 4.5);
            let (fill, label) = tones.button(0xfbbc04, Some(0xffffff), tones.ink);
            assert_eq!(fill, 0xfbbc04);
            assert!(contrast_ratio_u32(fill, label) >= 4.5);
        }
        assert_eq!(light.line(Some(0xdadce0), 0xebebea), 0xdadce0);
        assert_eq!(dark.line(Some(0xdadce0), 0x282828), 0x282828);
    }

    #[test]
    fn filled_links_become_buttons_in_the_sender_color() {
        let link = |style: serde_json::Value| {
            nodes(serde_json::json!([{
                "kind":"element","tag":"a","href":"https://example.com/activity",
                "style":style,"children":[text("Check  activity")]
            }]))
        };
        let found = button(
            &Style::default(),
            &link(serde_json::json!({
                "background":0x4184f3,"color":0xffffff,"padding":[10,24,10,24],"radius":5
            }))[0],
        )
        .unwrap();
        assert_eq!(found.label, "Check activity");
        assert_eq!(found.style.background, Some(0x4184f3));
        assert_eq!(found.style.padding, [10., 24., 10., 24.]);

        let plain = link(serde_json::json!({}));
        assert!(button(&Style::default(), &plain[0]).is_none());
        let filled = |background| Style {
            background: Some(background),
            ..Default::default()
        };
        let cell = boxed_button(&filled(0x188038), &plain).unwrap();
        assert_eq!(cell.style.background, Some(0x188038));
        // A panel that only holds a button stays a panel.
        let inside = link(serde_json::json!({"background":0x4184f3}));
        assert!(boxed_button(&filled(0x202124), &inside).is_none());
        assert!(boxed_button(&filled(0x4184f3), &inside).is_some());
        // A pale panel around an ordinary link is not a button.
        assert!(boxed_button(&filled(0xf5f5f5), &plain).is_none());
        let hostile = nodes(serde_json::json!([{
            "kind":"element","tag":"a","href":"javascript:alert(1)",
            "style":{"background":0},"children":[text("Go")]
        }]));
        assert!(button(&Style::default(), &hostile[0]).is_none());
    }

    #[test]
    fn images_keep_their_ratio_inside_the_column() {
        let size = |natural, width, height, style: &Style, available| {
            image_size(Some(natural), width, height, style, available)
        };
        let plain = Style::default();
        assert_eq!(size((1200., 600.), None, None, &plain, 620.), (620., 310.));
        assert_eq!(size((96., 96.), Some(24.), None, &plain, 620.), (24., 24.));
        assert_eq!(
            size((200., 100.), None, Some(50.), &plain, 620.),
            (100., 50.)
        );
        let half = Style {
            width_percent: Some(50.),
            ..Default::default()
        };
        assert_eq!(size((800., 400.), None, None, &half, 300.), (150., 75.));
    }
}
