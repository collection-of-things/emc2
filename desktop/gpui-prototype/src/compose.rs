use serde::{Deserialize, Serialize};

#[derive(Clone, Default, Deserialize, PartialEq, Eq, Serialize)]
pub struct Content {
    pub to: Vec<String>,
    pub subject: String,
    pub body: String,
}

pub fn insert_field_text(
    value: &mut String,
    text: &str,
    limit: usize,
    multiline: bool,
    replace: bool,
) -> bool {
    let capacity = if replace {
        limit
    } else {
        limit.saturating_sub(value.chars().count())
    };
    let mut text = text
        .chars()
        .filter(|c| !c.is_control() || multiline && *c == '\n')
        .take(capacity)
        .peekable();
    if text.peek().is_none() {
        return false;
    }
    if replace {
        value.clear();
    }
    value.extend(text);
    true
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
    pub fn is_plain(&self) -> bool {
        !self.extra.keys().any(|key| {
            matches!(
                key.as_str(),
                "cc" | "bcc"
                    | "html"
                    | "attachments"
                    | "inReplyTo"
                    | "threadId"
                    | "references"
                    | "invitation"
                    | "calendarContext"
            )
        })
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DraftSummary {
    pub id: String,
    pub subject: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Outbox {
    pub id: String,
    pub account_id: String,
    pub source_draft_id: String,
    pub state: Delivery,
    pub warning: Option<String>,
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
    fn selected_text_is_replaced_only_when_valid_input_arrives() {
        let mut value = "Original subject".to_owned();
        assert!(!insert_field_text(&mut value, "\n", 32, false, true));
        assert_eq!(value, "Original subject");
        assert!(insert_field_text(
            &mut value,
            "New subject",
            32,
            false,
            true
        ));
        assert_eq!(value, "New subject");
        assert!(insert_field_text(&mut value, "!", 32, false, false));
        assert_eq!(value, "New subject!");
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
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Payload<'a> {
    pub account_id: &'a str,
    #[serde(flatten)]
    pub content: &'a Content,
}
