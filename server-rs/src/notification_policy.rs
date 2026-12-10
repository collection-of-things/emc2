use crate::drafts::json_input;
use crate::http::handlers::{error, json_body};
use crate::outbox::{Dispatch, PAUSED};
use crate::store::Store;
use crate::workspace_edits::Rejected;
use jiff::Timestamp;
use laravel::{
    container::Inject,
    http::{Request, Response, StatusCode},
    routing::{Params, Router},
};
use regex::Regex;
use serde_json::{json, Map, Value};
use std::sync::{Arc, OnceLock};

pub const EXCEPTION_LIMIT: usize = 50;

pub fn routes(route: &mut Router) {
    route.get("/api/accounts/{id}/notification-policy", get_policy);
    route.put("/api/accounts/{id}/notification-policy", put_policy);
    route.patch("/api/accounts/{id}/notification-policy", patch_policy);
}

pub fn default_policy() -> Value {
    json!({
        "mode": "all",
        "quietHours": Value::Null,
        "senders": [],
        "threads": [],
    })
}

fn time_pattern() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"^(?:[01][0-9]|2[0-3]):[0-5][0-9]$").unwrap())
}

fn thread_id_pattern() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"^[^\s\x00-\x1f\x7f]{1,998}$").unwrap())
}

fn email_pattern() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(r"^[A-Za-z0-9.!#$%&'*+/=?^_`{|}~-]+@[A-Za-z0-9](?:[A-Za-z0-9-]{0,61}[A-Za-z0-9])?(?:\.[A-Za-z0-9](?:[A-Za-z0-9-]{0,61}[A-Za-z0-9])?)+$")
            .unwrap()
    })
}

pub fn normalize_sender(address: &str) -> String {
    address.trim().to_lowercase()
}

pub fn timezone_supported(tz: &str) -> bool {
    if tz.is_empty() || tz.len() > 100 || tz.starts_with('+') || tz.starts_with('-') {
        return false;
    }
    jiff::tz::db().get(tz).is_ok()
}

fn validate_mode(value: &Value) -> Result<Value, &'static str> {
    match value.as_str() {
        Some("all" | "attention" | "off") => Ok(value.clone()),
        _ => Err("Invalid notification mode."),
    }
}

fn validate_quiet_hours(value: &Value) -> Result<Value, &'static str> {
    if value.is_null() {
        return Ok(Value::Null);
    }
    let obj = value.as_object().ok_or("Invalid quiet hours.")?;
    if obj.len() != 3
        || !obj.contains_key("start")
        || !obj.contains_key("end")
        || !obj.contains_key("timeZone")
    {
        return Err("Invalid quiet hours.");
    }
    let start = obj
        .get("start")
        .and_then(Value::as_str)
        .filter(|s| time_pattern().is_match(s))
        .ok_or("Invalid quiet hours start time.")?;
    let end = obj
        .get("end")
        .and_then(Value::as_str)
        .filter(|s| time_pattern().is_match(s))
        .ok_or("Invalid quiet hours end time.")?;
    if start == end {
        return Err("Choose different start and end times.");
    }
    let tz = obj
        .get("timeZone")
        .and_then(Value::as_str)
        .filter(|s| timezone_supported(s))
        .ok_or("Invalid quiet hours time zone.")?;
    Ok(json!({
        "start": start,
        "end": end,
        "timeZone": tz,
    }))
}

fn validate_senders(value: &Value) -> Result<Value, &'static str> {
    let items = value.as_array().ok_or("Invalid sender exceptions.")?;
    if items.len() > EXCEPTION_LIMIT {
        return Err("Too many sender exceptions.");
    }
    let mut normalized = Vec::with_capacity(items.len());
    for item in items {
        let raw = item.as_str().ok_or("Invalid sender exception.")?;
        let trimmed = raw.trim();
        if trimmed.is_empty() || trimmed.len() > 254 || !email_pattern().is_match(trimmed) {
            return Err("Invalid sender exception.");
        }
        normalized.push(Value::String(trimmed.to_lowercase()));
    }
    Ok(Value::Array(normalized))
}

