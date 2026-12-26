use std::collections::{BTreeMap, HashSet};
use std::rc::Rc;
use std::sync::LazyLock;

use html5gum::{DefaultEmitter, Token, Tokenizer};
use regex::Regex;
use serde_json::{Value, json};
use url::Url;

use crate::native_privacy::{
    MASK, js_whitespace, recipient_entries, redact, redact_parts, unquote,
};

mod sheet;

enum Node {
    Text(String),
    Element(Element),
}

struct Element {
    name: String,
    tag: String,
    attrs: BTreeMap<String, String>,
    css: Css,
    children: Vec<Node>,
}

fn includes(list: &str, value: &str) -> bool {
    list.split_ascii_whitespace().any(|item| item == value)
}

fn block(tag: &str) -> bool {
    includes(
        "div p br hr h1 h2 h3 h4 h5 h6 blockquote pre ul ol li table tr td th caption center",
        tag,
    )
}

fn implicitly_closes(open: &str, next: &str) -> bool {
    let closes = match next {
        "tr" => "tr th td",
        "th" => "th",
        "td" => "thead th td",
        "body" => "head link script",
        "a" => "a",
        "li" => "li",
        "h1" | "h2" | "h3" | "h4" | "h5" | "h6" => "h1 h2 h3 h4 h5 h6 p",
        "select" | "input" | "output" | "button" | "datalist" | "textarea" => {
            "input option optgroup select button datalist textarea"
        }
        "option" => "option",
        "optgroup" => "optgroup option",
        "dd" | "dt" => "dd dt",
        "rt" | "rp" => "rt rp",
        "tbody" | "tfoot" => "thead tbody",
        "p" | "address" | "article" | "aside" | "blockquote" | "details" | "div" | "dl"
        | "fieldset" | "figcaption" | "figure" | "footer" | "form" | "header" | "hr" | "main"
        | "nav" | "ol" | "pre" | "section" | "table" | "ul" => "p",
        _ => "",
    };
    includes(closes, open)
}

fn parse(html: &str) -> Option<(Vec<Node>, Vec<String>)> {
    static POLICY: LazyLock<Value> = LazyLock::new(|| {
        serde_json::from_str(include_str!("../../shared/mail-content-policy.json")).unwrap()
    });
    const VOID: &str = "area base basefont br col command embed frame hr img input isindex keygen link meta param source track wbr";
    static PADDING: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"(?:[\u034F\u200B\u200C\u2060\uFEFF\u00AD]+[\s\uFEFF]*){3,}").unwrap()
    });
    if crate::wire_json::units(html).take(256_001).count() > 256_000 {
        return None;
    }
    let policy = |key| POLICY[key].as_array().unwrap();
    let allowed = policy("allowedTags");
    let dropped = policy("droppedTags");
    let attributes = policy("allowedAttributes");
    let contains = |entries: &[Value], value: &str| entries.iter().any(|item| item == value);
    let mut emitter = DefaultEmitter::default();
    emitter.naively_switch_states(true);
    let mut roots = Vec::new();
    let mut style_sources = Vec::new();
    let mut stack: Vec<(String, Option<Element>, Option<String>)> = Vec::new();
    fn push(
        stack: &mut [(String, Option<Element>, Option<String>)],
        roots: &mut Vec<Node>,
        node: Node,
    ) {
        if let Some((_, parent, _)) = stack.last_mut() {
            if let Some(parent) = parent {
                parent.children.push(node);
            }
        } else {
            roots.push(node);
        }
    }
    fn close(
        stack: &mut Vec<(String, Option<Element>, Option<String>)>,
        roots: &mut Vec<Node>,
        style_sources: &mut Vec<String>,
    ) {
        if let Some((_, node, capture)) = stack.pop() {
            if let Some(capture) = capture {
                style_sources.push(capture);
            }
            if let Some(node) = node {
                push(stack, roots, Node::Element(node));
            }
        }
    }
    let mut count = 0;
    for token in Tokenizer::new_with_emitter(html, emitter) {
        let token = token.ok()?;
        if matches!(token, Token::String(_) | Token::StartTag(_)) {
            count += 1;
            if count > 4000 {
                return None;
            }
        }
        match token {
            Token::StartTag(tag) => {
                let mut raw = String::from_utf8(tag.name.to_vec()).ok()?;
                let foreign = stack
                    .iter()
                    .any(|(name, _, _)| matches!(name.as_str(), "svg" | "math"));
                if raw == "image" && !foreign {
                    raw = "img".into();
                }
                if raw == "form" && stack.iter().any(|(name, _, _)| name == "form") {
                    continue;
                }
                while stack
                    .last()
                    .is_some_and(|(name, _, _)| implicitly_closes(name, &raw))
                {
                    close(&mut stack, &mut roots, &mut style_sources);
                }
                if stack.len() >= 56 {
                    return None;
                }
                let capture = (raw == "style"
                    && stack
                        .iter()
                        .all(|(ancestor, node, _)| node.is_some() || ancestor == "head")
                    && tag
                        .attributes
                        .get(b"type".as_slice())
                        .and_then(|attribute| std::str::from_utf8(&attribute.value).ok())
                        .is_none_or(|kind| {
                            let kind = kind.trim_matches(js_whitespace);
                            kind.is_empty() || kind.eq_ignore_ascii_case("text/css")
                        })
                    && tag
                        .attributes
                        .get(b"media".as_slice())
                        .and_then(|attribute| std::str::from_utf8(&attribute.value).ok())
                        .is_none_or(|media| sheet::media_matches(media)))
                .then_some(String::new());
                let element = (!contains(dropped, &raw)
                    && stack.last().is_none_or(|(_, parent, _)| parent.is_some()))
                .then(|| Element {
                    name: raw.clone(),
                    tag: if contains(allowed, &raw) {
                        raw.clone()
                    } else {
                        "span".into()
                    },
                    attrs: tag
                        .attributes
                        .iter()
                        .filter_map(|(name, value)| {
                            let name = std::str::from_utf8(name).ok()?;
                            contains(attributes, name).then(|| {
                                (
                                    name.to_owned(),
                                    String::from_utf8_lossy(&value.value).into_owned(),
                                )
                            })
                        })
                        .collect(),
                    css: Css::default(),
                    children: vec![],
                });
                if includes(VOID, &raw)
                    || tag.self_closing && (foreign || matches!(raw.as_str(), "svg" | "math"))
                {
                    if let Some(element) = element {
                        push(&mut stack, &mut roots, Node::Element(element));
                    }
                } else {
                    stack.push((raw, element, capture));
                }
            }
            Token::EndTag(tag) => {
                let name = tag.name.as_slice();
                let implicit = matches!(name, b"br" | b"p");
                if name != b"br"
                    && let Some(start) = stack
                        .iter()
                        .rposition(|(open, _, _)| open.as_bytes() == name)
                {
                    while stack.len() > start {
                        close(&mut stack, &mut roots, &mut style_sources);
                    }
                } else if implicit {
                    count += 1;
                    if count > 4000 || stack.len() >= 56 {
                        return None;
                    }
                    push(
                        &mut stack,
                        &mut roots,
                        Node::Element(Element {
                            name: String::from_utf8(name.to_vec()).ok()?,
                            tag: String::from_utf8(name.to_vec()).ok()?,
                            attrs: BTreeMap::new(),
                            css: Css::default(),
                            children: vec![],
                        }),
                    );
                }
            }
            Token::String(s) => {
                if stack.len() >= 56 {
                    return None;
                }
                if let Some((_, _, Some(capture))) = stack.last_mut() {
                    capture.push_str(&String::from_utf8_lossy(&s));
                    continue;
                }
                let target = match stack.last_mut() {
                    Some((_, Some(parent), _)) => &mut parent.children,
                    Some((_, None, _)) => continue,
                    None => &mut roots,
                };
                let s = String::from_utf8_lossy(&s);
                if let Some(Node::Text(previous)) = target.last_mut() {
                    previous.push_str(&s);
                } else {
                    target.push(Node::Text(s.into_owned()));
                }
            }
            _ => {}
        }
    }
    while !stack.is_empty() {
        close(&mut stack, &mut roots, &mut style_sources);
    }
    fn parts_cleanup(nodes: &mut [Node], depth: usize) -> Option<()> {
        if depth > 48 {
            return None;
        }
        for node in nodes {
            match node {
                Node::Text(s) => *s = PADDING.replace_all(s, " ").into_owned(),
                Node::Element(e) => parts_cleanup(&mut e.children, depth + 1)?,
            }
        }
        Some(())
    }
    parts_cleanup(&mut roots, 0)?;
    Some((roots, style_sources))
}

fn parts(nodes: &[Node], result: &mut Vec<String>) {
    for node in nodes {
        match node {
            Node::Text(s) => result.push(s.clone()),
            Node::Element(e) => {
                parts(&e.children, result);
                if block(&e.tag) {
                    result.push("\n".into());
                }
            }
        }
    }
}

pub fn formatted_text(html: &str) -> String {
    let Some((nodes, _)) = parse(html) else {
        return String::new();
    };
    let mut text = Vec::new();
    parts(&nodes, &mut text);
    text.concat().trim_matches(js_whitespace).to_owned()
}

fn safe_url(raw: &str, image: bool) -> Option<Url> {
    static DNS: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"^(?:[a-z0-9](?:[a-z0-9-]*[a-z0-9])?\.)+[a-z]{2,}$").unwrap());
    if raw.encode_utf16().take(2049).count() > 2048
        || raw
            .chars()
            .any(|c| c.is_ascii_control() || js_whitespace(c) || c == '\\')
    {
        return None;
    }
    if !image
        && (!raw
            .get(..7)
            .is_some_and(|p| p.eq_ignore_ascii_case("http://"))
            && !raw
                .get(..8)
                .is_some_and(|p| p.eq_ignore_ascii_case("https://"))
            || raw.as_bytes().iter().enumerate().any(|(i, &b)| {
                b == b'%'
                    && !raw
                        .as_bytes()
                        .get(i + 1..i + 3)
                        .is_some_and(|s| s.iter().all(u8::is_ascii_hexdigit))
            }))
    {
        return None;
    }
    let url = Url::parse(raw).ok()?;
    let host = url.host_str()?;
    if !url.username().is_empty()
        || url.password().is_some()
        || image
            && (url.scheme() != "https"
                || url.port().is_some()
                || !DNS.is_match(host)
                || includes(
                    "localhost local internal home lan onion",
                    host.rsplit('.').next()?,
                ))
    {
        return None;
    }
    Some(url)
}

fn private_url(mut raw: String, names: &[String]) -> bool {
    for _ in 0..5 {
        let spaced = raw.replace('+', " ");
        if redact(&raw, names) != raw || redact(&spaced, names) != spaced {
            return true;
        }
        let bytes = raw.as_bytes();
        let mut result = Vec::new();
        let mut i = 0;
        while i < bytes.len() {
            let hex = bytes
                .get(i + 1..i + 3)
                .and_then(|s| std::str::from_utf8(s).ok())
                .and_then(|s| u8::from_str_radix(s, 16).ok());
            if let (b'%', Some(value)) = (bytes[i], hex) {
                result.push(value);
                i += 3;
            } else {
                result.push(bytes[i]);
                i += 1;
            }
        }
        let next = String::from_utf8_lossy(&result);
        if next == raw {
            return false;
        }
        raw = next.into_owned();
    }
    true
}

fn dimension(value: &str, width: bool) -> Option<Option<f64>> {
    static LENGTH: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"^([+-]?(?:\d+(?:\.\d+)?|\.\d+))(px|pt|em|rem|ex|ch|%)$").unwrap()
    });
    if value.len() > 32 {
        return None;
    }
    let captures = LENGTH.captures(value)?;
    let amount: f64 = captures[1].parse().ok()?;
    if !amount.is_finite() {
        return None;
    }
    let scale = match &captures[2] {
        "px" => 1.0,
        "pt" => 4.0 / 3.0,
        "em" | "rem" => 16.0,
        "ex" | "ch" => 8.0,
        "%" if width && amount > 0.0 && amount <= 100.0 => return Some(None),
        _ => return None,
    };
    let px = (amount * scale * 100.0).round() / 100.0;
    (px > 0.0 && px <= 1200.0).then_some(Some(px))
}

#[derive(Clone)]
struct Declaration {
    key: Rc<str>,
    value: Rc<str>,
    important: bool,
}

/// Computed declarations of one element, ordered so the last one wins.
#[derive(Clone, Default)]
struct Css {
    declarations: Vec<Declaration>,
}

const KNOWN_PROPERTIES: &[&str] = &[
    "background",
    "background-color",
    "background-image",
    "background-position",
    "background-repeat",
    "background-size",
    "border",
    "border-bottom",
    "border-bottom-color",
    "border-bottom-style",
    "border-bottom-width",
    "border-color",
    "border-left",
    "border-left-color",
    "border-left-style",
    "border-left-width",
    "border-radius",
    "border-right",
    "border-right-color",
    "border-right-style",
    "border-right-width",
    "border-style",
    "border-top",
    "border-top-color",
    "border-top-style",
    "border-top-width",
    "border-width",
    "clear",
    "color",
    "display",
    "float",
    "font",
    "font-size",
    "font-style",
    "font-weight",
    "height",
    "line-height",
    "list-style",
    "list-style-type",
    "margin",
    "margin-bottom",
    "margin-left",
    "margin-right",
    "margin-top",
    "max-height",
    "max-width",
    "mso-hide",
    "opacity",
    "overflow",
    "overflow-x",
    "overflow-y",
    "padding",
    "padding-bottom",
    "padding-left",
    "padding-right",
    "padding-top",
    "text-align",
    "text-decoration",
    "text-decoration-line",
    "vertical-align",
    "visibility",
    "width",
];

fn strip_important_flag(value: &str) -> (&str, bool) {
    let trimmed = value.trim_end_matches(js_whitespace);
    if let Some((before, after)) = trimmed.rsplit_once('!')
        && after
            .trim_matches(js_whitespace)
            .eq_ignore_ascii_case("important")
    {
        (before.trim_end_matches(js_whitespace), true)
    } else {
        (trimmed, false)
    }
}

fn parse_declarations(source: &str, known_only: bool) -> Vec<Declaration> {
    let end = source
        .char_indices()
        .nth(8000)
        .map_or(source.len(), |(i, _)| i);
    split_declarations(&source[..end])
        .into_iter()
        .filter_map(|declaration| {
            let (key, value) = declaration.split_once(':')?;
            let key = key.trim_matches(js_whitespace).to_ascii_lowercase();
            if known_only && !KNOWN_PROPERTIES.contains(&key.as_str()) {
                return None;
            }
            let raw = value.trim_matches(js_whitespace);
            let (raw, important) = strip_important_flag(raw);
            let value = if matches!(key.as_str(), "background" | "background-image") {
                raw.to_owned()
            } else {
                raw.to_ascii_lowercase()
            };
            Some(Declaration {
                key: key.into(),
                value: value.into(),
                important,
            })
        })
        .collect()
}

fn valid_opacity(value: &str) -> bool {
    let number = value.strip_suffix('%').unwrap_or(value).trim();
    !number.is_empty() && number.parse::<f64>().is_ok_and(f64::is_finite)
}

fn valid_box_dimension(value: &str) -> bool {
    if matches!(
        value,
        "auto" | "none" | "max-content" | "min-content" | "fit-content"
    ) {
        return true;
    }
    length_parts(value)
        .is_some_and(|(amount, unit)| amount >= 0.0 && (!unit.is_empty() || amount == 0.0))
}

fn valid_css_value(key: &str, value: &str) -> bool {
    match key {
        "display" => includes(
            "none block inline inline-block inline-table table table-cell table-row table-row-group table-header-group table-footer-group table-caption flex inline-flex grid inline-grid list-item contents flow-root run-in compact marker",
            value,
        ),
        "visibility" => includes("visible hidden collapse", value),
        "opacity" => valid_opacity(value),
        "height" | "max-height" => valid_box_dimension(value),
        "overflow" | "overflow-x" | "overflow-y" => {
            includes("visible hidden clip scroll auto", value)
        }
        "mso-hide" => includes("all none screen", value),
        "float" => includes("left right none inline-start inline-end", value),
        "clear" => includes("left right both none inline-start inline-end", value),
        _ => true,
    }
}

impl Css {
    fn parse(attrs: &BTreeMap<String, String>) -> Self {
        let declarations = attrs
            .get("style")
            .map_or_else(Vec::new, |source| parse_declarations(source, false));
        Self { declarations }
    }

    fn valid_get(&self, key: &str) -> Option<&str> {
        self.declarations
            .iter()
            .rev()
            .find(|declaration| {
                declaration.key.as_ref() == key && valid_css_value(key, declaration.value.as_ref())
            })
            .map(|declaration| declaration.value.as_ref())
    }
}

