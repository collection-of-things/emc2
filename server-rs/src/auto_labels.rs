use std::collections::HashMap;
use std::sync::{
    Arc, Mutex, OnceLock,
    atomic::{AtomicBool, Ordering},
};

use laravel::{
    container::Inject,
    http::{Request, Response, StatusCode},
    routing::{Params, Router},
};
use serde_json::{Value, json};
use uuid::Uuid;

use crate::drafts::json_input;
use crate::http::handlers::{error, json_body};
use crate::outbox::Dispatch;
use crate::store::Store;
use crate::store::auto_labels::{
    AUTO_LABEL_LIMIT, AutoLabelError, PreviewReceipt, now_ms,
};

fn receipts() -> &'static Mutex<HashMap<String, PreviewReceipt>> {
    static RECEIPTS: OnceLock<Mutex<HashMap<String, PreviewReceipt>>> = OnceLock::new();
    RECEIPTS.get_or_init(|| Mutex::new(HashMap::new()))
}

fn previewing() -> &'static AtomicBool {
    static PREVIEWING: AtomicBool = AtomicBool::new(false);
    &PREVIEWING
}

struct PreviewGuard;
impl Drop for PreviewGuard {
    fn drop(&mut self) {
        previewing().store(false, Ordering::SeqCst);
    }
}

pub fn routes(route: &mut Router) {
    route.post("/api/auto-labels/preview", preview);
    route.post("/api/auto-labels", create);
    route.patch("/api/auto-labels/{id}/control", control);
    route.delete("/api/auto-labels/{id}", remove);
    route.post("/api/auto-label-runs/{id}/undo", undo_run);
    route.post("/api/messages/{id}/auto-label-exception", add_exception);
}

fn parse_definition(value: &Value) -> Result<Value, &'static str> {
    let obj = value.as_object().ok_or("Invalid Auto Label definition.")?;
    if !obj
        .keys()
        .all(|k| matches!(k.as_str(), "accountId" | "name" | "match" | "tab" | "except"))
    {
        return Err("Invalid Auto Label definition.");
    }
    let account_id = obj
        .get("accountId")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty() && s.len() <= 500)
        .ok_or("Invalid accountId.")?;
    let name = obj
        .get("name")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty() && s.len() <= 60)
        .ok_or("Invalid Auto Label name.")?;
    let match_obj = obj
        .get("match")
        .and_then(Value::as_object)
        .ok_or("Invalid Auto Label match.")?;
    let clean_match = match match_obj.get("kind").and_then(Value::as_str) {
        Some("filter") if match_obj.len() == 2 => {
            let query = match_obj
                .get("query")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty() && s.len() <= 500)
                .ok_or("Invalid filter query.")?;
            json!({ "kind": "filter", "query": query })
        }
        Some("ai") if match_obj.len() == 2 => {
            let prompt = match_obj
                .get("prompt")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty() && s.len() <= 1000)
                .ok_or("Invalid AI prompt.")?;
            json!({ "kind": "ai", "prompt": prompt })
        }
        _ => return Err("Invalid Auto Label match."),
    };
    let tab = match obj.get("tab") {
        Some(Value::Null) => Value::Null,
        Some(Value::String(s))
            if matches!(
                s.as_str(),
                "primary" | "transactions" | "updates" | "promotions" | "social"
            ) =>
        {
            Value::String(s.clone())
        }
        _ => return Err("Invalid Auto Label tab."),
    };
    let mut out = json!({
        "accountId": account_id,
        "name": name,
        "match": clean_match,
        "tab": tab,
    });
    if let Some(except_val) = obj.get("except") {
        let except = except_val
            .as_str()
            .map(str::trim)
            .filter(|s| !s.is_empty() && s.len() <= 500)
            .ok_or("Invalid exception filter.")?;
        out["except"] = Value::String(except.to_owned());
    }
    Ok(out)
}

