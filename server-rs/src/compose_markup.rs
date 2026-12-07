use url::Url;

use crate::wire_json;

const TAGS: &[&str] = &[
    "div",
    "p",
    "br",
    "strong",
    "em",
    "u",
    "a",
    "ul",
    "ol",
    "li",
    "blockquote",
];

enum Node<'a> {
    Text(String),
    Tag {
        name: &'a str,
        href: Option<String>,
        children: Vec<Node<'a>>,
    },
}

pub fn matches(html: &str, body: &str) -> bool {
    if wire_json::units(html).take(256_001).count() > 256_000 {
        return false;
    }
    let mut parser = Parser {
        input: html,
        events: 0,
    };
    let Some(nodes) = parser.children(&mut Vec::new()) else {
        return false;
    };
    if !parser.input.is_empty() {
        return false;
    }
    let mut plain = text(&nodes);
    if matches!(nodes.last(), Some(Node::Tag { name, .. }) if is_block(name))
        && plain.ends_with('\n')
    {
        plain.pop();
    }
    plain == body
}

struct Parser<'a> {
    input: &'a str,
    events: usize,
}

impl<'a> Parser<'a> {
    fn event(&mut self, depth: usize) -> Option<()> {
        self.events += 1;
        (self.events <= 4000 && depth < 48).then_some(())
    }

    fn children(&mut self, ancestors: &mut Vec<&'a str>) -> Option<Vec<Node<'a>>> {
        let mut children = Vec::new();
        while !self.input.is_empty() && !self.input.starts_with("</") {
            self.event(ancestors.len())?;
            if let Some(tag) = self.input.strip_prefix('<') {
                let end = tag.find('>')?;
                let (opening, rest) = tag.split_at(end);
                self.input = &rest[1..];
                let (name, href) = if let Some(attr) = opening
                    .strip_prefix("a href=\"")
                    .and_then(|value| value.strip_suffix('"'))
                {
                    let href = decode_text(attr, &mut self.events)?;
                    let url = Url::parse(&href).ok()?;
                    if wire_json::units(&href).take(2049).count() > 2048
                        || href
                            .chars()
                            .any(|c| js_whitespace(c) || c <= '\u{1f}' || c == '\u{7f}')
                        || !matches!(url.scheme(), "https" | "http" | "mailto")
                        || !url.username().is_empty()
                        || url.password().is_some()
                        || url.as_str() != href
                        || ancestors.contains(&"a")
                    {
                        return None;
                    }
                    ("a", Some(href))
                } else if opening != "a" && TAGS.contains(&opening) {
                    (opening, None)
                } else {
                    return None;
                };
                if (is_block(name) && ancestors.last() == Some(&"p"))
                    || (name == "li" && ancestors.last() == Some(&"li"))
                {
                    return None;
                }
                let nested = if name == "br" {
                    Vec::new()
                } else {
                    ancestors.push(name);
                    let nested = self.children(ancestors)?;
                    ancestors.pop();
                    self.input = self
                        .input
                        .strip_prefix("</")?
                        .strip_prefix(name)?
                        .strip_prefix('>')?;
                    nested
                };
                children.push(Node::Tag {
                    name,
                    href,
                    children: nested,
                });
            } else {
                let end = self.input.find('<').unwrap_or(self.input.len());
                let value = decode_text(&self.input[..end], &mut self.events)?;
                if matches!(ancestors.last(), Some(&("ul" | "ol")))
                    && value.chars().all(js_whitespace)
                {
                    return None;
                }
                self.input = &self.input[end..];
                children.push(Node::Text(value));
            }
        }
        Some(children)
    }
}

fn decode_text(mut input: &str, events: &mut usize) -> Option<String> {
    let mut text = String::with_capacity(input.len());
    while !input.is_empty() {
        let n = input
            .find(['&', '<', '>', '"', '\n', '\r'])
            .unwrap_or(input.len());
        text.push_str(&input[..n]);
        input = &input[n..];
        if input.is_empty() {
            break;
        }
        let (entity, value) = [
            ("&amp;", '&'),
            ("&lt;", '<'),
            ("&gt;", '>'),
            ("&quot;", '"'),
        ]
        .into_iter()
        .find(|(entity, _)| input.starts_with(entity))?;
        *events += 1;
        if *events > 4000 {
            return None;
        }
        text.push(value);
        input = &input[entity.len()..];
    }
    Some(text)
}

pub fn js_whitespace(c: char) -> bool {
    matches!(c, '\u{09}'..='\u{0d}' | ' ' | '\u{a0}' | '\u{1680}' | '\u{2000}'..='\u{200a}' | '\u{2028}' | '\u{2029}' | '\u{202f}' | '\u{205f}' | '\u{3000}' | '\u{feff}')
}

fn is_block(name: &str) -> bool {
    matches!(name, "div" | "p" | "li" | "ul" | "ol" | "blockquote")
}

fn text(nodes: &[Node<'_>]) -> String {
    let mut result = String::new();
    for node in nodes {
        let Node::Tag {
            name,
            href,
            children,
        } = node
        else {
            if let Node::Text(plain) = node {
                result.push_str(plain);
            }
            continue;
        };
        if is_block(name) && !result.is_empty() && !result.ends_with('\n') {
            result.push('\n');
        }
        if matches!(*name, "ol" | "ul") {
            let mut ordinal = 0;
            for child in children {
                if let Node::Tag {
                    name: "li",
                    children,
                    ..
                } = child
                {
                    ordinal += 1;
                    let marker = if *name == "ol" {
                        format!("{ordinal}. ")
                    } else {
                        "- ".into()
                    };
                    let inner = text(children);
                    let inner = inner.strip_suffix('\n').unwrap_or(&inner);
                    result.push_str(&marker);
                    result
                        .push_str(&inner.replace('\n', &format!("\n{}", " ".repeat(marker.len()))));
                    result.push('\n');
                } else {
                    result.push_str(&text(std::slice::from_ref(child)));
                }
            }
            continue;
        }
        let inner = text(children);
        match *name {
            "br" => result.push('\n'),
            "a" => {
                result.push_str(&inner);
                if let Some(href) = href.as_ref().filter(|href| **href != inner) {
                    result.push_str(" (");
                    result.push_str(href);
                    result.push(')');
                }
            }
            "blockquote" => {
                let inner = inner.strip_suffix('\n').unwrap_or(&inner);
                for line in inner.split('\n') {
                    result.push_str("> ");
                    result.push_str(line);
                    result.push('\n');
                }
            }
            name => {
                result.push_str(&inner);
                if is_block(name) {
                    result.push('\n');
                }
            }
        }
    }
    result
}