impl Css {
    /// True when the box hides what does not fit it, on either axis. A later
    /// `overflow` replaces what an earlier rule said about one axis.
    fn clips(&self) -> bool {
        let mut axes = [false; 2];
        for declaration in &self.declarations {
            let (key, value) = (declaration.key.as_ref(), declaration.value.as_ref());
            if !key.starts_with("overflow") || !valid_css_value(key, value) {
                continue;
            }
            let clips = matches!(value, "hidden" | "clip");
            match key {
                "overflow-x" => axes[0] = clips,
                "overflow-y" => axes[1] = clips,
                _ => axes = [clips; 2],
            }
        }
        axes.contains(&true)
    }
}

fn element_info(element: &Element) -> sheet::ElementInfo {
    sheet::ElementInfo {
        name: element.name.clone(),
        id: element.attrs.get("id").cloned(),
        classes: element.attrs.get("class").map_or_else(Vec::new, |classes| {
            classes
                .split_ascii_whitespace()
                .take(sheet::ELEMENT_CLASS_LIMIT)
                .map(str::to_owned)
                .collect()
        }),
    }
}

/// Applies sheet rules in cascade order, then removes the selectors' inputs.
/// Inline declarations are always kept, even when the sheet matching budget ends.
fn cascade_nodes(
    nodes: &mut [Node],
    sheet: &sheet::Sheet,
    budget: &mut sheet::MatchBudget,
    path: &mut Vec<sheet::ElementInfo>,
) {
    for node in nodes {
        let Node::Element(element) = node else {
            continue;
        };
        let info = element_info(element);
        path.push(info);
        let matched = sheet.matches(path, budget);
        let inline = Css::parse(&element.attrs);
        let mut declarations = matched.normal;
        declarations.extend(
            inline
                .declarations
                .iter()
                .filter(|declaration| !declaration.important)
                .cloned(),
        );
        declarations.extend(matched.important);
        declarations.extend(
            inline
                .declarations
                .iter()
                .filter(|declaration| declaration.important)
                .cloned(),
        );
        element.css = Css { declarations };
        element.attrs.remove("class");
        element.attrs.remove("id");

        cascade_nodes(&mut element.children, sheet, budget, path);
        path.pop();
    }
}

fn cascade(nodes: &mut [Node], sheet: &sheet::Sheet) -> sheet::MatchBudget {
    let mut budget = sheet::MatchBudget::default();
    cascade_nodes(nodes, sheet, &mut budget, &mut Vec::new());
    budget
}

#[cfg(test)]
fn cascade_metrics(html: &str) -> (usize, usize, bool) {
    let Some((mut nodes, sources)) = parse(html) else {
        return (0, 0, false);
    };
    let sheet = sheet::Sheet::parse(&sources);
    let budget = cascade(&mut nodes, &sheet);
    (budget.steps, budget.applied, budget.stopped)
}

#[derive(Default)]
struct CssScanState {
    quote: Option<char>,
    escaped: bool,
    parens: usize,
    brackets: usize,
}

impl CssScanState {
    /// Tracks CSS strings, escapes and nested grouping while returning whether
    /// this character is usable as a top-level delimiter.
    fn push(&mut self, c: char) -> bool {
        if self.escaped {
            self.escaped = false;
            return false;
        }
        if let Some(active) = self.quote {
            if c == '\n' || c == '\r' {
                self.quote = None;
                return self.parens == 0 && self.brackets == 0;
            }
            if c == '\\' {
                self.escaped = true;
            } else if c == active {
                self.quote = None;
            }
            return false;
        }
        if c == '\'' || c == '"' {
            self.quote = Some(c);
            return false;
        }
        let top = self.parens == 0 && self.brackets == 0;
        match c {
            '(' => self.parens += 1,
            ')' => self.parens = self.parens.saturating_sub(1),
            '[' => self.brackets += 1,
            ']' => self.brackets = self.brackets.saturating_sub(1),
            _ => {}
        }
        top
    }

    fn masked(&self) -> bool {
        self.quote.is_some() || self.escaped
    }
}

fn split_declarations(source: &str) -> Vec<&str> {
    let mut result = Vec::new();
    let mut start = 0;
    let mut scan = CssScanState::default();
    for (index, c) in source.char_indices() {
        if scan.push(c) && c == ';' {
            result.push(&source[start..index]);
            start = index + 1;
        }
    }
    result.push(&source[start..]);
    result
}

fn split_tokens(value: &str) -> Vec<&str> {
    let mut result = Vec::new();
    let mut start = None;
    let mut scan = CssScanState::default();
    for (index, c) in value.char_indices() {
        if scan.push(c) && c.is_whitespace() {
            if let Some(first) = start.take() {
                result.push(&value[first..index]);
            }
        } else if start.is_none() {
            start = Some(index);
        }
    }
    if let Some(first) = start {
        result.push(&value[first..]);
    }
    result
}

fn length_parts(value: &str) -> Option<(f64, &str)> {
    static LENGTH: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"^([+-]?(?:\d+(?:\.\d+)?|\.\d+))(px|pt|em|rem|ex|ch|%)?$").unwrap()
    });
    if value.len() > 32 {
        return None;
    }
    let captures = LENGTH.captures(value)?;
    let amount: f64 = captures[1].parse().ok()?;
    if !amount.is_finite() {
        return None;
    }
    Some((amount, captures.get(2).map_or("", |unit| unit.as_str())))
}

fn zero_length(value: &str) -> bool {
    length_parts(value).is_some_and(|(amount, _)| amount == 0.0)
}

#[derive(Clone, Copy)]
enum DimensionValue {
    Px(f64),
    Percent(f64),
    Zero,
}

fn dimension_value(value: &str, width: bool) -> Option<DimensionValue> {
    let (amount, unit) = length_parts(value)?;
    if amount == 0.0 {
        return Some(DimensionValue::Zero);
    }
    if amount < 0.0 {
        return None;
    }
    if unit == "%" {
        return (width && amount <= 100.0).then_some(DimensionValue::Percent(amount));
    }
    dimension(value, width).flatten().map(DimensionValue::Px)
}

fn dimension_attribute(value: &str, width: bool) -> Option<DimensionValue> {
    let value = value.trim_matches(js_whitespace).to_ascii_lowercase();
    if value.bytes().all(|b| b.is_ascii_digit()) {
        dimension_value(&format!("{value}px"), width)
    } else {
        dimension_value(&value, width)
    }
}

#[derive(Clone, Copy)]
enum ColourValue {
    Rgb(u32),
    Transparent,
}

fn composite(red: f64, green: f64, blue: f64, alpha: f64) -> ColourValue {
    if alpha <= 0.0 {
        return ColourValue::Transparent;
    }
    let alpha = alpha.clamp(0.0, 1.0);
    let channel = |value: f64| (value * alpha + 255.0 * (1.0 - alpha)).round() as u32;
    ColourValue::Rgb((channel(red) << 16) | (channel(green) << 8) | channel(blue))
}

#[rustfmt::skip]
fn named_colour(value: &str) -> Option<(u8, u8, u8)> {
    Some(match value {
        "aliceblue" => (240,248,255), "antiquewhite" => (250,235,215), "aqua" => (0,255,255),
        "aquamarine" => (127,255,212), "azure" => (240,255,255), "beige" => (245,245,220),
        "bisque" => (255,228,196), "black" => (0,0,0), "blanchedalmond" => (255,235,205),
        "blue" => (0,0,255), "blueviolet" => (138,43,226), "brown" => (165,42,42),
        "burlywood" => (222,184,135), "cadetblue" => (95,158,160), "chartreuse" => (127,255,0),
        "chocolate" => (210,105,30), "coral" => (255,127,80), "cornflowerblue" => (100,149,237),
        "cornsilk" => (255,248,220), "crimson" => (220,20,60), "cyan" => (0,255,255),
        "darkblue" => (0,0,139), "darkcyan" => (0,139,139), "darkgoldenrod" => (184,134,11),
        "darkgray" | "darkgrey" => (169,169,169), "darkgreen" => (0,100,0),
        "darkkhaki" => (189,183,107), "darkmagenta" => (139,0,139), "darkolivegreen" => (85,107,47),
        "darkorange" => (255,140,0), "darkorchid" => (153,50,204), "darkred" => (139,0,0),
        "darksalmon" => (233,150,122), "darkseagreen" => (143,188,143), "darkslateblue" => (72,61,139),
        "darkslategray" | "darkslategrey" => (47,79,79), "darkturquoise" => (0,206,209),
        "darkviolet" => (148,0,211), "deeppink" => (255,20,147), "deepskyblue" => (0,191,255),
        "dimgray" | "dimgrey" => (105,105,105), "dodgerblue" => (30,144,255),
        "firebrick" => (178,34,34), "floralwhite" => (255,250,240), "forestgreen" => (34,139,34),
        "fuchsia" => (255,0,255), "gainsboro" => (220,220,220), "ghostwhite" => (248,248,255),
        "gold" => (255,215,0), "goldenrod" => (218,165,32), "gray" | "grey" => (128,128,128),
        "green" => (0,128,0), "greenyellow" => (173,255,47), "honeydew" => (240,255,240),
        "hotpink" => (255,105,180), "indianred" => (205,92,92), "indigo" => (75,0,130),
        "ivory" => (255,255,240), "khaki" => (240,230,140), "lavender" => (230,230,250),
        "lavenderblush" => (255,240,245), "lawngreen" => (124,252,0), "lemonchiffon" => (255,250,205),
        "lightblue" => (173,216,230), "lightcoral" => (240,128,128), "lightcyan" => (224,255,255),
        "lightgoldenrodyellow" => (250,250,210), "lightgray" | "lightgrey" => (211,211,211),
        "lightgreen" => (144,238,144), "lightpink" => (255,182,193), "lightsalmon" => (255,160,122),
        "lightseagreen" => (32,178,170), "lightskyblue" => (135,206,250),
        "lightslategray" | "lightslategrey" => (119,136,153), "lightsteelblue" => (176,196,222),
        "lightyellow" => (255,255,224), "lime" => (0,255,0), "limegreen" => (50,205,50),
        "linen" => (250,240,230), "magenta" => (255,0,255), "maroon" => (128,0,0),
        "mediumaquamarine" => (102,205,170), "mediumblue" => (0,0,205), "mediumorchid" => (186,85,211),
        "mediumpurple" => (147,112,219), "mediumseagreen" => (60,179,113), "mediumslateblue" => (123,104,238),
        "mediumspringgreen" => (0,250,154), "mediumturquoise" => (72,209,204), "mediumvioletred" => (199,21,133),
        "midnightblue" => (25,25,112), "mintcream" => (245,255,250), "mistyrose" => (255,228,225),
        "moccasin" => (255,228,181), "navajowhite" => (255,222,173), "navy" => (0,0,128),
        "oldlace" => (253,245,230), "olive" => (128,128,0), "olivedrab" => (107,142,35),
        "orange" => (255,165,0), "orangered" => (255,69,0), "orchid" => (218,112,214),
        "palegoldenrod" => (238,232,170), "palegreen" => (152,251,152), "paleturquoise" => (175,238,238),
        "palevioletred" => (219,112,147), "papayawhip" => (255,239,213), "peachpuff" => (255,218,185),
        "peru" => (205,133,63), "pink" => (255,192,203), "plum" => (221,160,221),
        "powderblue" => (176,224,230), "purple" => (128,0,128), "rebeccapurple" => (102,51,153),
        "red" => (255,0,0), "rosybrown" => (188,143,143), "royalblue" => (65,105,225),
        "saddlebrown" => (139,69,19), "salmon" => (250,128,114), "sandybrown" => (244,164,96),
        "seagreen" => (46,139,87), "seashell" => (255,245,238), "sienna" => (160,82,45),
        "silver" => (192,192,192), "skyblue" => (135,206,235), "slateblue" => (106,90,205),
        "slategray" | "slategrey" => (112,128,144), "snow" => (255,250,250), "springgreen" => (0,255,127),
        "steelblue" => (70,130,180), "tan" => (210,180,140), "teal" => (0,128,128),
        "thistle" => (216,191,216), "tomato" => (255,99,71), "turquoise" => (64,224,208),
        "violet" => (238,130,238), "wheat" => (245,222,179), "white" => (255,255,255),
        "whitesmoke" => (245,245,245), "yellow" => (255,255,0), "yellowgreen" => (154,205,50),
        _ => return None,
    })
}

fn rgb_channel(value: &str) -> Option<f64> {
    let (amount, unit) = length_parts(value)?;
    match unit {
        "%" => Some(amount.clamp(0.0, 100.0) * 2.55),
        "" => Some(amount.clamp(0.0, 255.0)),
        _ => None,
    }
}

fn alpha_value(value: &str) -> Option<f64> {
    let (amount, unit) = length_parts(value)?;
    match unit {
        "" => Some(amount.clamp(0.0, 1.0)),
        "%" => Some(amount.clamp(0.0, 100.0) / 100.0),
        _ => None,
    }
}

fn colour(value: &str, bare_hex: bool) -> Option<ColourValue> {
    if value.len() > 64 || value.is_empty() {
        return None;
    }
    if value == "transparent" {
        return Some(ColourValue::Transparent);
    }
    let bare = bare_hex && value.len() == 6 && value.bytes().all(|b| b.is_ascii_hexdigit());
    let hex = value.strip_prefix('#').or(bare.then_some(value));
    if let Some(hex) = hex {
        let nibble = |index: usize| {
            u8::from_str_radix(hex.get(index..index + 1)?, 16)
                .ok()
                .map(|v| v * 17)
        };
        let byte = |index: usize| u8::from_str_radix(hex.get(index..index + 2)?, 16).ok();
        let (r, g, b, a) = match hex.len() {
            3 | 4 => (
                nibble(0)?,
                nibble(1)?,
                nibble(2)?,
                if hex.len() == 4 { nibble(3)? } else { 255 },
            ),
            6 | 8 => (
                byte(0)?,
                byte(2)?,
                byte(4)?,
                if hex.len() == 8 { byte(6)? } else { 255 },
            ),
            _ => return None,
        };
        return Some(composite(
            r.into(),
            g.into(),
            b.into(),
            f64::from(a) / 255.0,
        ));
    }
    if let Some(open) = value.find('(')
        && value.ends_with(')')
        && matches!(&value[..open], "rgb" | "rgba")
    {
        let inner = &value[open + 1..value.len() - 1];
        if inner.contains(['(', ')']) {
            return None;
        }
        let comma = inner.contains(',');
        let spaced;
        let parts: Vec<_> = if comma {
            inner.split(',').map(str::trim).collect()
        } else {
            spaced = inner.replace('/', " / ");
            split_tokens(&spaced)
        };
        let alpha_index = if comma { 3 } else { 4 };
        if parts.len() != 3 && parts.len() != alpha_index + 1 {
            return None;
        }
        if parts.len() == alpha_index + 1 && !comma && parts[3] != "/" {
            return None;
        }
        let alpha = if parts.len() == alpha_index + 1 {
            alpha_value(parts[alpha_index])?
        } else {
            1.0
        };
        return Some(composite(
            rgb_channel(parts[0])?,
            rgb_channel(parts[1])?,
            rgb_channel(parts[2])?,
            alpha,
        ));
    }
    let (r, g, b) = named_colour(value)?;
    Some(ColourValue::Rgb(
        ((r as u32) << 16) | ((g as u32) << 8) | b as u32,
    ))
}

#[derive(Clone, Copy)]
struct FontSizeValue {
    px: f64,
    zero: bool,
    relative: bool,
}

fn font_size_value(value: &str, inherited: f64) -> Option<FontSizeValue> {
    if let Some(px) = match value {
        "xx-small" => Some(9.0),
        "x-small" => Some(10.0),
        "small" => Some(13.0),
        "medium" => Some(16.0),
        "large" => Some(18.0),
        "x-large" => Some(24.0),
        "xx-large" => Some(32.0),
        _ => None,
    } {
        return Some(FontSizeValue {
            px,
            zero: false,
            relative: false,
        });
    }
    if value == "smaller" || value == "larger" {
        let scale = if value == "smaller" { 0.83 } else { 1.2 };
        return Some(FontSizeValue {
            px: inherited * scale,
            zero: inherited == 0.0,
            relative: true,
        });
    }
    let (amount, unit) = length_parts(value)?;
    if amount == 0.0 && matches!(unit, "" | "px" | "pt" | "rem" | "em" | "ex" | "ch" | "%") {
        return Some(FontSizeValue {
            px: 0.0,
            zero: true,
            relative: false,
        });
    }
    if amount <= 0.0 {
        return None;
    }
    let (px, absolute) = match unit {
        "px" => (amount, true),
        "pt" => (amount * 4.0 / 3.0, true),
        "rem" => (amount * 16.0, true),
        "em" => (amount * inherited, false),
        "%" => (amount * inherited / 100.0, false),
        _ => return None,
    };
    Some(FontSizeValue {
        px,
        zero: false,
        relative: !absolute,
    })
}