async fn preview(
    store: Inject<Store>,
    dispatch: Inject<Dispatch>,
    request: Request,
) -> Response {
    let Some(body) = json_input(&request) else {
        return error(StatusCode::BAD_REQUEST, "Invalid preview request.");
    };
    let Some(obj) = body.as_object() else {
        return error(StatusCode::BAD_REQUEST, "Invalid preview request.");
    };
    if !obj
        .keys()
        .all(|k| matches!(k.as_str(), "definition" | "edit" | "bulk"))
    {
        return error(StatusCode::BAD_REQUEST, "Invalid preview request.");
    }
    let definition = match obj.get("definition").ok_or("Missing definition.").and_then(parse_definition) {
        Ok(def) => def,
        Err(msg) => return error(StatusCode::BAD_REQUEST, msg),
    };
    let edit = match obj.get("edit") {
        None => None,
        Some(val) => {
            let Some(eo) = val.as_object().filter(|m| m.len() == 2) else {
                return error(StatusCode::BAD_REQUEST, "Invalid edit payload.");
            };
            let Some(id) = eo.get("id").and_then(Value::as_str).filter(|s| Uuid::parse_str(s).is_ok()) else {
                return error(StatusCode::BAD_REQUEST, "Invalid edit id.");
            };
            let Some(rev) = eo.get("revision").and_then(Value::as_str).filter(|s| Uuid::parse_str(s).is_ok()) else {
                return error(StatusCode::BAD_REQUEST, "Invalid edit revision.");
            };
            Some((id.to_owned(), rev.to_owned()))
        }
    };
    let bulk = match obj.get("bulk") {
        None => false,
        Some(Value::Bool(true)) => true,
        _ => return error(StatusCode::BAD_REQUEST, "Invalid bulk flag."),
    };

    if previewing().swap(true, Ordering::SeqCst) {
        return error(
            StatusCode::CONFLICT,
            "An Auto Label preview is already running.",
        );
    }
    let _preview_guard = PreviewGuard;
    let Some(_work) = dispatch.track_mcp() else {
        return error(
            StatusCode::SERVICE_UNAVAILABLE,
            "Mail is paused for an application update. Try again shortly.",
        );
    };

    let store: Arc<Store> = store.into();
    match tokio::task::spawn_blocking(move || store.preview_auto_label(definition, edit, bulk)).await
    {
        Ok(Ok((receipt, preview))) => {
            let token = preview["token"].as_str().unwrap_or("").to_owned();
            if let Ok(mut map) = receipts().lock() {
                if map.len() >= AUTO_LABEL_LIMIT
                    && let Some(oldest) = map
                        .iter()
                        .min_by_key(|(_, r)| r.expires_at)
                        .map(|(k, _)| k.clone())
                {
                    map.remove(&oldest);
                }
                map.insert(token, receipt);
            }
            json_body(preview.to_string())
        }
        Ok(Err(AutoLabelError::Conflict(msg))) => error(StatusCode::CONFLICT, msg),
        Ok(Err(AutoLabelError::NotFound(msg))) => error(StatusCode::NOT_FOUND, msg),
        _ => error(
            StatusCode::BAD_GATEWAY,
            "Could not preview this Auto Label. Check your connection and try again.",
        ),
    }
}

