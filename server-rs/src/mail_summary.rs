use icu_collator::{Collator, CollatorBorrowed};
use regex::Regex;
use serde_json::{Map, Value};
use std::sync::LazyLock;

use crate::wire_json;

pub static COLLATION: LazyLock<CollatorBorrowed<'static>> =
    LazyLock::new(|| Collator::try_new(Default::default(), Default::default()).unwrap());

pub fn project(mail: &Value, rules: &[Value], content_version: String) -> Value {
    let mut summary = select(
        mail,
        &[
            "id",
            "accountId",
            "remoteId",
            "sender",
            "address",
            "to",
            "cc",
            "replyTo",
            "subject",
            "preview",
            "date",
            "unread",
            "pinned",
            "labelIds",
            "category",
            "relevance",
            "reason",
            "archived",
            "snoozedUntil",
        ],
    );
    if mail["handled"].is_object() {
        summary.insert("handled".into(), mail["handled"].clone());
    }
    if !mail["inboxTabOverride"].is_null() {
        summary.insert("inboxTabOverride".into(), mail["inboxTabOverride"].clone());
    }
    if mail["autoLabels"]
        .as_array()
        .is_some_and(|items| !items.is_empty())
    {
        summary.insert("autoLabels".into(), mail["autoLabels"].clone());
    }
    if mail["autoLabelsPending"]
        .as_array()
        .is_some_and(|items| !items.is_empty())
    {
        summary.insert(
            "autoLabelsPending".into(),
            mail["autoLabelsPending"].clone(),
        );
    }
    if mail["autoLabelExceptions"]
        .as_array()
        .is_some_and(|items| !items.is_empty())
    {
        summary.insert(
            "autoLabelExceptions".into(),
            mail["autoLabelExceptions"].clone(),
        );
    }
    summary.extend(select(
        mail,
        &[
            "messageId",
            "threadId",
            "references",
            "direction",
            "inReplyTo",
            "mailbox",
        ],
    ));
    if let Some(attachments) = mail["attachments"].as_array() {
        summary.insert(
            "attachments".into(),
            Value::Array(
                attachments
                    .iter()
                    .map(|attachment| {
                        Value::Object(select(
                            attachment,
                            &[
                                "id",
                                "filename",
                                "contentType",
                                "size",
                                "unavailable",
                                "contentId",
                                "uploadId",
                                "sourceIndex",
                                "remotePart",
                                "sizeIsEstimate",
                            ],
                        ))
                    })
                    .collect(),
            ),
        );
    }
    summary.insert("contentVersion".into(), content_version.into());
    let decision = inbox_decision(mail, rules);
    summary.insert("inboxTab".into(), decision["tab"].clone());
    summary.insert("inboxDecision".into(), decision);
    Value::Object(summary)
}

fn select(value: &Value, names: &[&str]) -> Map<String, Value> {
    names
        .iter()
        .filter_map(|&name| Some((name.into(), value.get(name)?.clone())))
        .collect()
}

fn string<'a>(value: &'a Value, name: &str) -> &'a str {
    value[name].as_str().unwrap_or_default()
}

pub fn matches_rule(mail: &Value, rule: &Value) -> bool {
    rule_matches_sender(mail, rule, &string(mail, "address").to_lowercase())
}

pub fn has_matching_rule(mail: &Value, rules: &[Value]) -> bool {
    winning_rule(mail, rules).is_some()
}

pub fn winning_rule<'a>(mail: &Value, rules: &'a [Value]) -> Option<&'a Value> {
    matching_rule(mail, rules, &string(mail, "address").to_lowercase())
}