fn font_attribute_size(value: &str) -> Option<f64> {
    const SIZES: [f64; 7] = [10.0, 13.0, 16.0, 18.0, 24.0, 32.0, 40.0];
    let value = value.trim_matches(js_whitespace);
    let index = if let Some(relative) = value.strip_prefix('+') {
        3_i32.saturating_add(relative.parse().ok()?)
    } else if let Some(relative) = value.strip_prefix('-') {
        3_i32.saturating_sub(relative.parse().ok()?)
    } else {
        value.parse::<i32>().ok()?
    };
    SIZES
        .get(usize::try_from(index).ok()?.checked_sub(1)?)
        .copied()
}

fn font_shorthand_parts(value: &str) -> (Vec<&str>, Option<usize>) {
    let tokens = split_tokens(value);
    let index = tokens.iter().position(|token| {
        let size = token.split_once('/').map_or(*token, |(size, _)| size);
        font_size_value(size, 16.0).is_some()
    });
    (tokens, index)
}

fn font_shorthand_size(value: &str, inherited: f64) -> Option<FontSizeValue> {
    let (tokens, index) = font_shorthand_parts(value);
    index.and_then(|index| {
        let token = tokens[index];
        font_size_value(
            token.split_once('/').map_or(token, |(size, _)| size),
            inherited,
        )
    })
}

fn font_weight(value: &str) -> Option<u16> {
    match value {
        "normal" => Some(400),
        "bold" => Some(700),
        "lighter" => Some(300),
        _ if matches!(value.as_bytes(), [b'1'..=b'9', b'0', b'0']) => value.parse().ok(),
        _ => None,
    }
}

fn apply_weight(style: &mut Style, weight: u16) {
    if weight < 600 {
        style.bold = false;
        style.regular = true;
    } else {
        style.bold = true;
        style.regular = false;
    }
}

#[derive(Clone, Copy)]
enum LineHeightValue {
    Ratio(f64),
    Relative(f64),
    Px(f64),
    Unset,
}

fn line_height_value(value: &str) -> Option<LineHeightValue> {
    if value == "normal" {
        return Some(LineHeightValue::Ratio(1.3));
    }
    let (amount, unit) = length_parts(value)?;
    if amount <= 0.0 {
        return Some(LineHeightValue::Unset);
    }
    match unit {
        "" => Some(LineHeightValue::Ratio(amount)),
        "em" => Some(LineHeightValue::Relative(amount)),
        "%" => Some(LineHeightValue::Relative(amount / 100.0)),
        "px" => Some(LineHeightValue::Px(amount)),
        _ => None,
    }
}

fn expand<T: Copy>(values: &[T]) -> Option<[T; 4]> {
    (!values.is_empty() && values.len() <= 4).then(|| match values.len() {
        1 => [values[0]; 4],
        2 => [values[0], values[1], values[0], values[1]],
        3 => [values[0], values[1], values[2], values[1]],
        _ => [values[0], values[1], values[2], values[3]],
    })
}

fn box_length(value: &str, font_size: f64, negative_zero: bool) -> Option<f64> {
    let (amount, unit) = length_parts(value)?;
    if amount == 0.0 && unit.is_empty() {
        return Some(0.0);
    }
    if amount < 0.0 {
        return negative_zero.then_some(0.0);
    }
    let px = match unit {
        "px" => amount,
        "pt" => amount * 4.0 / 3.0,
        "rem" => amount * 16.0,
        "em" => amount * font_size,
        _ => return None,
    };
    px.is_finite().then_some(px)
}

#[derive(Clone, Copy, PartialEq, Default)]
enum MarginValue {
    #[default]
    Unset,
    Auto,
    Px(f64),
}

fn margin_length(value: &str, font_size: f64) -> Option<MarginValue> {
    if value == "auto" {
        return Some(MarginValue::Auto);
    }
    box_length(value, font_size, true).map(MarginValue::Px)
}

fn alignment(value: &str) -> Option<&'static str> {
    match value {
        "left" | "start" | "justify" => Some("left"),
        "right" | "end" => Some("right"),
        "center" | "-webkit-center" | "-moz-center" => Some("center"),
        _ => None,
    }
}

fn vertical_alignment(value: &str) -> Option<&'static str> {
    match value {
        "top" | "baseline" | "text-top" => Some("top"),
        "middle" => Some("middle"),
        "bottom" | "text-bottom" => Some("bottom"),
        _ => None,
    }
}

#[derive(Clone, Copy, Default)]
struct BorderSide {
    width: Option<f64>,
    visible: Option<bool>,
    colour: Option<ColourValue>,
}

fn border_width(value: &str) -> Option<f64> {
    match value {
        "thin" => return Some(1.0),
        "medium" => return Some(3.0),
        "thick" => return Some(5.0),
        _ => {}
    }
    let (amount, unit) = length_parts(value)?;
    if amount < 0.0 {
        return None;
    }
    if amount == 0.0 && unit.is_empty() {
        return Some(0.0);
    }
    match unit {
        "px" => Some(amount),
        "pt" => Some(amount * 4.0 / 3.0),
        "rem" => Some(amount * 16.0),
        _ => None,
    }
}

fn border_style(value: &str) -> Option<bool> {
    if includes(
        "solid dashed dotted double groove ridge inset outset",
        value,
    ) {
        Some(true)
    } else if includes("none hidden", value) {
        Some(false)
    } else {
        None
    }
}

fn apply_border_shorthand(side: &mut BorderSide, value: &str) {
    for token in split_tokens(value) {
        if let Some(width) = border_width(token) {
            side.width = Some(width);
        } else if let Some(visible) = border_style(token) {
            side.visible = Some(visible);
        } else if let Some(colour) = colour(token, false) {
            side.colour = Some(colour);
        }
    }
}

fn side_index(side: &str) -> Option<usize> {
    match side {
        "top" => Some(0),
        "right" => Some(1),
        "bottom" => Some(2),
        "left" => Some(3),
        _ => None,
    }
}

fn integer_attr(value: &str, min: i64, max: i64) -> Option<i64> {
    let number = value.trim_matches(js_whitespace).parse::<i64>().ok()?;
    (min..=max).contains(&number).then_some(number)
}

fn cellpadding(value: &str) -> Option<f64> {
    let value = value.trim_matches(js_whitespace);
    if !value.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    value.parse::<f64>().ok().map(|px| px.clamp(0.0, 64.0))
}

fn json_number(value: f64) -> Value {
    let value = (value * 100.0).round() / 100.0;
    if value.fract() == 0.0 {
        json!(value as i64)
    } else {
        json!(value)
    }
}

#[derive(Default)]
struct Style {
    width: Option<f64>,
    width_percent: Option<f64>,
    height: Option<f64>,
    width_zero: bool,
    height_zero: bool,
    max_width: Option<f64>,
    max_height: Option<f64>,
    max_width_tiny: bool,
    max_height_tiny: bool,
    attribute_tiny: bool,
    bold: bool,
    regular: bool,
    italic: bool,
    align: Option<&'static str>,
    align_boxes: bool,
    place: Option<&'static str>,
    valign: Option<&'static str>,
    padding: [f64; 4],
    margin_top: Option<f64>,
    margin_bottom: Option<f64>,
    margins: [MarginValue; 4],
    background: Option<u32>,
    background_image: Option<BackgroundImage>,
    color: Option<u32>,
    font_size: Option<f64>,
    resolved_font_size: f64,
    line_height: Option<f64>,
    /// A line height that children inherit in pixels, not as a ratio.
    line_pixels: Option<f64>,
    borders: [BorderSide; 4],
    radius: Option<f64>,
    underline: Option<bool>,
    strike: bool,
    start: Option<i64>,
    plain: bool,
    colspan: Option<i64>,
    rowspan: Option<i64>,
    grid: bool,
    side: Option<&'static str>,
    clear: bool,
}

impl Style {
    fn set_width(&mut self, value: DimensionValue) {
        match value {
            DimensionValue::Px(px) => {
                self.width = Some(px);
                self.width_percent = None;
                self.width_zero = false;
            }
            DimensionValue::Percent(percent) => {
                self.width = None;
                self.width_percent = Some(percent);
                self.width_zero = false;
            }
            DimensionValue::Zero => {
                self.width = None;
                self.width_percent = None;
                self.width_zero = true;
            }
        }
    }

    fn set_height(&mut self, value: DimensionValue) {
        match value {
            DimensionValue::Px(px) => {
                self.height = Some(px);
                self.height_zero = false;
            }
            DimensionValue::Percent(_) => {}
            DimensionValue::Zero => {
                self.height = None;
                self.height_zero = true;
            }
        }
    }

    fn tracking(&self) -> bool {
        self.attribute_tiny
            || self.max_width_tiny
            || self.max_height_tiny
            || self.width.is_some_and(|px| px <= 2.0)
            || self.height.is_some_and(|px| px <= 2.0)
            || self.width_zero
            || self.height_zero
    }

    fn set_font_size(&mut self, value: Option<FontSizeValue>, inherited: f64) {
        let Some(value) = value else {
            self.font_size = None;
            self.resolved_font_size = inherited;
            return;
        };
        if value.zero {
            self.font_size = None;
            self.resolved_font_size = 0.0;
            return;
        }
        self.resolved_font_size = value.px;
        self.font_size = Some(value.px.clamp(10.0, 40.0));
    }

    fn border_widths(&self) -> [f64; 4] {
        let mut result = [0.0; 4];
        for (index, side) in self.borders.iter().enumerate() {
            if side.visible == Some(true) && !matches!(side.colour, Some(ColourValue::Transparent))
            {
                result[index] = side.width.unwrap_or(3.0).clamp(0.0, 8.0);
            }
        }
        result
    }

    fn object(&self, image: bool) -> Value {
        let mut object = serde_json::Map::new();
        if let Some(value) = self.align {
            object.insert("align".into(), value.into());
        }
        if self.align_boxes {
            object.insert("alignBoxes".into(), true.into());
        }
        if let Some(value) = self.place {
            object.insert("place".into(), value.into());
        }
        if let Some(value) = self.valign {
            object.insert("valign".into(), value.into());
        }
        if !image && let Some(value) = self.width.filter(|px| *px >= 1.0) {
            object.insert("width".into(), json_number(value));
        }
        if let Some(value) = self.width_percent {
            object.insert("widthPercent".into(), json_number(value));
        }
        if let Some(value) = self.max_width.filter(|px| *px >= 1.0) {
            object.insert("maxWidth".into(), json_number(value));
        }
        if !image && let Some(value) = self.height.filter(|px| *px >= 1.0) {
            object.insert("height".into(), json_number(value));
        }
        if self.padding.iter().any(|px| *px != 0.0) {
            object.insert(
                "padding".into(),
                Value::Array(self.padding.iter().map(|px| json_number(*px)).collect()),
            );
        }
        if let Some(value) = self.margin_top {
            object.insert("marginTop".into(), json_number(value));
        }
        if let Some(value) = self.margin_bottom {
            object.insert("marginBottom".into(), json_number(value));
        }
        if let Some(value) = self.background {
            object.insert("background".into(), value.into());
        }
        if let Some(value) = self.color {
            object.insert("color".into(), value.into());
        }
        if let Some(value) = self.font_size {
            object.insert("fontSize".into(), json_number(value));
        }
        if let Some(value) = self.line_height {
            object.insert("lineHeight".into(), json_number(value));
        }
        let borders = self.border_widths();
        if borders.iter().any(|px| *px != 0.0) {
            object.insert(
                "border".into(),
                Value::Array(borders.iter().map(|px| json_number(*px)).collect()),
            );
            for (index, side) in self.borders.iter().enumerate() {
                if borders[index] != 0.0
                    && let Some(ColourValue::Rgb(colour)) = side.colour
                {
                    object.insert("borderColor".into(), colour.into());
                    break;
                }
            }
        }
        if let Some(value) = self.radius {
            object.insert("radius".into(), json_number(value));
        }
        if let Some(value) = self.underline {
            object.insert("underline".into(), value.into());
        }
        if self.strike {
            object.insert("strike".into(), true.into());
        }
        if self.regular {
            object.insert("regular".into(), true.into());
        }
        if let Some(value) = self.start {
            object.insert("start".into(), value.into());
        }
        if self.plain {
            object.insert("plain".into(), true.into());
        }
        if let Some(value) = self.colspan {
            object.insert("colspan".into(), value.into());
        }
        if let Some(value) = self.rowspan {
            object.insert("rowspan".into(), value.into());
        }
        if self.grid {
            object.insert("grid".into(), true.into());
        }
        if let Some(value) = &self.side {
            object.insert("side".into(), (*value).into());
        }
        if self.clear {
            object.insert("clear".into(), true.into());
        }
        Value::Object(object)
    }
}

fn apply_font_shorthand_weight_style(style: &mut Style, value: &str, inherited: f64) {
    let (tokens, Some(index)) = font_shorthand_parts(value) else {
        return;
    };
    for token in &tokens[..index] {
        if let Some(weight) = font_weight(token) {
            apply_weight(style, weight);
        } else if includes("normal italic oblique", token) {
            style.italic = token != &"normal";
        }
    }
    let token = tokens[index];
    let size = token.split_once('/').map_or(token, |(size, _)| size);
    style.set_font_size(font_size_value(size, inherited), inherited);
}

fn apply_line_height(style: &mut Style, value: LineHeightValue) {
    let size = style.resolved_font_size;
    style.line_pixels = match value {
        LineHeightValue::Px(px) => Some(px),
        LineHeightValue::Relative(ratio) => Some(ratio * size),
        LineHeightValue::Ratio(_) | LineHeightValue::Unset => None,
    };
    style.line_height = match value {
        LineHeightValue::Ratio(ratio) => line_ratio(ratio),
        _ => style.line_pixels.and_then(|px| line_ratio(px / size)),
    };
}

fn line_ratio(ratio: f64) -> Option<f64> {
    (ratio.is_finite() && ratio > 0.0).then(|| (ratio.clamp(1.0, 2.5) * 100.0).round() / 100.0)
}

fn apply_colour_value(target: &mut Option<u32>, value: Option<ColourValue>) {
    match value {
        Some(ColourValue::Rgb(value)) => *target = Some(value),
        Some(ColourValue::Transparent) => *target = None,
        None => {}
    }
}

#[derive(Clone, Default)]
struct BackgroundImage {
    source: String,
    fit: Option<&'static str>,
    width: Option<f64>,
    width_percent: Option<f64>,
    height: Option<f64>,
    height_percent: Option<f64>,
    position: [f64; 2],
    offset: [f64; 2],
    repeat: Option<&'static str>,
}

impl BackgroundImage {
    /// Drawn at no visible size, so loading it could only report the open. A
    /// thin tile counts as visible only when it repeats into one broad strip.
    fn unseen(&self) -> bool {
        type Side = (Option<f64>, Option<f64>, bool);
        let repeats = |axis| self.repeat.is_none_or(|repeat| repeat == axis);
        let hidden = |(px, percent, repeats): Side, across: Side| {
            let whole = if across.2 { 100.0 } else { 10.0 };
            let broad = across.1.is_some_and(|percent| percent >= whole)
                || !across.2 && across.0.is_some_and(|px| px > 2.0);
            percent.is_some_and(|percent| percent <= 0.0)
                || px.is_some_and(|px| px < 1.0 || px <= 2.0 && !(repeats && broad))
        };
        let x = (self.width, self.width_percent, repeats("x"));
        let y = (self.height, self.height_percent, repeats("y"));
        hidden(x, y) || hidden(y, x)
    }

    fn object(&self, source: &str) -> Value {
        let mut object = serde_json::Map::new();
        object.insert("source".into(), source.into());
        if let Some(fit) = self.fit {
            object.insert("fit".into(), fit.into());
        }
        if let Some(width) = self.width {
            object.insert("width".into(), json_number(width));
        }
        if let Some(width) = self.width_percent {
            object.insert("widthPercent".into(), json_number(width));
        }
        if let Some(height) = self.height {
            object.insert("height".into(), json_number(height));
        }
        if let Some(height) = self.height_percent {
            object.insert("heightPercent".into(), json_number(height));
        }
        object.insert(
            "position".into(),
            Value::Array(
                self.position
                    .iter()
                    .map(|value| json_number(*value))
                    .collect(),
            ),
        );
        if self.offset.iter().any(|value| *value != 0.0) {
            object.insert(
                "offset".into(),
                Value::Array(
                    self.offset
                        .iter()
                        .map(|value| json_number(*value))
                        .collect(),
                ),
            );
        }
        if let Some(repeat) = self.repeat {
            object.insert("repeat".into(), repeat.into());
        }
        Value::Object(object)
    }
}

