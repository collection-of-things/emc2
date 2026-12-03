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

pub fn format_selection(
    text: &str,
    selection: std::ops::Range<usize>,
    format: Format,
) -> Option<(String, String)> {
    let selected = text.get(selection.clone())?;
    if selected.is_empty() {
        return None;
    }
    let escape = |text: &str| {
        text.replace('&', "&amp;")
            .replace('<', "&lt;")
            .replace('>', "&gt;")
            .replace('"', "&quot;")
            .replace('\n', "<br>")
    };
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