fn rule_matches_sender(mail: &Value, rule: &Value, address: &str) -> bool {
    let body = || {
        let body = string(mail, "body");
        if body.is_empty() {
            string(mail, "preview")
        } else {
            body
        }
    };
    if rule["excludedMailIds"]
        .as_array()
        .is_some_and(|ids| string(mail, "id").is_empty() || ids.contains(&mail["id"]))
        || (!string(rule, "accountId").is_empty() && rule["accountId"] != mail["accountId"])
        || string(rule, "sender").to_lowercase() != address
    {
        return false;
    }
    let condition = &rule["condition"];
    let contains = || string(condition, "contains").to_lowercase();
    match string(condition, "field") {
        _ if condition.is_null() => true,
        "hasAttachment" => mail["attachments"]
            .as_array()
            .is_some_and(|items| !items.is_empty()),
        "directQuestion" => string(mail, "subject").contains('?') || body().contains('?'),
        "subject" => string(mail, "subject").to_lowercase().contains(&contains()),
        "body" => body().to_lowercase().contains(&contains()),
        _ => format!("{}, {}", string(mail, "to"), string(mail, "cc"))
            .to_lowercase()
            .contains(&contains()),
    }
}

fn matching_rule<'a>(mail: &Value, rules: &'a [Value], address: &str) -> Option<&'a Value> {
    let priority = |rule: &Value| {
        4 * u8::from(string(rule, "agentId").is_empty())
            + 2 * u8::from(!string(rule, "accountId").is_empty())
            + u8::from(!rule["condition"].is_null())
    };
    rules
        .iter()
        .filter(|rule| rule_matches_sender(mail, rule, address))
        .min_by(|a, b| {
            priority(b)
                .cmp(&priority(a))
                .then_with(|| {
                    b["createdAt"]
                        .as_f64()
                        .unwrap_or(0.0)
                        .total_cmp(&a["createdAt"].as_f64().unwrap_or(0.0))
                })
                .then_with(|| COLLATION.compare(string(a, "id"), string(b, "id")))
        })
}

macro_rules! pattern {
    ($name:ident, $pattern:literal) => {
        static $name: LazyLock<Regex> = LazyLock::new(|| {
            Regex::new(&$pattern.replace(r"\b", r"(?-u:\b)")
                .replace(r"\d", "[0-9]").replace(r"\w", "[a-z0-9_]")
                .replace(r"\s", r"[\x09-\x0d \x{a0}\x{1680}\x{2000}-\x{200a}\x{2028}\x{2029}\x{202f}\x{205f}\x{3000}\x{feff}]")).unwrap()
        });
    };
}

pub fn sort_incoming(mail: &mut Value, rules: &[Value]) {
    if let Some(rule) = matching_rule(mail, rules, &string(mail, "address").to_lowercase()) {
        mail["category"] = rule["category"].clone();
        mail["relevance"] = rule["relevance"].clone();
        mail["reason"] = rule["instruction"].clone();
        return;
    }
    pattern!(
        SECURITY_ALERT,
        r"(?i)verification|security|declined|failed|password|sign.in"
    );
    pattern!(
        ATTENTION,
        r"(?i)action required|please (review|reply|confirm)|meeting|invitation|itinerary|flight|deadline|invoice|receipt"
    );
    pattern!(
        PROMOTION,
        r"(?i)unsubscribe|newsletter|sale|discount|promotion|% off"
    );
    let input = format!("{} {}", string(mail, "subject"), string(mail, "preview"));
    let input = wire_json::from_units(wire_json::units(&input).take(4096));
    let lower = input.to_lowercase();
    let (category, relevance, reason) = if SECURITY_ALERT.is_match(&input)
        || lower
            .split_once("confirm")
            .is_some_and(|(_, after)| after.contains("code"))
    {
        ("important", 3, "Account or security alert")
    } else if ATTENTION.is_match(&input) {
        ("important", 3, "May need your attention")
    } else if PROMOTION.is_match(&input) {
        ("other", 1, "Newsletter or promotion")
    } else {
        ("important", 2, "Potential personal correspondence")
    };
    mail["category"] = category.into();
    mail["relevance"] = relevance.into();
    mail["reason"] = reason.into();
}

