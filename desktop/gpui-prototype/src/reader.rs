use gpui::{AnyElement, FontWeight, HighlightStyle, StyledText, div, prelude::*, px, rgb};
use roxmltree::{Document, Node};

use emc2_gpui_prototype::mail::Body;

const RULE: u32 = 0x2c2c30;

/// Renders the seeded mail's safe XHTML subset using native GPUI elements.
pub fn content(body: &Body) -> (AnyElement, bool) {
    if let Some(html) = &body.html
        && let Ok(document) = Document::parse(&format!("<body>{html}</body>"))
    {
        let blocks: Vec<_> = document
            .root_element()
            .children()
            .filter(Node::is_element)
            .filter_map(block)
            .collect();
        if !blocks.is_empty() {
            let table = document
                .descendants()
                .any(|node| node.has_tag_name("table"));
            return (
                div()
                    .flex()
                    .flex_col()
                    .gap(px(13.))
                    .children(blocks)
                    .into_any_element(),
                table,
            );
        }
    }
    (div().child(body.body.clone()).into_any_element(), false)
}

/// Dispatches document blocks without attaching URL or style handlers.
fn block(node: Node<'_, '_>) -> Option<AnyElement> {
    let element = match node.tag_name().name() {
        "h2" | "h3" => div()
            .text_size(px(17.))
            .font_weight(FontWeight::SEMIBOLD)
            .child(inline(node)),
        "p" => div().child(inline(node)),
        "ul" => div().flex().flex_col().gap_2().children(
            node.children()
                .filter(|child| child.has_tag_name("li"))
                .map(|item| {
                    div()
                        .flex()
                        .gap_2()
                        .child("•")
                        .child(div().min_w_0().child(inline(item)))
                }),
        ),
        "table" => div()
            .border_1()
            .border_color(rgb(RULE))
            .rounded_md()
            .overflow_hidden()
            .children(
                node.descendants()
                    .filter(|child| child.has_tag_name("tr"))
                    .map(|row| {
                        div().flex().border_b_1().border_color(rgb(RULE)).children(
                            row.children()
                                .filter(|cell| cell.has_tag_name("th") || cell.has_tag_name("td"))
                                .map(|cell| {
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .px_3()
                                        .py_2()
                                        .when(cell.has_tag_name("th"), |this| {
                                            this.bg(rgb(0x222226)).font_weight(FontWeight::SEMIBOLD)
                                        })
                                        .child(inline(cell))
                                }),
                        )
                    }),
            ),
        _ => return None,
    };
    Some(element.into_any_element())
}

/// Shapes text with bold ranges while leaving the browser and network out of the reader.
fn inline(node: Node<'_, '_>) -> StyledText {
    let mut text = String::new();
    let mut highlights = Vec::new();
    for descendant in node.descendants().filter(Node::is_text) {
        if descendant
            .ancestors()
            .any(|item| item.has_tag_name("script") || item.has_tag_name("style"))
        {
            continue;
        }
        let start = text.len();
        text.push_str(descendant.text().unwrap_or_default());
        if descendant
            .ancestors()
            .any(|item| item.has_tag_name("strong") || item.has_tag_name("b"))
        {
            highlights.push((
                start..text.len(),
                HighlightStyle {
                    font_weight: Some(FontWeight::SEMIBOLD),
                    ..Default::default()
                },
            ));
        }
    }
    StyledText::new(text).with_highlights(highlights)
}