fn split_layers(value: &str) -> Vec<&str> {
    let mut result = Vec::new();
    let mut start = 0;
    let mut scan = CssScanState::default();
    for (index, c) in value.char_indices() {
        if scan.push(c) && c == ',' {
            result.push(&value[start..index]);
            start = index + 1;
        }
    }
    result.push(&value[start..]);
    result
}

fn css_url(token: &str) -> Option<String> {
    let token = token.trim_matches(js_whitespace);
    if token.len() < 5
        || !token
            .get(..4)
            .is_some_and(|prefix| prefix.eq_ignore_ascii_case("url("))
        || !token.ends_with(')')
        || token.contains('\\')
    {
        return None;
    }
    let inner = token[4..token.len() - 1].trim_matches(js_whitespace);
    if inner.is_empty() {
        return None;
    }
    if let Some(quote) = inner
        .as_bytes()
        .first()
        .copied()
        .filter(|b| matches!(b, b'\'' | b'"'))
    {
        if inner.len() < 2 || inner.as_bytes()[inner.len() - 1] != quote {
            return None;
        }
        let inner = &inner[1..inner.len() - 1];
        return (!inner.is_empty()).then_some(inner.to_owned());
    }
    (!inner
        .chars()
        .any(|c| c.is_whitespace() || matches!(c, '(' | ')' | '\'' | '"')))
    .then_some(inner.to_owned())
}

fn first_url(value: &str) -> Option<String> {
    split_layers(value)
        .into_iter()
        .find_map(|layer| css_url(layer.trim_matches(js_whitespace)))
}

fn position_axis(token: &str, horizontal: bool) -> Option<(f64, f64)> {
    let keyword = if horizontal {
        match token {
            "left" => Some(0.0),
            "center" => Some(50.0),
            "right" => Some(100.0),
            _ => None,
        }
    } else {
        match token {
            "top" => Some(0.0),
            "center" => Some(50.0),
            "bottom" => Some(100.0),
            _ => None,
        }
    };
    if let Some(percent) = keyword {
        return Some((percent, 0.0));
    }
    let (amount, unit) = length_parts(token)?;
    if unit == "%" {
        return Some((amount.clamp(0.0, 100.0), 0.0));
    }
    let scale = match unit {
        "px" => 1.0,
        "" if amount == 0.0 => 1.0,
        "pt" => 4.0 / 3.0,
        "em" | "rem" => 16.0,
        _ => return None,
    };
    Some((0.0, (amount * scale).clamp(0.0, 1200.0)))
}

fn background_position(value: &str) -> Option<([f64; 2], [f64; 2])> {
    let lower = value.to_ascii_lowercase();
    let tokens = split_tokens(&lower);
    if tokens.is_empty() || tokens.len() > 2 {
        return None;
    }
    let vertical_first = matches!(tokens[0], "top" | "bottom");
    let x_token = if vertical_first && tokens.len() == 2 {
        tokens[1]
    } else if vertical_first {
        "center"
    } else {
        tokens[0]
    };
    let y_token = if tokens.len() == 1 && !vertical_first {
        "center"
    } else if vertical_first {
        tokens[0]
    } else {
        tokens[1]
    };
    let (x, x_offset) = position_axis(x_token, true)?;
    let (y, y_offset) = position_axis(y_token, false)?;
    Some(([x, y], [x_offset, y_offset]))
}

fn background_size(style: &mut BackgroundImage, value: &str) {
    let lower = value.to_ascii_lowercase();
    let tokens = split_tokens(&lower);
    if tokens.len() == 1 && matches!(tokens[0], "cover" | "contain") {
        style.fit = Some(if tokens[0] == "cover" {
            "cover"
        } else {
            "contain"
        });
        style.width = None;
        style.width_percent = None;
        style.height = None;
        style.height_percent = None;
        return;
    }
    if tokens.is_empty() || tokens.len() > 2 {
        return;
    }
    let parse = |token: &str| {
        if token == "auto" {
            return Some((None, None));
        }
        let (amount, unit) = length_parts(token)?;
        if unit == "%" {
            return Some((None, Some(amount.clamp(0.0, 100.0))));
        }
        let scale = match unit {
            "px" => 1.0,
            "" if amount == 0.0 => 1.0,
            "pt" => 4.0 / 3.0,
            "em" | "rem" => 16.0,
            _ => return None,
        };
        Some((Some((amount * scale).clamp(0.0, 1200.0)), None))
    };
    let width = parse(tokens[0]);
    let height = if tokens.len() == 2 {
        parse(tokens[1])
    } else {
        Some((None, None))
    };
    if let (Some((width, width_percent)), Some((height, height_percent))) = (width, height) {
        style.fit = None;
        style.width = width;
        style.width_percent = width_percent;
        style.height = height;
        style.height_percent = height_percent;
    }
}

fn background_repeat(value: &str) -> Option<Option<&'static str>> {
    match value
        .trim_matches(js_whitespace)
        .to_ascii_lowercase()
        .as_str()
    {
        "no-repeat" => Some(Some("none")),
        "repeat-x" => Some(Some("x")),
        "repeat-y" => Some(Some("y")),
        "repeat" => Some(None),
        _ => None,
    }
}

fn apply_background_image(style: &mut Style, value: &str) {
    if let Some(source) = first_url(value) {
        let image = style.background_image.get_or_insert_with(Default::default);
        image.source = source;
    } else if let Some(image) = &mut style.background_image {
        image.source.clear();
    }
}

fn apply_background_shorthand_image(style: &mut Style, value: &str) {
    let layer = split_layers(value)
        .into_iter()
        .find(|layer| {
            split_tokens(layer)
                .iter()
                .any(|token| css_url(token).is_some())
        })
        .unwrap_or(value);
    let tokens = split_tokens(layer);
    let source = tokens.iter().find_map(|token| css_url(token));
    let mut image = BackgroundImage {
        source: source.unwrap_or_default(),
        ..Default::default()
    };
    for token in &tokens {
        if let Some(repeat) = background_repeat(token) {
            image.repeat = repeat;
        }
    }
    let slash = tokens.iter().position(|token| {
        css_url(token).is_none()
            && (*token == "/"
                || (token.contains('/')
                    && !token.contains('(')
                    && colour(&token.to_ascii_lowercase(), false).is_none()))
    });
    let position_end = slash.unwrap_or(tokens.len());
    let mut position_tokens = Vec::new();
    for token in &tokens[..position_end] {
        let lower = token.to_ascii_lowercase();
        if css_url(token).is_some()
            || background_repeat(&lower).is_some()
            || colour(&lower, false).is_some()
            || includes(
                "scroll fixed local border-box padding-box content-box none",
                &lower,
            )
        {
            continue;
        }
        position_tokens.push(lower);
    }
    if let Some(slash) = slash
        && let Some((before, _)) = tokens[slash].split_once('/')
        && !before.is_empty()
    {
        position_tokens.push(before.to_ascii_lowercase());
    }
    if !position_tokens.is_empty()
        && let Some((position, offset)) = background_position(&position_tokens.join(" "))
    {
        image.position = position;
        image.offset = offset;
    }
    if let Some(slash) = slash {
        let token = tokens[slash];
        let mut size_tokens = Vec::new();
        let mut next = slash + 1;
        if token != "/"
            && let Some((_, after)) = token.split_once('/')
            && !after.is_empty()
        {
            size_tokens.push(after);
        }
        while size_tokens.len() < 2
            && let Some(token) = tokens.get(next)
        {
            let lower = token.to_ascii_lowercase();
            let size_token = matches!(lower.as_str(), "auto" | "cover" | "contain")
                || length_parts(&lower)
                    .is_some_and(|(_, unit)| matches!(unit, "%" | "px" | "pt" | "em" | "rem"));
            if !size_token {
                break;
            }
            size_tokens.push(token);
            next += 1;
        }
        if !size_tokens.is_empty() {
            background_size(&mut image, &size_tokens.join(" "));
        }
    }
    style.background_image = (!image.source.is_empty()).then_some(image);
}

fn apply_background(style: &mut Style, value: &str) {
    let tokens = split_tokens(value);
    // `none` in the shorthand is the missing image, so a color still wins.
    if let Some(value) = tokens
        .iter()
        .find_map(|token| colour(&token.to_ascii_lowercase(), false))
    {
        apply_colour_value(&mut style.background, Some(value));
    } else if tokens
        .iter()
        .any(|token| token.eq_ignore_ascii_case("none"))
    {
        style.background = None;
    }
}

fn parse_list<T>(value: &str, parse: impl Fn(&str) -> Option<T>) -> Option<Vec<T>> {
    let values: Vec<_> = split_tokens(value).into_iter().map(parse).collect();
    (!values.is_empty() && values.len() <= 4 && values.iter().all(Option::is_some))
        .then(|| values.into_iter().flatten().collect())
}

fn border_longhand(key: &str) -> Option<(usize, &str)> {
    let rest = key.strip_prefix("border-")?;
    for kind in ["width", "style", "color"] {
        if let Some(side) = rest.strip_suffix(&format!("-{kind}")) {
            return side_index(side).map(|index| (index, kind));
        }
    }
    None
}

/// Values an element takes from its ancestors.
#[derive(Clone, Copy)]
struct Inherited {
    font_size: f64,
    line_pixels: Option<f64>,
    cell_padding: Option<f64>,
    color: Option<u32>,
}

impl Default for Inherited {
    fn default() -> Self {
        Self {
            font_size: 16.0,
            line_pixels: None,
            cell_padding: None,
            color: None,
        }
    }
}

/// Reads presentation from attributes and inline CSS into typed, clamped
/// values. CSS wins over attributes, and anything unrecognized is ignored.
fn style(attrs: &BTreeMap<String, String>, css: &Css, tag: &str, inherited: Inherited) -> Style {
    let Inherited {
        font_size: inherited_font_size,
        line_pixels,
        cell_padding,
        color: inherited_color,
    } = inherited;
    let get = |key: &str| attrs.get(key).map_or("", String::as_str);
    let mut style = Style {
        resolved_font_size: inherited_font_size,
        ..Default::default()
    };
    if let Some(value) = dimension_attribute(get("width"), true) {
        style.set_width(value);
    }
    if let Some(value) = dimension_attribute(get("height"), false) {
        style.set_height(value);
    }
    style.attribute_tiny = [get("width"), get("height")].iter().any(|value| {
        value
            .trim_matches(js_whitespace)
            .parse::<f64>()
            .is_ok_and(|number| number <= 2.0)
    });
    if tag == "font"
        && let Some(px) = font_attribute_size(get("size"))
    {
        style.resolved_font_size = px;
        style.font_size = Some(px.clamp(10.0, 40.0));
    }
    let align = alignment(
        &get("align")
            .trim_matches(js_whitespace)
            .to_ascii_lowercase(),
    );
    if tag == "table" || tag == "img" {
        style.place = align;
    } else {
        style.align = align;
    }
    if tag == "center" {
        style.align = Some("center");
    }
    style.align_boxes = style.align.is_some();
    style.valign = vertical_alignment(
        &get("valign")
            .trim_matches(js_whitespace)
            .to_ascii_lowercase(),
    );
    if let Some(value) = colour(
        &get("bgcolor")
            .trim_matches(js_whitespace)
            .to_ascii_lowercase(),
        true,
    ) {
        apply_colour_value(&mut style.background, Some(value));
    }
    if let Some(value) = colour(
        &get("color")
            .trim_matches(js_whitespace)
            .to_ascii_lowercase(),
        true,
    ) {
        apply_colour_value(&mut style.color, Some(value));
    }
    if !get("background").trim_matches(js_whitespace).is_empty() {
        style.background_image = Some(BackgroundImage {
            source: get("background").trim_matches(js_whitespace).into(),
            ..Default::default()
        });
    }
    if matches!(tag, "td" | "th")
        && let Some(padding) = cell_padding
    {
        style.padding = [padding; 4];
    }
    if tag == "ol" {
        style.start = integer_attr(get("start"), 0, 9999);
    }
    if matches!(tag, "td" | "th") {
        style.colspan = integer_attr(get("colspan"), 2, 20);
        style.rowspan = integer_attr(get("rowspan"), 2, 50);
    }
    if tag == "table" {
        style.grid = get("border")
            .trim_matches(js_whitespace)
            .parse::<f64>()
            .is_ok_and(|border| border > 0.0);
    }

    for declaration in &css.declarations {
        let key = declaration.key.as_ref();
        let value = declaration.value.as_ref();
        match key {
            "font-size" => style.set_font_size(
                font_size_value(value, inherited_font_size),
                inherited_font_size,
            ),
            "font" => apply_font_shorthand_weight_style(&mut style, value, inherited_font_size),
            "font-weight" => {
                if let Some(weight) = font_weight(value) {
                    apply_weight(&mut style, weight);
                }
            }
            "font-style" if includes("normal italic oblique", value) => {
                style.italic = value != "normal"
            }
            _ => {}
        }
    }
    style.line_pixels = line_pixels;
    if style.font_size.is_some() {
        style.line_height = line_pixels.and_then(|px| line_ratio(px / style.resolved_font_size));
    }

    for declaration in &css.declarations {
        let key = declaration.key.as_ref();
        let value = declaration.value.as_ref();
        match key {
            "width" => {
                if value == "auto" {
                    style.width = None;
                    style.width_percent = None;
                    style.width_zero = false;
                } else if let Some(value) = dimension_value(value, true) {
                    style.set_width(value);
                }
            }
            "height" => {
                if value == "auto" {
                    style.height = None;
                    style.height_zero = false;
                } else if let Some(value) = dimension_value(value, false) {
                    style.set_height(value);
                }
            }
            "max-width" => {
                if value == "none" || value == "100%" {
                    style.max_width = None;
                    style.max_width_tiny = false;
                } else if let Some(dimension) = dimension_value(value, false) {
                    if let DimensionValue::Px(px) = dimension {
                        style.max_width = Some(px);
                    }
                    style.max_width_tiny = matches!(dimension, DimensionValue::Zero)
                        || matches!(dimension, DimensionValue::Px(px) if px <= 2.0);
                }
            }
            "max-height" => {
                if value == "none" {
                    style.max_height = None;
                    style.max_height_tiny = false;
                } else if let Some(dimension) = dimension_value(value, false) {
                    style.max_height = match dimension {
                        DimensionValue::Px(px) => Some(px),
                        _ => None,
                    };
                    style.max_height_tiny = matches!(dimension, DimensionValue::Zero)
                        || matches!(dimension, DimensionValue::Px(px) if px <= 2.0);
                }
            }
            "text-align" => {
                if let Some(value) = alignment(value) {
                    style.align = Some(value);
                    style.align_boxes = false;
                }
            }
            "vertical-align" => {
                if let Some(value) = vertical_alignment(value) {
                    style.valign = Some(value);
                }
            }
            "padding" => {
                if let Some(values) = parse_list(value, |token| {
                    box_length(token, style.resolved_font_size, false)
                })
                .and_then(|values| expand(&values))
                {
                    style.padding = values.map(|px| px.clamp(0.0, 64.0));
                }
            }
            "padding-top" | "padding-right" | "padding-bottom" | "padding-left" => {
                if let Some(px) = box_length(value, style.resolved_font_size, false)
                    && let Some(index) =
                        side_index(key.strip_prefix("padding-").unwrap_or_default())
                {
                    style.padding[index] = px.clamp(0.0, 64.0);
                }
            }
            "margin" => {
                if let Some(values) = parse_list(value, |token| {
                    margin_length(token, style.resolved_font_size)
                })
                .and_then(|values| expand(&values))
                {
                    style.margins = values;
                }
            }
            "margin-top" | "margin-right" | "margin-bottom" | "margin-left" => {
                if let Some(margin) = margin_length(value, style.resolved_font_size)
                    && let Some(index) = side_index(key.strip_prefix("margin-").unwrap_or_default())
                {
                    style.margins[index] = margin;
                }
            }
            "background-color" => {
                if value == "none" {
                    style.background = None;
                } else {
                    apply_colour_value(&mut style.background, colour(value, false));
                }
            }
            "background" => {
                apply_background(&mut style, value);
                apply_background_shorthand_image(&mut style, value);
            }
            "background-image" => apply_background_image(&mut style, value),
            "background-position" => {
                if let Some((position, offset)) = background_position(value) {
                    let image = style.background_image.get_or_insert_with(Default::default);
                    image.position = position;
                    image.offset = offset;
                }
            }
            "background-size" => {
                let image = style.background_image.get_or_insert_with(Default::default);
                background_size(image, value);
            }
            "background-repeat" => {
                if let Some(repeat) = background_repeat(value) {
                    style
                        .background_image
                        .get_or_insert_with(Default::default)
                        .repeat = repeat;
                }
            }

            "color" => {
                if value == "inherit" {
                    style.color = Some(inherited_color.unwrap_or(0));
                } else {
                    apply_colour_value(&mut style.color, colour(value, false));
                }
            }

            "line-height" => {
                if let Some(value) = line_height_value(value) {
                    apply_line_height(&mut style, value);
                }
            }
            "font" => {
                let (tokens, index) = font_shorthand_parts(value);
                if let Some(index) = index
                    && let Some((_, line_height)) = tokens[index].split_once('/')
                    && let Some(value) = line_height_value(line_height)
                {
                    apply_line_height(&mut style, value);
                }
            }
            "border" => {
                let mut side = BorderSide::default();
                apply_border_shorthand(&mut side, value);
                for target in &mut style.borders {
                    if side.width.is_some() {
                        target.width = side.width;
                    }
                    if side.visible.is_some() {
                        target.visible = side.visible;
                    }
                    if side.colour.is_some() {
                        target.colour = side.colour;
                    }
                }
            }
            "border-top" | "border-right" | "border-bottom" | "border-left" => {
                if let Some(index) = side_index(key.strip_prefix("border-").unwrap_or_default()) {
                    apply_border_shorthand(&mut style.borders[index], value);
                }
            }
            "border-width" => {
                if let Some(values) =
                    parse_list(value, border_width).and_then(|values| expand(&values))
                {
                    for (side, width) in style.borders.iter_mut().zip(values) {
                        side.width = Some(width);
                    }
                }
            }
            "border-style" => {
                if let Some(values) =
                    parse_list(value, border_style).and_then(|values| expand(&values))
                {
                    for (side, visible) in style.borders.iter_mut().zip(values) {
                        side.visible = Some(visible);
                    }
                }
            }
            "border-color" => {
                if let Some(values) = parse_list(value, |token| colour(token, false))
                    .and_then(|values| expand(&values))
                {
                    for (side, colour) in style.borders.iter_mut().zip(values) {
                        side.colour = Some(colour);
                    }
                }
            }
            "border-radius" => {
                if let Some(token) = split_tokens(value.split('/').next().unwrap_or(value)).first()
                {
                    let radius = if let Some((amount, "%")) = length_parts(token) {
                        (amount >= 0.0).then(|| if amount >= 50.0 { 32.0 } else { 8.0 })
                    } else {
                        border_width(token).map(|px| px.clamp(0.0, 32.0))
                    };
                    if let Some(radius) = radius.filter(|px| *px > 0.0) {
                        style.radius = Some(radius);
                    }
                }
            }
            "text-decoration" | "text-decoration-line" => {
                let tokens = split_tokens(value);
                if tokens.iter().any(|token| *token == "none") {
                    style.underline = Some(false);
                    style.strike = false;
                } else {
                    if tokens.iter().any(|token| *token == "underline") {
                        style.underline = Some(true);
                    }
                    if tokens.iter().any(|token| *token == "line-through") {
                        style.strike = true;
                    }
                }
            }
            "list-style" | "list-style-type" if matches!(tag, "ul" | "ol" | "li") => {
                if split_tokens(value).iter().any(|token| *token == "none") {
                    style.plain = true;
                }
            }
            _ => {}
        }
        if let Some((index, kind)) = border_longhand(key) {
            match kind {
                "width" => {
                    if let Some(width) = border_width(value) {
                        style.borders[index].width = Some(width);
                    }
                }
                "style" => {
                    if let Some(visible) = border_style(value) {
                        style.borders[index].visible = Some(visible);
                    }
                }
                _ => {
                    if let Some(colour) = colour(value, false) {
                        style.borders[index].colour = Some(colour);
                    }
                }
            }
        }
    }

    if !matches!(tag, "td" | "th" | "tr" | "tbody" | "li") {
        if tag == "table" && matches!(align, Some("left" | "right")) {
            style.side = align;
        }
        if matches!(
            css.valid_get("display"),
            Some("inline-block" | "inline-table" | "table-cell")
        ) {
            style.side = Some("inline".into());
        } else if matches!(css.valid_get("display"), Some("block" | "inline" | "table")) {
            style.side = None;
        }
        style.side = match css.valid_get("float") {
            Some("left") => Some("left"),
            Some("right") => Some("right"),
            _ => style.side,
        };
    }
    style.clear = matches!(css.valid_get("clear"), Some("left" | "right" | "both"));

    style.margin_top = match style.margins[0] {
        MarginValue::Px(px) => Some(px.clamp(0.0, 64.0)),
        _ => None,
    };
    style.margin_bottom = match style.margins[2] {
        MarginValue::Px(px) => Some(px.clamp(0.0, 64.0)),
        _ => None,
    };
    if style.margins[3] == MarginValue::Auto && style.margins[1] == MarginValue::Auto {
        style.place = Some("center");
    } else if style.margins[3] == MarginValue::Auto {
        style.place = Some("right");
    }
    style
}