async fn create(
    store: Inject<Store>,
    dispatch: Inject<Dispatch>,
    request: Request,
) -> Response {
    let Some(body) = json_input(&request) else {
        return error(StatusCode::BAD_REQUEST, "Invalid Auto Label request.");
    };
    let Some(obj) = body.as_object().filter(|m| m.len() == 2) else {
        return error(StatusCode::BAD_REQUEST, "Invalid Auto Label request.");
    };
    let Some(token) = obj
        .get("token")
        .and_then(Value::as_str)
        .filter(|s| Uuid::parse_str(s).is_ok())
    else {
        return error(StatusCode::BAD_REQUEST, "Invalid preview token.");
    };
    let Some(apply_preview) = obj.get("applyPreview").and_then(Value::as_bool) else {
        return error(StatusCode::BAD_REQUEST, "Invalid applyPreview flag.");
    };

    let receipt = receipts()
        .lock()
        .ok()
        .and_then(|mut map| map.remove(token));
    let Some(receipt) = receipt.filter(|r| r.expires_at >= now_ms()) else {
        return error(
            StatusCode::CONFLICT,
            "This preview expired. Preview again before saving.",
        );
    };

    let Some(_work) = dispatch.track_mcp() else {
        return error(
            StatusCode::SERVICE_UNAVAILABLE,
            "Mail is paused for an application update. Try again shortly.",
        );
    };
    let store: Arc<Store> = store.into();
    match tokio::task::spawn_blocking(move || store.save_auto_label(&receipt, apply_preview)).await {
        Ok(Ok(label)) => {
            dispatch.events.changed();
            json_body(label.to_string())
        }
        Ok(Err(AutoLabelError::Conflict(msg))) => error(StatusCode::CONFLICT, msg),
        Ok(Err(AutoLabelError::NotFound(msg))) => error(StatusCode::NOT_FOUND, msg),
        _ => error(StatusCode::INTERNAL_SERVER_ERROR, "Request failed."),
    }
}

