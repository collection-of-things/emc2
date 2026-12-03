use serde::{Deserialize, Serialize};

#[derive(Clone, Copy)]
pub enum Format {
    Bold,
    Italic,
    Underline,
    Link,
    Bullets,
    Numbers,
    Quote,
}

fn escape(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\n', "<br>")
}

#[derive(Clone)]
enum Run {
    Text(String, Vec<Format>),
    Markup(String, String),
}

impl Run {
    fn plain(&self) -> &str {
        match self {
            Self::Text(text, _) | Self::Markup(text, _) => text,
        }
    }

    fn html(&self) -> String {
        match self {
            Self::Markup(_, html) => html.clone(),
            Self::Text(text, formats) => formats.iter().rev().fold(escape(text), |html, format| {
                let tag = match format {
                    Format::Bold => "strong",
                    Format::Italic => "em",
                    Format::Underline => "u",
                    _ => unreachable!(),
                };
                format!("<{tag}>{html}</{tag}>")
            }),
        }
    }
}

#[derive(Clone)]
pub struct FormattedBody {
    runs: Vec<Run>,
    pub plain: String,
    pub html: String,
}

impl FormattedBody {
    pub fn saved(plain: String, html: String) -> Self {
        Self {
            runs: vec![Run::Markup(plain.clone(), html.clone())],
            plain,
            html,
        }
    }

    pub fn apply(
        prior: Option<&Self>,
        text: &str,
        range: std::ops::Range<usize>,
        format: Format,
    ) -> Option<Self> {
        if prior.is_some_and(|body| body.plain != text) {
            return None;
        }
        let (plain, html) = format_selection(text, range.clone(), format)?;
        let base = [Run::Text(text.to_owned(), Vec::new())];
        let runs = prior.map_or(base.as_slice(), |body| &body.runs);
        let mut groups = [Vec::new(), Vec::new(), Vec::new()];
        let mut start = 0;
        for run in runs {
            let end = start + run.plain().len();
            let left = range.start.clamp(start, end) - start;
            let right = range.end.clamp(start, end) - start;
            match run {
                Run::Text(value, formats) => {
                    for (group, chunk) in groups.iter_mut().zip([
                        &value[..left],
                        &value[left..right],
                        &value[right..],
                    ]) {
                        if !chunk.is_empty() {
                            group.push(Run::Text(chunk.to_owned(), formats.clone()));
                        }
                    }
                }
                Run::Markup(_, _) if end <= range.start => groups[0].push(run.clone()),
                Run::Markup(_, _) if start >= range.end => groups[2].push(run.clone()),
                Run::Markup(_, _) => return None,
            }
            start = end;
        }
        let [mut before, mut selected, after] = groups;
        if matches!(format, Format::Bold | Format::Italic | Format::Underline) {
            for run in &mut selected {
                if let Run::Text(_, formats) = run {
                    formats.push(format);
                }
            }
            before.extend(selected);
        } else {
            // Preserve the selected inline runs inside a link, quote or list.
            let prefix = &text[..range.start];
            let suffix = &text[range.end..];
            let mut inner = html
                .strip_prefix(&escape(prefix))?
                .strip_suffix(&escape(suffix))?
                .to_owned();
            let mut lines = vec![String::new()];
            for run in &selected {
                let Run::Text(value, formats) = run else {
                    return None;
                };
                for (index, part) in value.split('\n').enumerate() {
                    if index > 0 {
                        lines.push(String::new());
                    }
                    lines
                        .last_mut()?
                        .push_str(&Run::Text(part.to_owned(), formats.clone()).html());
                }
            }
            let original = match format {
                Format::Bullets | Format::Numbers => text[range]
                    .split('\n')
                    .map(|line| format!("<li>{}</li>", escape(line)))
                    .collect::<String>(),
                _ => escape(&text[range]),
            };
            let replacement = match format {
                Format::Bullets | Format::Numbers => lines
                    .iter()
                    .map(|line| format!("<li>{line}</li>"))
                    .collect::<String>(),
                _ => lines.join("<br>"),
            };
            let start_tag = inner.find('>')? + 1;
            let end_tag = inner.rfind("</")?;
            if inner[start_tag..end_tag] != original {
                return None;
            }
            inner.replace_range(start_tag..end_tag, &replacement);
            let changed = plain.strip_prefix(prefix)?.strip_suffix(suffix)?;
            before.push(Run::Markup(changed.to_owned(), inner));
        }
        before.extend(after);
        let html = before.iter().map(Run::html).collect();
        Some(Self {
            runs: before,
            plain,
            html,
        })
    }

    pub fn marks(&self) -> Vec<(std::ops::Range<usize>, Vec<Format>)> {
        let mut start = 0;
        let mut marks = Vec::new();
        for run in &self.runs {
            let end = start + run.plain().len();
            if let Run::Text(_, formats) = run
                && !formats.is_empty()
            {
                marks.push((start..end, formats.clone()));
            } else if let Run::Markup(_, html) = run
                && html.starts_with("<a ")
                && html.ends_with("</a>")
            {
                marks.push((start..end, vec![Format::Link]));
            }
            start = end;
        }
        marks
    }
}

