use std::collections::HashMap;
use std::sync::{Arc, Mutex, OnceLock};

use crate::app::Settings;
use crate::drafts::json_input;
use crate::http::handlers::{error, json_body};
use crate::outbox::Dispatch;
use crate::providers;
use crate::store::Store;
use crate::store::history_import::{HISTORY_FOLDERS, HistoryPage, history_key};
use laravel::{
    container::Inject,
    http::{Request, Response, StatusCode},
    routing::{Params, Router},
};
use serde_json::json;
use tokio::task::AbortHandle;

#[derive(Debug)]
pub struct HistoryFolderUnavailable(pub String);

impl std::fmt::Display for HistoryFolderUnavailable {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for HistoryFolderUnavailable {}

fn active_jobs() -> &'static Mutex<HashMap<String, AbortHandle>> {
    static JOBS: OnceLock<Mutex<HashMap<String, AbortHandle>>> = OnceLock::new();
    JOBS.get_or_init(|| Mutex::new(HashMap::new()))
}

pub fn abort_job(key: &str) {
    if let Ok(mut map) = active_jobs().lock()
        && let Some(handle) = map.remove(key)
    {
        handle.abort();
    }
}

pub fn abort_account_jobs(account_id: &str) {
    for folder in HISTORY_FOLDERS {
        abort_job(&history_key(account_id, folder));
    }
}

pub fn resume_running(store: Arc<Store>, settings: Arc<Settings>, dispatch: Arc<Dispatch>) {
    tokio::spawn(async move {
        let read_store = store.clone();
        let Ok(Ok(keys)) =
            tokio::task::spawn_blocking(move || read_store.running_history_import_keys()).await
        else {
            return;
        };
        for key in keys {
            schedule(key, store.clone(), settings.clone(), dispatch.clone());
        }
    });
}

pub fn routes(route: &mut Router) {
    route.get("/api/accounts/{id}/history-import", get_status);
    route.post(
        "/api/accounts/{id}/history-import/{folder}/{action}",
        post_action,
    );
}

async fn get_status(Params(id): Params<String>, store: Inject<Store>) -> Response {
    let store: Arc<Store> = store.into();
    match tokio::task::spawn_blocking(move || store.history_import_status(&id)).await {
        Ok(Ok(Some(folders))) => json_body(json!({ "folders": folders }).to_string()),
        Ok(Ok(None)) => error(StatusCode::NOT_FOUND, "Account not found."),
        Ok(Err(_)) | Err(_) => error(StatusCode::INTERNAL_SERVER_ERROR, "Request failed."),
    }
}

async fn post_action(
    Params((id, folder, action)): Params<(String, String, String)>,
    store: Inject<Store>,
    settings: Inject<Settings>,
    dispatch: Inject<Dispatch>,
    request: Request,
) -> Response {
    if !HISTORY_FOLDERS.contains(&folder.as_str()) {
        return error(StatusCode::BAD_REQUEST, "Invalid history import folder.");
    }
    if !matches!(action.as_str(), "start" | "stop" | "resume") {
        return error(StatusCode::BAD_REQUEST, "Invalid history import action.");
    }
    if request.content().is_some_and(|b| !b.is_empty()) {
        let Some(body) = json_input(&request) else {
            return error(StatusCode::BAD_REQUEST, "Invalid history import request.");
        };
        if !matches!(body.as_object(), Some(map) if map.is_empty()) {
            return error(StatusCode::BAD_REQUEST, "Invalid history import request.");
        }
    }

    let store: Arc<Store> = store.into();
    let settings: Arc<Settings> = settings.into();
    let dispatch: Arc<Dispatch> = dispatch.into();

    let Some(_guard) = dispatch.track_mcp() else {
        return error(
            StatusCode::SERVICE_UNAVAILABLE,
            "Mail is paused for an application update. Try again shortly.",
        );
    };

    let act_store = store.clone();
    let act_id = id.clone();
    let act_folder = folder.clone();
    let act_action = action.clone();
    let outcome = tokio::task::spawn_blocking(move || {
        act_store.history_import_act(&act_id, &act_folder, &act_action)
    })
    .await;

    match outcome {
        Ok(Ok(Some((progress, should_schedule)))) => {
            let key = history_key(&id, &folder);
            if action == "stop" {
                abort_job(&key);
            }
            dispatch.events.changed();
            if should_schedule {
                schedule(key, store, settings, dispatch.clone());
            }
            json_body(json!({ "progress": progress }).to_string())
        }
        Ok(Ok(None)) => error(StatusCode::NOT_FOUND, "Account not found."),
        Ok(Err(_)) | Err(_) => error(StatusCode::INTERNAL_SERVER_ERROR, "Request failed."),
    }
}

