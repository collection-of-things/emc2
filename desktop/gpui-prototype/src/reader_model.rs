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

/// Why a block stands beside its neighbors instead of on its own line.
#[derive(Clone, Copy, Debug, Deserialize, PartialEq)]
#[serde(rename_all = "lowercase")]
pub enum Side {
    Inline,
    Left,
    Right,
}

#[derive(Clone, Copy, Debug, Deserialize, PartialEq)]
#[serde(rename_all = "lowercase")]
pub enum Fit {
    Cover,
    Contain,
}

#[derive(Clone, Copy, Debug, Deserialize, PartialEq)]
#[serde(rename_all = "lowercase")]
pub enum Repeat {
    None,
    X,
    Y,
}

/// A background image. `source` is absent from the payload, and so is the
/// whole value, when images are hidden or the service suppressed it.
#[derive(Clone, Debug, Default, Deserialize, PartialEq)]
#[serde(default, rename_all = "camelCase")]
pub struct Backdrop {
    pub source: String,
    pub fit: Option<Fit>,
    pub width: Option<f32>,
    pub width_percent: Option<f32>,
    pub height: Option<f32>,
    pub height_percent: Option<f32>,
    /// Horizontal and vertical position in percent, then in pixels.
    pub position: [f32; 2],
    pub offset: [f32; 2],
    /// `None` repeats both ways.
    pub repeat: Option<Repeat>,
}

/// More tiles than this are a texture too fine to draw one by one.
const TILES_MAX: usize = 1024;

impl Backdrop {
    /// Where to draw an image of size `image` inside a box of size `frame`, as
    /// x, y, width and height relative to the box.
    pub fn tiles(&self, image: (f32, f32), frame: (f32, f32)) -> Vec<[f32; 4]> {
        if !(image.0 > 0. && image.1 > 0. && frame.0 > 0. && frame.1 > 0.) {
            return vec![];
        }
        let ratio = image.0 / image.1;
        let (width, height) = match self.fit {
            Some(fit) if (frame.0 / frame.1 > ratio) == (fit == Fit::Cover) => {
                (frame.0, frame.0 / ratio)
            }
            Some(_) => (frame.1 * ratio, frame.1),
            None => {
                let side = |px: Option<f32>, percent: Option<f32>, frame: f32| {
                    px.or_else(|| percent.map(|percent| frame * percent / 100.))
                };
                match (
                    side(self.width, self.width_percent, frame.0),
                    side(self.height, self.height_percent, frame.1),
                ) {
                    (Some(width), Some(height)) => (width, height),
                    (Some(width), None) => (width, width / ratio),
                    (None, Some(height)) => (height * ratio, height),
                    (None, None) => image,
                }
            }
        };
        if !(width >= 1. && height >= 1.) {
            return vec![];
        }
        let axis = |index: usize, size: f32, frame: f32, repeats: bool| {
            let start = self.offset[index] + (frame - size) * self.position[index] / 100.;
            if repeats {
                let first = start - (start / size).ceil() * size;
                (first, ((frame - first) / size).ceil().max(1.) as usize)
            } else {
                (start, 1)
            }
        };
        let (left, columns) = axis(
            0,
            width,
            frame.0,
            matches!(self.repeat, None | Some(Repeat::X)),
        );
        let (top, rows) = axis(
            1,
            height,
            frame.1,
            matches!(self.repeat, None | Some(Repeat::Y)),
        );
        if columns.saturating_mul(rows) > TILES_MAX {
            return vec![];
        }
        (0..rows)
            .flat_map(|row| {
                (0..columns).map(move |column| {
                    [
                        left + column as f32 * width,
                        top + row as f32 * height,
                        width,
                        height,
                    ]
                })
            })
            .collect()
    }
}

/// The average color of BGRA `pixels` on top of `behind`, from an even sample.
/// Text on a background image is checked against it.
pub fn average_color(pixels: &[u8], behind: u32) -> u32 {
    let count = pixels.len() / 4;
    let step = (count / 1024).max(1);
    let mut sums = [0_u64; 3];
    let mut samples = 0;
    for pixel in pixels.chunks_exact(4).step_by(step) {
        let alpha = u64::from(pixel[3]);
        for (sum, (channel, shift)) in sums.iter_mut().zip([(2, 16), (1, 8), (0, 0)]) {
            let under = u64::from(behind >> shift & 0xff);
            *sum += (u64::from(pixel[channel]) * alpha + under * (255 - alpha)) / 255;
        }
        samples += 1;
    }
    if samples == 0 {
        return behind;
    }
    sums.iter()
        .fold(0, |color, sum| color << 8 | (sum / samples) as u32)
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
    pub rowspan: Option<usize>,
    pub side: Option<Side>,
    /// Starts below floated blocks.
    pub clear: bool,
    pub background_image: Option<Backdrop>,
    /// A table with a non-zero `border` attribute.
    pub grid: bool,
}

impl Style {
    pub fn bordered(&self) -> bool {
        self.border.iter().any(|width| *width > 0.)
    }

    pub fn filled(&self) -> bool {
        self.background.is_some() || self.background_image.is_some()
    }

    pub fn painted(&self) -> bool {
        self.filled() || self.bordered()
    }

    /// The box shows its background image even without content.
    pub fn scenic(&self) -> bool {
        self.background_image.is_some() && self.height.is_some_and(|height| height > 2.)
    }

    /// The box is a picture with content on it, not a button with a texture.
    pub fn stage(&self) -> bool {
        self.background_image.is_some() && self.height.is_none_or(|height| height > 80.)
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
        fn add(source: &str, sources: &mut Vec<String>) {
            if sources.len() < 32 && !sources.iter().any(|known| known == source) {
                sources.push(source.to_owned());
            }
        }
        fn collect(nodes: &[Node], sources: &mut Vec<String>) {
            for node in nodes {
                match node {
                    Node::Element {
                        style, children, ..
                    } => {
                        if let Some(backdrop) = &style.background_image {
                            add(&backdrop.source, sources);
                        }
                        collect(children, sources);
                    }
                    Node::Image {
                        source: Some(source),
                        tiny: false,
                        ..
                    } => add(source, sources),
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
        Node::Element {
            tag,
            style,
            children,
            ..
        } => tag != "hr" && !style.scenic() && blank(children),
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
            table_extent(self.tag, self.children, size, natural)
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
        let framed = !outer.filled() && !outer.padded() && !inner.bordered();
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
        if inner.background_image.is_some() {
            merged.background_image = inner.background_image.clone();
        }
        if merged.background_image.is_some() {
            merged.height = larger(outer.height, inner.height);
            merged.valign = inner.valign.or(outer.valign);
        }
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
    /// First grid column, counting taller cells that reach down to this row.
    pub column: usize,
    /// Rows beside a taller cell, from `stack`. `children` is empty then.
    pub rows: Vec<Row<'a>>,
}

impl Cell<'_> {
    /// A cell that only keeps its place in the grid.
    fn empty(column: usize, span: usize, background: Option<u32>) -> Self {
        Cell {
            tag: "td",
            style: Style {
                colspan: (span > 1).then_some(span),
                background,
                ..Default::default()
            },
            children: &[],
            bold: false,
            italic: false,
            blank: true,
            column,
            rows: vec![],
        }
    }

    pub fn span(&self) -> usize {
        self.style.colspan.unwrap_or(1)
    }
}

pub struct Row<'a> {
    pub style: Style,
    pub cells: Vec<Cell<'a>>,
    /// Grid columns the row covers.
    pub span: usize,
}

impl Row<'_> {
    /// True when the row shows several cells beside each other.
    pub fn parted(&self) -> bool {
        self.visible() > 1 || self.cells.iter().any(|cell| !cell.rows.is_empty())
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
            column: 0,
            rows: vec![],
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
                blank: !style.scenic() && blank(children),
                column: 0,
                rows: vec![],
            }),
            node => stray(node, row_bold, row_italic),
        }
    }
    let loose = |cells| Row {
        style: Style::default(),
        cells,
        span: 0,
    };
    if tag == "tr" {
        let mut row = vec![loose(
            nodes
                .iter()
                .filter_map(|node| cell(node, false, false))
                .collect(),
        )];
        settle(&mut row);
        return row;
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
                span: 0,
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
    settle(&mut result);
    result
}

