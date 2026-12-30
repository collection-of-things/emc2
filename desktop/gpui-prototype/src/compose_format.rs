use std::{borrow::Cow, ops::Range};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Format {
    Bold,
    Italic,
    Underline,
    Link,
    Bullets,
    Numbers,
    Quote,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Gutter {
    Quote,
    Bullet,
    Number(usize),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EditorLine {
    pub range: Range<usize>,
    pub gutter: Option<Gutter>,
}

impl EditorLine {
    pub fn local_index(&self, index: usize) -> Option<usize> {
        (self.range.start..=self.range.end)
            .contains(&index)
            .then(|| index - self.range.start)
    }

    pub fn body_index(&self, local: usize) -> usize {
        self.range.start + local.min(self.range.len())
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Span {
    range: Range<usize>,
    format: Format,
    href: Option<String>,
}

impl Span {
    fn destination(&self, text: &str) -> Option<Cow<'_, str>> {
        self.href.as_deref().map(Cow::Borrowed).or_else(|| {
            (self.format == Format::Link)
                .then(|| safe_link(&text[self.range.clone()]))
                .flatten()
                .map(Cow::Owned)
        })
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Styles(Vec<Span>);

impl Format {
    fn block(self) -> bool {
        matches!(self, Self::Bullets | Self::Numbers | Self::Quote)
    }

    fn tag(self) -> &'static str {
        match self {
            Self::Bold => "strong",
            Self::Italic => "em",
            Self::Underline => "u",
            Self::Link => "a",
            Self::Bullets => "ul",
            Self::Numbers => "ol",
            Self::Quote => "blockquote",
        }
    }
}

fn escape(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

fn unescape(text: &str) -> String {
    text.replace("&quot;", "\"")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&amp;", "&")
}

fn safe_link(value: &str) -> Option<String> {
    if value.encode_utf16().count() > 2048
        || value.chars().any(|c| c.is_whitespace() || c.is_control())
    {
        return None;
    }
    let url = url::Url::parse(value).ok()?;
    (matches!(url.scheme(), "http" | "https" | "mailto")
        && url.username().is_empty()
        && url.password().is_none())
    .then(|| url.to_string())
}

impl Styles {
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    pub fn apply(&mut self, text: &str, mut range: Range<usize>, format: Format) -> bool {
        let Some(selected) = text.get(range.clone()).filter(|text| !text.is_empty()) else {
            return false;
        };
        if format == Format::Link && safe_link(selected).is_none() {
            return false;
        }
        if format.block() {
            range.start = text[..range.start].rfind('\n').map_or(0, |i| i + 1);
            if text[..range.end].ends_with('\n') {
                range.end -= 1;
            } else {
                range.end = text[range.end..]
                    .find('\n')
                    .map_or(text.len(), |i| range.end + i);
            }
        }
        let mut spans = Vec::new();
        for span in self.0.drain(..) {
            if (span.format == format || span.format.block() && format.block())
                && if format.block() {
                    span.range.start <= range.end && range.start <= span.range.end
                } else {
                    span.range.start < range.end && range.start < span.range.end
                }
            {
                if span.range.start < range.start {
                    spans.push(Span {
                        range: span.range.start..range.start - usize::from(format.block()),
                        ..span.clone()
                    });
                }
                if span.range.end > range.end {
                    spans.push(Span {
                        range: range.end + usize::from(format.block())..span.range.end,
                        ..span
                    });
                }
            } else {
                spans.push(span);
            }
        }
        spans.push(Span {
            range,
            format,
            href: None,
        });
        self.0 = spans;
        true
    }

    fn block_for(&self, line: &Range<usize>) -> Option<Format> {
        self.0
            .iter()
            .rev()
            .find(|span| {
                span.format.block() && span.range.start <= line.end && span.range.end >= line.start
            })
            .map(|span| span.format)
    }

    fn lines<'a>(
        &'a self,
        text: &'a str,
    ) -> impl Iterator<Item = (Range<usize>, Option<Format>)> + 'a {
        let mut offset = 0;
        text.split('\n').map(move |line| {
            let range = offset..offset + line.len();
            offset = range.end + 1;
            let block = self.block_for(&range);
            (range, block)
        })
    }

    pub fn has_blocks(&self) -> bool {
        self.0.iter().any(|span| span.format.block())
    }

    pub fn editor_lines<'a>(&'a self, text: &'a str) -> impl Iterator<Item = EditorLine> + 'a {
        let mut number = 0;
        self.lines(text).map(move |(range, format)| {
            let gutter = match format {
                Some(Format::Numbers) => {
                    number += 1;
                    Some(Gutter::Number(number))
                }
                other => {
                    number = 0;
                    match other {
                        Some(Format::Quote) => Some(Gutter::Quote),
                        Some(Format::Bullets) => Some(Gutter::Bullet),
                        _ => None,
                    }
                }
            };
            EditorLine { range, gutter }
        })
    }

    pub fn replace(&mut self, edit: Range<usize>, inserted: usize, text: &str) {
        self.0.retain_mut(|span| {
            if span.range.end <= edit.start {
                return true;
            }
            if span.range.start >= edit.end && (span.range.start != edit.start || edit.is_empty()) {
                span.range.start = span.range.start - edit.len() + inserted;
                span.range.end = span.range.end - edit.len() + inserted;
                return true;
            }
            if !edit.is_empty()
                && span.range.start >= edit.start
                && span.range.end <= edit.end
                && (span.range.start > edit.start || span.range.end < edit.end)
            {
                return false;
            }
            span.range.start = span.range.start.min(edit.start);
            span.range.end = if span.range.end <= edit.end {
                let end = edit.start + inserted;
                end - usize::from(span.format.block() && text[..end].ends_with('\n'))
            } else {
                span.range.end - edit.len() + inserted
            };
            if span.format == Format::Link {
                span.href = None;
            }
            !span.range.is_empty()
        });
    }

    pub fn marks(&self, range: Range<usize>) -> Vec<(Range<usize>, Vec<Format>)> {
        self.runs(range)
            .into_iter()
            .filter_map(|(range, spans)| {
                let marks = spans.iter().map(|span| span.format).collect::<Vec<_>>();
                (!marks.is_empty()).then_some((range, marks))
            })
            .collect()
    }

    fn runs(&self, range: Range<usize>) -> Vec<(Range<usize>, Vec<&Span>)> {
        let mut endpoints = vec![range.start, range.end];
        let spans = self
            .0
            .iter()
            .filter(|span| {
                !span.format.block() && span.range.start < range.end && range.start < span.range.end
            })
            .collect::<Vec<_>>();
        for span in &spans {
            endpoints.extend([
                span.range.start.max(range.start),
                span.range.end.min(range.end),
            ]);
        }
        endpoints.sort_unstable();
        endpoints.dedup();
        endpoints
            .windows(2)
            .map(|pair| {
                let run = pair[0]..pair[1];
                let mut active = spans
                    .iter()
                    .copied()
                    .filter(|span| span.range.start <= run.start && run.end <= span.range.end)
                    .collect::<Vec<_>>();
                active.reverse();
                active.sort_by_key(|span| span.format as u8);
                active.dedup_by_key(|span| span.format);
                (run, active)
            })
            .collect()
    }

    fn inline(&self, text: &str, range: Range<usize>) -> (String, String) {
        let mut html = String::new();
        let mut plain = String::new();
        let mut open: Vec<&Span> = Vec::new();
        let mut link_text = String::new();
        for (range, mut active) in self.runs(range) {
            // An outer link must stay open across changes to its inline styles.
            active.sort_by_key(|span| span.format != Format::Link);
            active.retain(|span| span.format != Format::Link || span.destination(text).is_some());
            let common = open
                .iter()
                .zip(&active)
                .take_while(|(a, b)| *a == *b)
                .count();
            close_inline(
                &mut open,
                common,
                text,
                &mut html,
                &mut plain,
                &mut link_text,
            );
            for span in &active[common..] {
                let tag = span.format.tag();
                if let Some(href) = span.destination(text) {
                    html.push_str(&format!("<a href=\"{}\">", escape(&href)));
                } else {
                    html.push_str(&format!("<{tag}>"));
                }
            }
            open = active;
            let value = &text[range];
            html.push_str(&escape(value));
            plain.push_str(value);
            if open.first().is_some_and(|span| span.format == Format::Link) {
                link_text.push_str(value);
            }
        }
        close_inline(&mut open, 0, text, &mut html, &mut plain, &mut link_text);
        (html, plain)
    }

    pub fn serialize(&self, text: &str) -> Option<(String, String)> {
        if self.0.is_empty() {
            return None;
        }
        let lines = self.lines(text).collect::<Vec<_>>();
        let mut html = String::new();
        let mut plain = String::new();
        let mut index = 0;
        while index < lines.len() {
            let (range, block) = &lines[index];
            let Some(format) = block else {
                let (line_html, line_plain) = self.inline(text, range.clone());
                html.push_str(&line_html);
                plain.push_str(&line_plain);
                if index + 1 < lines.len() && (lines[index + 1].1.is_none() || range.is_empty()) {
                    html.push_str("<br>");
                    plain.push('\n');
                } else if index + 1 == lines.len()
                    && range.is_empty()
                    && index > 0
                    && lines[index - 1].1.is_some()
                {
                    html.push_str("<p></p>");
                }
                index += 1;
                continue;
            };
            if !plain.is_empty() && !plain.ends_with('\n') {
                plain.push('\n');
            }
            let tag = format.tag();
            html.push_str(&format!("<{tag}>"));
            let mut number = 1;
            let mut trailing_empty_quote = false;
            while index < lines.len() && lines[index].1 == Some(*format) {
                let (line_html, line_plain) = self.inline(text, lines[index].0.clone());
                match format {
                    Format::Quote => {
                        if number > 1 {
                            html.push_str("<br>");
                        }
                        html.push_str(&line_html);
                        plain.push_str("> ");
                        trailing_empty_quote = number > 1 && line_plain.is_empty();
                    }
                    Format::Bullets | Format::Numbers => {
                        html.push_str(&format!("<li>{line_html}</li>"));
                        if *format == Format::Bullets {
                            plain.push_str("- ");
                        } else {
                            plain.push_str(&format!("{number}. "));
                        }
                    }
                    _ => unreachable!(),
                }
                plain.push_str(&line_plain);
                plain.push('\n');
                number += 1;
                index += 1;
            }
            if trailing_empty_quote {
                plain.truncate(plain.len() - 3);
            }
            html.push_str(&format!("</{tag}>"));
        }
        if lines.last().is_some_and(|(_, block)| block.is_some()) {
            plain.pop();
        }
        Some((plain, html))
    }

    pub fn reopen(html: &str) -> Option<(String, Self)> {
        let mut result = Self::default();
        let mut text = String::new();
        let mut stack: Vec<(&str, Option<Format>, Option<String>, usize)> = Vec::new();
        let mut rest = html;
        let mut boundary = false;
        while !rest.is_empty() {
            if !rest.starts_with('<') {
                let end = rest.find('<').unwrap_or(rest.len());
                if boundary {
                    text.push('\n');
                }
                boundary = false;
                text.push_str(&unescape(&rest[..end]));
                rest = &rest[end..];
                continue;
            }
            let end = rest.find('>')?;
            let token = &rest[1..end];
            rest = &rest[end + 1..];
            if token == "br" {
                if boundary {
                    text.push('\n');
                }
                text.push('\n');
                boundary = false;
                continue;
            }
            if let Some(tag) = token.strip_prefix('/') {
                let (open, format, href, start) = stack.pop()?;
                if open != tag {
                    return None;
                }
                if let Some(format) = format
                    && (format.block() || start < text.len())
                {
                    result.0.push(Span {
                        range: start..text.len(),
                        format,
                        href,
                    });
                }
                boundary |= matches!(tag, "div" | "p" | "li" | "blockquote" | "ul" | "ol");
                continue;
            }
            let href = token
                .strip_prefix("a href=\"")
                .and_then(|value| value.strip_suffix('"'))
                .map(unescape);
            let tag = if href.is_some() { "a" } else { token };
            let format = match tag {
                "strong" => Some(Format::Bold),
                "em" => Some(Format::Italic),
                "u" => Some(Format::Underline),
                "a" => Some(Format::Link),
                "blockquote" => Some(Format::Quote),
                "ul" => Some(Format::Bullets),
                "ol" => Some(Format::Numbers),
                "p" | "div" | "li" => None,
                _ => return None,
            };
            if boundary {
                text.push('\n');
                boundary = false;
            } else if matches!(tag, "div" | "p" | "li" | "blockquote" | "ul" | "ol")
                && !text.is_empty()
                && !text.ends_with('\n')
            {
                text.push('\n');
            }
            stack.push((tag, format, href, text.len()));
        }
        stack.is_empty().then_some((text, result))
    }
}

fn close_inline(
    open: &mut Vec<&Span>,
    common: usize,
    text: &str,
    html: &mut String,
    plain: &mut String,
    link_text: &mut String,
) {
    for span in open.drain(common..).rev() {
        html.push_str(&format!("</{}>", span.format.tag()));
        if let Some(href) = span.destination(text) {
            if link_text.as_str() != href.as_ref() {
                plain.push_str(&format!(" ({href})"));
            }
            link_text.clear();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::compose_text::ComposeText;

    fn fixture(name: &str, styles: &Styles, text: &str) {
        let fixtures: serde_json::Value =
            serde_json::from_str(include_str!("../compose-markup-fixtures.json")).unwrap();
        let (body, html) = styles.serialize(text).unwrap();
        assert_eq!(
            serde_json::json!({ "html": html, "body": body }),
            fixtures[name]
        );
    }

    #[test]
    fn adjacent_quotes_use_one_canonical_boundary() {
        let text = "first\nsecond";
        let mut styles = Styles::default();
        assert!(styles.apply(text, 0..6, Format::Quote));
        fixture("quoteThenPlain", &styles, text);
        assert!(styles.apply(text, 6..12, Format::Quote));
        fixture("adjacentQuotes", &styles, text);
    }

    #[test]
    fn reopening_a_draft_rebuilds_editable_styles() {
        let (text, mut styles) = Styles::reopen("<strong>first</strong> second").unwrap();
        assert!(styles.apply(&text, 6..12, Format::Italic));
        fixture("reopen", &styles, &text);
        let (text, mut styles) = Styles::reopen("<strong>first</strong> second").unwrap();
        assert!(styles.apply(&text, 3..12, Format::Italic));
        fixture("overlap", &styles, &text);
    }

    #[test]
    fn editing_formatted_text_preserves_spans_for_the_next_format_and_save() {
        let (text, styles) = Styles::reopen("<strong>first</strong> second").unwrap();
        let mut field = ComposeText::from(text);
        field.styles = styles;
        field.replace(Some(2..3), "<&", 100, true, None);
        assert!(field.styles.apply(&field.text, 7..13, Format::Underline));
        fixture("edit", field.committed_styles(), field.committed());
        field.replace(Some(2..4), "あ", 100, true, Some(None));
        fixture("edit", field.committed_styles(), field.committed());
        assert!(!field.finish_composition_on_blur(false));
        fixture("edit", field.committed_styles(), field.committed());
    }

    #[test]
    fn lists_and_links_have_canonical_text_alternatives() {
        let mut styles = Styles::default();
        assert!(styles.apply("one\ntwo", 0..7, Format::Numbers));
        fixture("list", &styles, "one\ntwo");
        let mut styles = Styles::default();
        assert!(!styles.apply("javascript:alert(1)", 0..19, Format::Link));
        let raw = "https://example.test";
        assert!(styles.apply(raw, 0..raw.len(), Format::Link));
        fixture("link", &styles, raw);
    }

    #[test]
    fn edited_link_uses_the_current_url_or_falls_back_to_text() {
        let (text, styles) =
            Styles::reopen("<a href=\"https://old.test/path\">https://old.test/path</a>").unwrap();
        let mut field = ComposeText::from(text);
        field.styles = styles;
        field.replace(Some(8..11), "new", 100, true, None);
        fixture("editedLink", &field.styles, &field.text);
        field.select_all();
        field.replace(None, "not a URL", 100, true, None);
        fixture("invalidatedLink", &field.styles, &field.text);
    }

    #[test]
    fn quotes_and_lists_round_trip_blank_lines_and_style_spans() {
        for style in [Format::Quote, Format::Bullets, Format::Numbers] {
            for prefix in ["", "before"] {
                for suffix in ["", "after"] {
                    for before in usize::from(!prefix.is_empty())..=3 {
                        for after in usize::from(!suffix.is_empty())..=3 {
                            for block in ["quote", "one\ntwo", "one\n\ntwo"] {
                                let start = prefix.len() + before;
                                let text = format!(
                                    "{prefix}{}{block}{}{suffix}",
                                    "\n".repeat(before),
                                    "\n".repeat(after)
                                );
                                let mut styles = Styles::default();
                                assert!(styles.apply(&text, start..start + block.len(), style));
                                let (plain, html) = styles.serialize(&text).unwrap();
                                let (reopened, reopened_styles) = Styles::reopen(&html).unwrap();
                                assert_eq!(reopened, text, "{style:?} {html}");
                                assert_eq!(reopened_styles, styles, "{style:?} {html}");
                                assert_eq!(
                                    reopened_styles.serialize(&reopened),
                                    Some((plain, html))
                                );
                            }
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn blank_lines_around_blocks_match_compose_markup() {
        let mut styles = Styles::default();
        assert!(styles.apply("before\n\nquote\n\nafter", 8..13, Format::Quote));
        fixture("blankLinesAroundQuote", &styles, "before\n\nquote\n\nafter");
        let mut styles = Styles::default();
        assert!(styles.apply("before\n\n\none\ntwo\n\n\nafter", 9..16, Format::Bullets));
        fixture(
            "blankLinesAroundList",
            &styles,
            "before\n\n\none\ntwo\n\n\nafter",
        );
        let mut styles = Styles::default();
        assert!(styles.apply("quote\n", 0..5, Format::Quote));
        fixture("trailingLineAfterQuote", &styles, "quote\n");
    }

    #[test]
    fn replacing_the_last_block_line_does_not_style_an_uncovered_trailing_line() {
        for format in [Format::Quote, Format::Bullets, Format::Numbers] {
            for original in ["first\nlast", "first\nlast\n\nafter"] {
                for replacement in ["pasted\n", "pasted\nsecond\n", ""] {
                    let mut field = ComposeText::from(original.to_owned());
                    assert!(field.styles.apply(original, 0..10, format));
                    field.replace(Some(6..10), replacement, 100, true, None);
                    let next = 6 + replacement.len();
                    assert_eq!(
                        field.styles.block_for(&(next..next)),
                        None,
                        "{format:?} {replacement:?}"
                    );
                    let (plain, html) = field.styles.serialize(&field.text).unwrap();
                    let (reopened, spans) = Styles::reopen(&html).unwrap();
                    assert_eq!(reopened, field.text);
                    assert_eq!(spans, field.styles);
                    assert_eq!(spans.serialize(&reopened), Some((plain, html)));
                    if format == Format::Numbers
                        && original == "first\nlast"
                        && replacement == "pasted\n"
                    {
                        fixture("pastedLastListItem", &field.styles, &field.text);
                    }
                }
            }
        }
    }

    #[test]
    fn editor_gutters_round_trip_without_adding_marker_offsets() {
        let html = "<blockquote>é🙂</blockquote><ol><li>你</li><li>好</li></ol><ul><li>item</li></ul>plain<ol><li>again</li></ol>";
        let (body, styles) = Styles::reopen(html).unwrap();
        let lines = styles.editor_lines(&body).collect::<Vec<_>>();
        assert_eq!(
            lines.iter().map(|line| line.gutter).collect::<Vec<_>>(),
            [
                Some(Gutter::Quote),
                Some(Gutter::Number(1)),
                Some(Gutter::Number(2)),
                Some(Gutter::Bullet),
                None,
                Some(Gutter::Number(1)),
            ]
        );
        assert_eq!(lines[0].local_index(2), Some(2));
        assert_eq!(lines[0].body_index(usize::MAX), "é🙂".len());
        assert_eq!(lines[1].body_index(0), "é🙂\n".len());
        assert_eq!(lines[1].local_index("é🙂\n你".len()), Some("你".len()));
        let field = ComposeText::from(body.clone());
        assert_eq!(
            field.to_utf16(lines[1].body_index(0)..lines[2].body_index(0)),
            4..6
        );
        let (_, saved) = styles.serialize(&body).unwrap();
        let (body, styles) = Styles::reopen(&saved).unwrap();
        assert_eq!(styles.editor_lines(&body).collect::<Vec<_>>(), lines);
    }
}
