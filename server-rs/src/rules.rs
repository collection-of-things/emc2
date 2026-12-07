use std::sync::LazyLock;

use laravel::{
    container::Inject,
    http::{Request, Response, StatusCode},
    routing::Router,
};
use regex::Regex;
use serde_json::{Map, Value};

use crate::{
    compose_markup::js_whitespace,
    drafts::json_input,
    http::handlers::{error, json_body, unreadable_store},
    outbox::{Dispatch, PAUSED},
    store::Store,
    wire_json,
    workspace_edits::Rejected,
};

const FIELDS: &[&str] = &[
    "tab",
    "sender",
    "instruction",
    "category",
    "relevance",
    "accountId",
    "condition",
];
const INVALID: &str = "Invalid rule request.";

pub fn routes(route: &mut Router) {
    route.post("/api/rules/preview", preview);
    route.post("/api/rules", save);
}

fn trimmed(value: &Value, max: usize) -> Option<String> {
    let text = value.as_str()?.trim_matches(js_whitespace);
    (1..=max)
        .contains(&wire_json::units(text).take(max + 1).count())
        .then(|| text.to_owned())
}

pub fn validate_fields(rule: &mut Value) -> Option<()> {
    static EMAIL: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(
        r"^(?:[A-Za-z0-9_+'-]+\.)*[A-Za-z0-9_+'-]*[A-Za-z0-9_+-]@(?:[A-Za-z0-9][A-Za-z0-9-]*\.)+[A-Za-z]{2,}$"
    ).unwrap()
    });
    let sender = rule["sender"].as_str()?;
    if sender.len() > 320 || !EMAIL.is_match(sender) {
        return None;
    }
    rule["instruction"] = trimmed(&rule["instruction"], 500)?.into();
    if !matches!(rule["category"].as_str()?, "important" | "other")
        || !matches!(rule["relevance"].as_f64()?, 1.0 | 2.0 | 3.0)
        || rule.get("tab").is_some_and(|tab| {
            !matches!(
                tab.as_str(),
                Some(
                    "primary"
                        | "social"
                        | "promotions"
                        | "newsletters"
                        | "transactions"
                        | "updates"
                )
            )
        })
    {
        return None;
    }
    if let Some(condition) = rule.get_mut("condition") {
        let fields = condition.as_object()?;
        let mut ordered = Map::new();
        ordered.insert("field".into(), fields.get("field")?.clone());
        match fields["field"].as_str()? {
            "hasAttachment" | "directQuestion" if fields.len() == 1 => {}
            "subject" | "body" | "recipient" if fields.len() == 2 => {
                ordered.insert(
                    "contains".into(),
                    trimmed(fields.get("contains")?, 300)?.into(),
                );
            }
            _ => return None,
        }
        *condition = Value::Object(ordered);
    }
    Some(())
}

fn parse(mut rule: Value) -> Option<Value> {
    rule.as_object()?;
    validate_fields(&mut rule)?;
    rule["accountId"] = trimmed(&rule["accountId"], 2000)?.into();
    let fields = rule.as_object_mut()?;
    if fields.keys().any(|field| !FIELDS.contains(&field.as_str())) {
        return None;
    }
    Some(Value::Object(
        FIELDS
            .iter()
            .filter_map(|&field| {
                fields
                    .shift_remove(field)
                    .map(|value| (field.to_owned(), value))
            })
            .collect(),
    ))
}

async fn preview(store: Inject<Store>, dispatch: Inject<Dispatch>, request: Request) -> Response {
    let Some(rule) = json_input(&request).and_then(parse) else {
        return error(StatusCode::BAD_REQUEST, INVALID);
    };
    run(store, dispatch, rule, None).await
}

async fn save(store: Inject<Store>, dispatch: Inject<Dispatch>, request: Request) -> Response {
    let input = json_input(&request).and_then(|mut value| {
        let fields = value.as_object_mut()?;
        let digest = fields.shift_remove("previewDigest")?.as_str()?.to_owned();
        if wire_json::units(&digest).count() != 64 {
            return None;
        }
        let apply_existing = fields.shift_remove("applyExisting")?.as_bool()?;
        Some((parse(value)?, digest, apply_existing))
    });
    let Some((rule, digest, apply_existing)) = input else {
        return error(StatusCode::BAD_REQUEST, INVALID);
    };
    run(store, dispatch, rule, Some((digest, apply_existing))).await
}

async fn run(
    store: Inject<Store>,
    dispatch: Inject<Dispatch>,
    rule: Value,
    save: Option<(String, bool)>,
) -> Response {
    match tokio::task::spawn_blocking(move || {
        dispatch.while_running(|| store.teach_rule(rule, save))
    })
    .await
    {
        Ok(Some(Ok(value))) => json_body(wire_json::encode(&value)),
        Ok(Some(Err(err))) => match err.downcast_ref::<Rejected>() {
            Some(Rejected(status, message)) => error(*status, message),
            None => unreadable_store(),
        },
        Ok(None) => error(StatusCode::SERVICE_UNAVAILABLE, PAUSED),
        Err(_) => unreadable_store(),
    }
}