fn schedule(key: String, store: Arc<Store>, settings: Arc<Settings>, dispatch: Arc<Dispatch>) {
    let mut jobs = match active_jobs().lock() {
        Ok(guard) => guard,
        Err(_) => return,
    };
    if jobs.contains_key(&key) {
        return;
    }
    let task_key = key.clone();
    let handle = tokio::spawn(async move {
        run_loop(task_key.clone(), store, settings, dispatch).await;
        if let Ok(mut guard) = active_jobs().lock() {
            guard.remove(&task_key);
        }
    });
    jobs.insert(key, handle.abort_handle());
}

async fn run_loop(
    key: String,
    store: Arc<Store>,
    settings: Arc<Settings>,
    dispatch: Arc<Dispatch>,
) {
    loop {
        if let Some(online) = &dispatch.online
            && !online()
        {
            tokio::time::sleep(std::time::Duration::from_secs(5)).await;
            continue;
        }
        let Some(_work) = dispatch.track_mcp() else {
            break;
        };
        let read_store = store.clone();
        let read_key = key.clone();
        let Some((checkpoint, account)) =
            (match tokio::task::spawn_blocking(move || {
                read_store.history_import_checkpoint(&read_key)
            })
            .await
            {
                Ok(Ok(pair)) => pair,
                _ => break,
            })
        else {
            break;
        };

        let folder = checkpoint["folder"].as_str().unwrap_or("").to_owned();
        let connection = checkpoint["connection"].as_str().unwrap_or("").to_owned();
        let expected_updated_at = checkpoint["updatedAt"].as_i64();
        let cursor = checkpoint.get("cursor").cloned().filter(|v| !v.is_null());
        let account_id = account["id"].as_str().unwrap_or("").to_owned();

        let id_store = store.clone();
        let id_account = account_id.clone();
        let id_folder = folder.clone();
        let (known_ids, known_mids) = match tokio::task::spawn_blocking(move || {
            id_store.history_import_known_identities(&id_account, &id_folder)
        })
        .await
        {
            Ok(Ok(known)) => known,
            _ => break,
        };

        let page_result: anyhow::Result<HistoryPage> = match account["provider"].as_str() {
            Some("gmail") => {
                providers::gmail::fetch_history_page(
                    &store,
                    &settings,
                    &account,
                    &folder,
                    cursor.as_ref(),
                    &known_ids,
                )
                .await
            }
            Some("imap" | "gmail-imap") => {
                providers::imap::fetch_history_page(
                    &account,
                    &folder,
                    cursor.as_ref(),
                    &known_ids,
                    &known_mids,
                )
                .await
            }
            _ => Err(HistoryFolderUnavailable(
                "History import isn\u{2019}t available for this account.".into(),
            )
            .into()),
        };

        match page_result {
            Ok(page) => {
                let write_store = store.clone();
                let write_key = key.clone();
                let write_conn = connection.clone();
                match tokio::task::spawn_blocking(move || {
                    write_store.apply_history_import_page(
                        &write_key,
                        &write_conn,
                        expected_updated_at,
                        page,
                    )
                })
                .await
                {
                    Ok(Ok(Some(has_next))) => {
                        dispatch.events.changed();
                        if !has_next {
                            break;
                        }
                    }
                    _ => break,
                }
            }
            Err(err) => {
                let unavailable = err.downcast_ref::<HistoryFolderUnavailable>().is_some();
                let explanation = if unavailable {
                    err.to_string()
                } else {
                    "History import could not read the next page. Previously imported mail was kept."
                        .to_owned()
                };
                let fail_store = store.clone();
                let fail_key = key.clone();
                let fail_conn = connection.clone();
                if let Ok(Ok(true)) = tokio::task::spawn_blocking(move || {
                    fail_store.fail_history_import(
                        &fail_key,
                        &fail_conn,
                        expected_updated_at,
                        unavailable,
                        &explanation,
                    )
                })
                .await
                {
                    dispatch.events.changed();
                }
                break;
            }
        }
    }
}