fn has_link(element: &Element) -> bool {
    element.tag == "a"
        && element
            .attrs
            .get("href")
            .is_some_and(|href| safe_url(href, false).is_some())
        || element
            .children
            .iter()
            .any(|node| matches!(node, Node::Element(child) if has_link(child)))
}

fn collect_hidden_images(nodes: &[Node], hidden_images: &mut HashSet<String>) {
    for node in nodes {
        if let Node::Element(element) = node {
            if element.tag == "img"
                && let Some(source) = element.attrs.get("src").and_then(|src| safe_url(src, true))
            {
                hidden_images.insert(source.as_str().to_owned());
            }
            collect_hidden_images(&element.children, hidden_images);
        }
    }
}

fn opacity_zero(value: &str) -> bool {
    if let Some(percent) = value.strip_suffix('%') {
        return percent
            .trim()
            .parse::<f64>()
            .is_ok_and(|value| value == 0.0);
    }
    value.parse::<f64>().is_ok_and(|value| value == 0.0)
}

fn font_zero(attrs: &BTreeMap<String, String>, css: &Css, tag: &str, inherited: bool) -> bool {
    let mut zero = inherited;
    if zero
        && tag == "font"
        && attrs
            .get("size")
            .and_then(|size| font_attribute_size(size))
            .is_some_and(|px| px > 0.0)
    {
        zero = false;
    }
    for declaration in &css.declarations {
        let key = declaration.key.as_ref();
        let value = declaration.value.as_ref();
        let size = match key {
            "font-size" => font_size_value(value, 16.0),
            "font" => font_shorthand_size(value, 16.0),
            _ => None,
        };
        if let Some(size) = size {
            if size.zero {
                zero = true;
            } else if !size.relative {
                zero = false;
            }
        }
    }
    zero
}

fn merge_text(nodes: &mut Vec<Node>, node: Node) {
    match node {
        Node::Text(text) => {
            if let Some(Node::Text(previous)) = nodes.last_mut() {
                previous.push_str(&text);
            } else {
                nodes.push(Node::Text(text));
            }
        }
        element => nodes.push(element),
    }
}

fn strip_hidden_paint(element: &mut Element) {
    for attribute in ["bgcolor", "background", "border"] {
        element.attrs.remove(attribute);
    }
    element.css.declarations.retain(|declaration| {
        !(declaration.key.starts_with("background") || declaration.key.starts_with("border"))
    });
}

/// Drops what the sender hides. Run it before `parts`, so the redacted leaves
/// keep matching the nodes `Render::node` visits. Images in dropped content go
/// to `hidden_images`, which keeps hidden trackers out of the fallback images.
fn prune(
    nodes: Vec<Node>,
    zero: bool,
    visible: bool,
    hidden_images: &mut HashSet<String>,
) -> Vec<Node> {
    let mut result = Vec::new();
    for node in nodes {
        let node = match node {
            Node::Text(text) => (!zero && visible).then_some(Node::Text(text)),
            Node::Element(mut element) => {
                let css = &element.css;
                let display = css
                    .valid_get("display")
                    .is_some_and(|value| value == "none");
                let opacity = css.valid_get("opacity").is_some_and(opacity_zero);
                let clipped = (css.valid_get("max-height").is_some_and(zero_length)
                    || css.valid_get("height").is_some_and(zero_length))
                    && css.clips();
                // Outlook bulletproof buttons use mso-hide:all on the real button;
                // keep it when it contains a usable link.
                let mso = css
                    .valid_get("mso-hide")
                    .is_some_and(|value| value == "all")
                    && !has_link(&element);
                if display || opacity || clipped || mso {
                    if element.tag == "img"
                        && let Some(source) =
                            element.attrs.get("src").and_then(|src| safe_url(src, true))
                    {
                        hidden_images.insert(source.as_str().to_owned());
                    }
                    collect_hidden_images(&element.children, hidden_images);
                    None
                } else {
                    let element_visible = match css.valid_get("visibility") {
                        Some("hidden" | "collapse") => false,
                        Some("visible") => true,
                        _ => visible,
                    };
                    if !element_visible {
                        if element.tag == "img"
                            && let Some(source) =
                                element.attrs.get("src").and_then(|src| safe_url(src, true))
                        {
                            hidden_images.insert(source.as_str().to_owned());
                        }
                        strip_hidden_paint(&mut element);
                    }
                    if matches!(element.tag.as_str(), "img" | "hr") && !element_visible {
                        None
                    } else {
                        let child_zero =
                            font_zero(&element.attrs, &element.css, &element.tag, zero);
                        element.children =
                            prune(element.children, child_zero, element_visible, hidden_images);
                        if !element_visible && element.children.is_empty() {
                            None
                        } else {
                            Some(Node::Element(element))
                        }
                    }
                }
            }
        };
        if let Some(node) = node {
            merge_text(&mut result, node);
        }
    }
    result
}

pub fn text<'a>(value: &'a Value, field: &str) -> &'a str {
    value[field].as_str().unwrap_or("")
}

fn element_tiny_dimensions(element: &Element) -> bool {
    let style = style(
        &element.attrs,
        &element.css,
        &element.tag,
        Inherited::default(),
    );
    style.tracking()
}

fn element_background_draws(element: &Element) -> bool {
    let style = style(
        &element.attrs,
        &element.css,
        &element.tag,
        Inherited::default(),
    );
    style.background_image.as_ref().is_some_and(|image| {
        !image.source.is_empty() && style.height.is_some_and(|height| height > 2.0)
    })
}

fn draws_content(nodes: &[Node]) -> bool {
    nodes.iter().any(|node| match node {
        Node::Text(text) => !text.trim_matches(js_whitespace).is_empty(),
        Node::Element(element) => {
            if element.tag == "hr" {
                return true;
            }
            if element.tag == "img"
                && !element_tiny_dimensions(element)
                && element
                    .attrs
                    .get("src")
                    .and_then(|source| safe_url(source, true))
                    .is_some()
            {
                return true;
            }
            element_background_draws(element) || draws_content(&element.children)
        }
    })
}

struct Render<'a> {
    names: Option<&'a [String]>,
    images: bool,
    rendered: std::vec::IntoIter<String>,
    tiny_sources: HashSet<String>,
    has_image: bool,
    has_background: bool,
}

impl Render<'_> {
    fn redact(&self, s: &str) -> String {
        self.names
            .map_or_else(|| s.into(), |names| redact(s, names))
    }

    fn permits(&self, raw: &str, url: &Url) -> bool {
        self.names.is_none_or(|names| {
            !private_url(raw.into(), names) && !private_url(url.as_str().into(), names)
        })
    }

    fn image_access(&self, raw: &str) -> (Option<Url>, bool) {
        let source = safe_url(raw, true);
        let permitted = source
            .as_ref()
            .is_some_and(|url| self.images && self.permits(raw, url));
        (source, permitted)
    }

    fn image(&mut self, raw: &str, alt: &str, style: &Style, formatted: bool) -> Value {
        let (source, permitted) = self.image_access(raw);
        let tiny = style.tracking();
        if let Some(source) = &source {
            if tiny {
                self.tiny_sources.insert(source.as_str().to_owned());
            } else if formatted {
                self.has_image = true;
            }
        }
        let alt = self.redact(alt);
        let alt =
            String::from_utf16_lossy(&crate::wire_json::units(&alt).take(500).collect::<Vec<_>>());
        let mut value = json!({"kind":"image", "alt":alt, "tiny":tiny});
        if !tiny
            && permitted
            && let Some(source) = source
        {
            value["source"] = source.as_str().into();
        }
        for (key, pixels) in [("width", style.width), ("height", style.height)] {
            if let Some(px) = pixels {
                value[key] = json_number(px);
            }
        }
        if !tiny {
            let typed = style.object(true);
            if typed.as_object().is_some_and(|object| !object.is_empty()) {
                value["style"] = typed;
            }
        }
        value
    }

    fn node(&mut self, node: Node, inherited: Inherited) -> Value {
        match node {
            Node::Text(s) => json!({"kind":"text", "text": self.rendered.next().unwrap_or(s)}),
            Node::Element(e) => {
                let attr = |name: &str| e.attrs.get(name).map_or("", String::as_str);
                let style = style(&e.attrs, &e.css, &e.tag, inherited);
                let within = Inherited {
                    font_size: style.resolved_font_size,
                    line_pixels: style.line_pixels,
                    cell_padding: if e.tag == "table" {
                        cellpadding(attr("cellpadding"))
                    } else {
                        inherited.cell_padding
                    },
                    color: style.color.or(inherited.color),
                };
                if e.tag == "img" {
                    return self.image(attr("src"), attr("alt"), &style, true);
                }
                let has_content = style.background_image.as_ref().is_some_and(|image| {
                    !image.source.is_empty() && !style.height.is_some_and(|height| height > 2.0)
                }) && draws_content(&e.children);
                let children: Vec<_> = e
                    .children
                    .into_iter()
                    .map(|node| self.node(node, within))
                    .collect();
                if block(&e.tag) {
                    self.rendered.next();
                }
                let mut value = json!({"kind":"element", "tag":e.tag, "children":children});
                if e.tag == "a"
                    && let Some(url) =
                        safe_url(attr("href"), false).filter(|url| self.permits(attr("href"), url))
                {
                    value["href"] = url.as_str().into();
                }
                if style.bold {
                    value["bold"] = true.into();
                }
                if style.italic {
                    value["italic"] = true.into();
                }
                let mut typed = style.object(false);
                if let Some(image) = &style.background_image {
                    let tracking = style.tracking() || image.unseen();
                    let contentless = !has_content && !style.height.is_some_and(|px| px > 2.0);
                    let (source, permitted) = self.image_access(&image.source);
                    if tracking || contentless {
                        if let Some(source) = source {
                            self.tiny_sources.insert(source.as_str().to_owned());
                        }
                    } else if permitted && let Some(source) = source {
                        typed["backgroundImage"] = image.object(source.as_str());
                        self.has_background = true;
                    }
                }
                if typed.as_object().is_some_and(|object| !object.is_empty()) {
                    value["style"] = typed;
                }
                value
            }
        }
    }
}

pub fn render(mail: &Value, names: Option<&[String]>, images: bool) -> Value {
    let mut hidden_images = HashSet::new();
    let (mut nodes, sources) = parse(text(mail, "html")).unwrap_or_default();
    let sheet = sheet::Sheet::parse(&sources);
    cascade(&mut nodes, &sheet);
    let nodes = prune(nodes, false, true, &mut hidden_images);
    let mut leaves = Vec::new();
    parts(&nodes, &mut leaves);
    let visible = leaves
        .iter()
        .any(|leaf| !leaf.trim_matches(js_whitespace).is_empty());
    let mut render = Render {
        names,
        images,
        rendered: names
            .map_or_else(Vec::new, |names| redact_parts(&leaves, names))
            .into_iter(),
        tiny_sources: hidden_images,
        has_image: false,
        has_background: false,
    };
    let nodes: Vec<_> = nodes
        .into_iter()
        .map(|node| render.node(node, Inherited::default()))
        .collect();
    let body = text(mail, "body");
    // A background may never load and leaves no trace then, so on its own it
    // does not replace the text the sender wrote.
    let written = !body.trim_matches(js_whitespace).is_empty();
    let formatted = visible || render.has_image || render.has_background && !written;
    let sender = text(mail, "sender");
    let address = text(mail, "address");
    let mask = |s: &str| {
        let redacted = render.redact(s);
        if names.is_some() && redacted == s {
            MASK.to_owned()
        } else {
            redacted
        }
    };
    let sender = if sender.is_empty() || sender == "Unknown sender" {
        sender.to_owned()
    } else {
        mask(sender)
    };
    let address = if address.trim_matches(js_whitespace).is_empty() {
        address.to_owned()
    } else {
        mask(address)
    };
    let subject = render.redact(text(mail, "subject"));
    let body = if formatted {
        String::new()
    } else {
        render.redact(if body.is_empty() {
            "This email has no plain-text body."
        } else {
            body
        })
    };
    let fallback_images = if formatted {
        vec![]
    } else {
        mail["images"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|item| {
                let raw = text(item, "src");
                let source = safe_url(raw, true)?;
                (!render.tiny_sources.contains(source.as_str()))
                    .then(|| render.image(raw, text(item, "alt"), &Style::default(), false))
            })
            .collect::<Vec<_>>()
    };
    json!({"subject":subject,"sender":sender,"address":address,"text":body,"nodes": if formatted { nodes } else { vec![] }, "images":fallback_images})
}

