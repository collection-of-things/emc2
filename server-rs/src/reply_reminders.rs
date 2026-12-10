use std::sync::LazyLock;

use laravel::{
    container::Inject,
    http::{Request, Response, StatusCode},
    routing::{Params, Router},
};
use regex::Regex;
use serde_json::{Value, json};
use uuid::Uuid;

use crate::{
    drafts::json_input,
    http::handlers::{error, json_body, unreadable_store},
    outbox::{Dispatch, PAUSED},
    store::Store,
    wire_json,
    workspace_edits::Rejected,
};

const MAX_REMINDER_AT: u64 = 8_640_000_000_000_000;
const ONE_YEAR_MS: u64 = 366 * 86_400_000;

pub const INBOX_TABS: &[(&str, &str)] = &[
    ("primary", "Primary"),
    ("social", "Social"),
    ("promotions", "Promotions"),
    ("newsletters", "Newsletters"),
    ("transactions", "Transactions"),
    ("updates", "Updates"),
];

pub fn routes(route: &mut Router) {
    route.post("/api/messages/{id}/inbox-tab", set_inbox_tab);
    route.put("/api/reply-reminders/preferences", put_preferences);
    route.put("/api/reply-reminders/sent/{id}", put_sent_reminder);
    route.patch("/api/reply-reminders/{id}", patch_reminder);
    route.delete("/api/reply-reminders/{id}", delete_reminder);
}

pub fn tab_label(id: &str) -> Option<&'static str> {
    INBOX_TABS
        .iter()
        .find(|(tab, _)| *tab == id)
        .map(|(_, label)| *label)
}

fn parse_reminder_at(body: &Value) -> Option<u64> {
    let fields = body.as_object()?;
    if fields.len() != 1 {
        return None;
    }
    let at = fields.get("at")?.as_u64()?;
    (1..=MAX_REMINDER_AT).contains(&at).then_some(at)
}

fn validate_reminder_window(at: u64, now: u64) -> Result<(), Rejected> {
    if at <= now || at > now.saturating_add(ONE_YEAR_MS) {
        return Err(Rejected(
            StatusCode::BAD_REQUEST,
            "Choose a reminder time after sending and within one year.",
        ));
    }
    Ok(())
}

fn parse_preferences(body: &Value) -> Option<Value> {
    static TIME: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"^(?:[01]\d|2[0-3]):[0-5]\d$").unwrap());
    let fields = body.as_object()?;
    if fields.len() != 2 {
        return None;
    }
    let time = fields.get("time")?.as_str()?;
    let weekdays_only = fields.get("weekdaysOnly")?.as_bool()?;
    TIME.is_match(time)
        .then(|| json!({ "time": time, "weekdaysOnly": weekdays_only }))
}

struct InboxTabInput {
    account_id: String,
    tab: Option<&'static str>,
    future: bool,
}

fn parse_inbox_tab(body: &Value) -> Result<InboxTabInput, Rejected> {
    let invalid = || Rejected(StatusCode::BAD_REQUEST, "Invalid inbox tab request.");
    let fields = body.as_object().ok_or_else(invalid)?;
    if fields.len() != 3 {
        return Err(invalid());
    }
    let account_id = fields
        .get("accountId")
        .and_then(Value::as_str)
        .ok_or_else(invalid)?;
    let len = wire_json::units(account_id).take(501).count();
    if !(1..=500).contains(&len) {
        return Err(invalid());
    }
    let tab = match fields.get("tab").ok_or_else(invalid)? {
        Value::Null => None,
        Value::String(value) => Some(
            INBOX_TABS
                .iter()
                .find(|(id, _)| *id == value.as_str())
                .map(|(id, _)| *id)
                .ok_or_else(invalid)?,
        ),
        _ => return Err(invalid()),
    };
    let future = fields
        .get("future")
        .and_then(Value::as_bool)
        .ok_or_else(invalid)?;
    if future && tab.is_none() {
        return Err(Rejected(
            StatusCode::BAD_REQUEST,
            "Choose a tab for future mail.",
        ));
    }
    Ok(InboxTabInput {
        account_id: account_id.to_owned(),
        tab,
        future,
    })
}

