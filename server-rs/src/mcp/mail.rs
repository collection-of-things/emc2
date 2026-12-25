use chrono::{DateTime, SecondsFormat, Utc};
use serde_json::{Value, json};

use super::privacy;
pub use super::privacy::{private_names, redact_address, redact_text};
use crate::{mail_summary::COLLATION, search::Search, wire_json};

pub fn text<'a>(record: &'a Value, key: &str) -> &'a str {
    record[key].as_str().unwrap_or_default()
}

fn time(date: &Value) -> Option<String> {
    DateTime::<Utc>::from_timestamp_millis(date.as_i64()?)
        .map(|date| date.to_rfc3339_opts(SecondsFormat::Millis, true))
}

fn category(mail: &Value, now: u64) -> &Value {
    static ARCHIVE: std::sync::LazyLock<Value> = std::sync::LazyLock::new(|| "archive".into());
    static SNOOZED: std::sync::LazyLock<Value> = std::sync::LazyLock::new(|| "snoozed".into());
    if mail["archived"] == true {
        &ARCHIVE
    } else if mail["snoozedUntil"]
        .as_u64()
        .is_some_and(|until| until > now)
    {
        &SNOOZED
    } else {
        &mail["category"]
    }
}

pub fn handled(mail: &Value) -> Value {
    if let Some(value) = mail["handled"].as_object() {
        let mut result = json!({"at":time(&mail["handled"]["at"]),"by":mail["handled"]["by"]});
        if let Some(reason) = value
            .get("reason")
            .filter(|reason| reason.as_str().is_some_and(|s| !s.is_empty()))
        {
            result["reason"] = reason.clone();
        }
        result
    } else {
        Value::Null
    }
}

pub fn summary(mail: &Value, now: u64) -> Value {
    let mut result = json!({
        "id":mail["id"], "from":{"name":mail["sender"],"address":mail["address"]},
        "to":mail["to"], "subject":mail["subject"], "preview":mail["preview"],
        "date":time(&mail["date"]), "unread":mail["unread"], "category":category(mail,now),
        "relevance":mail["relevance"], "accountId":mail["accountId"],
        "direction":mail["direction"].as_str().filter(|s| !s.is_empty()).unwrap_or("received"),
        "pinned":mail["pinned"] == true, "snoozedUntil":mail["snoozedUntil"],
    });
    if mail["handled"].is_object() {
        result["handled"] = handled(mail);
    }
    result
}

pub fn full(mail: &Value, now: u64) -> Value {
    let mut result = summary(mail, now);
    result["body"] = mail["body"].clone();
    result["cc"] = text(mail, "cc").into();
    result["replyTo"] = mail["replyTo"]
        .as_str()
        .filter(|s| !s.is_empty())
        .unwrap_or(text(mail, "address"))
        .into();
    for field in ["messageId", "threadId"] {
        result[field] = json!(mail[field].as_str().filter(|s| !s.is_empty()));
    }
    result["references"] = json!(
        mail["references"]
            .as_array()
            .map(Vec::as_slice)
            .unwrap_or_default()
    );
    if !text(mail, "inReplyTo").is_empty() {
        result["inReplyTo"] = mail["inReplyTo"].clone();
    }
    if let Some(attachments) = mail["attachments"].as_array() {
        result["attachments"] = json!(attachments);
    }
    result
}

pub fn page(input: &Value, mail: &[Value], accounts: &[Value], now: u64) -> Option<Value> {
    let query = input["query"].as_str().map(str::trim);
    let compiled = if input["syntax"] == "app" {
        Some(Search::compile(query?, accounts)?)
    } else {
        None
    };
    let typo = compiled.as_ref().is_some_and(|search| {
        search.typo_eligible()
            && !mail.iter().any(|m| search.matches(m, false, false))
            && mail.iter().any(|m| search.matches(m, false, true))
    });
    let query = query.map(str::to_lowercase);
    let mut matches = mail
        .iter()
        .filter(|mail| {
            (input["view"] != "sent" || mail["direction"] == "sent")
                && (input["view"] != "inbox"
                    || (mail["direction"] != "sent"
                        && mail["archived"] != true
                        && mail["handled"].is_null()
                        && category(mail, now) != "snoozed"))
                && (input["category"].is_null() || &input["category"] == category(mail, now))
                && (text(input, "accountId").is_empty() || input["accountId"] == mail["accountId"])
                && (input["unreadOnly"] != true || mail["unread"] == true)
                && (input["pinnedOnly"] != true || mail["pinned"] == true)
                && if let Some(search) = compiled.as_ref() {
                    search.matches(mail, false, typo)
                } else {
                    query.as_ref().is_none_or(|query| {
                        ["sender", "address", "subject", "body"]
                            .iter()
                            .any(|key| text(mail, key).to_lowercase().contains(query))
                    })
                }
        })
        .collect::<Vec<_>>();
    matches.sort_by(|a, b| {
        b["date"]
            .as_i64()
            .cmp(&a["date"].as_i64())
            .then_with(|| COLLATION.compare(text(a, "id"), text(b, "id")))
    });
    let offset = input["offset"].as_f64().unwrap_or(0.0) as usize;
    let limit = input["limit"].as_f64().unwrap_or(25.0) as usize;
    let end = offset.saturating_add(limit);
    let redact = input["redact"] == true;
    let envelopes = redact.then(|| crate::workspace::Conversations::new(mail));
    let emails = matches
        .iter()
        .skip(offset)
        .take(limit)
        .map(|m| {
            let Some(index) = &envelopes else {
                return summary(m, now);
            };
            let names = privacy::names(accounts, index.members(text(m, "id")).unwrap_or_default());
            redacted(m, now, &names, false)
        })
        .collect::<Vec<_>>();
    let mut response = json!({"emails":emails,"nextOffset":(end < matches.len()).then_some(end)});
    if typo {
        response["typos"] = true.into();
    }
    Some(response)
}