fn validate_threads(value: &Value) -> Result<Value, &'static str> {
    let items = value.as_array().ok_or("Invalid thread exceptions.")?;
    if items.len() > EXCEPTION_LIMIT {
        return Err("Too many thread exceptions.");
    }
    let mut out = Vec::with_capacity(items.len());
    for item in items {
        let obj = item.as_object().ok_or("Invalid thread exception.")?;
        if obj.len() != 2 || !obj.contains_key("kind") || !obj.contains_key("id") {
            return Err("Invalid thread exception.");
        }
        let kind = match obj.get("kind").and_then(Value::as_str) {
            Some(k @ ("provider" | "message")) => k,
            _ => return Err("Invalid thread exception."),
        };
        let id = obj
            .get("id")
            .and_then(Value::as_str)
            .filter(|s| thread_id_pattern().is_match(s))
            .ok_or("Invalid thread exception.")?;
        out.push(json!({ "kind": kind, "id": id }));
    }
    Ok(Value::Array(out))
}

pub fn parse_full_policy(body: &Value) -> Result<Value, &'static str> {
    let obj = body.as_object().ok_or("Invalid notification policy.")?;
    if obj.len() != 4
        || !obj.contains_key("mode")
        || !obj.contains_key("quietHours")
        || !obj.contains_key("senders")
        || !obj.contains_key("threads")
    {
        return Err("Invalid notification policy.");
    }
    Ok(json!({
        "mode": validate_mode(&obj["mode"])?,
        "quietHours": validate_quiet_hours(&obj["quietHours"])?,
        "senders": validate_senders(&obj["senders"])?,
        "threads": validate_threads(&obj["threads"])?,
    }))
}

pub fn parse_patch_policy(body: &Value) -> Result<Map<String, Value>, &'static str> {
    let obj = body.as_object().ok_or("Invalid notification policy.")?;
    let mut patch = Map::new();
    for (key, value) in obj {
        match key.as_str() {
            "mode" => {
                patch.insert("mode".into(), validate_mode(value)?);
            }
            "quietHours" => {
                patch.insert("quietHours".into(), validate_quiet_hours(value)?);
            }
            "senders" => {
                patch.insert("senders".into(), validate_senders(value)?);
            }
            "threads" => {
                patch.insert("threads".into(), validate_threads(value)?);
            }
            _ => return Err("Invalid notification policy."),
        }
    }
    Ok(patch)
}

pub fn is_quiet(hours: &Value, now_ms: i64) -> bool {
    let Some(start) = hours["start"].as_str() else {
        return false;
    };
    let Some(end) = hours["end"].as_str() else {
        return false;
    };
    let Some(tz_name) = hours["timeZone"].as_str() else {
        return false;
    };
    let Ok(tz) = jiff::tz::db().get(tz_name) else {
        return false;
    };
    let Ok(ts) = Timestamp::from_millisecond(now_ms) else {
        return false;
    };
    let dt = tz.to_datetime(ts);
    let time = format!("{:02}:{:02}", dt.hour(), dt.minute());
    if start < end {
        time.as_str() >= start && time.as_str() < end
    } else {
        start > end && (time.as_str() >= start || time.as_str() < end)
    }
}

fn matches_thread(mail: &Value, thread: &Value) -> bool {
    let Some(id) = thread["id"].as_str() else {
        return false;
    };
    match thread["kind"].as_str() {
        Some("provider") => mail["threadId"].as_str() == Some(id),
        Some("message") => {
            mail["messageId"].as_str() == Some(id)
                || mail["inReplyTo"].as_str() == Some(id)
                || mail["references"]
                    .as_array()
                    .is_some_and(|refs| refs.iter().any(|r| r.as_str() == Some(id)))
        }
        _ => false,
    }
}