pattern!(
    PERSONAL,
    r"verification|verify|one[- ]time|\botp\b|passcode|security (alert|code|notice)|new sign[- ]?in|(sign[- ]?in|log[- ]?in) (attempt|alert|code|link|request)|two[- ]factor|\b2fa\b|support (ticket|request|case)|\bticket\s*#|\bcase\s*#|^(re|fwd?):"
);
pattern!(
    PASSWORD_PREFIX,
    r"\b(?:reset|change|forgot)\w{0,24}\s+(?:your\s+)?$"
);
pattern!(PASSWORD_SUFFIX, r"^\s+(?:reset|change)");
pattern!(CODE, r"\bcode\b");
pattern!(
    TRANSACTIONS,
    r"receipt|invoice|your order|order (#|no\.|number|confirm|shipped|delivered)|shipp(ed|ing) (confirm|update)|payment|\bpaid\b|refund|billing|subscription|your plan|charged|transaction|statement is ready"
);
pattern!(
    SOCIAL_SENDERS,
    r"@([a-z0-9-]+\.)*(linkedin\.com|facebookmail\.com|facebook\.com|instagram\.com|x\.com|twitter\.com|reddit(mail)?\.com|discord\.com|skool\.com|tiktok\.com|pinterest\.com|quora\.com|threads\.net|bsky\.app)$"
);
pattern!(
    SOCIAL,
    r"commented on|mentioned you|new follower|followed you|connection request|reacted to|liked your|replied to your (post|comment)|invited you to (join|connect)"
);
pattern!(
    NEWSLETTER_SENDERS,
    r"@([a-z0-9-]+\.)*(substack\.com|beehiiv\.com|mailchimp(app)?\.com|convertkit\.com|ghost\.io|buttondown\.email|mail\.beehiiv\.com)$"
);
pattern!(
    NEWSLETTERS,
    r"newsletter|digest|weekly|roundup|this week in|issue #?\d+|edition|peek at the week"
);
pattern!(
    PROMOTIONS,
    r"\bsale\b|% off|discount|\bdeals?\b|\boffer\b|coupon|promo|limited time|free trial|save \$?\d|black friday|cyber monday|shop now|exclusive"
);
pattern!(
    AUTOMATED_SENDERS,
    r"^(no-?reply|do-?not-?reply|notifications?|alerts?|updates?|mailer|info|news)@|@(notifications?|alerts?|mail|email|e)\."
);
pattern!(
    UPDATES,
    r"notification|alert|reminder|update|status|activity|job alert|new jobs|has (moved|changed)"
);

fn password_notice(text: &str) -> bool {
    let units: Vec<_> = text.to_lowercase().encode_utf16().collect();
    units.windows(8).enumerate().any(|(at, word)| {
        word.iter().copied().eq("password".encode_utf16())
            && (PASSWORD_PREFIX
                .is_match(&String::from_utf16_lossy(&units[at.saturating_sub(48)..at]))
                || PASSWORD_SUFFIX.is_match(&String::from_utf16_lossy(
                    &units[at + 8..units.len().min(at + 24)],
                )))
    })
}

fn code_near_digits(text: &str) -> bool {
    let units: Vec<_> = text.encode_utf16().collect();
    let digit = |unit: &u16| (48..=57).contains(unit);
    CODE.find_iter(text).any(|m| {
        let start = text[..m.start()].encode_utf16().count();
        let end = start + 4;
        // Scan adjacent units, then continue a digit run past the distance cap.
        let scan = |side: Vec<&u16>, positions: usize| {
            for (i, unit) in side.iter().take(positions).enumerate() {
                if **unit == 46 {
                    break;
                }
                if side
                    .get(i..i + 4)
                    .is_some_and(|run| run.iter().all(|unit| digit(unit)))
                {
                    return true;
                }
            }
            false
        };
        scan(units[..start].iter().rev().take(23).collect(), 20)
            || scan(units[end..].iter().take(24).collect(), 21)
    })
}