fn emitted_background(value: &Value, source: &str) -> bool {
    if value["style"]["backgroundImage"]["source"] == source {
        return true;
    }
    value["children"].as_array().is_some_and(|children| {
        children
            .iter()
            .any(|child| emitted_background(child, source))
    })
}

/// Reports whether rendering this message emits the given background image. It derives the answer from the real render path so reference checks cannot diverge.
pub fn draws_background(mail: &Value, source: &Url) -> bool {
    render(mail, None, true)["nodes"]
        .as_array()
        .is_some_and(|nodes| {
            nodes
                .iter()
                .any(|node| emitted_background(node, source.as_str()))
        })
}

fn clean(s: &str) -> String {
    s.split(js_whitespace)
        .filter(|s| !s.is_empty())
        .collect::<Vec<_>>()
        .join(" ")
}

fn private_names(candidates: impl IntoIterator<Item = String>) -> Vec<String> {
    static PART: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"^\p{L}[\p{L}\p{M}’'-]*$").unwrap());
    let mut result = candidates
        .into_iter()
        .map(|name| clean(&name))
        .filter(|name| name.chars().any(char::is_alphabetic))
        .collect::<Vec<_>>();
    let parts = result
        .iter()
        .flat_map(|name| name.split([',', ' ']))
        .filter(|part| PART.is_match(part) && !includes("mr mrs ms mx dr", &part.to_lowercase()))
        .map(ToOwned::to_owned)
        .collect::<Vec<_>>();
    result.extend(parts);
    unique(result)
}

fn unique(candidates: impl IntoIterator<Item = String>) -> Vec<String> {
    let mut result = Vec::new();
    let mut seen = HashSet::new();
    for name in candidates {
        if !name.is_empty() && seen.insert(name.to_lowercase()) {
            result.push(name);
        }
    }
    result
}

fn business(name: &str, email: &str) -> bool {
    const DOMAINS: &str = "gmail.com googlemail.com outlook.com hotmail.com live.com msn.com yahoo.com ymail.com icloud.com me.com mac.com aol.com proton.me protonmail.com gmx.com gmx.de mail.com zoho.com fastmail.com hey.com yandex.com qq.com 163.com 126.com";
    static ROLE: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"^(?:no-?reply|do-?not-?reply|donotreply|info|support|news|newsletters?|notifications?|notify|alerts?|updates?|marketing|billing|accounts?|customer-?service|mailer|orders?|receipts?|security|digest)(?:\+[^@]*|[-_.]?\d+)?$").unwrap()
    });
    static ORG: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"^(?:inc|llc|ltd|corp|company|group|hq|official|news|mail|bank|support|info|updates?)$").unwrap()
    });
    static ROLE_WORD: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"^(?:the|of|and|by|team|inc|llc|ltd|corp|company|group|hq|official|news|newsletters?|mail|bank|support|info|updates?|billing|alerts?|notifications?|orders?|receipts?|security|service|customer|care|accounts?|marketing|digest)$").unwrap()
    });
    let Some((local, domain)) = email
        .to_lowercase()
        .rsplit_once('@')
        .map(|(l, d)| (l.trim().to_owned(), d.trim().to_owned()))
    else {
        return false;
    };
    if local.is_empty() || domain.is_empty() || includes(DOMAINS, &domain) {
        return false;
    }
    let compact = |value: &str| {
        value
            .chars()
            .filter(char::is_ascii_alphanumeric)
            .collect::<String>()
    };
    let labels = domain
        .rsplit_once('.')
        .map(|(prefix, _)| prefix.split('.').map(compact).collect::<Vec<_>>())
        .unwrap_or_default();
    let lower = name.to_lowercase();
    let tokens = lower
        .split(|c: char| !c.is_alphanumeric())
        .filter(|w| !w.is_empty())
        .collect::<Vec<_>>();
    let whole = tokens.concat();
    if ROLE.is_match(&local) {
        let brand = labels.last().map(String::as_str).unwrap_or("");
        let brand = if labels.len() > 1 && includes("co com org net ac gov edu ne or", brand) {
            &labels[labels.len() - 2]
        } else {
            brand
        };
        let rest = tokens
            .iter()
            .filter(|word| !ROLE_WORD.is_match(word))
            .copied()
            .collect::<String>();
        let domain = compact(&domain);
        return (whole.len() >= 3 && (whole == domain || whole == brand))
            || rest.is_empty()
            || (rest.len() >= 3 && (rest == domain || rest == brand));
    }
    if whole.len() < 3
        || tokens.iter().any(|word| {
            word.len() >= 3 && local.contains(word) && !labels.iter().any(|label| label == word)
        })
    {
        return false;
    }
    whole == compact(&domain)
        || labels.iter().any(|label| {
            whole == *label
                || label.len() >= 3
                    && whole
                        .strip_prefix(label)
                        .is_some_and(|suffix| ORG.is_match(suffix))
        })
}

fn choose(names: Vec<String>, hidden: &[Value], visible: &[Value]) -> Vec<String> {
    let hidden: HashSet<_> = hidden
        .iter()
        .filter_map(Value::as_str)
        .map(|s| clean(s).to_lowercase())
        .collect();
    let visible: HashSet<_> = visible
        .iter()
        .filter_map(Value::as_str)
        .map(|s| clean(s).to_lowercase())
        .collect();
    let mut dropped_parts = HashSet::new();
    let mut remaining_parts = HashSet::new();
    let names = unique(names.into_iter().chain(hidden.iter().cloned()));
    let names = names
        .into_iter()
        .filter(|name| {
            let key = name.to_lowercase();
            if visible.contains(&key) {
                dropped_parts.extend(
                    key.split([' ', ','])
                        .filter(|s| !s.is_empty())
                        .map(ToOwned::to_owned),
                );
                return false;
            }
            if key.contains([' ', ',']) {
                remaining_parts.extend(key.split([' ', ',']).map(ToOwned::to_owned));
            }
            true
        })
        .collect::<Vec<_>>();
    names
        .into_iter()
        .filter(|name| {
            let key = name.to_lowercase();
            !dropped_parts.contains(&key) || hidden.contains(&key) || remaining_parts.contains(&key)
        })
        .collect()
}

pub struct PrivacyNames {
    emails: HashSet<String>,
    account_names: Vec<String>,
    learned: Vec<(String, usize, bool)>,
    learned_indices: std::collections::HashMap<String, usize>,
}

const COMMON: &str = "the and of to a an in on at by for from with or my your our dear customer member user subscriber valued team";

impl PrivacyNames {
    pub fn new(accounts: &[Value]) -> Self {
        Self {
            emails: accounts
                .iter()
                .map(|a| text(a, "email").trim_matches(js_whitespace).to_lowercase())
                .collect(),
            account_names: accounts
                .iter()
                .map(|a| text(a, "name").to_owned())
                .collect(),
            learned: vec![],
            learned_indices: Default::default(),
        }
    }

    fn owner(&self, mail: &Value) -> String {
        let sender = text(mail, "sender");
        if sender.is_empty()
            || sender == "Unknown sender"
            || !self.emails.contains(
                &text(mail, "address")
                    .trim_matches(js_whitespace)
                    .to_lowercase(),
            )
        {
            return String::new();
        }
        if sender.contains('<') {
            return recipient_entries(sender)
                .into_iter()
                .next()
                .map_or_else(String::new, |entry| entry.0);
        }
        if sender.contains('@') {
            String::new()
        } else {
            unquote(sender)
        }
    }

    fn recipients(mail: &Value, fields: &[&str]) -> Vec<(String, String)> {
        fields
            .iter()
            .flat_map(|field| recipient_entries(text(mail, field)))
            .collect()
    }

    pub fn learn(&mut self, mail: &Value) {
        let mut seen = HashSet::new();
        let received = Self::recipients(mail, &["to", "cc"])
            .into_iter()
            .filter(|(_, email)| self.emails.contains(email))
            .map(|(name, _)| (name, false));
        let sent = (text(mail, "direction") == "sent").then(|| (self.owner(mail), true));
        for (candidate, sent) in received.chain(sent) {
            if sent {
                seen.clear();
            }
            let name = clean(&candidate);
            let key = name.to_lowercase();
            let words = name.split([' ', '+']).filter(|s| !s.is_empty()).count();
            let length = crate::wire_json::units(&name).count();
            if name.contains('@')
                || !name.chars().any(char::is_alphabetic)
                || (if sent {
                    length > 100 || words > 8
                } else {
                    length > 60
                        || words > 4
                        || key.split([' ', ',']).all(|word| includes(COMMON, word))
                })
                || !seen.insert(key.clone())
            {
                continue;
            }
            let index = *self.learned_indices.entry(key).or_insert_with(|| {
                let index = self.learned.len();
                self.learned.push((name, 0, false));
                index
            });
            self.learned[index].1 += 1;
            self.learned[index].2 |= sent;
        }
    }

