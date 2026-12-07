use laravel::container::Inject;
use laravel::http::{IntoResponse, Json, Request, Response, StatusCode};
use serde_json::{Value, json};

use crate::{
    http::handlers::error,
    outbox::{Dispatch, PAUSED},
    store::Store,
    wire_json,
};

const AUTOPILOT_TABS: [&str; 5] = [
    "social",
    "promotions",
    "newsletters",
    "transactions",
    "updates",
];

pub async fn get_inbox_autopilot(store: Inject<Store>) -> Response {
    match tokio::task::spawn_blocking(move || store.inbox_autopilot()).await {
        Ok(Ok(settings)) => Json(settings).into_response(),
        _ => error(
            StatusCode::INTERNAL_SERVER_ERROR,
            "The mail store could not be read.",
        ),
    }
}

pub async fn put_inbox_autopilot(
    store: Inject<Store>,
    dispatch: Inject<Dispatch>,
    request: Request,
) -> Response {
    let is_json = request.header("content-type").is_some_and(|mime| {
        mime.split(';')
            .next()
            .unwrap_or_default()
            .trim()
            .eq_ignore_ascii_case("application/json")
    });
    let input = if let Some(body) = request.content().filter(|body| is_json && !body.is_empty()) {
        match wire_json::decode(body) {
            Ok(input) => Some(input),
            Err(_) => return error(StatusCode::BAD_REQUEST, "Invalid JSON request."),
        }
    } else {
        None
    };
    let input = match validate_autopilot(input.as_ref()) {
        Ok(input) => input,
        Err(message) => return error(StatusCode::BAD_REQUEST, &message),
    };
    match tokio::task::spawn_blocking(move || {
        dispatch.while_running(|| {
            store.save_inbox_autopilot(&input)?;
            Ok::<_, anyhow::Error>(input)
        })
    })
    .await
    {
        Ok(Some(Ok(input))) => Json(input).into_response(),
        Ok(None) => error(StatusCode::SERVICE_UNAVAILABLE, PAUSED),
        _ => error(
            StatusCode::INTERNAL_SERVER_ERROR,
            "The mail store could not be written.",
        ),
    }
}

fn validate_autopilot(input: Option<&Value>) -> Result<Value, String> {
    let Some(object) = input.and_then(Value::as_object) else {
        return Err(type_error("object", input));
    };
    let mut issues = Vec::new();
    let enabled = object.get("enabled").and_then(Value::as_bool);
    if enabled.is_none() {
        issues.push(type_error("boolean", object.get("enabled")));
    }
    if let Some(tabs) = object.get("tabs").and_then(Value::as_array) {
        let mut seen = [false; AUTOPILOT_TABS.len()];
        let mut duplicate = false;
        for tab in tabs {
            if let Some(index) = AUTOPILOT_TABS.iter().position(|allowed| tab == allowed) {
                duplicate |= seen[index];
                seen[index] = true;
            } else {
                issues.push(format!(
                    "Invalid option: expected one of \"{}\"",
                    AUTOPILOT_TABS.join("\"|\"")
                ));
            }
        }
        if tabs.len() > AUTOPILOT_TABS.len() {
            issues.push(format!(
                "Too big: expected array to have <={} items",
                AUTOPILOT_TABS.len()
            ));
        } else if duplicate
            && tabs
                .iter()
                .all(|tab| AUTOPILOT_TABS.iter().any(|allowed| tab == allowed))
        {
            issues.push("Choose each Inbox category once.".into());
        }
    } else {
        issues.push(type_error("array", object.get("tabs")));
    }
    let extra: Vec<_> = object
        .keys()
        .filter(|key| !matches!(key.as_str(), "enabled" | "tabs"))
        .map(|key| wire_json::encode(&Value::String(key.clone())))
        .collect();
    if !extra.is_empty() {
        let label = if extra.len() == 1 { "key" } else { "keys" };
        issues.push(format!("Unrecognized {label}: {}", extra.join(", ")));
    }
    if !issues.is_empty() {
        return Err(issues.join("; "));
    }
    let tabs = &object["tabs"];
    if enabled == Some(true) && tabs.as_array().is_some_and(Vec::is_empty) {
        return Err("Choose at least one low-value Inbox category.".into());
    }
    Ok(json!({"enabled": enabled, "tabs": tabs}))
}

fn type_error(expected: &str, input: Option<&Value>) -> String {
    let actual = match input {
        None => "undefined",
        Some(Value::Null) => "null",
        Some(Value::Bool(_)) => "boolean",
        Some(Value::Number(_)) => "number",
        Some(Value::String(_)) => "string",
        Some(Value::Array(_)) => "array",
        Some(Value::Object(_)) => "object",
    };
    format!("Invalid input: expected {expected}, received {actual}")
}
