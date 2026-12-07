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
                if stack.len() >= 96 {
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
                    if count > 4000 || stack.len() >= 96 {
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
                if stack.len() >= 96 {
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
    static LENGTH: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"^(\d+(?:\.\d+)?|\.\d+)(px|pt|em|rem|ex|ch|%)$").unwrap());
    if value.len() > 32 {
        return None;
    }
    let captures = LENGTH.captures(value)?;
    let amount: f64 = captures[1].parse().ok()?;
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

#[derive(Default)]
struct Style {
    width: Option<f64>,
    height: Option<f64>,
    bold: bool,
    italic: bool,
}

fn style(attrs: &BTreeMap<String, String>) -> Style {
    let get = |key: &str| attrs.get(key).map_or("", String::as_str);
    let size = |name| {
        let value = get(name);
        if value.bytes().all(|b| b.is_ascii_digit()) {
            dimension(&format!("{value}px"), name == "width").flatten()
        } else {
            dimension(
                &value.trim_matches(js_whitespace).to_ascii_lowercase(),
                name == "width",
            )
            .flatten()
        }
    };
    let mut style = Style {
        width: size("width"),
        height: size("height"),
        ..Default::default()
    };
    let declarations = get("style");
    let end = declarations
        .char_indices()
        .nth(8000)
        .map_or(declarations.len(), |(i, _)| i);
    for declaration in declarations[..end].split(';') {
        let Some((key, value)) = declaration.split_once(':') else {
            continue;
        };
        let value = value.trim_matches(js_whitespace).to_ascii_lowercase();
        let value = match value.rsplit_once('!') {
            Some((before, after)) if after.trim_matches(js_whitespace) == "important" => {
                before.trim_end_matches(js_whitespace)
            }
            _ => &value,
        };
        match key
            .trim_matches(js_whitespace)
            .to_ascii_lowercase()
            .as_str()
        {
            "width" if let Some(px) = dimension(value, true) => style.width = px,
            "height" if let Some(px) = dimension(value, false) => style.height = px,
            "font-weight"
                if value == "bold"
                    || value == "normal"
                    || matches!(value.as_bytes(), [b'1'..=b'9', b'0', b'0']) =>
            {
                style.bold =
                    value == "bold" || matches!(value.as_bytes(), [b'6'..=b'9', b'0', b'0']);
            }
            "font-style" if includes("normal italic oblique", value) => {
                style.italic = value != "normal"
            }
            _ => {}
        }
    }
    style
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
        let tiny =
            style.width.is_some_and(|px| px <= 2.0) || style.height.is_some_and(|px| px <= 2.0);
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
                value[key] = if px.fract() == 0.0 {
                    json!(px as u32)
                } else {
                    json!(px)
                };
            }
        }
        value
    }

    fn node(&mut self, node: Node) -> Value {
        match node {
            Node::Text(s) => json!({"kind":"text", "text": self.rendered.next().unwrap_or(s)}),
            Node::Element(e) => {
                let children: Vec<_> = e.children.into_iter().map(|node| self.node(node)).collect();
                if block(&e.tag) {
                    self.rendered.next();
                }
                let attr = |name: &str| e.attrs.get(name).map_or("", String::as_str);
                let style = style(&e.attrs);
                if e.tag == "img" {
                    return self.image(attr("src"), attr("alt"), &style, true);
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
                value
            }
        }
    }
}

pub fn render(mail: &Value, names: Option<&[String]>, images: bool) -> Value {
    let nodes = parse(text(mail, "html")).unwrap_or_default();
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
        tiny_sources: HashSet::new(),
        has_image: false,
    };
    let nodes: Vec<_> = nodes.into_iter().map(|node| render.node(node)).collect();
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