    pub fn scoped(mut self, mail: &Value, words: &Value) -> Vec<String> {
        let hidden = words["hidden"].as_array().map_or(&[][..], Vec::as_slice);
        let visible = words["visible"].as_array().map_or(&[][..], Vec::as_slice);
        self.learned.retain(|(_, count, sent)| *sent || *count >= 2);
        self.learned
            .sort_by_key(|(_, count, sent)| (std::cmp::Reverse(*sent), std::cmp::Reverse(*count)));
        let mut top: Vec<(String, bool)> = Vec::new();
        for (name, _, sent) in self.learned.drain(..) {
            if top.len() >= 4 {
                break;
            }
            let names = top
                .iter()
                .map(|(name, _)| name.clone())
                .chain([name.clone()]);
            if private_names(names).len() <= 24 {
                top.push((name, sent));
            }
        }
        let sent_parts: HashSet<_> = private_names(
            top.iter()
                .filter(|(_, sent)| *sent)
                .map(|(name, _)| name.clone()),
        )
        .into_iter()
        .map(|name| name.to_lowercase())
        .collect();
        let learned = private_names(top.into_iter().map(|(name, _)| name))
            .into_iter()
            .filter(|name| {
                let key = name.to_lowercase();
                !(name.len() == 1 && name.as_bytes()[0].is_ascii_alphabetic())
                    && (sent_parts.contains(&key) || !includes(COMMON, &key))
            });
        let inherited = choose(
            private_names(self.account_names.clone())
                .into_iter()
                .chain(learned)
                .collect(),
            hidden,
            visible,
        );
        let owner = self.owner(mail);
        let mut owner_names = private_names(
            self.account_names.into_iter().chain(
                Self::recipients(mail, &["to", "cc"])
                    .into_iter()
                    .filter(|(_, email)| self.emails.contains(email))
                    .map(|(name, _)| name),
            ),
        );
        owner_names.extend(private_names([owner.clone()]));
        let mut added = owner_names.clone();
        let sender = text(mail, "sender");
        if owner.is_empty() && !sender.is_empty() && sender != "Unknown sender" {
            if sender.contains('<') {
                added.extend(
                    recipient_entries(sender)
                        .into_iter()
                        .filter(|(name, email)| !business(name, email))
                        .map(|(name, _)| clean(&name)),
                );
            } else if !sender.contains('@') && !business(&unquote(sender), text(mail, "address")) {
                added.push(clean(&unquote(sender)));
            }
        }
        added.extend(
            Self::recipients(mail, &["to", "cc", "replyTo"])
                .into_iter()
                .filter(|(name, email)| self.emails.contains(email) || !business(name, email))
                .map(|(name, _)| clean(&name)),
        );
        added.retain(|name| !name.contains('@') && name.chars().any(char::is_alphabetic));
        unique(
            inherited
                .into_iter()
                .chain(choose(owner_names, &[], visible))
                .chain(choose(added, &[], visible)),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mail(html: &str) -> Value {
        json!({
            "html": html,
            "body": "plain body",
            "sender": "Example Sender",
            "address": "sender@example.com",
            "subject": "Example subject",
            "images": []
        })
    }

    fn render_html(html: &str) -> Value {
        render(&mail(html), None, true)
    }

    fn tags<'a>(value: &'a Value, tag: &str, result: &mut Vec<&'a Value>) {
        if value["kind"] == "element" {
            if value["tag"] == tag {
                result.push(value);
            }
            if let Some(children) = value["children"].as_array() {
                for child in children {
                    tags(child, tag, result);
                }
            }
        } else if let Some(children) = value.as_array() {
            for child in children {
                tags(child, tag, result);
            }
        }
    }

    fn first_tag<'a>(value: &'a Value, tag: &str) -> &'a Value {
        let mut result = Vec::new();
        tags(&value["nodes"], tag, &mut result);
        result.into_iter().next().unwrap()
    }

    fn images<'a>(value: &'a Value, result: &mut Vec<&'a Value>) {
        if value["kind"] == "image" {
            result.push(value);
        }
        if let Some(children) = value["children"].as_array() {
            for child in children {
                images(child, result);
            }
        } else if let Some(children) = value.as_array() {
            for child in children {
                images(child, result);
            }
        }
    }

    fn text_nodes(value: &Value, result: &mut Vec<String>) {
        if value["kind"] == "text" {
            result.push(value["text"].as_str().unwrap().to_owned());
        }
        if let Some(children) = value["children"].as_array() {
            for child in children {
                text_nodes(child, result);
            }
        } else if let Some(children) = value.as_array() {
            for child in children {
                text_nodes(child, result);
            }
        }
    }

    fn output_text(value: &Value) -> String {
        let mut parts = Vec::new();
        text_nodes(&value["nodes"], &mut parts);
        parts.concat()
    }

    #[test]
    fn shorthand_and_precedence_values() {
        let rendered = render_html(
            r#"<div width="100" height="30" style="width:50%;height:20px;text-align:end;vertical-align:text-bottom">x</div>"#,
        );
        let style = &first_tag(&rendered, "div")["style"];
        assert_eq!(style["widthPercent"], 50);
        assert!(style.get("width").is_none());
        assert_eq!(style["height"], 20);
        assert_eq!(style["align"], "right");
        assert_eq!(style["valign"], "bottom");

        let rendered = render_html(
            r#"<div style="padding:1px 2px 3px;font:bold 18px/1.5 Example Serif;background:url(https://cdn.example.com/x.png) #112233 no-repeat;border:2px solid #ff0000">x</div>"#,
        );
        let div = first_tag(&rendered, "div");
        let style = &div["style"];
        assert_eq!(style["padding"], json!([1, 2, 3, 2]));
        assert_eq!(style["fontSize"], 18);
        assert_eq!(style["lineHeight"], 1.5);
        assert_eq!(div["bold"], true);
        assert_eq!(style["background"], 0x112233);
        assert_eq!(style["border"], json!([2, 2, 2, 2]));
        assert_eq!(style["borderColor"], 0xff0000);

        let rendered = render_html(
            r#"<table align="right" style="margin-left:auto;margin-right:auto"><tr><td>x</td></tr></table>"#,
        );
        assert_eq!(first_tag(&rendered, "table")["style"]["place"], "center");

        let rendered =
            render_html(r#"<div style="color:rgb(999,-10,0);background:rgba(0,0,0,50%)">x</div>"#);
        let style = &first_tag(&rendered, "div")["style"];
        assert_eq!(style["color"], 0xff0000);
        assert_eq!(style["background"], 0x808080);

        let rendered = render_html(
            r#"<div style="background:none repeat scroll 0 0 #fafafa"><p bgcolor="red" style="background:none">x</p></div><font size="+2147483647">y</font>"#,
        );
        assert_eq!(first_tag(&rendered, "div")["style"]["background"], 0xfafafa);
        assert!(first_tag(&rendered, "p").get("style").is_none());
        assert!(first_tag(&rendered, "font").get("style").is_none());

        let rendered = render_html(
            r#"<img src="https://cdn.example.com/photo.png" width="100" style="width:50%" alt="Example">"#,
        );
        let mut found = Vec::new();
        images(&rendered["nodes"], &mut found);
        assert!(found[0].get("width").is_none());
        assert_eq!(found[0]["style"]["widthPercent"], 50);
    }

    #[test]
    fn cellpadding_nested_reset_and_em_sizes() {
        let rendered = render_html(
            r#"<table cellpadding="6"><tr><td>outer<table><tr><td>inner</td></tr></table></td></tr></table>"#,
        );
        let mut cells = Vec::new();
        tags(&rendered["nodes"], "td", &mut cells);
        assert_eq!(cells[0]["style"]["padding"], json!([6, 6, 6, 6]));
        assert!(cells[1]["style"].get("padding").is_none());

        let rendered = render_html(
            r#"<div style="font-size:20px"><span style="font-size:.5em;padding-left:.5em">x</span></div>"#,
        );
        let style = &first_tag(&rendered, "span")["style"];
        assert_eq!(style["fontSize"], 10);
        assert_eq!(style["padding"], json!([0, 0, 0, 5]));
    }

    #[test]
    fn line_heights_in_pixels_inherit_as_pixels() {
        let rendered = render_html(
            r#"<div style="line-height:32px"><p style="font-size:24px">x</p></div><section style="line-height:1.5"><h1 style="font-size:24px">x</h1></section>"#,
        );
        assert_eq!(first_tag(&rendered, "div")["style"]["lineHeight"], 2);
        assert_eq!(first_tag(&rendered, "p")["style"]["lineHeight"], 1.33);
        assert_eq!(first_tag(&rendered, "h1")["style"], json!({"fontSize":24}));
    }

    #[test]
    fn clamped_and_misc_values() {
        let rendered = render_html(
            r#"<ol start="7" bgcolor="010203" style="padding:99px;margin-top:-4px;margin-bottom:99px;border:20px solid red;border-radius:99px;font-size:99px;line-height:9;color:#010203"><li style="list-style:none">x</li></ol>"#,
        );
        let ol = first_tag(&rendered, "ol");
        let style = &ol["style"];
        assert_eq!(style["padding"], json!([64, 64, 64, 64]));
        assert_eq!(style["marginTop"], 0);
        assert_eq!(style["marginBottom"], 64);
        assert_eq!(style["border"], json!([8, 8, 8, 8]));
        assert_eq!(style["radius"], 32);
        assert_eq!(style["fontSize"], 40);
        assert_eq!(style["lineHeight"], 2.5);
        assert_eq!(style["color"], 0x010203);
        assert_eq!(style["background"], 0x010203);
        assert_eq!(style["start"], 7);
        assert_eq!(first_tag(&rendered, "li")["style"]["plain"], true);

        let rendered = render_html(
            r#"<table border="1"><tr><td colspan="2" valign="bottom">x</td></tr></table><span style="font-weight:normal;text-decoration:underline line-through">x</span>"#,
        );
        assert_eq!(first_tag(&rendered, "table")["style"]["grid"], true);
        let td = first_tag(&rendered, "td");
        assert_eq!(td["style"]["colspan"], 2);
        assert_eq!(td["style"]["valign"], "bottom");
        let span = first_tag(&rendered, "span");
        assert_eq!(span["style"]["underline"], true);
        assert_eq!(span["style"]["strike"], true);
        assert_eq!(span["style"]["regular"], true);
        assert!(span.get("bold").is_none());
    }

    #[test]
    fn hostile_css_is_rejected() {
        let filler = "x".repeat(8100);
        let html = format!(
            r#"<div style="background:url(javascript:alert(1));color:expression(alert(1));border-color:var(--x);width:calc(100px);padding:-1px 2px;font-size:1e9px;line-height:NaN;{filler};margin-top:4px">safe</div><div style="color:{{{{tone}}}};}}padding:4px">next</div>"#
        );
        let rendered = render_html(&html);
        let serialized = rendered.to_string();
        for hostile in ["url(", "expression", "javascript", "var("] {
            assert!(!serialized.contains(hostile), "{hostile}");
        }
        let mut divs = Vec::new();
        tags(&rendered["nodes"], "div", &mut divs);
        assert!(divs[0]["style"].get("background").is_none());
        assert!(divs[0]["style"].get("color").is_none());
        assert!(divs[0]["style"].get("padding").is_none());
        assert!(divs[0]["style"].get("marginTop").is_none());
        assert!(divs[0]["style"].get("lineHeight").is_none());
        assert!(divs[1].get("style").is_none());
        assert_eq!(output_text(&rendered), "safenext");
    }

    #[test]
    fn url_semicolon_cannot_smuggle_declarations() {
        let rendered = render_html(
            r#"<div style="background:url(data:image/png;base64,aaaa;padding:9px) red">safe</div>"#,
        );
        let style = &first_tag(&rendered, "div")["style"];
        assert!(style.get("padding").is_none());
        assert_eq!(output_text(&rendered), "safe");
    }

    #[test]
    fn hidden_rules_drop_and_near_misses_stay() {
        for style in [
            "display:none",
            "visibility:hidden",
            "visibility:collapse",
            "opacity:0",
            "opacity:0%",
            "max-height:0;overflow:hidden",
            "height:0;overflow-y:clip",
            "mso-hide:all",
        ] {
            let rendered = render_html(&format!(
                r#"<div style="{style}">secret</div><div>shown</div>"#
            ));
            let text = output_text(&rendered);
            assert!(!text.contains("secret"), "{style}: {text}");
            assert!(text.contains("shown"), "{style}");
        }

        for html in [
            r#"<div style="height:0">stay</div>"#,
            r#"<div style="opacity:0.5">stay</div>"#,
            r#"<span style="font-size:0">gone<span style="font-size:14px">stay</span></span>"#,
            r#"<a href="https://example.com/security" style="mso-hide:all">stay</a>"#,
        ] {
            let text = output_text(&render_html(html));
            assert!(text.contains("stay"), "{html}: {text}");
        }

        let rendered = render_html(
            r#"<span style="font-size:0">gone<img src="https://cdn.example.com/icon.png" width="20" height="20"></span>"#,
        );
        let mut found = Vec::new();
        images(&rendered["nodes"], &mut found);
        assert_eq!(found.len(), 1);
        assert!(!output_text(&rendered).contains("gone"));
    }

    #[test]
    fn privacy_redaction_stays_aligned_across_hidden_content() {
        let html = r#"<span style="display:none">Ada Lovelace hidden</span>Ada <span style="display:none">hidden</span>Lovelace <p>Hello Ada Lovelace</p><div style="display:none">Ada Lovelace</div>"#;
        let names = vec!["Ada Lovelace".to_owned()];
        let rendered = render(&mail(html), Some(&names), true);
        let mut leaves = Vec::new();
        text_nodes(&rendered["nodes"], &mut leaves);
        let text = leaves.concat();
        assert!(leaves.iter().any(|leaf| leaf.contains(MASK)), "{leaves:?}");
        assert!(!text.contains("Ada"), "{text}");
        assert!(!text.contains("Lovelace"), "{text}");
        assert!(!text.contains("hidden"), "{text}");
        assert!(text.contains("Hello"), "{text}");

        // Hidden blocks also carry a line break leaf, so every later leaf would
        // shift by one if it were counted.
        let html = r#"<p>One</p><div style="display:none"><p>Ada</p><p>Lovelace</p></div><p>Two Ada Lovelace</p><table><tr><td style="opacity:0">x</td><td>Three</td></tr></table><p>Four</p>"#;
        let rendered = render(&mail(html), Some(&names), true);
        let mut leaves = Vec::new();
        text_nodes(&rendered["nodes"], &mut leaves);
        assert_eq!(leaves.len(), 4, "{leaves:?}");
        assert_eq!(
            (leaves[0].as_str(), leaves[2].as_str(), leaves[3].as_str()),
            ("One", "Three", "Four")
        );
        assert!(leaves[1].starts_with("Two ") && leaves[1].contains(MASK));
    }

    #[test]
    fn visibility_hidden_can_be_reopened_by_visible_children() {
        let rendered = render_html(
            r#"<div style="visibility:hidden;height:20px;background:#ff0000;background-image:url(https://cdn.example.com/parent.png);border:2px solid #00ff00"><span style="visibility:visible">visible child</span>hidden copy</div>"#,
        );
        let text = output_text(&rendered);
        assert!(text.contains("visible child"), "{text}");
        assert!(!text.contains("hidden copy"), "{text}");
        let parent = first_tag(&rendered, "div");
        assert!(parent["style"].get("background").is_none());
        assert!(parent["style"].get("backgroundImage").is_none());
        assert!(parent["style"].get("border").is_none());
        assert!(!rendered.to_string().contains("parent.png"));

        let rendered = render_html(
            r#"<style>.hidden{visibility:hidden;background-color:#ff0000;background-image:url(https://cdn.example.com/sheet.png)}.visible{visibility:visible}</style><div class="hidden"><span class="visible">sheet child</span>sheet hidden</div>"#,
        );
        let text = output_text(&rendered);
        assert!(text.contains("sheet child"), "{text}");
        assert!(!text.contains("sheet hidden"), "{text}");
        assert!(!rendered.to_string().contains("sheet.png"));

        let rendered = render_html(
            r#"<div style="visibility:hidden">outer hidden<span style="visibility:visible">visible start<span style="visibility:hidden">nested hidden</span>visible end</span></div>"#,
        );
        let text = output_text(&rendered);
        assert!(text.contains("visible startvisible end"), "{text}");
        assert!(!text.contains("outer hidden"), "{text}");
        assert!(!text.contains("nested hidden"), "{text}");

        let rendered = render_html(
            r#"<div style="display:none"><span style="visibility:visible">still hidden</span></div>"#,
        );
        assert!(!output_text(&rendered).contains("still hidden"));
    }

    #[test]
    fn visibility_hidden_images_and_names_stay_aligned() {
        let mut item = mail(
            r#"<div style="visibility:hidden"><img src="https://cdn.example.com/hidden.png"></div>"#,
        );
        item["images"] = json!([{"src":"https://cdn.example.com/hidden.png","alt":""}]);
        let rendered = render(&item, None, true);
        assert_eq!(rendered["images"], json!([]));
        let mut found = Vec::new();
        images(&rendered["nodes"], &mut found);
        assert!(found.is_empty());

        let names = vec!["Ada Lovelace".to_owned()];
        let rendered = render(
            &mail(
                r#"<div style="visibility:hidden">Ada <span style="visibility:visible">Ada Lovelace</span></div>"#,
            ),
            Some(&names),
            true,
        );
        let text = output_text(&rendered);
        assert!(text.contains(MASK), "{text}");
        assert!(!text.contains("Ada"), "{text}");
        assert!(!text.contains("Lovelace"), "{text}");
    }

    #[test]
    fn hidden_and_zero_pixels_never_fallback() {
        for html in [
            r#"<div style="display:none"><img src="https://cdn.example.com/pixel.png"></div>"#,
            r#"<img src="https://cdn.example.com/pixel.png" width="0" height="10">"#,
            r#"<img src="https://cdn.example.com/pixel.png" width="1" height="1">"#,
        ] {
            let mut item = mail(html);
            item["images"] = json!([{"src":"https://cdn.example.com/pixel.png","alt":""}]);
            let rendered = render(&item, None, true);
            assert_eq!(rendered["images"], json!([]), "{html}");
            let mut found = Vec::new();
            images(&rendered["nodes"], &mut found);
            assert!(
                found.iter().all(|image| image.get("source").is_none()),
                "{html}"
            );
        }

        let rendered = render_html(
            r#"<img src="https://cdn.example.com/photo.png" width="10" height="10" alt="Example photo">"#,
        );
        let mut found = Vec::new();
        images(&rendered["nodes"], &mut found);
        assert_eq!(found[0]["tiny"], false);
        assert_eq!(found[0]["source"], "https://cdn.example.com/photo.png");
    }

    const GOOGLE_NOTICE: &str = r#"
<div style="display:none">Your example.com sign-in mobile duplicate</div>
<div style="display:none;max-height:0;overflow:hidden">preheader Your example.com sign-in</div>
<table width="600" style="margin:0 auto"><tr><td>
<table width="100%"><tr><td>
<table width="100%"><tr><td>
<table><tr><td style="height:12px;line-height:12px">&nbsp;</td></tr></table>
<table><tr><td align="center"><img src="https://cdn.example.com/logo.png" width="72" height="24" style="margin:0 auto" alt="Example logo"></td></tr></table>
<table style="border:1px solid #dadce0;border-radius:8px"><tr><td>
<table><tr><td><img src="https://cdn.example.com/icon.png" width="24" height="24" alt=""></td><td><b>Your example.com sign-in</b></td></tr></table>
<p>A new sign-in was used on Example Browser.</p>
<table><tr><td><a href="https://example.com/security" style="background:#1a73e8;color:#ffffff;padding:10px 18px;border-radius:4px;text-decoration:none">Check activity</a></td></tr></table>
</td></tr></table>
</td></tr></table>
</td></tr></table>
</td></tr></table>
"#;

    #[test]
    fn google_notice_shape() {
        let rendered = render_html(GOOGLE_NOTICE);
        let text = output_text(&rendered);
        assert_eq!(
            text.matches("Your example.com sign-in").count(),
            1,
            "{text}"
        );
        assert!(!text.contains("preheader"));

        let button = first_tag(&rendered, "a");
        let style = &button["style"];
        assert_eq!(style["background"], 0x1a73e8);
        assert_eq!(style["color"], 0xffffff);
        assert_eq!(style["padding"], json!([10, 18, 10, 18]));
        assert_eq!(style["radius"], 4);
        assert_eq!(style["underline"], false);
        assert_eq!(button["href"], "https://example.com/security");

        let mut tables = Vec::new();
        tags(&rendered["nodes"], "table", &mut tables);
        let card = tables
            .iter()
            .find(|table| table["style"]["radius"] == 8)
            .unwrap();
        assert_eq!(card["style"]["border"], json!([1, 1, 1, 1]));
        assert_eq!(card["style"]["borderColor"], 0xdadce0);

        let mut found = Vec::new();
        images(&rendered["nodes"], &mut found);
        let logo = found.iter().find(|image| image["width"] == 72).unwrap();
        assert_eq!(logo["style"]["place"], "center");
        let icon = found.iter().find(|image| image["width"] == 24).unwrap();
        assert_eq!(icon["tiny"], false);
    }

    #[test]
    fn formatted_text_keeps_hidden_text() {
        let html = r#"<div style="display:none">hidden copy</div><p>visible</p>"#;
        let formatted = formatted_text(html);
        assert!(formatted.contains("hidden copy"));
        assert!(formatted.contains("visible"));
        assert!(!output_text(&render_html(html)).contains("hidden copy"));
    }

    #[test]
    fn style_blocks_cascade_media_and_hide() {
        let rendered = render_html(
            r#"<head><style>
                .secret{display:none}
                .clipped{max-height:0;overflow:hidden}
                .zero{font-size:0}
                .mso{mso-hide:all}
                @media (max-width:600px){.mobile{display:none}}
                @media (prefers-color-scheme:dark){.dark{display:none}}
                div{color:red}
                .shade{color:green}
                #box{color:blue}
                .important{font-size:24px!important}
            </style></head>
            <div class="secret">secret</div><div class="clipped">clipped</div><div class="zero">zero</div><div class="mso">mso</div>
            <div class="mobile">mobile stays</div><div class="dark">dark stays</div>
            <div id="box" class="shade important" style="color:yellow;font-size:10px">shown</div>"#,
        );
        let text = output_text(&rendered);
        for hidden in ["secret", "clipped", "zero", "mso"] {
            assert!(!text.contains(hidden), "{hidden}: {text}");
        }
        assert!(text.contains("mobile stays"));
        assert!(text.contains("dark stays"));
        let mut divs = Vec::new();
        tags(&rendered["nodes"], "div", &mut divs);
        let div = divs
            .iter()
            .find(|div| div["style"]["fontSize"] == 24)
            .unwrap();
        assert_eq!(div["style"]["color"], 0xffff00);
        let serialized = rendered.to_string();
        assert!(!serialized.contains("secret"));
        assert!(!serialized.contains("class"));
        assert!(!serialized.contains("background-image:url"));
    }

    #[test]
    fn sheet_specificity_and_source_order_cascade() {
        let rendered = render_html(
            r#"<style>div{color:red}.x{color:green}div{color:yellow}.x{color:blue}.x{color:green}</style><div class="x">x</div>"#,
        );
        assert_eq!(first_tag(&rendered, "div")["style"]["color"], 0x008000);

        let rendered = render_html(
            r#"<style>.x{color:green}#x{color:blue}.x{color:red}</style><div id="x" class="x">x</div>"#,
        );
        assert_eq!(first_tag(&rendered, "div")["style"]["color"], 0x0000ff);
    }

    #[test]
    fn important_sheet_rules_beat_inline_and_mjml_pattern() {
        let rendered = render_html(
            r#"<style>
            .x{width:20px!important}
            @media screen and (min-width:480px){.mj-column-per-50{width:50%!important}}
            </style><div class="x mj-column-per-50" style="width:100%">x</div>"#,
        );
        assert_eq!(first_tag(&rendered, "div")["style"]["widthPercent"], 50);

        let rendered = render_html(
            r#"<style>.x{font-size:30px!important}</style><div class="x" style="font-size:24px!important">x</div>"#,
        );
        assert_eq!(first_tag(&rendered, "div")["style"]["fontSize"], 24);
    }

    #[test]
    fn style_block_does_not_change_formatted_text_or_privacy_alignment() {
        let html = r#"<style>.gone{display:none}.name{color:red}</style><span class="gone">Ada hidden</span>Ada <span class="gone">x</span>Lovelace"#;
        let formatted = formatted_text(html);
        assert!(formatted.contains("Ada hidden"));
        assert!(!formatted.contains("display:none"));
        let names = vec!["Ada Lovelace".to_owned()];
        let rendered = render(&mail(html), Some(&names), true);
        let text = output_text(&rendered);
        assert!(text.contains(MASK), "{text}");
        assert!(!text.contains("Ada"), "{text}");
        assert!(!text.contains("hidden"), "{text}");
    }

    #[test]
    fn inherit_columns_clear_rowspan_and_dimension_clears() {
        let rendered = render_html(
            r#"<div style="color:#010203"><span style="color:inherit">x</span></div>
            <div style="float:left">f</div><section class="unused" style="display:inline-block">i</section><div class="inline" style="display:inline-block">i</div><br style="clear:both">
            <table><tr><td rowspan="3" style="float:left">c</td></tr></table>
            <div style="width:100px;height:20px;max-width:200px;width:auto;height:auto;max-width:none">d</div>"#,
        );
        assert_eq!(first_tag(&rendered, "span")["style"]["color"], 0x010203);
        let mut divs = Vec::new();
        tags(&rendered["nodes"], "div", &mut divs);
        assert_eq!(divs[1]["style"]["side"], "left");
        assert_eq!(divs[2]["style"]["side"], "inline");
        assert_eq!(first_tag(&rendered, "br")["style"]["clear"], true);
        let td = first_tag(&rendered, "td");
        assert_eq!(td["style"]["rowspan"], 3);
        assert!(td["style"].get("side").is_none());
        let clearance = divs.last().unwrap();
        assert!(clearance["style"].get("width").is_none());
        assert!(clearance["style"].get("height").is_none());
        assert!(clearance["style"].get("maxWidth").is_none());
    }

    #[test]
    fn stylesheet_width_does_not_unhide_tracking_pixel() {
        let rendered = render_html(
            r#"<style>img{width:100%;height:auto}</style><span>visible</span><img src="https://cdn.example.com/pixel.png" width="1" height="1">"#,
        );
        let mut found = Vec::new();
        images(&rendered["nodes"], &mut found);
        assert_eq!(found[0]["tiny"], true);
        assert!(found[0].get("source").is_none());
    }

    #[test]
    fn background_images_are_typed_and_safe() {
        let rendered = render_html(
            r#"<div style="height:20px;background:url('https://cdn.example.com/Bg.png') center/cover no-repeat">x</div>"#,
        );
        let image = &first_tag(&rendered, "div")["style"]["backgroundImage"];
        assert_eq!(image["source"], "https://cdn.example.com/Bg.png");
        assert_eq!(image["fit"], "cover");
        assert_eq!(image["position"], json!([50, 50]));
        assert_eq!(image["repeat"], "none");

        let rendered = render_html(
            r#"<div style="height:20px;background:url(https://cdn.example.com/size.png) center / 50% 30px no-repeat">x</div>"#,
        );
        let image = &first_tag(&rendered, "div")["style"]["backgroundImage"];
        assert_eq!(image["widthPercent"], 50);
        assert_eq!(image["height"], 30);

        let rendered = render_html(
            r#"<table><tr><td background="https://cdn.example.com/cell.png" height="30">x</td></tr></table>"#,
        );
        assert_eq!(
            first_tag(&rendered, "td")["style"]["backgroundImage"]["source"],
            "https://cdn.example.com/cell.png"
        );

        let rendered = render_html(
            r#"<style>.bg{background-position:left top;background-size:50% 20px;background-repeat:repeat-x;background-image:url(https://cdn.example.com/block.png)}</style><div class="bg" style="height:20px">x</div>"#,
        );
        let image = &first_tag(&rendered, "div")["style"]["backgroundImage"];
        assert_eq!(image["source"], "https://cdn.example.com/block.png");
        assert_eq!(image["widthPercent"], 50);
        assert_eq!(image["height"], 20);
        assert_eq!(image["position"], json!([0, 0]));
        assert_eq!(image["repeat"], "x");

        let rendered = render_html(
            r#"<div style="height:20px;background-image:url(https://cdn.example.com/block.png);background-position:bottom">x</div>"#,
        );
        assert_eq!(
            first_tag(&rendered, "div")["style"]["backgroundImage"]["position"],
            json!([50, 100])
        );

        let rendered = render_html(
            r#"<div style="height:20px;background:rgb(0 0 0 / 50%) url(https://cdn.example.com/slash.png) center no-repeat">x</div>"#,
        );
        let image = &first_tag(&rendered, "div")["style"]["backgroundImage"];
        assert_eq!(image["position"], json!([50, 50]));
        assert!(image.get("width").is_none());
        assert_eq!(first_tag(&rendered, "div")["style"]["background"], 0x808080);

        let rendered = render_html(
            r#"<div style="height:20px;background-image:url(https://cdn.example.com/old.png);background-position:right top;background-repeat:repeat-x;background-image:linear-gradient(red,blue);background-image:url(https://cdn.example.com/new.png)">x</div>"#,
        );
        let image = &first_tag(&rendered, "div")["style"]["backgroundImage"];
        assert_eq!(image["source"], "https://cdn.example.com/new.png");
        assert_eq!(image["position"], json!([100, 0]));
        assert_eq!(image["repeat"], "x");
    }

    #[test]
    fn background_images_reject_or_suppress_unsafe_uses() {
        for declaration in [
            "background-image:url(http://cdn.example.com/x.png)",
            "background-image:url(data:image/png;base64,aaaa)",
            "background-image:linear-gradient(red,blue)",
            "background-image:url(https://localhost/x.png)",
        ] {
            let rendered = render_html(&format!(
                r#"<div style="height:20px;{declaration}">x</div>"#
            ));
            assert!(
                first_tag(&rendered, "div")["style"]
                    .get("backgroundImage")
                    .is_none(),
                "{declaration}"
            );
        }

        let rendered = render(
            &mail(
                r#"<div style="height:20px;background-image:url(https://cdn.example.com/x.png)">x</div>"#,
            ),
            None,
            false,
        );
        assert!(
            first_tag(&rendered, "div")["style"]
                .get("backgroundImage")
                .is_none()
        );

        for html in [
            r#"<div style="width:1px;height:20px;background-image:url(https://cdn.example.com/x.png)">x</div>"#,
            r#"<div style="background-image:url(https://cdn.example.com/x.png)"></div>"#,
        ] {
            let mut item = mail(html);
            item["images"] = json!([{"src":"https://cdn.example.com/x.png","alt":""}]);
            let rendered = render(&item, None, true);
            assert_eq!(rendered["images"], json!([]), "{html}");
            let mut divs = Vec::new();
            tags(&rendered["nodes"], "div", &mut divs);
            assert!(
                divs.iter()
                    .all(|div| div["style"].get("backgroundImage").is_none()),
                "{html}"
            );
        }

        let names = vec!["Ada Lovelace".to_owned()];
        let rendered = render(
            &mail(
                r#"<div style="height:20px;background-image:url(https://cdn.example.com/Ada%20Lovelace.png)">x</div>"#,
            ),
            Some(&names),
            true,
        );
        assert!(
            first_tag(&rendered, "div")["style"]
                .get("backgroundImage")
                .is_none()
        );
    }

    #[test]
    fn unicode_important_spacing_and_invalid_values_do_not_reveal_hidden_content() {
        for html in [
            r#"<div style="display:none ! important">hidden</div>"#,
            r#"<style>.x{display:none ! important}</style><div class="x">hidden</div>"#,
            r#"<div style="display:none;display:foo">hidden</div>"#,
            r#"<div style="visibility:hidden;visibility:foo">hidden</div>"#,
            r#"<div style="opacity:0;opacity:foo">hidden</div>"#,
            r#"<div style="height:0;height:foo;overflow:hidden">hidden</div>"#,
        ] {
            assert!(
                !output_text(&render_html(html)).contains("hidden"),
                "{html}"
            );
        }
        let rendered = render_html(
            r#"<style>.x{color:ééééééé! important}</style><div class="x" style="color:ééééééé! important;visibility:foo;visibility:visible">shown</div>"#,
        );
        assert!(output_text(&rendered).contains("shown"));
    }

    #[test]
    fn important_precedence_table() {
        let rendered =
            render_html(r#"<div style="display:block!important;display:none">shown</div>"#);
        assert!(output_text(&rendered).contains("shown"));
        let rendered =
            render_html(r#"<div style="display:none!important;display:block">hidden</div>"#);
        assert!(!output_text(&rendered).contains("hidden"));

        let rendered = render_html(r#"<div style="padding-top:5px!important;padding:0">x</div>"#);
        assert_eq!(
            first_tag(&rendered, "div")["style"]["padding"],
            json!([5, 0, 0, 0])
        );

        let rendered = render_html(
            r#"<style>.x{padding-top:6px!important}</style><div class="x" style="padding-top:2px">x</div>"#,
        );
        assert_eq!(
            first_tag(&rendered, "div")["style"]["padding"],
            json!([6, 0, 0, 0])
        );
        let rendered = render_html(
            r#"<style>.x{padding-top:6px!important}</style><div class="x" style="padding-top:2px!important">x</div>"#,
        );
        assert_eq!(
            first_tag(&rendered, "div")["style"]["padding"],
            json!([2, 0, 0, 0])
        );
    }

    #[test]
    fn nonmatching_media_do_not_leak_and_desktop_copy_stays() {
        let rendered = render_html(
            r#"<style>
            .m{display:none}
            @media (max-width:600px){.m{display:block!important}.d{display:none!important}}
            @media (prefers-color-scheme:dark){.dark{color:rgb(1,2,3)}}
            </style><div class="m">mobile copy</div><div class="d">desktop copy</div><div class="dark">dark copy</div>"#,
        );
        let text = output_text(&rendered);
        assert!(text.contains("desktop copy"), "{text}");
        assert!(!text.contains("mobile copy"), "{text}");
        let mut divs = Vec::new();
        tags(&rendered["nodes"], "div", &mut divs);
        let dark = divs
            .iter()
            .find(|div| div["children"].to_string().contains("dark copy"))
            .unwrap();
        assert!(dark["style"].get("color").is_none());
    }

    #[test]
    fn hostile_sheet_bounds_finish() {
        let start = std::time::Instant::now();
        let mut sheet = String::new();
        for _ in 0..1500 {
            sheet.push_str("html body div div div div div .c{color:red}");
        }
        let mut html = format!("<style>{sheet}</style>");
        let group = format!("{}x{}", "<div class='c'>".repeat(45), "</div>".repeat(45));
        for _ in 0..45 {
            html.push_str(&group);
        }
        html.push_str(r#"<div class='c' style='padding-top:5px'>last</div>"#);
        assert!(html.encode_utf16().count() <= 256_000);
        let first = cascade_metrics(&html);
        assert_eq!(first, cascade_metrics(&html));
        assert!(first.2, "budget did not stop: {first:?}");
        assert!(first.0 <= sheet::MATCH_STEP_LIMIT);
        assert!(first.1 <= sheet::APPLIED_DECLARATION_LIMIT);
        let rendered = render_html(&html);
        assert!(
            rendered["nodes"]
                .as_array()
                .is_some_and(|nodes| !nodes.is_empty())
        );
        let mut divs = Vec::new();
        tags(&rendered["nodes"], "div", &mut divs);
        assert!(divs.iter().any(|div| {
            div["children"].to_string().contains("last")
                && div["style"]["padding"] == json!([5, 0, 0, 0])
        }));
        println!("hostile sheet render: {:?}", start.elapsed());
        assert!(start.elapsed() < std::time::Duration::from_secs(10));
    }

    #[test]
    fn hostile_applied_declaration_budget_stops() {
        let declarations = "color:red;".repeat(300);
        let group = format!("{}x{}", "<div>".repeat(45), "</div>".repeat(45));
        let mut html = format!("<style>*{{{declarations}}}</style>");
        for _ in 0..45 {
            html.push_str(&group);
        }
        let metrics = cascade_metrics(&html);
        assert!(metrics.2, "budget did not stop: {metrics:?}");
        assert!(metrics.1 <= sheet::APPLIED_DECLARATION_LIMIT);
    }

    #[test]
    fn hostile_unbalanced_braces_finish() {
        let declarations = "color:red;".repeat(3000);
        let rendered = render_html(&format!(
            r#"<style>.x{{{}{}</style><div class="x">x</div>"#,
            declarations,
            "{".repeat(2000)
        ));
        assert!(rendered["nodes"].is_array());
    }

    #[test]
    fn hostile_declaration_lists_finish() {
        let declarations = "color:red;".repeat(3000);
        let rendered = render_html(&format!(r#"<div style="{declarations}">x</div>"#));
        assert_eq!(first_tag(&rendered, "div")["style"]["color"], 0xff0000);
        let rendered = render_html(&format!(
            r#"<style>.x{{{declarations}}}</style><div class="x">x</div>"#
        ));
        assert_eq!(first_tag(&rendered, "div")["style"]["color"], 0xff0000);
    }

    #[test]
    fn a_background_alone_does_not_replace_the_written_text() {
        let html =
            r#"<div style="height:200px;background:url(https://cdn.example.com/hero.png)"></div>"#;
        let mut item = mail(html);
        assert_eq!(render(&item, None, true)["nodes"], json!([]));
        item["body"] = " \n".into();
        assert!(
            render(&item, None, true)["nodes"]
                .to_string()
                .contains("hero.png")
        );
        item["body"] = "plain body".into();
        item["html"] = format!("<p>Hello</p>{html}").into();
        assert!(
            render(&item, None, true)["nodes"]
                .to_string()
                .contains("hero.png")
        );
    }

    #[test]
    fn later_rules_reopen_images_and_sections() {
        let rendered = render_html(
            r#"<style>.i{max-height:0}.i{max-height:none}.j{max-height:1px}.j{max-height:300px}</style><img class="i" src="https://cdn.example.com/i.png"><img class="j" src="https://cdn.example.com/j.png">"#,
        );
        let mut found = Vec::new();
        images(&rendered["nodes"], &mut found);
        assert_eq!(found.len(), 2);
        assert!(found.iter().all(|image| image["tiny"] == false));
        for (rules, shown) in [
            ("max-height:0;overflow-y:hidden;overflow:visible", true),
            ("max-height:0;overflow:hidden;overflow-y:visible", false),
            ("max-height:0;overflow:visible;overflow-y:hidden", false),
            ("max-height:0;overflow:hidden;overflow:nonsense", false),
        ] {
            let rendered = render_html(&format!(r#"<div style="{rules}">section</div><p>x</p>"#));
            assert_eq!(output_text(&rendered).contains("section"), shown, "{rules}");
        }
    }

    #[test]
    fn backgrounds_drawn_at_no_size_are_never_loaded() {
        let shown = |size: &str, repeat: &str| {
            render_html(&format!(
                r#"<div style="background-image:url(https://t.example.com/open.png);background-size:{size};background-repeat:{repeat}">text</div>"#
            ))
            .to_string()
            .contains("open.png")
        };
        for size in [
            "0",
            "0 0",
            "auto 0",
            "1px 1px",
            "2px 2px",
            "100% 0%",
            "0.5px 100%",
        ] {
            for repeat in ["repeat", "repeat-x", "repeat-y", "no-repeat"] {
                assert!(!shown(size, repeat), "{size} {repeat}");
            }
        }
        // A thin tile fills the box only when it repeats along its thin side.
        for (size, repeat, visible) in [
            ("100% 2px", "repeat-y", true),
            ("100% 2px", "repeat", true),
            ("100% 2px", "repeat-x", false),
            ("100% 2px", "no-repeat", false),
            ("1px 100%", "repeat-x", true),
            ("1px 40px", "repeat-x", true),
            ("99% 2px", "repeat-y", true),
            ("99% 2px", "repeat", false),
            // Too fine to draw, or as small as the image itself turns out to be.
            ("1px 40px", "repeat", false),
            ("2px", "repeat", false),
            ("2px 1%", "repeat-x", false),
            ("2px", "repeat-y", false),
            ("2px", "no-repeat", false),
            ("24px", "no-repeat", true),
        ] {
            assert_eq!(shown(size, repeat), visible, "{size} {repeat}");
        }
    }
}