pub fn addresses(header: &str) -> Vec<String> {
    if header.contains(['\r', '\n', '\0']) {
        return Vec::new();
    }
    let header = format!("To: {header}\r\n\r\n");
    mail_parser::MessageParser::default()
        .parse_headers(header.as_bytes())
        .and_then(|m| {
            Some(
                m.to()?
                    .mailboxes()
                    .filter_map(|m| m.address().map(str::to_owned))
                    .collect(),
            )
        })
        .unwrap_or_default()
}

pub fn reply(mail: &Value, account: &Value, input: &Value) -> Option<Value> {
    let own = text(account, "email");
    let to = if mail["direction"] == "sent" {
        let list = addresses(text(mail, "to"));
        list.iter()
            .find(|a| !a.eq_ignore_ascii_case(own))
            .or(list.first())?
            .clone()
    } else {
        let address = text(mail, "replyTo");
        if address.is_empty() {
            text(mail, "address")
        } else {
            address
        }
        .to_owned()
    };
    let valid = |a: &str| a.len() <= 320 && crate::contacts::valid_email(a);
    if !valid(&to) {
        return None;
    }
    let mut seen = std::collections::HashSet::from([to.to_lowercase(), own.to_lowercase()]);
    let extra = if input["replyAll"] == true {
        addresses(&format!("{}, {}", text(mail, "to"), text(mail, "cc")))
    } else {
        Vec::new()
    };
    let cc = input["cc"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .chain(extra.iter().map(String::as_str))
        .filter(|a| seen.insert(a.to_lowercase()))
        .collect::<Vec<_>>();
    if cc.len() > 100 || !cc.iter().all(|a| valid(a)) {
        return None;
    }
    let subject = text(mail, "subject");
    let subject = if subject
        .get(..3)
        .is_some_and(|s| s.eq_ignore_ascii_case("Re:"))
    {
        subject.into()
    } else {
        format!("Re: {subject}")
    };
    let safe_line = |s: &str| {
        wire_json::units(s).count() <= 998
            && !s
                .chars()
                .any(|c| matches!(c, '\0'..='\u{001f}' | '\u{007f}'))
    };
    if !safe_line(&subject) {
        return None;
    }
    let mut content = json!({"accountId":mail["accountId"],"to":[to],"cc":cc,"subject":subject,"body":input["body"]});
    let mid = text(mail, "messageId");
    if !mid.is_empty() {
        if !safe_line(mid) {
            return None;
        }
        content["inReplyTo"] = mid.into();
    }
    if let Some(thread) = mail.get("threadId").and_then(Value::as_str) {
        if wire_json::units(thread).count() > 100 {
            return None;
        }
        content["threadId"] = thread.into();
    }
    let mut references = mail["references"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .filter(|reference| mid.is_empty() || *reference != mid)
        .collect::<Vec<_>>();
    if !mid.is_empty() {
        references.drain(..references.len().saturating_sub(99));
        references.push(mid);
    }
    if references.len() > 100 || !references.iter().all(|s| safe_line(s)) {
        return None;
    }
    if !references.is_empty() || mail["references"].is_array() {
        content["references"] = json!(references);
    }
    (wire_json::encode(&content).len() <= 1_900_000).then_some(content)
}

pub fn redacted(mail: &Value, now: u64, names: &[String], expanded: bool) -> Value {
    let mut result = if expanded {
        full(mail, now)
    } else {
        summary(mail, now)
    };
    let redact_address = |value: &Value| {
        let input = value.as_str().unwrap_or_default();
        privacy::address(input, names)
    };
    for field in ["to", "cc", "replyTo"] {
        if let Some(value) = result.get_mut(field) {
            *value = redact_address(value);
        }
    }
    result["from"]["address"] = redact_address(&result["from"]["address"]);
    if result["from"]["name"] != "Unknown sender" {
        result["from"]["name"] = redact_address(&result["from"]["name"]);
    }
    for field in ["subject", "preview", "body"] {
        if let Some(value) = result.get_mut(field) {
            *value = redact_text(value.as_str().unwrap_or_default(), names).into();
        }
    }
    if let Some(reason) = result
        .get_mut("handled")
        .and_then(|handled| handled.get_mut("reason"))
    {
        *reason = redact_text(reason.as_str().unwrap_or_default(), names).into();
    }
    for field in ["messageId", "inReplyTo"] {
        if let Some(value) = result.get_mut(field) {
            *value = privacy::message_id(value);
        }
    }
    if let Some(references) = result.get_mut("references").and_then(Value::as_array_mut) {
        for reference in references {
            *reference = privacy::message_id(reference);
        }
    }
    if let Some(attachments) = result.get_mut("attachments").and_then(Value::as_array_mut) {
        for file in attachments {
            if let Some(filename) = file.get_mut("filename") {
                *filename = redact_text(filename.as_str().unwrap_or_default(), names).into();
            }
            if let Some(obj) = file.as_object_mut() {
                obj.shift_remove("contentId");
            }
        }
    }
    result
}
