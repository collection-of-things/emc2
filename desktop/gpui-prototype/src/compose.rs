use serde::{Deserialize, Serialize};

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
    #[serde(default)]
    pub to: Vec<String>,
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
    pub fn draft_identity(&self, drafts: &[DraftSummary], private: bool) -> Option<String> {
        if private {
            return Some("Private draft".into());
        }
        let draft = drafts
            .iter()
            .find(|draft| draft.account_id == self.account_id && draft.id == self.source_draft_id)?;
        let subject = if draft.subject.is_empty() {
            "(No subject)"
        } else {
            draft.subject.as_str()
        };
        let recipients = if draft.to.is_empty() {
            "No recipient".into()
        } else {
            draft.to.join(", ")
        };
        Some(format!("{subject} · To: {recipients}"))
    }

    pub fn needs_review(&self) -> bool {
        self.state == Delivery::Pending && self.review
    }

    pub fn can_edit_or_discard(&self) -> bool {
        self.needs_review() || self.state == Delivery::Failed
    }

    pub fn label(&self) -> &'static str {
        if self.needs_review() {
            "Not sent. Review this saved message."
        } else {
            self.state.label()
        }
    }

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
            Delivery::Pending if entry.needs_review() => {
                "Review this send in Outbox — draft is read-only."
            }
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
    fn outbox_identity_distinguishes_held_drafts_and_respects_privacy() {
        let entry = |id| {
            serde_json::from_value::<Outbox>(json!({
                "id": "receipt", "accountId": "a", "sourceDraftId": id,
                "state": "pending", "review": true,
            }))
            .unwrap()
        };
        let draft = |account, id, subject, to| {
            serde_json::from_value::<DraftSummary>(json!({
                "id": id, "accountId": account, "subject": subject, "to": [to],
            }))
            .unwrap()
        };
        let drafts = [
            draft("other", "one", "Wrong account", "other@example.test"),
            draft("a", "one", "First", "first@example.test"),
            draft("a", "two", "Second", "second@example.test"),
        ];
        assert_eq!(
            entry("one").draft_identity(&drafts, false).as_deref(),
            Some("First · To: first@example.test")
        );
        assert_eq!(
            entry("two").draft_identity(&drafts, false).as_deref(),
            Some("Second · To: second@example.test")
        );
        assert_eq!(
            entry("one").draft_identity(&drafts, true).as_deref(),
            Some("Private draft")
        );
        assert_eq!(entry("missing").draft_identity(&drafts, false), None);
    }

    #[test]
    fn undo_is_only_available_during_the_unscheduled_send_delay() {
        let entry = |state, review, scheduled_for| {
            serde_json::from_value::<Outbox>(json!({
                "id": "send", "accountId": "account", "sourceDraftId": "draft",
                "state": state, "review": review, "scheduledFor": scheduled_for, "dueAt": 5000,
            }))
            .unwrap()
        };
        let pending = entry("pending", false, None);
        assert!(pending.can_undo_send(4999));
        assert!(!pending.can_undo_send(5000));
        assert!(!entry("pending", true, None).can_undo_send(4999));
        assert!(!entry("pending", false, Some(5000)).can_undo_send(4999));
        assert!(!entry("submitting", false, None).can_undo_send(4999));
        let held = entry("pending", true, Some(5000));
        assert!(held.needs_review());
        assert!(held.can_edit_or_discard());
        assert_eq!(held.label(), "Not sent. Review this saved message.");
        assert_eq!(pending.label(), "Queued");
        assert!(!entry("unknown", true, None).needs_review());
    }

    #[test]
    fn provider_rejection_allows_edit_or_discard_but_not_send_now() {
        let entry: Outbox = serde_json::from_value(json!({
            "id": "send", "accountId": "account", "sourceDraftId": "draft",
            "state": "failed", "review": true,
        }))
        .unwrap();
        assert!(entry.can_edit_or_discard());
        assert!(!entry.needs_review());
        assert!(!entry.can_undo_send(0));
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
