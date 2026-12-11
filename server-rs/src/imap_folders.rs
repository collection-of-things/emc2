use crate::drafts::json_input;
use crate::http::handlers::{error, json_body};
use crate::outbox::{Dispatch, PAUSED};
use crate::providers::imap;
use crate::store::Store;
use crate::workspace_edits::Rejected;
use laravel::{
    container::Inject,
    http::{Request, Response, StatusCode},
    routing::{Params, Router},
};
use serde_json::{json, Value};
use std::sync::Arc;

pub fn routes(route: &mut Router) {
    route.get("/api/accounts/{id}/folders", list_folders);
    route.post("/api/accounts/{id}/folders/browse", browse_folder);
    route.post("/api/messages/{id}/move", move_message);
}

fn parse_folder_path(body: &Value) -> Result<String, &'static str> {
    let obj = body.as_object().ok_or("Invalid folder.")?;
    if obj.len() != 1 || !obj.contains_key("path") {
        return Err("Invalid folder.");
    }
    let path = obj
        .get("path")
        .and_then(Value::as_str)
        .ok_or("Invalid folder.")?;
    let units = path.encode_utf16().count();
    if units == 0 || units > 1024 || path.chars().any(|c| c.is_control()) {
        return Err("Invalid folder.");
    }
    Ok(path.to_owned())
}

fn map_error(err: anyhow::Error) -> Response {
    match err.downcast::<Rejected>() {
        Ok(Rejected(status, message)) => error(status, message),
        Err(err) => error(StatusCode::BAD_REQUEST, &err.to_string()),
    }
}

async fn list_folders(Params(id): Params<String>, store: Inject<Store>) -> Response {
    let store: Arc<Store> = store.into();
    let account = match tokio::task::spawn_blocking(move || store.imap_account(&id)).await {
        Ok(Ok(acc)) => acc,
        Ok(Err(err)) => return map_error(err),
        Err(_) => return error(StatusCode::INTERNAL_SERVER_ERROR, "Request failed."),
    };
    match imap::list_folders(&account).await {
        Ok(result) => json_body(result.to_string()),
        Err(err) => map_error(err),
    }
}

async fn browse_folder(
    Params(id): Params<String>,
    store: Inject<Store>,
    dispatch: Inject<Dispatch>,
    request: Request,
) -> Response {
    let Some(body) = json_input(&request) else {
        return error(StatusCode::BAD_REQUEST, "Invalid folder.");
    };
    let path = match parse_folder_path(&body) {
        Ok(p) => p,
        Err(msg) => return error(StatusCode::BAD_REQUEST, msg),
    };
    let store: Arc<Store> = store.into();
    let dispatch: Arc<Dispatch> = dispatch.into();
    let read_store = store.clone();
    let read_id = id.clone();
    let (account, cached) = match tokio::task::spawn_blocking(move || {
        let acc = read_store.imap_account(&read_id)?;
        let cached = read_store.account_cached_mail(&read_id)?;
        Ok::<_, anyhow::Error>((acc, cached))
    })
    .await
    {
        Ok(Ok(pair)) => pair,
        Ok(Err(err)) => return map_error(err),
        Err(_) => return error(StatusCode::INTERNAL_SERVER_ERROR, "Request failed."),
    };
    let found = match imap::browse_folder(&account, &path, &cached).await {
        Ok(found) => found,
        Err(err) => return map_error(err),
    };
    let total = found.total;
    let examined = found.present.len();
    let elsewhere = found.elsewhere;
    let complete = (total as usize) <= imap::FOLDER_BROWSE_LIMIT;
    let apply_path = path.clone();
    let apply_dispatch = dispatch.clone();
    match tokio::task::spawn_blocking(move || {
        apply_dispatch.while_running(|| {
            let (imported, removed) =
                store.apply_folder_browse(&account, &apply_path, &cached, found)?;
            if imported > 0 || removed > 0 {
                apply_dispatch.events.changed();
            }
            Ok::<_, anyhow::Error>((imported, removed))
        })
    })
    .await
    {
        Ok(Some(Ok((imported, removed)))) => json_body(
            json!({
                "accountId": id,
                "path": path,
                "limit": imap::FOLDER_BROWSE_LIMIT,
                "total": total,
                "examined": examined,
                "imported": imported,
                "elsewhere": elsewhere,
                "removed": removed,
                "complete": complete,
            })
            .to_string(),
        ),
        Ok(Some(Err(err))) => map_error(err),
        Ok(None) => error(StatusCode::SERVICE_UNAVAILABLE, PAUSED),
        Err(_) => error(StatusCode::INTERNAL_SERVER_ERROR, "Request failed."),
    }
}

async fn move_message(
    Params(id): Params<String>,
    store: Inject<Store>,
    dispatch: Inject<Dispatch>,
    request: Request,
) -> Response {
    let id_units = id.encode_utf16().count();
    if id_units == 0 || id_units > 500 {
        return error(StatusCode::BAD_REQUEST, "Invalid message identifier.");
    }
    let Some(body) = json_input(&request) else {
        return error(StatusCode::BAD_REQUEST, "Invalid folder.");
    };
    let path = match parse_folder_path(&body) {
        Ok(p) => p,
        Err(msg) => return error(StatusCode::BAD_REQUEST, msg),
    };
    let store: Arc<Store> = store.into();
    let dispatch: Arc<Dispatch> = dispatch.into();
    let _work = match dispatch.admit() {
        Ok(work) => work,
        Err(message) => return error(StatusCode::SERVICE_UNAVAILABLE, message),
    };
    let read_store = store.clone();
    let read_id = id.clone();
    let (mail, account) =
        match tokio::task::spawn_blocking(move || read_store.mail_and_imap_account(&read_id)).await
        {
            Ok(Ok(pair)) => pair,
            Ok(Err(err)) => return map_error(err),
            Err(_) => return error(StatusCode::INTERNAL_SERVER_ERROR, "Request failed."),
        };
    let identity = match imap::move_mail(&account, &mail, &path).await {
        Ok(ident) => ident,
        Err(err) => return map_error(err),
    };
    let apply_dispatch = dispatch.clone();
    match tokio::task::spawn_blocking(move || {
        apply_dispatch.while_running(|| {
            let result = store.apply_mail_move(&id, identity)?;
            apply_dispatch.events.changed();
            Ok::<_, anyhow::Error>(result)
        })
    })
    .await
    {
        Ok(Some(Ok(result))) => json_body(result.to_string()),
        Ok(Some(Err(err))) => map_error(err),
        Ok(None) => error(StatusCode::SERVICE_UNAVAILABLE, PAUSED),
        Err(_) => error(StatusCode::INTERNAL_SERVER_ERROR, "Request failed."),
    }
}