pub fn is_eligible(
    policy: &Value,
    mail: &Value,
    now_ms: i64,
    needs_attention: impl FnOnce() -> bool,
) -> bool {
    let mode = policy["mode"].as_str().unwrap_or("all");
    if mode == "off" {
        return false;
    }
    if let Some(address) = mail["address"].as_str() {
        let sender = normalize_sender(address);
        if policy["senders"]
            .as_array()
            .is_some_and(|senders| senders.iter().any(|s| s.as_str() == Some(sender.as_str())))
        {
            return true;
        }
    }
    if policy["threads"]
        .as_array()
        .is_some_and(|threads| threads.iter().any(|thread| matches_thread(mail, thread)))
    {
        return true;
    }
    let quiet = !policy["quietHours"].is_null() && is_quiet(&policy["quietHours"], now_ms);
    !quiet && (mode == "all" || needs_attention())
}

fn map_error(err: anyhow::Error) -> Response {
    match err.downcast::<Rejected>() {
        Ok(Rejected(status, message)) => error(status, message),
        Err(_) => error(StatusCode::INTERNAL_SERVER_ERROR, "Request failed."),
    }
}

async fn get_policy(Params(id): Params<String>, store: Inject<Store>) -> Response {
    let store: Arc<Store> = store.into();
    match tokio::task::spawn_blocking(move || store.notification_policy(&id)).await {
        Ok(Ok(policy)) => json_body(policy.to_string()),
        Ok(Err(err)) => map_error(err),
        Err(_) => error(StatusCode::INTERNAL_SERVER_ERROR, "Request failed."),
    }
}

async fn put_policy(
    Params(id): Params<String>,
    store: Inject<Store>,
    dispatch: Inject<Dispatch>,
    request: Request,
) -> Response {
    let Some(body) = json_input(&request) else {
        return error(StatusCode::BAD_REQUEST, "Invalid notification policy.");
    };
    let policy = match parse_full_policy(&body) {
        Ok(p) => p,
        Err(msg) => return error(StatusCode::BAD_REQUEST, msg),
    };
    let store: Arc<Store> = store.into();
    let dispatch: Arc<Dispatch> = dispatch.into();
    match tokio::task::spawn_blocking(move || {
        dispatch.while_running(|| {
            let saved = store.put_notification_policy(&id, &policy)?;
            dispatch.events.changed();
            Ok::<_, anyhow::Error>(saved)
        })
    })
    .await
    {
        Ok(Some(Ok(saved))) => json_body(saved.to_string()),
        Ok(Some(Err(err))) => map_error(err),
        Ok(None) => error(StatusCode::SERVICE_UNAVAILABLE, PAUSED),
        Err(_) => error(StatusCode::INTERNAL_SERVER_ERROR, "Request failed."),
    }
}

async fn patch_policy(
    Params(id): Params<String>,
    store: Inject<Store>,
    dispatch: Inject<Dispatch>,
    request: Request,
) -> Response {
    let Some(body) = json_input(&request) else {
        return error(StatusCode::BAD_REQUEST, "Invalid notification policy.");
    };
    let patch = match parse_patch_policy(&body) {
        Ok(p) => p,
        Err(msg) => return error(StatusCode::BAD_REQUEST, msg),
    };
    let store: Arc<Store> = store.into();
    let dispatch: Arc<Dispatch> = dispatch.into();
    match tokio::task::spawn_blocking(move || {
        dispatch.while_running(|| {
            let saved = store.patch_notification_policy(&id, &patch)?;
            dispatch.events.changed();
            Ok::<_, anyhow::Error>(saved)
        })
    })
    .await
    {
        Ok(Some(Ok(saved))) => json_body(saved.to_string()),
        Ok(Some(Err(err))) => map_error(err),
        Ok(None) => error(StatusCode::SERVICE_UNAVAILABLE, PAUSED),
        Err(_) => error(StatusCode::INTERNAL_SERVER_ERROR, "Request failed."),
    }
}