fn make_decision(
    tab: &str,
    source: &str,
    detail: Option<&str>,
    matched_user_teach_id: Option<&str>,
) -> Value {
    let mut map = Map::new();
    map.insert("tab".into(), tab.into());
    map.insert("source".into(), source.into());
    if let Some(detail) = detail {
        map.insert("detail".into(), detail.into());
    }
    if let Some(teach_id) = matched_user_teach_id {
        map.insert("matchedUserTeachId".into(), teach_id.into());
    }
    Value::Object(map)
}

pub fn collect_correspondent_addresses(
    to: &str,
    cc: &str,
    out: &mut std::collections::HashSet<String>,
) {
    pattern!(
        CORRESPONDENT_ADDRESS,
        r#"[^\s<>,;"'()]+@[^\s<>,;"'()]+\.[^\s<>,;"'()]+"#
    );
    let combined = format!("{to}, {cc}");
    let bounded: String = combined.chars().take(20_000).collect();
    for m in CORRESPONDENT_ADDRESS.find_iter(&bounded) {
        out.insert(m.as_str().to_lowercase());
    }
}

pub fn is_primary_attention(
    mail: &Value,
    rules: &[Value],
    known: &std::collections::HashSet<String>,
) -> bool {
    let decision = inbox_decision(mail, rules);
    if decision["tab"] == "primary" {
        return true;
    }
    if mail["inboxTabOverride"]
        .as_str()
        .is_some_and(|s| !s.is_empty())
        || mail["direction"] == "sent"
    {
        return false;
    }
    let is_known = mail["address"]
        .as_str()
        .is_some_and(|addr| known.contains(&addr.to_lowercase()));
    is_known && decision["matchedUserTeachId"].is_null()
}

fn inbox_decision(mail: &Value, rules: &[Value]) -> Value {
    let Some(address) = mail["address"].as_str() else {
        return make_decision("primary", "default", None, None);
    };
    if let Some(override_tab) = mail["inboxTabOverride"].as_str().filter(|s| !s.is_empty()) {
        return make_decision(override_tab, "manual", None, None);
    }
    let address = address.to_lowercase();
    let rule = matching_rule(mail, rules, &address);
    let (tab, source, detail) = classify_inbox(mail, rule, &address);
    let teach_id = if tab != "primary" {
        rule.and_then(|r| {
            let id = r["id"].as_str().filter(|s| !s.is_empty())?;
            if string(r, "agentId").is_empty() {
                Some(id)
            } else {
                None
            }
        })
    } else {
        None
    };
    make_decision(tab, source, detail, teach_id)
}

pub(crate) fn is_protected_mail(mail: &Value) -> bool {
    let subject_units: Vec<_> = wire_json::units(string(mail, "subject"))
        .take(4096)
        .collect();
    let text = String::from_utf16_lossy(
        &subject_units
            .iter()
            .copied()
            .chain(" ".encode_utf16())
            .chain(wire_json::units(string(mail, "preview")))
            .take(4096)
            .collect::<Vec<_>>(),
    )
    .to_ascii_lowercase();
    let subject = String::from_utf16_lossy(&subject_units).to_ascii_lowercase();
    [&subject, &text]
        .into_iter()
        .any(|s| PERSONAL.is_match(s) || password_notice(s) || code_near_digits(s))
}

fn apply_rule<'a>(rule: &'a Value) -> Option<(&'a str, &'static str, Option<&'a str>)> {
    for tab in [
        "primary",
        "social",
        "promotions",
        "newsletters",
        "transactions",
        "updates",
    ] {
        if rule["tab"] == tab {
            return Some((tab, "teach", rule["id"].as_str()));
        }
    }
    if rule["category"] == "important" {
        return Some(("primary", "teach", rule["id"].as_str()));
    }
    None
}

