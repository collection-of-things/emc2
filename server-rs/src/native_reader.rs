use std::collections::{BTreeMap, HashSet};
use std::sync::LazyLock;

use html5gum::{DefaultEmitter, Token, Tokenizer};
use regex::Regex;
use serde_json::{Value, json};
use url::Url;

use crate::native_privacy::{
    MASK, js_whitespace, recipient_entries, redact, redact_parts, unquote,
};

enum Node {
    Text(String),
    Element(Element),
}

struct Element {
    tag: String,
    attrs: BTreeMap<String, String>,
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

fn parse(html: &str) -> Option<Vec<Node>> {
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
    let mut stack: Vec<(String, Option<Element>)> = Vec::new();
    fn push(stack: &mut [(String, Option<Element>)], roots: &mut Vec<Node>, node: Node) {
        if let Some((_, parent)) = stack.last_mut() {
            if let Some(parent) = parent {
                parent.children.push(node);
            }
        } else {
            roots.push(node);
        }
    }
    fn close(stack: &mut Vec<(String, Option<Element>)>, roots: &mut Vec<Node>) {
        if let Some((_, Some(node))) = stack.pop() {
            push(stack, roots, Node::Element(node));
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
                    .any(|(name, _)| matches!(name.as_str(), "svg" | "math"));
                if raw == "image" && !foreign {
                    raw = "img".into();
                }
                if raw == "form" && stack.iter().any(|(name, _)| name == "form") {
                    continue;
                }
                while stack
                    .last()
                    .is_some_and(|(name, _)| implicitly_closes(name, &raw))
                {
                    close(&mut stack, &mut roots);
                }
                if stack.len() >= 56 {
                    return None;
                }
                let element = (!contains(dropped, &raw)
                    && stack.last().is_none_or(|(_, parent)| parent.is_some()))
                .then(|| Element {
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
                    children: vec![],
                });
                if includes(VOID, &raw)
                    || tag.self_closing && (foreign || matches!(raw.as_str(), "svg" | "math"))
                {
                    if let Some(element) = element {
                        push(&mut stack, &mut roots, Node::Element(element));
                    }
                } else {
                    stack.push((raw, element));
                }
            }
            Token::EndTag(tag) => {
                let name = tag.name.as_slice();
                let implicit = matches!(name, b"br" | b"p");
                if name != b"br"
                    && let Some(start) = stack.iter().rposition(|(open, _)| open.as_bytes() == name)
                {
                    while stack.len() > start {
                        close(&mut stack, &mut roots);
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
                            tag: String::from_utf8(name.to_vec()).ok()?,
                            attrs: BTreeMap::new(),
                            children: vec![],
                        }),
                    );
                }
            }
            Token::String(s) => {
                if stack.len() >= 56 {
                    return None;
                }
                let target = match stack.last_mut() {
                    Some((_, Some(parent))) => &mut parent.children,
                    Some((_, None)) => continue,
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
        close(&mut stack, &mut roots);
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
    Some(roots)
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
    let Some(nodes) = parse(html) else {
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

/// Inline declarations of one element, in source order and lowercased. Both
/// `prune` and `style` read them, so they agree on what a declaration says.
struct Css {
    declarations: Vec<(String, String)>,
}

impl Css {
    fn parse(attrs: &BTreeMap<String, String>) -> Self {
        let Some(source) = attrs.get("style") else {
            return Self {
                declarations: vec![],
            };
        };
        let end = source
            .char_indices()
            .nth(8000)
            .map_or(source.len(), |(i, _)| i);
        let declarations = split_declarations(&source[..end])
            .into_iter()
            .filter_map(|declaration| {
                let (key, value) = declaration.split_once(':')?;
                let value = value.trim_matches(js_whitespace).to_ascii_lowercase();
                Some((
                    key.trim_matches(js_whitespace).to_ascii_lowercase(),
                    strip_important(&value).to_owned(),
                ))
            })
            .collect();
        Self { declarations }
    }

    fn get(&self, key: &str) -> Option<&str> {
        self.declarations
            .iter()
            .rev()
            .find(|(name, _)| name == key)
            .map(|(_, value)| value.as_str())
    }
}

fn split_declarations(source: &str) -> Vec<&str> {
    let mut result = Vec::new();
    let mut start = 0;
    let mut depth = 0usize;
    let mut quote = None;
    let mut escaped = false;
    for (index, c) in source.char_indices() {
        if escaped {
            escaped = false;
            continue;
        }
        if c == '\\' {
            escaped = true;
            continue;
        }
        if let Some(active) = quote {
            if c == active {
                quote = None;
            }
            continue;
        }
        match c {
            '\'' | '"' => quote = Some(c),
            '(' => depth += 1,
            ')' => depth = depth.saturating_sub(1),
            ';' if depth == 0 => {
                result.push(&source[start..index]);
                start = index + 1;
            }
            _ => {}
        }
    }
    result.push(&source[start..]);
    result
}

fn strip_important(value: &str) -> &str {
    let mut depth = 0usize;
    let mut quote = None;
    let mut escaped = false;
    let mut bang = None;
    for (index, c) in value.char_indices() {
        if escaped {
            escaped = false;
            continue;
        }
        if c == '\\' {
            escaped = true;
            continue;
        }
        if let Some(active) = quote {
            if c == active {
                quote = None;
            }
            continue;
        }
        match c {
            '\'' | '"' => quote = Some(c),
            '(' => depth += 1,
            ')' => depth = depth.saturating_sub(1),
            '!' if depth == 0 => bang = Some(index),
            _ => {}
        }
    }
    if let Some(index) = bang
        && value[index + 1..].trim_matches(js_whitespace) == "important"
    {
        return value[..index].trim_end_matches(js_whitespace);
    }
    value.trim_matches(js_whitespace)
}

fn split_tokens(value: &str) -> Vec<&str> {
    let mut result = Vec::new();
    let mut start = None;
    let mut depth = 0usize;
    let mut quote = None;
    let mut escaped = false;
    for (index, c) in value.char_indices() {
        if escaped {
            escaped = false;
            continue;
        }
        if c == '\\' {
            escaped = true;
            continue;
        }
        if let Some(active) = quote {
            if c == active {
                quote = None;
            }
            continue;
        }
        match c {
            '\'' | '"' => quote = Some(c),
            '(' => depth += 1,
            ')' => depth = depth.saturating_sub(1),
            _ if depth == 0 && c.is_whitespace() => {
                if let Some(first) = start.take() {
                    result.push(&value[first..index]);
                }
            }
            _ => {
                if start.is_none() {
                    start = Some(index);
                }
            }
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
    grid: bool,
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
        if self.grid {
            object.insert("grid".into(), true.into());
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

fn apply_background(style: &mut Style, value: &str) {
    let tokens = split_tokens(value);
    // `none` in the shorthand is the missing image, so a color still wins.
    if let Some(value) = tokens.iter().find_map(|token| colour(token, false)) {
        apply_colour_value(&mut style.background, Some(value));
    } else if tokens.contains(&"none") {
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
}

/// Reads presentation from attributes and inline CSS into typed, clamped
/// values. CSS wins over attributes, and anything unrecognized is ignored.
fn style(attrs: &BTreeMap<String, String>, tag: &str, inherited: Inherited) -> Style {
    let Inherited {
        font_size: inherited_font_size,
        line_pixels,
        cell_padding,
    } = inherited;
    let get = |key: &str| attrs.get(key).map_or("", String::as_str);
    let css = Css::parse(attrs);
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
    }
    if tag == "table" {
        style.grid = get("border")
            .trim_matches(js_whitespace)
            .parse::<f64>()
            .is_ok_and(|border| border > 0.0);
    }

    for (key, value) in &css.declarations {
        match key.as_str() {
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

    for (key, value) in &css.declarations {
        match key.as_str() {
            "width" => {
                if let Some(value) = dimension_value(value, true) {
                    style.set_width(value);
                }
            }
            "height" => {
                if let Some(value) = dimension_value(value, false) {
                    style.set_height(value);
                }
            }
            "max-width" => {
                if let Some(DimensionValue::Px(px)) = dimension_value(value, false) {
                    style.max_width = Some(px);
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
            "background" => apply_background(&mut style, value),
            "color" => apply_colour_value(&mut style.color, colour(value, false)),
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

fn font_zero(attrs: &BTreeMap<String, String>, tag: &str, inherited: bool) -> bool {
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
    let css = Css::parse(attrs);
    for (key, value) in &css.declarations {
        let size = match key.as_str() {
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

/// Drops what the sender hides. Run it before `parts`, so the redacted leaves
/// keep matching the nodes `Render::node` visits. Images in dropped content go
/// to `hidden_images`, which keeps hidden trackers out of the fallback images.
fn prune(nodes: Vec<Node>, zero: bool, hidden_images: &mut HashSet<String>) -> Vec<Node> {
    let mut result = Vec::new();
    for node in nodes {
        let node = match node {
            Node::Text(text) => (!zero).then_some(Node::Text(text)),
            Node::Element(mut element) => {
                let css = Css::parse(&element.attrs);
                let display = css.get("display").is_some_and(|value| value == "none");
                let visibility = css
                    .get("visibility")
                    .is_some_and(|value| matches!(value, "hidden" | "collapse"));
                let opacity = css.get("opacity").is_some_and(opacity_zero);
                let clipped = (css.get("max-height").is_some_and(zero_length)
                    || css.get("height").is_some_and(zero_length))
                    && ["overflow", "overflow-x", "overflow-y"].iter().any(|key| {
                        css.get(key)
                            .is_some_and(|value| matches!(value, "hidden" | "clip"))
                    });
                // Outlook bulletproof buttons use mso-hide:all on the real button;
                // keep it when it contains a usable link.
                let mso =
                    css.get("mso-hide").is_some_and(|value| value == "all") && !has_link(&element);
                if display || visibility || opacity || clipped || mso {
                    if element.tag == "img"
                        && let Some(source) =
                            element.attrs.get("src").and_then(|src| safe_url(src, true))
                    {
                        hidden_images.insert(source.as_str().to_owned());
                    }
                    collect_hidden_images(&element.children, hidden_images);
                    None
                } else {
                    let child_zero = font_zero(&element.attrs, &element.tag, zero);
                    element.children = prune(element.children, child_zero, hidden_images);
                    Some(Node::Element(element))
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

struct Render<'a> {
    names: Option<&'a [String]>,
    images: bool,
    rendered: std::vec::IntoIter<String>,
    tiny_sources: HashSet<String>,
    has_image: bool,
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

    fn image(&mut self, raw: &str, alt: &str, style: &Style, formatted: bool) -> Value {
        let source = safe_url(raw, true);
        let tiny = style.width.is_some_and(|px| px <= 2.0)
            || style.height.is_some_and(|px| px <= 2.0)
            || style.width_zero
            || style.height_zero;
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
        if self.images
            && !tiny
            && let Some(source) = source.filter(|url| self.permits(raw, url))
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
                let style = style(&e.attrs, &e.tag, inherited);
                let within = Inherited {
                    font_size: style.resolved_font_size,
                    line_pixels: style.line_pixels,
                    cell_padding: if e.tag == "table" {
                        cellpadding(attr("cellpadding"))
                    } else {
                        inherited.cell_padding
                    },
                };
                if e.tag == "img" {
                    return self.image(attr("src"), attr("alt"), &style, true);
                }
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
                let typed = style.object(false);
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
    let nodes = prune(
        parse(text(mail, "html")).unwrap_or_default(),
        false,
        &mut hidden_images,
    );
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
    };
    let nodes: Vec<_> = nodes
        .into_iter()
        .map(|node| {
            render.node(
                node,
                Inherited {
                    font_size: 16.0,
                    line_pixels: None,
                    cell_padding: None,
                },
            )
        })
        .collect();
    let formatted = visible || render.has_image;
    let body = text(mail, "body");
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
}