/// Gives every cell its grid column, skipping the places that taller cells
/// above still fill, and cuts row spans at the last row.
fn settle(rows: &mut [Row]) {
    let count = rows.len();
    // How many rows, from the current one on, each column is taken for.
    let mut taken: Vec<usize> = Vec::new();
    for (index, row) in rows.iter_mut().enumerate() {
        let above = taken.clone();
        let mut column = 0;
        for cell in &mut row.cells {
            while above.get(column).is_some_and(|rows| *rows > 0) {
                column += 1;
            }
            let tall = cell.style.rowspan.unwrap_or(1).min(count - index);
            cell.style.rowspan = (tall > 1).then_some(tall);
            cell.column = column;
            column += cell.span();
            taken.resize(taken.len().max(column), 0);
            for place in &mut taken[cell.column..column] {
                *place = tall.max(*place);
            }
        }
        row.span = taken
            .iter()
            .rposition(|rows| *rows > 0)
            .map_or(0, |i| i + 1);
        for rows in &mut taken {
            *rows = rows.saturating_sub(1);
        }
    }
}

/// Folds rows that a `rowspan` ties together into one row, where the shorter
/// cells stand in stacks beside the taller ones. Stacks do not share row
/// heights, so `data` rows that need several stay apart instead. Every row that
/// comes out can be drawn as one line of boxes.
pub fn stack(rows: Vec<Row>, data: bool) -> Vec<Row> {
    let mut result = Vec::new();
    let mut band: Vec<Row> = Vec::new();
    let mut open = 0;
    for row in rows {
        let tall = row.cells.iter().filter_map(|cell| cell.style.rowspan).max();
        open = open.max(tall.unwrap_or(1));
        band.push(row);
        open -= 1;
        if open == 0 {
            if band.len() == 1 {
                result.append(&mut band);
            } else {
                result.extend(fold(std::mem::take(&mut band), data));
            }
        }
    }
    result.extend(band);
    result
}

/// Cuts rows that hang together into columns: around the cells that are as tall
/// as all of them, or else wherever no cell is in the way.
fn fold(rows: Vec<Row>, data: bool) -> Vec<Row> {
    let count = rows.len();
    let span = rows.iter().map(|row| row.span).max().unwrap_or(0);
    let tall = |cell: &Cell| cell.style.rowspan == Some(count);
    let cells = || rows.iter().flat_map(|row| &row.cells);
    let mut cuts: Vec<usize> = if cells().any(tall) {
        cells()
            .filter(|cell| tall(cell))
            .flat_map(|cell| [cell.column, cell.column + cell.span()])
            .collect()
    } else {
        cells().map(|cell| cell.column).collect()
    };
    let mut crossed = vec![false; span + 1];
    for cell in cells() {
        crossed[cell.column + 1..cell.column + cell.span()].fill(true);
    }
    cuts.retain(|cut| !crossed[*cut]);
    cuts.extend([0, span]);
    cuts.sort_unstable();
    cuts.dedup();
    let stacked = |cut: &&[usize]| {
        let held = |row: &&Row| {
            let mut cells = row.cells.iter();
            cells.any(|cell| (cut[0]..cut[1]).contains(&cell.column))
        };
        rows.iter().filter(held).count() > 1
    };
    if cuts.len() < 3 || data && cuts.windows(2).filter(stacked).count() > 1 {
        return hold(rows, span);
    }
    let mut parts: Vec<Vec<Row>> = cuts.windows(2).map(|_| Vec::new()).collect();
    for (index, row) in rows.into_iter().enumerate() {
        let mut shares: Vec<Vec<Cell>> = cuts.windows(2).map(|_| Vec::new()).collect();
        for mut cell in row.cells {
            let part = cuts.partition_point(|cut| *cut <= cell.column) - 1;
            cell.column -= cuts[part];
            let style = &mut cell.style;
            if !style.filled() {
                style.background = row.style.background;
            }
            style.valign = style.valign.or(row.style.valign);
            style.color = style.color.or(row.style.color);
            style.font_size = style.font_size.or(row.style.font_size);
            shares[part].push(cell);
        }
        for ((part, cells), cut) in parts.iter_mut().zip(shares).zip(cuts.windows(2)) {
            part.push(Row {
                style: Style {
                    // Remembers the row while empty ones are dropped below.
                    start: Some(index),
                    ..Default::default()
                },
                cells,
                span: cut[1] - cut[0],
            });
        }
    }
    let mut cells = Vec::new();
    for (part, cut) in parts.into_iter().zip(cuts.windows(2)) {
        let kept: Vec<usize> = part
            .iter()
            .filter(|row| !row.cells.is_empty())
            .filter_map(|row| row.style.start)
            .collect();
        let mut part: Vec<Row> = part
            .into_iter()
            .filter(|row| !row.cells.is_empty())
            .collect();
        for row in &mut part {
            let index = row.style.start.take().unwrap_or(0);
            for cell in &mut row.cells {
                let end = index + cell.style.rowspan.unwrap_or(1);
                let tall = kept
                    .iter()
                    .filter(|row| (index..end).contains(*row))
                    .count();
                cell.style.rowspan = (tall > 1).then_some(tall);
            }
        }
        let mut part = stack(part, data);
        if part.len() == 1 {
            cells.extend(part.remove(0).cells.into_iter().map(|mut cell| {
                cell.column += cut[0];
                cell
            }));
        } else if !part.is_empty() {
            cells.push(Cell {
                tag: "td",
                style: Style {
                    colspan: Some(cut[1] - cut[0]),
                    ..Default::default()
                },
                children: &[],
                bold: false,
                italic: false,
                blank: part.iter().all(|row| row.visible() == 0),
                column: cut[0],
                rows: part,
            });
        }
    }
    vec![Row {
        style: Style::default(),
        cells,
        span,
    }]
}

/// Keeps rows apart by giving a tall cell to the first of them and an empty
/// cell in its place to the others.
fn hold(rows: Vec<Row>, span: usize) -> Vec<Row> {
    let mut held: Vec<(usize, Option<u32>)> = vec![(0, None); span];
    let mut result = Vec::new();
    for mut row in rows {
        let mut taken = vec![false; span];
        let tall: Vec<_> = row
            .cells
            .iter_mut()
            .map(|cell| {
                let range = cell.column..cell.column + cell.span();
                taken[range.clone()].fill(true);
                let below = cell.style.rowspan.take().unwrap_or(1) - 1;
                (range, (below, cell.style.background))
            })
            .collect();
        for (column, (left, background)) in held.iter_mut().enumerate() {
            if *left > 0 && !taken[column] {
                row.cells.push(Cell::empty(column, 1, *background));
            }
            *left = left.saturating_sub(1);
        }
        for (range, below) in tall {
            held[range].fill(below);
        }
        row.cells.sort_by_key(|cell| cell.column);
        result.push(row);
    }
    result
}

