use laravel::{
    container::Inject,
    http::{Request, Response, StatusCode},
    routing::{Params, Router},
};
use regex::Regex;
use serde_json::{Value, json};
use std::sync::LazyLock;

use crate::{
    compose_markup::js_whitespace,
    drafts::{json_input, revision},
    http::handlers::{error, json_body, unreadable_store},
    outbox::{Dispatch, PAUSED},
    store::Store,
    wire_json,
};

const INVALID: &str = "Enter a single-line name of 1 to 80 characters and valid search filters.";
pub type Outcome = Result<(StatusCode, Value), (StatusCode, &'static str)>;

pub enum Change {
    Create(Value),
    Rename(String, u64, String),
    Delete(String, u64),
}

pub fn routes(router: &mut Router) {
    router.get("/api/saved-views", list);
    router.post("/api/saved-views", create);
    router.patch("/api/saved-views/{id}", rename);
    router.delete("/api/saved-views/{id}", remove);
}

fn name(input: &Value) -> Option<String> {
    static CONTROL: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"[\p{Cc}\p{Cf}\p{Zl}\p{Zp}]").unwrap());
    let name = input["name"].as_str()?.trim_matches(js_whitespace);
    (bounded(name, 1, 80) && !CONTROL.is_match(name)).then(|| name.to_owned())
}

fn bounded(text: &str, min: usize, max: usize) -> bool {
    (min..=max).contains(&wire_json::units(text).take(max + 1).count())
}

fn definition(value: &Value) -> Option<()> {
    if value.as_object()?.len() != 8 {
        return None;
    }
    let field = |name: &str| value[name].as_str();
    let valid = matches!(
        field("view")?,
        "inbox" | "snoozed" | "handled" | "archive" | "sent" | "all" | "drafts"
    ) && matches!(
        field("tab")?,
        "primary" | "social" | "promotions" | "newsletters" | "transactions" | "updates"
    ) && bounded(field("query")?, 0, 4000)
        && bounded(field("accountFilter")?, 1, 200)
        && bounded(field("labelFilter")?, 1, 500)
        && matches!(field("readFilter")?, "all" | "unread")
        && matches!(field("relevanceFilter")?, "all" | "1" | "2" | "3")
        && matches!(field("sort")?, "newest" | "oldest" | "relevance");
    valid.then_some(())
}

async fn list(store: Inject<Store>) -> Response {
    match tokio::task::spawn_blocking(move || store.saved_views()).await {
        Ok(Ok(views)) => json_body(wire_json::encode(&Value::Array(views))),
        _ => unreadable_store(),
    }
}

async fn create(store: Inject<Store>, dispatch: Inject<Dispatch>, request: Request) -> Response {
    let Some(change) = json_input(&request).and_then(|input| {
        if input.as_object()?.len() != 2 {
            return None;
        }
        definition(&input["definition"])?;
        Some(Change::Create(
            json!({"name":name(&input)?,"definition":input["definition"]}),
        ))
    }) else {
        return error(StatusCode::BAD_REQUEST, INVALID);
    };
    write(store, dispatch, change).await
}

async fn rename(
    store: Inject<Store>,
    dispatch: Inject<Dispatch>,
    Params(id): Params<String>,
    request: Request,
) -> Response {
    let Some(change) = json_input(&request).and_then(|input| {
        if input.as_object()?.len() != 2 {
            return None;
        }
        Some(Change::Rename(
            id,
            revision(&input["revision"])?,
            name(&input)?,
        ))
    }) else {
        return error(StatusCode::BAD_REQUEST, INVALID);
    };
    write(store, dispatch, change).await
}

async fn remove(
    store: Inject<Store>,
    dispatch: Inject<Dispatch>,
    Params(id): Params<String>,
    request: Request,
) -> Response {
    let Some(change) = json_input(&request).and_then(|input| {
        if input.as_object()?.len() != 1 {
            return None;
        }
        Some(Change::Delete(id, revision(&input["revision"])?))
    }) else {
        return error(StatusCode::BAD_REQUEST, INVALID);
    };
    write(store, dispatch, change).await
}

async fn write(store: Inject<Store>, dispatch: Inject<Dispatch>, change: Change) -> Response {
    match tokio::task::spawn_blocking(move || {
        dispatch.while_running(|| store.change_saved_view(change))
    })
    .await
    {
        Ok(Some(Ok(Ok((status, value))))) => {
            json_body(wire_json::encode(&value)).with_status(status)
        }
        Ok(Some(Ok(Err((status, message))))) => error(status, message),
        Ok(None) => error(StatusCode::SERVICE_UNAVAILABLE, PAUSED),
        _ => unreadable_store(),
    }
}
