use serde::{Deserialize, Serialize};

#[derive(Clone, Default, Deserialize, PartialEq, Eq, Serialize)]
pub struct Content {
    pub to: Vec<String>,
    pub subject: String,
    pub body: String,
}

pub enum CaretMove {
    Left,
    Right,
    Home,
    End,
}

#[derive(Default)]
pub struct Caret(Option<usize>);

impl Caret {
    pub fn offset(&self, value: &str) -> usize {
        self.0
            .filter(|&offset| value.is_char_boundary(offset))
            .unwrap_or(value.len())
    }

    pub fn move_to(&mut self, value: &str, movement: CaretMove, selected: bool) {
        let offset = self.offset(value);
        self.0 = Some(match (movement, selected) {
            (CaretMove::Left | CaretMove::Home, true) => 0,
            (CaretMove::Right | CaretMove::End, true) => value.len(),
            (CaretMove::Left, false) => value[..offset]
                .char_indices()
                .next_back()
                .map_or(0, |(i, _)| i),
            (CaretMove::Right, false) => {
                offset + value[offset..].chars().next().map_or(0, char::len_utf8)
            }
            (CaretMove::Home, false) => value[..offset].rfind('\n').map_or(0, |i| i + 1),
            (CaretMove::End, false) => value[offset..]
                .find('\n')
                .map_or(value.len(), |i| offset + i),
        });
    }

    pub fn backspace(&mut self, value: &mut String, selected: bool) {
        if selected {
            value.clear();
            self.0 = None;
        } else {
            let end = self.offset(value);
            self.move_to(value, CaretMove::Left, false);
            value.replace_range(self.offset(value)..end, "");
        }
    }
}

pub fn insert_field_text(
    value: &mut String,
    caret: &mut Caret,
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
    let text: String = text
        .chars()
        .filter(|c| !c.is_control() || multiline && *c == '\n')
        .take(capacity)
        .collect();
    if text.is_empty() {
        return false;
    }
    let offset = if replace {
        value.clear();
        0
    } else {
        caret.offset(value)
    };
    value.insert_str(offset, &text);
    caret.0 = Some(offset + text.len());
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
        let mut caret = Caret::default();
        assert!(!insert_field_text(
            &mut value, &mut caret, "\n", 32, false, true
        ));
        assert_eq!(value, "Original subject");
        assert!(insert_field_text(
            &mut value,
            &mut caret,
            "New subject",
            32,
            false,
            true
        ));
        assert_eq!(value, "New subject");
        assert!(insert_field_text(
            &mut value, &mut caret, "!", 32, false, false
        ));
        assert_eq!(value, "New subject!");
    }

    #[test]
    fn caret_collapse_and_movement_preserve_text_and_utf8_boundaries() {
        let mut value = "éx".to_owned();
        let mut caret = Caret::default();
        caret.move_to(&value, CaretMove::Left, true);
        assert_eq!(caret.offset(&value), 0);
        caret.move_to(&value, CaretMove::Right, false);
        assert_eq!(caret.offset(&value), "é".len());
        assert!(insert_field_text(
            &mut value, &mut caret, "!", 32, false, false
        ));
        assert_eq!(value, "é!x");
        caret.move_to(&value, CaretMove::End, true);
        assert_eq!(caret.offset(&value), value.len());
        caret.move_to(&value, CaretMove::Home, false);
        assert_eq!(caret.offset(&value), 0);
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