async fn control(
    Params(id): Params<String>,
    store: Inject<Store>,
    dispatch: Inject<Dispatch>,
    request: Request,
) -> Response {
    let Some(body) = json_input(&request) else {
        return error(StatusCode::BAD_REQUEST, "Invalid control request.");
    };
    let Some(obj) = body.as_object().filter(|m| m.len() == 3) else {
        return error(StatusCode::BAD_REQUEST, "Invalid control request.");
    };
    let Some(revision) = obj
        .get("revision")
        .and_then(Value::as_str)
        .filter(|s| Uuid::parse_str(s).is_ok())
        .map(str::to_owned)
    else {
        return error(StatusCode::BAD_REQUEST, "Invalid revision.");
    };
    let Some(action) = obj
        .get("action")
        .and_then(Value::as_str)
        .filter(|s| matches!(*s, "pause" | "resume" | "up" | "down"))
        .map(str::to_owned)
    else {
        return error(StatusCode::BAD_REQUEST, "Invalid action.");
    };
    let Some(position) = obj.get("position").and_then(Value::as_u64) else {
        return error(StatusCode::BAD_REQUEST, "Invalid position.");
    };

    let Some(_work) = dispatch.track_mcp() else {
        return error(
            StatusCode::SERVICE_UNAVAILABLE,
            "Mail is paused for an application update. Try again shortly.",
        );
    };
    let store: Arc<Store> = store.into();
    match tokio::task::spawn_blocking(move || {
        store.control_auto_label(&id, &revision, &action, position as usize)
    })
    .await
    {
        Ok(Ok(true)) => {
            dispatch.events.changed();
            json_body(r#"{"ok":true}"#.into())
        }
        Ok(Ok(false)) => error(
            StatusCode::CONFLICT,
            "The rule order or status changed. Reload Auto Labels and try again.",
        ),
        _ => error(StatusCode::INTERNAL_SERVER_ERROR, "Request failed."),
    }
}

async fn remove(
    Params(id): Params<String>,
    store: Inject<Store>,
    dispatch: Inject<Dispatch>,
    request: Request,
) -> Response {
    let Some(body) = json_input(&request) else {
        return error(StatusCode::BAD_REQUEST, "Invalid delete request.");
    };
    let Some(obj) = body.as_object().filter(|m| m.len() == 1) else {
        return error(StatusCode::BAD_REQUEST, "Invalid delete request.");
    };
    let Some(revision) = obj
        .get("revision")
        .and_then(Value::as_str)
        .filter(|s| Uuid::parse_str(s).is_ok())
        .map(str::to_owned)
    else {
        return error(StatusCode::BAD_REQUEST, "Invalid revision.");
    };

    let Some(_work) = dispatch.track_mcp() else {
        return error(
            StatusCode::SERVICE_UNAVAILABLE,
            "Mail is paused for an application update. Try again shortly.",
        );
    };
    let store: Arc<Store> = store.into();
    match tokio::task::spawn_blocking(move || store.delete_auto_label(&id, &revision)).await {
        Ok(Ok(())) => {
            dispatch.events.changed();
            json_body(r#"{"ok":true}"#.into())
        }
        Ok(Err(AutoLabelError::NotFound(msg))) => error(StatusCode::NOT_FOUND, msg),
        Ok(Err(AutoLabelError::Conflict(msg))) => error(StatusCode::CONFLICT, msg),
        _ => error(StatusCode::INTERNAL_SERVER_ERROR, "Request failed."),
    }
}

async fn undo_run(
    Params(id): Params<String>,
    store: Inject<Store>,
    dispatch: Inject<Dispatch>,
    request: Request,
) -> Response {
    let Some(body) = json_input(&request) else {
        return error(StatusCode::BAD_REQUEST, "Invalid undo request.");
    };
    let Some(obj) = body.as_object().filter(|m| m.len() == 1) else {
        return error(StatusCode::BAD_REQUEST, "Invalid undo request.");
    };
    let Some(account_id) = obj
        .get("accountId")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty() && s.len() <= 500)
        .map(str::to_owned)
    else {
        return error(StatusCode::BAD_REQUEST, "Invalid accountId.");
    };

    let Some(_work) = dispatch.track_mcp() else {
        return error(
            StatusCode::SERVICE_UNAVAILABLE,
            "Mail is paused for an application update. Try again shortly.",
        );
    };
    let store: Arc<Store> = store.into();
    match tokio::task::spawn_blocking(move || store.undo_auto_label_run(&id, &account_id)).await {
        Ok(Ok(true)) => {
            dispatch.events.changed();
            json_body(r#"{"ok":true}"#.into())
        }
        Ok(Ok(false)) => error(StatusCode::CONFLICT, "This run is not available to undo."),
        _ => error(StatusCode::INTERNAL_SERVER_ERROR, "Request failed."),
    }
}

async fn add_exception(
    Params(id): Params<String>,
    store: Inject<Store>,
    dispatch: Inject<Dispatch>,
    request: Request,
) -> Response {
    let Some(body) = json_input(&request) else {
        return error(StatusCode::BAD_REQUEST, "Invalid exception request.");
    };
    let Some(obj) = body.as_object().filter(|m| m.len() == 2) else {
        return error(StatusCode::BAD_REQUEST, "Invalid exception request.");
    };
    let Some(account_id) = obj
        .get("accountId")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty() && s.len() <= 500)
        .map(str::to_owned)
    else {
        return error(StatusCode::BAD_REQUEST, "Invalid accountId.");
    };
    let Some(label_id) = obj
        .get("labelId")
        .and_then(Value::as_str)
        .filter(|s| Uuid::parse_str(s).is_ok())
        .map(str::to_owned)
    else {
        return error(StatusCode::BAD_REQUEST, "Invalid labelId.");
    };

    let Some(_work) = dispatch.track_mcp() else {
        return error(
            StatusCode::SERVICE_UNAVAILABLE,
            "Mail is paused for an application update. Try again shortly.",
        );
    };
    let store: Arc<Store> = store.into();
    match tokio::task::spawn_blocking(move || {
        store.add_auto_label_exception(&id, &account_id, &label_id)
    })
    .await
    {
        Ok(Ok(true)) => {
            dispatch.events.changed();
            json_body(r#"{"ok":true}"#.into())
        }
        Ok(Ok(false)) => error(
            StatusCode::CONFLICT,
            "This label is no longer applied to this Inbox email.",
        ),
        _ => error(StatusCode::INTERNAL_SERVER_ERROR, "Request failed."),
    }
}