/// Ends every row of a data table at the last of its `span` columns, so a row
/// that leaves out its last cells still lines up with the others. A lone cell
/// keeps the whole width.
pub fn complete(rows: &mut [Row]) {
    let span = rows.iter().map(|row| row.span).max().unwrap_or(0);
    for row in rows {
        if row.span > 1 && row.span < span {
            row.cells.push(Cell::empty(row.span, span - row.span, None));
            row.span = span;
        }
    }
}

/// How the cells of a row share leftover space.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Spread {
    Place(Align),
    Between,
}

/// One line of blocks the sender floated or set inline.
pub struct Line<'a> {
    pub row: Row<'a>,
    /// `None` follows the text alignment.
    pub spread: Option<Spread>,
}

/// How a block stands beside its neighbors, if it does.
fn beside(node: &Node) -> Option<Side> {
    match node {
        Node::Element {
            tag,
            href: None,
            style,
            children,
            ..
        } if matches!(tag.as_str(), "table" | "div" | "center" | "p")
            || heading_size(tag).is_some()
            || tag == "span" && (style.has_width() || contains_block(children)) =>
        {
            style.side
        }
        _ => None,
    }
}

/// Siblings one line search looks at, which bounds the work on hostile mail.
const ABREAST_MAX: usize = 64;

/// Reads the blocks at the start of `nodes` that stand side by side, breaking
/// lines where the next block no longer fits `design`, the width the sender laid
/// them out in. Returns the lines and how many nodes they took, or `None` when
/// every block ends up on its own line.
pub fn abreast<'a>(
    nodes: &'a [Node],
    design: f32,
    size: f32,
    natural: NaturalSize,
) -> Option<(Vec<Line<'a>>, usize)> {
    beside(nodes.first()?)?;
    let mut lines: Vec<(Vec<(Side, Cell)>, f32)> = Vec::new();
    let mut taken = 0;
    for (index, node) in nodes.iter().take(ABREAST_MAX).enumerate() {
        let Node::Element {
            tag,
            children,
            bold,
            italic,
            style,
            ..
        } = node
        else {
            if blank(std::slice::from_ref(node)) {
                continue;
            }
            break;
        };
        let Some(side) = beside(node) else { break };
        taken = index + 1;
        let empty = !style.scenic() && blank(children);
        if empty && !style.has_width() {
            continue;
        }
        let (clear, limit) = (style.clear, style.max_width.unwrap_or(f32::MAX));
        let mut style = style.clone();
        let sent = match (style.width, style.width_percent) {
            (Some(width), _) => Some(width.min(limit)),
            (None, Some(percent)) if design * percent / 100. <= limit => None,
            (None, None) if style.max_width.is_none() => None,
            _ => Some(limit.min(design)),
        };
        let width = sent
            .or(style.width_percent.map(|percent| design * percent / 100.))
            .unwrap_or_else(|| {
                extent(children, size, *bold, natural)
                    .boxed(&style)
                    .max
                    .min(design)
            });
        if sent.is_some() {
            style.width = sent.map(|width| (width - style.inset()).max(1.));
            style.width_percent = None;
        }
        style.max_width = None;
        style.colspan = None;
        style.valign = style.valign.or(Some(VerticalAlign::Top));
        let cell = Cell {
            tag,
            style,
            children,
            bold: *bold,
            italic: *italic,
            blank: empty,
            column: 0,
            rows: vec![],
        };
        // A pixel or two of slack covers borders and rounded percentages.
        match lines.last_mut() {
            Some((line, used)) if !clear && *used + width <= design + 2. => {
                line.push((side, cell));
                *used += width;
            }
            _ => lines.push((vec![(side, cell)], width)),
        }
    }
    lines
        .iter()
        .any(|(line, _)| line.iter().filter(|(_, cell)| !cell.blank).count() > 1)
        .then(|| {
            (
                lines.into_iter().map(|(line, _)| set(line)).collect(),
                taken,
            )
        })
}

/// Puts floated blocks where they end up: left ones first, right ones reversed.
fn set(line: Vec<(Side, Cell)>) -> Line {
    let (mut right, mut left) = (Vec::new(), Vec::new());
    let inline = line.iter().any(|(side, _)| *side == Side::Inline);
    for (side, cell) in line {
        if side == Side::Right && !inline {
            right.push(cell);
        } else {
            left.push(cell);
        }
    }
    let spread = match (inline, left.is_empty(), right.is_empty()) {
        (true, ..) => None,
        (_, true, _) => Some(Spread::Place(Align::Right)),
        (_, _, true) => Some(Spread::Place(Align::Left)),
        _ => Some(Spread::Between),
    };
    left.extend(right.into_iter().rev());
    for (column, cell) in left.iter_mut().enumerate() {
        cell.column = column;
    }
    let margin = |pick: &dyn Fn(&Style) -> Option<f32>| {
        left.iter()
            .fold(None, |most, cell| larger(most, pick(&cell.style)))
    };
    Line {
        row: Row {
            style: Style {
                margin_top: margin(&|style| style.margin_top),
                margin_bottom: margin(&|style| style.margin_bottom),
                ..Default::default()
            },
            span: left.len(),
            cells: left,
        },
        spread,
    }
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

/// Longer words may break in layout text, while a data table keeps words whole
/// up to a long address or order number.
const DATA_WORD: f32 = 260.;

struct Pen<'a> {
    natural: NaturalSize<'a>,
    longest: f32,
    line: f32,
    word: f32,
    extent: Extent,
}