pub fn format_selection(
    text: &str,
    selection: std::ops::Range<usize>,
    format: Format,
) -> Option<(String, String)> {
    let selected = text.get(selection.clone())?;
    if selected.is_empty() {
        return None;
    }
    let before = &text[..selection.start];
    let after = &text[selection.end..];
    let escaped = escape(selected);
    let tag = match format {
        Format::Bold => "strong",
        Format::Italic => "em",
        Format::Underline => "u",
        Format::Link => {
            if selected.len() > 2048
                || selected
                    .chars()
                    .any(|ch| ch.is_whitespace() || ch.is_control())
            {
                return None;
            }
            let url = url::Url::parse(selected).ok()?;
            if !matches!(url.scheme(), "http" | "https" | "mailto")
                || !url.username().is_empty()
                || url.password().is_some()
            {
                return None;
            }
            let plain = if url.as_str() == selected {
                text.to_owned()
            } else {
                format!("{before}{selected} ({url}){after}")
            };
            return Some((
                plain,
                format!(
                    "{}<a href=\"{}\">{escaped}</a>{}",
                    escape(before),
                    escape(url.as_str()),
                    escape(after)
                ),
            ));
        }
        Format::Bullets | Format::Numbers | Format::Quote => {
            let mut plain = before.to_owned();
            if !plain.is_empty() && !plain.ends_with('\n') {
                plain.push('\n');
            }
            let tag = match format {
                Format::Bullets => "ul",
                Format::Numbers => "ol",
                _ => "blockquote",
            };
            let mut html = format!("{}<{tag}>", escape(before));
            let mut lines = selected.split('\n').peekable();
            let mut i = 0;
            while let Some(line) = lines.next() {
                if i > 0 && matches!(format, Format::Quote) {
                    html.push_str("<br>");
                }
                if matches!(format, Format::Quote)
                    && line.is_empty()
                    && i > 0
                    && lines.peek().is_none()
                {
                    break;
                }
                match format {
                    Format::Bullets => plain.push_str("- "),
                    Format::Numbers => plain.push_str(&format!("{}. ", i + 1)),
                    _ => plain.push_str("> "),
                }
                plain.push_str(line);
                plain.push('\n');
                if matches!(format, Format::Quote) {
                    html.push_str(&escape(line));
                } else {
                    html.push_str(&format!("<li>{}</li>", escape(line)));
                }
                i += 1;
            }
            html.push_str(&format!("</{tag}>"));
            if after.is_empty() {
                plain.pop();
            }
            plain.push_str(after);
            html.push_str(&escape(after));
            return Some((plain, html));
        }
    };
    Some((
        text.to_owned(),
        format!(
            "{}<{tag}>{escaped}</{tag}>{}",
            escape(before),
            escape(after)
        ),
    ))
}

#[derive(Clone, Default, Deserialize, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Content {
    pub to: Vec<String>,
    pub subject: String,
    pub body: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub cc: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub bcc: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub html: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub attachments: Vec<Attachment>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub in_reply_to: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub thread_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub references: Option<Vec<String>>,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Attachment {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub id: Option<String>,
    pub filename: String,
    pub content_type: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub size: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub content: Option<String>,
}

#[derive(Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Draft {
    pub id: String,
    pub account_id: String,
    pub revision: u64,
    pub send_unknown: bool,
    #[serde(flatten)]
    pub content: Content,
    #[serde(flatten)]
    extra: std::collections::BTreeMap<String, serde::de::IgnoredAny>,
}