fn write_result(result: Result<Option<anyhow::Result<Value>>, tokio::task::JoinError>) -> Response {
    match result {
        Ok(Some(Ok(value))) => json_body(wire_json::encode(&value)),
        Ok(Some(Err(err))) => match err.downcast_ref::<Rejected>() {
            Some(Rejected(status, message)) => error(*status, message),
            None => error(
                StatusCode::INTERNAL_SERVER_ERROR,
                "The mail store could not be written.",
            ),
        },
        Ok(None) => error(StatusCode::SERVICE_UNAVAILABLE, PAUSED),
        Err(_) => unreadable_store(),
    }
}

async fn set_inbox_tab(
    store: Inject<Store>,
    dispatch: Inject<Dispatch>,
    Params(id): Params<String>,
    request: Request,
) -> Response {
    let Some(body) = json_input(&request) else {
        return error(StatusCode::BAD_REQUEST, "Invalid inbox tab request.");
    };
    let input = match parse_inbox_tab(&body) {
        Ok(input) => input,
        Err(Rejected(status, message)) => return error(status, message),
    };
    let result = tokio::task::spawn_blocking(move || {
        dispatch.while_running(|| {
            let value = store.set_inbox_tab(&id, &input.account_id, input.tab, input.future)?;
            dispatch.events.changed();
            Ok(value)
        })
    })
    .await;
    write_result(result)
}

async fn put_preferences(
    store: Inject<Store>,
    dispatch: Inject<Dispatch>,
    request: Request,
) -> Response {
    let Some(body) = json_input(&request) else {
        return error(StatusCode::BAD_REQUEST, "Invalid reminder preferences.");
    };
    let Some(preferences) = parse_preferences(&body) else {
        return error(StatusCode::BAD_REQUEST, "Invalid reminder preferences.");
    };
    let result = tokio::task::spawn_blocking(move || {
        dispatch.while_running(|| {
            let value = store.put_reply_reminder_preferences(preferences)?;
            dispatch.events.changed();
            Ok(value)
        })
    })
    .await;
    write_result(result)
}

async fn put_sent_reminder(
    store: Inject<Store>,
    dispatch: Inject<Dispatch>,
    Params(id): Params<String>,
    request: Request,
) -> Response {
    let Some(body) = json_input(&request) else {
        return error(StatusCode::BAD_REQUEST, "Invalid reminder time.");
    };
    let Some(at) = parse_reminder_at(&body) else {
        return error(StatusCode::BAD_REQUEST, "Invalid reminder time.");
    };
    let now = match crate::store::now_millis() {
        Ok(now) => now,
        Err(_) => return unreadable_store(),
    };
    if let Err(Rejected(status, message)) = validate_reminder_window(at, now) {
        return error(status, message);
    }
    let result = tokio::task::spawn_blocking(move || {
        dispatch.while_running(|| {
            let value = store.upsert_sent_reply_reminder(&id, at)?;
            dispatch.events.changed();
            Ok(value)
        })
    })
    .await;
    write_result(result)
}

async fn patch_reminder(
    store: Inject<Store>,
    dispatch: Inject<Dispatch>,
    Params(id): Params<String>,
    request: Request,
) -> Response {
    if Uuid::parse_str(&id).is_err() {
        return error(StatusCode::BAD_REQUEST, "Invalid reminder ID.");
    }
    let Some(body) = json_input(&request) else {
        return error(StatusCode::BAD_REQUEST, "Invalid reminder time.");
    };
    let Some(at) = parse_reminder_at(&body) else {
        return error(StatusCode::BAD_REQUEST, "Invalid reminder time.");
    };
    let now = match crate::store::now_millis() {
        Ok(now) => now,
        Err(_) => return unreadable_store(),
    };
    if let Err(Rejected(status, message)) = validate_reminder_window(at, now) {
        return error(status, message);
    }
    let result = tokio::task::spawn_blocking(move || {
        dispatch.while_running(|| {
            let value = store.reschedule_reply_reminder(&id, at)?;
            dispatch.events.changed();
            Ok(value)
        })
    })
    .await;
    write_result(result)
}

async fn delete_reminder(
    store: Inject<Store>,
    dispatch: Inject<Dispatch>,
    Params(id): Params<String>,
) -> Response {
    if Uuid::parse_str(&id).is_err() {
        return error(StatusCode::BAD_REQUEST, "Invalid reminder ID.");
    }
    let result = tokio::task::spawn_blocking(move || {
        dispatch.while_running(|| {
            let value = store.delete_reply_reminder(&id)?;
            dispatch.events.changed();
            Ok(value)
        })
    })
    .await;
    write_result(result)
}