fn classify_inbox<'a>(
    mail: &'a Value,
    rule: Option<&'a Value>,
    address: &str,
) -> (&'a str, &'static str, Option<&'a str>) {
    if let Some(rule) = rule
        && rule["agentId"].is_null()
        && let Some(result) = apply_rule(rule)
    {
        return result;
    }
    if is_protected_mail(mail) {
        return ("primary", "protected", None);
    }
    if let Some(rule) = rule
        && !rule["agentId"].is_null()
        && let Some(result) = apply_rule(rule)
    {
        return result;
    }
    if rule.is_none() {
        if let Some(labels) = mail["autoLabels"].as_array() {
            if let Some(routed) = labels
                .iter()
                .find(|label| label["tab"].as_str().is_some_and(|s| !s.is_empty()))
            {
                if let Some(tab) = routed["tab"].as_str() {
                    return (tab, "auto-label", routed["id"].as_str());
                }
            }
        }
    }
    if let Some(ids) = mail["labelIds"].as_array() {
        for id in ids {
            let raw = id.as_str().unwrap_or_default();
            match raw {
                "CATEGORY_PERSONAL" => return ("primary", "gmail", Some("CATEGORY_PERSONAL")),
                "CATEGORY_SOCIAL" => return ("social", "gmail", Some("CATEGORY_SOCIAL")),
                "CATEGORY_PROMOTIONS" => {
                    return ("promotions", "gmail", Some("CATEGORY_PROMOTIONS"))
                }
                "CATEGORY_FORUMS" => return ("newsletters", "gmail", Some("CATEGORY_FORUMS")),
                "CATEGORY_UPDATES" => return ("updates", "gmail", Some("CATEGORY_UPDATES")),
                _ => {}
            }
        }
    }
    let subject = string(mail, "subject").to_ascii_lowercase();
    let text = format!("{subject} {}", string(mail, "snippet").to_ascii_lowercase());
    let reason = string(mail, "reason");
    match reason {
        "Receipt" => ("transactions", "sorting", Some("Receipt")),
        "Promotion" => ("promotions", "sorting", Some("Promotion")),
        "Newsletter" => ("newsletters", "sorting", Some("Newsletter")),
        "Notification" => ("updates", "sorting", Some("Notification")),
        "Security alert" | "Needs a reply" | "Action needed" | "Scheduling" => {
            ("primary", "sorting", Some(reason))
        }
        _ if TRANSACTIONS.is_match(&text) => ("transactions", "pattern", None),
        _ if SOCIAL_SENDERS.is_match(address) || SOCIAL.is_match(&text) => {
            ("social", "pattern", None)
        }
        _ if NEWSLETTER_SENDERS.is_match(address) || NEWSLETTERS.is_match(&subject) => {
            ("newsletters", "pattern", None)
        }
        _ if PROMOTIONS.is_match(&text) => ("promotions", "pattern", None),
        _ if AUTOMATED_SENDERS.is_match(address) || UPDATES.is_match(&subject) => {
            ("updates", "pattern", None)
        }
        _ if reason
            .to_ascii_lowercase()
            .contains("newsletter or promotion") =>
        {
            ("newsletters", "sorting", Some("Newsletter or promotion"))
        }
        _ => ("primary", "default", None),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn assistant_rule_cannot_override_protected_mail_while_user_rule_still_applies() {
        let mail = json!({
            "id": "m-1",
            "accountId": "acc-1",
            "from": "security@example.test",
            "subject": "Your verification code is 123456",
            "snippet": "Use this one-time passcode to sign in.",
            "reason": "Security alert",
            "direction": "received"
        });
        let agent_rule = json!({
            "id": "r-agent",
            "sender": "security@example.test",
            "tab": "promotions",
            "category": "other",
            "relevance": 1,
            "agentId": "agent-1"
        });
        let user_rule = json!({
            "id": "r-user",
            "sender": "security@example.test",
            "tab": "updates",
            "category": "other",
            "relevance": 2
        });
        assert_eq!(
            classify_inbox(&mail, Some(&agent_rule), "security@example.test"),
            ("primary", "protected", None)
        );
        assert_eq!(
            classify_inbox(&mail, Some(&user_rule), "security@example.test"),
            ("updates", "teach", Some("r-user"))
        );
    }
}