impl Draft {
    pub fn is_supported(&self) -> bool {
        !self
            .extra
            .keys()
            .any(|key| matches!(key.as_str(), "invitation" | "calendarContext"))
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DraftSummary {
    pub id: String,
    pub account_id: String,
    pub subject: String,
}

pub(crate) fn collect_drafts<E>(
    accounts: &[String],
    mut load: impl FnMut(&str) -> Result<Vec<DraftSummary>, E>,
) -> Result<Vec<DraftSummary>, E> {
    let mut drafts = Vec::new();
    for account in accounts {
        drafts.extend(load(account)?);
    }
    Ok(drafts)
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Outbox {
    pub id: String,
    pub account_id: String,
    pub source_draft_id: String,
    pub state: Delivery,
    pub warning: Option<String>,
    #[serde(default)]
    pub due_at: u64,
    #[serde(default)]
    pub review: bool,
    pub scheduled_for: Option<u64>,
}

impl Outbox {
    pub fn can_undo_send(&self, now: u64) -> bool {
        self.state == Delivery::Pending
            && !self.review
            && self.scheduled_for.is_none()
            && self.due_at > now
    }
}

pub fn draft_outbox_status(draft: &Draft, outbox: &[Outbox]) -> Option<&'static str> {
    let entry = outbox
        .iter()
        .find(|entry| entry.account_id == draft.account_id && entry.source_draft_id == draft.id);
    if entry.is_some_and(|entry| entry.state == Delivery::Unknown) {
        return Some("Delivery unknown — draft is read-only. Do not resend.");
    }
    if let Some(entry) = entry {
        return Some(match entry.state {
            Delivery::Pending => "Queued in Outbox — draft is read-only.",
            Delivery::Submitting => "Sending — draft is read-only.",
            _ => "Review this send in Outbox — draft is read-only.",
        });
    }
    draft
        .send_unknown
        .then_some("Delivery unknown — draft is read-only. Do not resend.")
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn quote_ending_at_next_line_start_matches_compose_markup() {
        assert_eq!(
            format_selection("first\nsecond", 0..6, Format::Quote),
            Some((
                "> first\nsecond".into(),
                "<blockquote>first<br></blockquote>second".into()
            ))
        );
    }

    #[test]
    fn formatting_another_range_preserves_prior_inline_and_block_styles() {
        let first = FormattedBody::apply(None, "first second", 0..5, Format::Bold).unwrap();
        let second =
            FormattedBody::apply(Some(&first), &first.plain, 3..12, Format::Italic).unwrap();
        assert_eq!(
            second.html,
            "<strong>fir</strong><strong><em>st</em></strong><em> second</em>"
        );
        let quote = FormattedBody::apply(Some(&first), &first.plain, 0..5, Format::Quote).unwrap();
        assert_eq!(quote.plain, "> first\n second");
        let after =
            FormattedBody::apply(Some(&quote), &quote.plain, 9..15, Format::Underline).unwrap();
        assert_eq!(
            after.html,
            "<blockquote><strong>first</strong></blockquote> <u>second</u>"
        );
    }

    #[test]
    fn formatted_selection_uses_canonical_markup_and_matching_plain_text() {
        assert_eq!(
            format_selection("a<&z", 1..3, Format::Bold),
            Some(("a<&z".into(), "a<strong>&lt;&amp;</strong>z".into()))
        );
        assert_eq!(
            format_selection("one\ntwo", 0..7, Format::Numbers),
            Some((
                "1. one\n2. two".into(),
                "<ol><li>one</li><li>two</li></ol>".into()
            ))
        );
        assert_eq!(
            format_selection("javascript:alert(1)", 0..19, Format::Link),
            None
        );
    }

    #[test]
    fn draft_listing_loads_each_account_and_preserves_its_identity() {
        let accounts = ["first".to_owned(), "second".to_owned()];
        let drafts = collect_drafts(&accounts, |account| {
            Ok::<_, serde_json::Error>(vec![serde_json::from_value(json!({
                "id": account, "accountId": account, "subject": "Synthetic draft",
            }))?])
        })
        .unwrap();
        assert_eq!(
            drafts
                .iter()
                .map(|draft| draft.account_id.as_str())
                .collect::<Vec<_>>(),
            ["first", "second"]
        );
    }

    #[test]
    fn only_the_referenced_draft_is_locked_by_a_queued_send() {
        let draft: Draft = serde_json::from_value(json!({
            "id": "draft", "accountId": "account", "revision": 2, "sendUnknown": false,
            "to": [], "subject": "", "body": "",
        }))
        .unwrap();
        let entry = |account: &str, id: &str, state: &str| {
            serde_json::from_value(json!({
                "id": "send", "accountId": account, "sourceDraftId": id, "state": state,
            }))
            .unwrap()
        };
        assert_eq!(
            draft_outbox_status(
                &draft,
                &[
                    entry("other", "draft", "pending"),
                    entry("account", "other", "pending")
                ]
            ),
            None
        );
        assert_eq!(
            draft_outbox_status(&draft, &[entry("account", "draft", "pending")]),
            Some("Queued in Outbox — draft is read-only.")
        );
        assert_eq!(
            draft_outbox_status(&draft, &[entry("account", "draft", "unknown")]),
            Some("Delivery unknown — draft is read-only. Do not resend.")
        );
    }
}
#[derive(Deserialize)]
pub(crate) struct QueueReceipt {
    pub queued: bool,
    pub entry: Outbox,
}

#[derive(Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum Delivery {
    Pending,
    Submitting,
    Sent,
    Failed,
    Unknown,
}

impl Delivery {
    pub fn label(&self) -> &'static str {
        match self {
            Self::Pending => "Queued",
            Self::Submitting => "Submitting",
            Self::Sent => "Delivered",
            Self::Failed => "Rejected — not delivered",
            Self::Unknown => "Delivery unknown — do not resend",
        }
    }
}

#[derive(Serialize)]
pub(crate) struct Save<'a> {
    pub revision: u64,
    #[serde(flatten)]
    pub content: &'a Content,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Enqueue<'a> {
    pub source_draft_id: &'a str,
    pub source_revision: u64,
    pub payload: Payload<'a>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub schedule_at: Option<u64>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Payload<'a> {
    pub account_id: &'a str,
    #[serde(flatten)]
    pub content: &'a Content,
}