impl Pen<'_> {
    fn advance(&mut self, width: f32) {
        self.word += width;
        self.line += width;
        self.extent.min = self.extent.min.max(self.word.min(self.longest));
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
                    let aside = beside(node).is_some();
                    if tag == "br" {
                        self.finish_line();
                    } else if aside || is_block(tag) {
                        let inner = if is_table_part(tag) {
                            table_extent(tag, children, size, self.natural)
                        } else {
                            extent(children, size, bold, self.natural)
                        }
                        .boxed(style);
                        if aside {
                            self.line += inner.max;
                            self.extent.min = self.extent.min.max(inner.min);
                        } else {
                            self.finish_line();
                            self.extent = self.extent.wider(inner);
                        }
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
    measure(nodes, size, bold, natural, READABLE)
}

fn measure(nodes: &[Node], size: f32, bold: bool, natural: NaturalSize, longest: f32) -> Extent {
    let mut pen = Pen {
        natural,
        longest,
        line: 0.,
        word: 0.,
        extent: Extent::default(),
    };
    pen.visit(nodes, size, bold);
    pen.finish_line();
    pen.extent
}

fn table_extent(tag: &str, nodes: &[Node], size: f32, natural: NaturalSize) -> Extent {
    rows_extent(&stack(rows(tag, nodes), false), size, natural)
}

fn rows_extent(rows: &[Row], size: f32, natural: NaturalSize) -> Extent {
    rows.iter()
        .map(|row| {
            row.cells.iter().fold(Extent::default(), |sum, cell| {
                let cell = if cell.rows.is_empty() {
                    cell_extent(cell, size, natural, READABLE)
                } else {
                    rows_extent(&cell.rows, size, natural)
                };
                Extent {
                    min: sum.min + cell.min,
                    max: sum.max + cell.max,
                }
            })
        })
        .fold(Extent::default(), Extent::wider)
}

fn cell_extent(cell: &Cell, size: f32, natural: NaturalSize, longest: f32) -> Extent {
    let size = cell.style.font_size.unwrap_or(size);
    let inner = if is_table_part(cell.tag) {
        table_extent(cell.tag, cell.children, size, natural)
    } else {
        measure(cell.children, size, cell.bold, natural, longest)
    };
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

    /// The sender's width in pixels at the full measure.
    fn sized(&self) -> f32 {
        let share = |percent| MEASURE * percent / 100.;
        self.px.or(self.percent.map(share)).unwrap_or(0.)
    }

    fn include(&mut self, other: Self) {
        *self = Self {
            px: larger(self.px, other.px),
            percent: larger(self.percent, other.percent),
            min: self.min.max(other.min),
            max: self.max.max(other.max),
            empty: self.empty && other.empty,
        };
    }

    fn icon(&self) -> bool {
        self.px.is_some_and(|px| px.max(self.min) <= ICON)
            || self.open() && self.max <= ICON && self.max - self.min < 1.
    }
}

/// Collects the columns `rows` share. An empty column becomes a gutter when it
/// has a width and disappears otherwise. `data` keeps longer words whole.
pub fn columns(rows: &[&Row], size: f32, natural: NaturalSize, data: bool) -> Vec<Column> {
    let count = rows.iter().map(|row| row.span).max().unwrap_or(0);
    let mut columns = vec![
        Column {
            empty: true,
            ..Default::default()
        };
        count
    ];
    let mut seen = vec![false; count];
    let mut spanning = Vec::new();
    for cell in rows.iter().flat_map(|row| &row.cells) {
        let range = cell.column..cell.column + cell.span();
        if !cell.rows.is_empty() {
            let inner = self::columns(&cell.rows.iter().collect::<Vec<_>>(), size, natural, data);
            for (column, inner) in columns[cell.column..].iter_mut().zip(inner) {
                column.include(inner);
            }
            seen[range].fill(true);
            continue;
        }
        let extent = if cell.blank {
            Extent::default()
        } else {
            let longest = if data { DATA_WORD } else { READABLE };
            cell_extent(cell, size, natural, longest)
        };
        if cell.span() > 1 {
            if !cell.blank {
                spanning.push((range, cell, extent));
            }
        } else {
            seen[cell.column] = true;
            columns[cell.column].include(Column {
                px: cell.style.width.map(|width| width + cell.style.inset()),
                percent: cell.style.width_percent,
                min: extent.min,
                max: extent.max,
                empty: cell.blank,
            });
        }
    }
    spanning.sort_by_key(|(range, ..)| range.len());
    // Blank columns that only carry the width of a cell above them are not
    // gutters, so they keep it.
    let blank: Vec<bool> = columns.iter().map(|column| column.empty).collect();
    for (range, ..) in &spanning {
        if !blank[range.clone()].contains(&false) {
            for column in &mut columns[range.clone()] {
                column.empty = column.open();
            }
        }
    }
    for column in columns.iter_mut().filter(|c| c.empty && !c.open()) {
        column.px = Some(gutter(column.px, column.percent));
        column.percent = None;
    }
    for (range, cell, extent) in spanning {
        spread_span(&mut columns[range.clone()], &seen[range], cell, extent);
    }
    for column in columns.iter_mut().filter(|c| c.empty && c.open()) {
        column.px = Some(0.);
    }
    columns
}

/// Gives the columns under a spanning cell what the cell still needs. Columns
/// that no single cell uses take it all, so they do not vanish. Otherwise the
/// flexible columns grow, and gutters and icons stay as they are. When nothing
/// can grow, the empty columns without a width take it. Room to spare in sized
/// columns holds the longest word first.
fn spread_span(columns: &mut [Column], seen: &[bool], cell: &Cell, extent: Extent) {
    let missing = |pick: &dyn Fn(&Column) -> f32, columns: &[Column], whole: f32| {
        (whole - columns.iter().map(pick).sum::<f32>()).max(0.)
    };
    let mut min = missing(&|column| column.min, columns, extent.min);
    let unused = seen.contains(&false);
    let spare = |column: &Column| {
        let width = if column.empty { 0. } else { column.sized() };
        (width - column.min).max(0.)
    };
    let room: f32 = columns.iter().map(spare).sum();
    if room > 0. {
        let grows = unused || columns.iter().any(Column::open);
        let held = if grows { min.min(room) } else { min };
        for column in columns.iter_mut() {
            column.min += held * spare(column) / room;
        }
        min -= held;
    }
    let max = missing(
        &|column| column.px.unwrap_or(column.max),
        columns,
        extent.max,
    );
    let open = |column: &Column| !column.empty && column.open();
    if !unused && columns.iter().any(open) {
        // Short labels look like icons, so they only grow when nothing else can.
        let roomy = columns.iter().any(|column| open(column) && !column.icon());
        let takes = |column: &Column| open(column) && !(roomy && column.icon());
        // A column that is still zero wide can grow too.
        let weight = |column: &Column| column.max.max(1.);
        let total: f32 = columns.iter().filter(|c| takes(c)).map(weight).sum();
        for column in columns.iter_mut().filter(|column| takes(column)) {
            let share = weight(column) / total;
            column.min += min * share;
            column.max += max * share;
        }
        return;
    }
    let takes: Vec<bool> = columns
        .iter()
        .zip(seen)
        .map(|(column, seen)| if unused { !seen } else { column.open() })
        .collect();
    let share = 1. / takes.iter().filter(|takes| **takes).count().max(1) as f32;
    let width = cell.style.width.map(|width| width + cell.style.inset());
    let px = width.map(|px| missing(&|column| column.px.unwrap_or(column.max), columns, px));
    let claimed = |column: &Column| column.sized() / MEASURE * 100.;
    let percent = cell
        .style
        .width_percent
        .map(|percent| missing(&claimed, columns, percent));
    for (column, _) in columns.iter_mut().zip(takes).filter(|(_, takes)| *takes) {
        *column = Column {
            px: px
                .map(|px| column.px.unwrap_or(column.max) + px * share)
                .or(column.px),
            percent: percent
                .map(|percent| column.percent.unwrap_or(0.) + percent * share)
                .or(column.percent),
            min: column.min + min * share,
            max: column.max + max * share,
            empty: false,
        };
    }
}

/// The narrowest a table can be before words in it break.
pub fn floor(columns: &[Column]) -> f32 {
    columns
        .iter()
        .map(|column| {
            if column.empty {
                column.px.unwrap_or(0.)
            } else {
                column.min
            }
        })
        .sum()
}

/// Width kept for an empty cell that only spaces its neighbors.
pub fn gutter(px: Option<f32>, percent: Option<f32>) -> f32 {
    px.or_else(|| percent.map(|percent| MEASURE * percent / 100.))
        .unwrap_or(0.)
        .min(GUTTER_MAX)
}

/// Splits `available` between columns the way a browser lays out a table:
/// sender widths first, then unsized columns by content. Icon columns keep
/// their size. Everything else shrinks in proportion, but not below its longest
/// word while all of those fit. The result never exceeds `available`. `fill`
/// spreads what is left over.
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
    let least = |column: &Column| column.min;
    let firm = |column: &Column| !column.open() && !column.icon();
    let floor = sum(&least, &Column::open);
    let wanted = sum(&|column| column.max, &Column::open);
    let icons = sum(&claim, &|column| !column.open() && column.icon());
    let room = (available - icons).max(0.);
    let tight = (room / (floor + sum(&least, &firm)).max(1.)).min(1.);
    // Each round stops the columns that reached their longest word, which
    // leaves less for the others.
    let mut scale = 1_f32;
    for _ in columns {
        let stops = |column: &Column| claim(column) * scale < column.min;
        let held = sum(&least, &|column| firm(column) && stops(column));
        let loose = sum(&claim, &|column| firm(column) && !stops(column));
        let next = (room - floor - held).max(0.) / loose.max(1.);
        if next >= scale {
            break;
        }
        scale = next;
    }
    let shrunk = |column: &Column| (claim(column) * scale).max(column.min) * tight;
    let rest = (room - sum(&shrunk, &firm)).max(0.);
    let mut widths: Vec<f32> = columns
        .iter()
        .map(|column| {
            if firm(column) {
                shrunk(column)
            } else if !column.open() {
                claim(column)
            } else if wanted <= rest {
                column.max
            } else if floor >= rest {
                column.min * tight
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
    pub max: Option<f32>,
}

impl Track {
    /// One track for a cell that covers several columns. It narrows as much as
    /// those columns do together, so the cell keeps lining up with them.
    pub fn join(tracks: &[Track]) -> Track {
        let sum = |pick: fn(&Track) -> f32| tracks.iter().map(pick).sum::<f32>();
        let basis = sum(|track| track.basis);
        let give = sum(|track| track.basis * track.shrink);
        Track {
            width: sum(|track| track.width),
            narrow: sum(|track| track.narrow),
            basis,
            grow: sum(|track| track.grow),
            // Flexbox leaves an overflow when a row's factors add up to less
            // than one. Only their ratio counts, so scale them all up.
            shrink: 100. * give / basis.max(1.),
            min: sum(|track| track.min),
            max: tracks.iter().map(|track| track.max).sum(),
        }
    }
}

/// How small a wrapping column gets, compared to the sender's width, before it
/// moves to the next line.
const SQUEEZE: f32 = 0.8;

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
    let scale = if wrap {
        let scale = sized()
            .filter(|(_, width)| *width > 0.)
            .map(|(column, width)| readable((column, width)) / width)
            .fold(0., f32::max);
        if fill {
            scale.min(0.98)
        } else {
            scale.clamp(SQUEEZE, 1.)
        }
    } else {
        1.
    };
    let tracks = sized()
        .zip(solve_columns(columns, narrow, fill))
        .map(|((column, width), shrunk)| Track {
            width,
            narrow: if wrap { narrow.min(width) } else { shrunk },
            basis: width * scale,
            grow: if (fill || wrap) && !column.icon() {
                width
            } else {
                0.
            },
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
            max: (wrap && !fill).then_some(width),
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
/// The WCAG ratio for large text, for text on a picture of mixed colors.
const PICTURE_CONTRAST: f64 = 3.;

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

    /// Like `text`, on a picture whose average color is `average`. Senders pick
    /// a color for the picture, so theirs only gives way when it would vanish.
    pub fn text_on_picture(&self, sender: Option<u32>, default: u32, average: u32) -> u32 {
        sender
            .filter(|color| contrast_ratio_u32(*color, average) >= PICTURE_CONTRAST)
            .unwrap_or_else(|| self.text(sender, default, average))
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
    fn a_spanning_cell_narrows_like_the_columns_under_it() {
        let track = |basis, shrink| Track {
            width: basis,
            basis,
            shrink,
            ..Default::default()
        };
        let columns = [track(150., 1.), track(300., 1.), track(50., 0.)];
        let narrowed = |tracks: &[Track], missing: f32| -> Vec<f32> {
            let give: f32 = tracks.iter().map(|track| track.basis * track.shrink).sum();
            tracks
                .iter()
                .map(|track| track.basis - missing * track.basis * track.shrink / give)
                .collect()
        };
        let apart = narrowed(&columns, 90.);
        let first = Track::join(&columns[..1]);
        let joined = Track::join(&columns[1..]);
        assert!(first.shrink >= 1. && joined.shrink >= 1.);
        let beside = narrowed(&[first, joined], 90.);
        assert!((beside[0] - apart[0]).abs() < 0.01, "{apart:?} {beside:?}");
        assert_eq!(Track::join(&columns[2..]).shrink, 0.);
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
        let columns = columns(&rows.iter().collect::<Vec<_>>(), 15., NO_IMAGES, false);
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

    fn cells(row: &[(&str, serde_json::Value)]) -> serde_json::Value {
        let cells = row
            .iter()
            .map(|(label, style)| element("td", style.clone(), vec![text(label)]))
            .collect();
        element("tr", serde_json::json!({}), cells)
    }

    /// Writes rows as `label@column`, with stacks in brackets.
    fn outline(rows: &[Row]) -> String {
        rows.iter()
            .map(|row| {
                row.cells
                    .iter()
                    .map(|cell| match cell.children {
                        [Node::Text { text }] => format!("{text}@{}", cell.column),
                        _ => format!("[{}]@{}", outline(&cell.rows), cell.column),
                    })
                    .collect::<Vec<_>>()
                    .join(" ")
            })
            .collect::<Vec<_>>()
            .join(" / ")
    }

    #[test]
    fn row_spans_place_later_cells_and_fold_into_stacks() {
        let plain = || serde_json::json!({});
        let tall = |rows: usize| serde_json::json!({"rowspan":rows});
        let drawn = |tree: serde_json::Value, data| {
            let tree = nodes(tree);
            outline(&stack(rows("table", &tree), data))
        };
        let folded = |tree| drawn(tree, false);
        assert_eq!(
            folded(serde_json::json!([
                cells(&[
                    ("Region", plain()),
                    ("Quarter", plain()),
                    ("Sales", plain())
                ]),
                cells(&[("North", tall(2)), ("Q1", plain()), ("10", plain())]),
                cells(&[("Q2", plain()), ("20", plain())]),
                cells(&[("South", plain()), ("Q1", plain()), ("30", plain())]),
            ])),
            "Region@0 Quarter@1 Sales@2 / North@0 [Q1@0 10@1 / Q2@0 20@1]@1 / South@0 Q1@1 30@2"
        );
        // A picture between two texts, and a span past the last row.
        let between = serde_json::json!([
            cells(&[("a", plain()), ("photo", tall(9)), ("b", plain())]),
            cells(&[("c", plain()), ("d", plain())]),
        ]);
        assert_eq!(
            folded(between.clone()),
            "[a@0 / c@0]@0 photo@1 [b@0 / d@0]@2"
        );
        // Values of one record stay on one line in a data table.
        assert_eq!(drawn(between, true), "a@0 photo@1 b@2 / c@0 []@1 d@2");
        // Rows with nothing of their own do not leave a stack behind.
        assert_eq!(
            folded(serde_json::json!([
                cells(&[("photo", tall(2)), ("text", plain())]),
                cells(&[]),
            ])),
            "photo@0 text@1"
        );
        // Staggered spans split into columns; interlocked ones fall back to rows.
        assert_eq!(
            folded(serde_json::json!([
                cells(&[("a", tall(2)), ("b", plain())]),
                cells(&[("c", tall(2))]),
                cells(&[("d", plain())]),
            ])),
            "[a@0 / d@0]@0 [b@0 / c@0]@1"
        );
        let wide = || serde_json::json!({"colspan":2});
        let ring = folded(serde_json::json!([
            cells(&[("a", wide()), ("b", tall(2))]),
            cells(&[("c", tall(2)), ("d", plain())]),
            cells(&[("e", wide())]),
        ]));
        assert_eq!(ring, "a@0 b@2 / c@0 d@1 []@2 / []@0 e@1");
        for label in ["a", "b", "c", "d", "e"] {
            assert_eq!(ring.matches(&format!("{label}@")).count(), 1);
        }
    }

    #[test]
    fn any_mix_of_spans_keeps_every_cell_inside_the_table() {
        let mut seed = 7_u32;
        let mut pick = |most: u32| {
            seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            (seed >> 16) % most
        };
        for _ in 0..3000 {
            let mut count = 0;
            let table: Vec<_> = (0..1 + pick(5))
                .map(|_| {
                    let row: Vec<_> = (0..pick(5))
                        .map(|_| {
                            count += 1;
                            let (wide, tall) = (1 + pick(3), 1 + pick(4));
                            let style = serde_json::json!({"colspan":wide,"rowspan":tall});
                            element("td", style, vec![text(&format!("<{count}>"))])
                        })
                        .collect();
                    element("tr", serde_json::json!({}), row)
                })
                .collect();
            let tree = nodes(serde_json::json!(table));
            for data in [false, true] {
                let mut rows = rows("table", &tree);
                if data {
                    complete(&mut rows);
                }
                let rows = stack(rows, data);
                for row in &rows {
                    columns(&[row], 15., NO_IMAGES, data);
                }
                let outline = outline(&rows);
                for label in 1..=count {
                    let label = format!("<{label}>@");
                    assert_eq!(outline.matches(&label).count(), 1, "{label} {outline}");
                }
            }
        }
    }

    #[test]
    fn data_rows_that_leave_out_cells_stay_in_the_grid() {
        let plain = || serde_json::json!({});
        let tree = nodes(serde_json::json!([
            cells(&[("a", plain()), ("b", plain()), ("c", plain())]),
            cells(&[("d", plain()), ("e", plain())]),
            cells(&[("title", plain())]),
        ]));
        let mut rows = rows("table", &tree);
        complete(&mut rows);
        assert_eq!(outline(&rows), "a@0 b@1 c@2 / d@0 e@1 []@2 / title@0");
        assert_eq!([rows[0].span, rows[1].span, rows[2].span], [3, 3, 1]);
    }

    #[test]
    fn stacked_rows_share_the_table_columns() {
        let sized = |width: usize| serde_json::json!({"width":width});
        let tree = nodes(serde_json::json!([
            cells(&[
                ("North", serde_json::json!({"rowspan":2,"width":100})),
                ("Q1", sized(80)),
                ("10", sized(60)),
            ]),
            cells(&[("Q2", sized(90)), ("20", sized(60))]),
        ]));
        let rows = stack(rows("table", &tree), false);
        assert_eq!(rows.len(), 1);
        assert!(rows[0].parted());
        let columns = columns(&[&rows[0]], 15., NO_IMAGES, false);
        let widths: Vec<_> = columns.iter().map(|column| column.px).collect();
        assert_eq!(widths, [Some(100.), Some(90.), Some(60.)]);
    }

    #[test]
    fn floated_and_inline_blocks_form_lines_while_they_fit() {
        let block =
            |label: &str, style: serde_json::Value| element("div", style, vec![text(label)]);
        let lines = |tree: &[Node], design| {
            abreast(tree, design, 15., NO_IMAGES).map(|(lines, taken)| {
                let lines: Vec<_> = lines
                    .iter()
                    .map(|line| (outline(std::slice::from_ref(&line.row)), line.spread))
                    .collect();
                (lines, taken)
            })
        };
        let inline = |width: usize| serde_json::json!({"side":"inline","width":width});
        let four = nodes(serde_json::json!([
            block("a", inline(300)),
            text("\n  "),
            block("b", inline(300)),
            block("c", inline(300)),
            block("d", inline(300)),
            block("after", serde_json::json!({})),
        ]));
        assert_eq!(
            lines(&four, 620.),
            Some((vec![("a@0 b@1".into(), None), ("c@0 d@1".into(), None)], 5))
        );
        // One per line is ordinary stacking.
        assert!(lines(&four, 400.).is_none());
        assert!(lines(&four[5..], 620.).is_none());
        // Fluid columns: full width up to a maximum, wider than the measure.
        let fluid = serde_json::json!({"side":"inline","widthPercent":100,"maxWidth":320});
        let pair = nodes(serde_json::json!([
            block("a", fluid.clone()),
            block("b", fluid)
        ]));
        assert!(lines(&pair, 620.).is_none());
        assert!(lines(&pair, 640.).is_some());
        let (found, _) = abreast(&pair, 640., 15., NO_IMAGES).unwrap();
        let shared = columns(&[&found[0].row], 15., NO_IMAGES, false);
        let widths = solve_columns(&shared, 620., false);
        assert!((widths[0] - 310.).abs() < 0.1 && (widths[1] - 310.).abs() < 0.1);

        let float = |side: &str| serde_json::json!({"side":side,"widthPercent":30});
        let mixed = nodes(serde_json::json!([
            block("end", float("right")),
            block("a", float("left")),
            block("before", float("right")),
        ]));
        assert_eq!(
            lines(&mixed, 620.),
            Some((
                vec![("a@0 before@1 end@2".into(), Some(Spread::Between))],
                3
            ))
        );
        let tables = nodes(serde_json::json!([
            element(
                "table",
                serde_json::json!({"side":"left","width":290}),
                vec![cells(&[("a", serde_json::json!({}))])]
            ),
            element(
                "table",
                serde_json::json!({"side":"left","width":290}),
                vec![cells(&[("b", serde_json::json!({}))])]
            ),
        ]));
        let (found, taken) = abreast(&tables, 600., 15., NO_IMAGES).unwrap();
        assert_eq!((found.len(), taken), (1, 2));
        assert_eq!(found[0].row.cells[0].tag, "table");
        assert_eq!(found[0].spread, Some(Spread::Place(Align::Left)));
        let cleared = serde_json::json!({"side":"left","widthPercent":30,"clear":true});
        let steps = nodes(serde_json::json!([
            block("a", float("left")),
            block("b", float("left")),
            block("c", cleared),
        ]));
        let left = Some(Spread::Place(Align::Left));
        assert_eq!(
            lines(&steps, 620.),
            Some((vec![("a@0 b@1".into(), left), ("c@0".into(), left)], 3))
        );
        // An inline link is text, not a column.
        let links = nodes(serde_json::json!([
            {"kind":"element","tag":"a","href":"https://example.com","style":{"side":"inline"},"children":[text("One")]},
            {"kind":"element","tag":"a","href":"https://example.com","style":{"side":"inline"},"children":[text("Two")]},
        ]));
        assert!(lines(&links, 620.).is_none());
        // Two columns stay side by side at 620px and stack at 300px.
        let shared = [
            Column {
                px: Some(290.),
                min: 60.,
                max: 400.,
                ..Default::default()
            },
            Column {
                px: Some(290.),
                min: 60.,
                max: 400.,
                ..Default::default()
            },
        ];
        let (tracks, wrap) = arrange(&shared, 620., 300., false, true);
        assert!(wrap);
        for track in tracks {
            // Both still share a line in a slightly narrower pane, and stack
            // at the sender's width below that.
            assert_eq!((track.basis, track.max), (290. * SQUEEZE, Some(290.)));
            assert!(track.grow > 0.);
        }
    }

    #[test]
    fn wide_data_tables_keep_words_whole() {
        let word = "Reference-number-2024";
        let labels = ["Order", word, "Quantity", "Delivery", "Amount"];
        let cell = |label: &&str| {
            let style = serde_json::json!({"padding":[6,3,6,3]});
            element("td", style, vec![text(label)])
        };
        let row = || {
            element(
                "tr",
                serde_json::json!({}),
                labels.iter().map(cell).collect(),
            )
        };
        let grid = nodes(serde_json::json!([row(), row()]));
        let rows = rows("table", &grid);
        let rows: Vec<&Row> = rows.iter().collect();
        let columns = columns(&rows, 14., NO_IMAGES, true);
        for (column, label) in columns.iter().zip(labels) {
            assert!(column.min >= text_width(label, 14., false) + 5.9, "{label}");
        }
        let floor = floor(&columns);
        assert!(floor > NARROWEST && floor < MEASURE);
        // At its floor every column keeps the width of its longest word.
        let (tracks, wrap) = arrange(&columns, MEASURE, floor, true, false);
        assert!(!wrap);
        for (track, column) in tracks.iter().zip(&columns) {
            assert!(track.narrow >= column.min - 0.1 && track.min >= column.min - 0.1);
        }
    }

    #[test]
    fn background_images_load_like_images_and_fall_back_to_color() {
        let tree = nodes(serde_json::json!([
            element("div", serde_json::json!({
                "background":0x112233,
                "height":240,
                "backgroundImage":{"source":"https://images.example.org/hero","fit":"cover"}
            }), vec![]),
            {"kind":"image","source":"https://images.example.org/hero","alt":"","tiny":false},
        ]));
        assert!(!blank(&tree[..1]));
        let Node::Element { style, .. } = &tree[0] else {
            panic!()
        };
        assert!(style.painted() && style.scenic() && style.stage());
        let reader = Reader {
            subject: String::new(),
            sender: String::new(),
            address: String::new(),
            text: String::new(),
            nodes: tree,
            images: vec![],
        };
        assert_eq!(reader.image_sources(), ["https://images.example.org/hero"]);
        // Hidden images leave no backdrop, so only the color and gap remain.
        let hidden = nodes(serde_json::json!([element(
            "div",
            serde_json::json!({"background":0x112233,"height":240}),
            vec![]
        )]));
        assert!(blank(&hidden));
    }

    #[test]
    fn background_tiles_follow_size_position_and_repeat() {
        let drop = |json| serde_json::from_value::<Backdrop>(json).unwrap();
        let once = |json| {
            let tiles = drop(json).tiles((200., 100.), (400., 400.));
            assert_eq!(tiles.len(), 1);
            tiles[0]
        };
        assert_eq!(
            once(serde_json::json!({"fit":"cover","position":[50,50],"repeat":"none"})),
            [-200., 0., 800., 400.]
        );
        assert_eq!(
            once(serde_json::json!({"fit":"contain","position":[50,100],"repeat":"none"})),
            [0., 200., 400., 200.]
        );
        assert_eq!(
            once(
                serde_json::json!({"widthPercent":50,"position":[100,0],"offset":[0,10],"repeat":"none"})
            ),
            [200., 10., 200., 100.]
        );
        assert_eq!(
            drop(serde_json::json!({}))
                .tiles((200., 100.), (400., 400.))
                .len(),
            8
        );
        let row = drop(serde_json::json!({"repeat":"x","offset":[10,0]}))
            .tiles((200., 100.), (400., 400.));
        assert_eq!(
            row.iter().map(|tile| tile[0]).collect::<Vec<_>>(),
            [-190., 10., 210.]
        );
        assert!(row.iter().all(|tile| tile[1] == 0.));
        // Nothing to draw, or far too much of it.
        assert!(
            drop(serde_json::json!({}))
                .tiles((3., 3.), (600., 600.))
                .is_empty()
        );
        assert!(
            drop(serde_json::json!({"fit":"cover"}))
                .tiles((200., 100.), (0., 400.))
                .is_empty()
        );
    }

    #[test]
    fn text_on_a_picture_is_checked_against_its_average() {
        let photo: Vec<u8> = [[200, 80, 20, 255], [160, 60, 10, 255]].concat();
        assert_eq!(average_color(&photo, 0xffffff), 0x0f46b4);
        assert_eq!(average_color(&[0, 0, 0, 0], 0xf0e0d0), 0xf0e0d0);
        assert_eq!(average_color(&[], 0x123456), 0x123456);
        let tones = Tones {
            paper: 0xffffff,
            ink: 0x2c2c2a,
        };
        // White on a mid-tone picture stays; white on a pale one does not.
        assert_eq!(
            tones.text_on_picture(Some(0xffffff), tones.ink, 0x4a86e8),
            0xffffff
        );
        assert_eq!(
            tones.text_on_picture(Some(0xffffff), tones.ink, 0xf0e0d0),
            tones.ink
        );
        assert_eq!(tones.text_on_picture(None, tones.ink, 0x101010), 0xffffff);
    }

    #[test]
    fn columns_only_merged_cells_use_keep_their_width() {
        let wide = || serde_json::json!({"colspan":2});
        let plain = || serde_json::json!({});
        let solved = |tree: serde_json::Value, fill| {
            let tree = nodes(tree);
            let rows = rows("table", &tree);
            let columns = columns(&rows.iter().collect::<Vec<_>>(), 15., NO_IMAGES, false);
            (solve_columns(&columns, 620., fill), columns)
        };
        // "Description" always spans two columns, and only "Amount" is single.
        let (widths, columns) = solved(
            serde_json::json!([
                cells(&[("Description", wide()), ("Amount", plain())]),
                cells(&[
                    ("A longer description of the item", wide()),
                    ("$5", plain())
                ]),
            ]),
            false,
        );
        assert!(columns.iter().all(|column| !column.empty));
        let text = text_width("A longer description of the item", 15., false);
        assert!(
            (widths[0] + widths[1] - text).abs() < text * 0.06,
            "{widths:?}"
        );
        assert!(widths[2] >= text_width("Amount", 15., false) - 1.);
        // A sender width on the merged cell is shared by its columns.
        let sized = serde_json::json!({"colspan":2,"width":400});
        let (widths, _) = solved(
            serde_json::json!([cells(&[("Item", sized), ("Amount", plain())])]),
            false,
        );
        assert_eq!(widths[..2], [200., 200.]);
        // A heading over an icon and its text widens the text, not the icon.
        let (widths, _) = solved(
            serde_json::json!([
                cells(&[("A heading above both of them", wide())]),
                cells(&[("i", serde_json::json!({"width":24})), ("Text", plain())]),
            ]),
            false,
        );
        assert_eq!(widths[0], 24.);
        assert!(widths[0] + widths[1] >= text_width("A heading above both", 15., false));
        // A gutter under a heading stays a gutter.
        let (_, columns) = solved(
            serde_json::json!([
                cells(&[("Heading", serde_json::json!({"colspan":3}))]),
                cells(&[
                    ("a", plain()),
                    ("\u{a0}", serde_json::json!({"width":20})),
                    ("b", plain())
                ]),
            ]),
            true,
        );
        assert_eq!((columns[1].px, columns[1].empty), (Some(20.), true));
    }

    #[test]
    fn no_column_shrinks_below_its_longest_word_while_there_is_room() {
        let column = |px: Option<f32>, percent: Option<f32>, min: f32, max: f32| Column {
            px,
            percent,
            min,
            max,
            empty: false,
        };
        let kinds = [
            column(None, None, 80., 400.),
            column(None, None, 120., 120.),
            column(Some(900.), None, 60., 200.),
            column(Some(300.), None, 200., 260.),
            column(None, Some(90.), 150., 300.),
            column(Some(24.), None, 24., 24.),
        ];
        for picked in 1..1_usize << kinds.len() {
            let columns: Vec<Column> = (0..kinds.len())
                .filter(|index| picked >> index & 1 == 1)
                .map(|index| kinds[index])
                .collect();
            let floor = floor(&columns);
            for available in [floor * 0.5, floor, floor + 1., floor * 1.3, 620., 2000.] {
                for fill in [false, true] {
                    let widths = solve_columns(&columns, available, fill);
                    let context = format!("{available} {fill} {columns:?} {widths:?}");
                    assert!(widths.iter().sum::<f32>() <= available + 0.1, "{context}");
                    if available >= floor {
                        for (column, width) in columns.iter().zip(&widths) {
                            assert!(*width >= column.min - 0.1, "{context}");
                        }
                    }
                }
            }
        }
        // The word over the first two columns fits, so the third gives way.
        let plain = || serde_json::json!({});
        let word = "W".repeat(17);
        let tree = nodes(serde_json::json!([
            cells(&[
                ("A", serde_json::json!({"width":300})),
                ("a long phrase made of short words that wraps well", plain()),
                ("C", serde_json::json!({"width":900}))
            ]),
            cells(&[
                (word.as_str(), serde_json::json!({"colspan":2})),
                ("C", plain())
            ]),
        ]));
        let rows = rows("table", &tree);
        let columns = columns(&rows.iter().collect::<Vec<_>>(), 15., NO_IMAGES, true);
        let widths = solve_columns(&columns, 620., true);
        assert!(
            widths[0] + widths[1] >= text_width(&word, 15., false) - 1.,
            "{widths:?}"
        );
    }

    #[test]
    fn a_table_keeps_the_longest_merged_word_in_any_row_order() {
        let word = |length: usize| "w".repeat(length);
        // The columns below are blank, hold short text, or stretch.
        for (first, second) in [("", ""), ("a", "b"), ("", "b")] {
            for sized in [true, false] {
                let floor_of = |order: [usize; 3]| {
                    let merged = |length| {
                        let wide = serde_json::json!({"colspan":2});
                        cells(&[(word(length).as_str(), wide), ("$5", serde_json::json!({}))])
                    };
                    let last = if sized {
                        serde_json::json!({"width":60})
                    } else {
                        serde_json::json!({})
                    };
                    let tree = [
                        merged(4),
                        merged(18),
                        cells(&[
                            (first, serde_json::json!({"width":90})),
                            (second, last),
                            ("$5", serde_json::json!({})),
                        ]),
                    ];
                    let tree = nodes(order.map(|index| tree[index].clone()).to_vec().into());
                    let rows = rows("table", &tree);
                    floor(&columns(
                        &rows.iter().collect::<Vec<_>>(),
                        15.,
                        NO_IMAGES,
                        true,
                    ))
                };
                let least = text_width(&word(18), 15., false) + text_width("$5", 15., false);
                let floors = [[0, 1, 2], [1, 0, 2], [2, 1, 0], [2, 0, 1]].map(floor_of);
                for floor in floors {
                    let context = format!("{first:?} {second:?} {sized} {floors:?} {least}");
                    assert!((floor - floors[0]).abs() < 0.1, "{context}");
                    assert!(floor >= least - 1. && floor < least + 40., "{context}");
                }
            }
        }
    }

    #[test]
    fn a_merged_cell_keeps_its_width_over_empty_columns() {
        let plain = || serde_json::json!({});
        let widths = |tree: serde_json::Value| {
            let tree = nodes(tree);
            let mut rows = rows("table", &tree);
            complete(&mut rows);
            let rows = stack(rows, true);
            let columns = columns(&rows.iter().collect::<Vec<_>>(), 15., NO_IMAGES, true);
            solve_columns(&columns, 620., false)
        };
        let sum = |widths: &[f32]| widths.iter().sum::<f32>();
        // Labels on both sides of a cell that is two columns wide and two rows tall.
        let sized = serde_json::json!({"colspan":2,"rowspan":2,"width":180});
        let beside = widths(serde_json::json!([
            cells(&[("Plan", plain()), ("Shared", sized), ("$5", plain())]),
            cells(&[("Seats", plain()), ("$9", plain())]),
        ]));
        assert_eq!(sum(&beside[1..3]), 180., "{beside:?}");
        // The sender can leave the cells below it empty instead.
        let text = "Included with every plan";
        let above = widths(serde_json::json!([
            cells(&[
                ("Plan", plain()),
                (text, serde_json::json!({"colspan":2})),
                ("$5", plain())
            ]),
            cells(&[
                ("Seats", plain()),
                ("", plain()),
                ("", plain()),
                ("$9", plain())
            ]),
        ]));
        assert!(
            sum(&above[1..3]) >= text_width(text, 15., false) - 1.,
            "{above:?}"
        );
        // A share of the table counts the fixed column the cell already covers.
        let half = serde_json::json!({"colspan":2,"widthPercent":50});
        let note = "A note that needs the rest of the table for its words";
        let shared = widths(serde_json::json!([
            cells(&[("Plan", half), (note, plain())]),
            cells(&[
                ("Team", serde_json::json!({"width":310})),
                ("", plain()),
                (note, plain())
            ]),
        ]));
        assert_eq!(shared[..2], [310., 0.], "{shared:?}");
        // Blank columns under a heading keep their width, however wide.
        let heading = |style| cells(&[("Plan details by region", style), ("Total", plain())]);
        let wide = || serde_json::json!({"width":310});
        let blank = |second| cells(&[("", wide()), ("", second), ("$5", plain())]);
        let half = serde_json::json!({"colspan":2,"widthPercent":50});
        let over = widths(serde_json::json!([heading(half), blank(plain())]));
        assert_eq!(sum(&over[..2]), 310., "{over:?}");
        let over = serde_json::json!({"colspan":2});
        let over = widths(serde_json::json!([
            heading(over),
            blank(serde_json::json!({"width":60}))
        ]));
        assert_eq!(over[..2], [310., 60.], "{over:?}");
        // Beside text they are gutters, and only their narrow width counts.
        let half = serde_json::json!({"colspan":3,"widthPercent":50});
        let beside = widths(serde_json::json!([
            cells(&[("Plan details by region", half), ("Total", plain())]),
            cells(&[
                ("", wide()),
                ("Team", serde_json::json!({"width":60})),
                ("", plain()),
                ("$5", plain())
            ]),
        ]));
        assert!((sum(&beside[..3]) - 310.).abs() < 0.1, "{beside:?}");
        // A row that ends one column early does not take that column away.
        let fixed = serde_json::json!({"width":60});
        let short = widths(serde_json::json!([
            cells(&[("Plan", plain()), (text, serde_json::json!({"colspan":2}))]),
            cells(&[("Seats", plain()), ("9", fixed)]),
        ]));
        assert_eq!(short[1], 60.);
        assert!(
            sum(&short[1..3]) >= text_width(text, 15., false) - 1.,
            "{short:?}"
        );
    }
}
