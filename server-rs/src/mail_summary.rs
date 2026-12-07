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
    summary.insert("inboxTab".into(), inbox_tab(mail, rules).into());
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

fn inbox_tab(mail: &Value, rules: &[Value]) -> &'static str {
    let Some(address) = mail["address"].as_str() else {
        return "primary";
    };
    let address = address.to_lowercase();
    if let Some(rule) = matching_rule(mail, rules, &address) {
        for tab in [
            "primary",
            "social",
            "promotions",
            "newsletters",
            "transactions",
            "updates",
        ] {
            if rule["tab"] == tab {
                return tab;
            }
        }
        if rule["category"] == "important" {
            return "primary";
        }
    }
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
    if [&subject, &text]
        .into_iter()
        .any(|s| PERSONAL.is_match(s) || password_notice(s) || code_near_digits(s))
    {
        return "primary";
    }
    if let Some(ids) = mail["labelIds"].as_array() {
        for id in ids {
            match id.as_str().unwrap_or_default() {
                "CATEGORY_PERSONAL" => return "primary",
                "CATEGORY_SOCIAL" => return "social",
                "CATEGORY_PROMOTIONS" => return "promotions",
                "CATEGORY_FORUMS" => return "newsletters",
                "CATEGORY_UPDATES" => return "updates",
                _ => {}
            }
        }
    }
    let reason = string(mail, "reason");
    match reason {
        "Receipt" => "transactions",
        "Promotion" => "promotions",
        "Newsletter" => "newsletters",
        "Notification" => "updates",
        "Security alert" | "Needs a reply" | "Action needed" | "Scheduling" => "primary",
        _ if TRANSACTIONS.is_match(&text) => "transactions",
        _ if SOCIAL_SENDERS.is_match(&address) || SOCIAL.is_match(&text) => "social",
        _ if NEWSLETTER_SENDERS.is_match(&address) || NEWSLETTERS.is_match(&subject) => {
            "newsletters"
        }
        _ if PROMOTIONS.is_match(&text) => "promotions",
        _ if AUTOMATED_SENDERS.is_match(&address) || UPDATES.is_match(&subject) => "updates",
        _ if reason
            .to_ascii_lowercase()
            .contains("newsletter or promotion") =>
        {
            "newsletters"
        }
        _ => "primary",
    }
}
