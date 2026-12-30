pub mod accounts;
pub(crate) mod gmail;
pub(crate) mod imap;
pub(crate) mod microsoft;
pub mod microsoft_oauth;
pub(crate) mod mime;
pub mod oauth;
mod smtp;

pub use mime::Incoming;

use std::{
    net::SocketAddr,
    sync::{
        Arc, LazyLock,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};

use anyhow::{Context, Result, ensure};
use laravel::{
    container::Inject,
    http::{Request, Response, StatusCode},
    routing::Params,
};
use regex::Regex;
use serde_json::{Value, json};

use crate::{
    app::Settings,
    http::handlers::{error, json_body, unreadable_store},
    outbox::{Delivery, Dispatch},
    store::Store,
    wire_json,
};

const CONNECT: Duration = Duration::from_secs(15);
const IO: Duration = Duration::from_secs(30);
const IMAP_PROVIDERS: [&str; 5] = ["imap", "gmail-imap", "icloud", "fastmail", "yahoo"];

pub(crate) fn is_imap(account: &Value) -> bool {
    account["provider"]
        .as_str()
        .is_some_and(|provider| IMAP_PROVIDERS.contains(&provider))
}

pub fn string(value: &Value) -> Result<String> {
    Ok(String::from_utf16(
        &wire_json::units(value.as_str().context("Missing mail setting")?).collect::<Vec<_>>(),
    )?)
}

pub async fn rename(
    store: Inject<Store>,
    dispatch: Inject<Dispatch>,
    Params(id): Params<String>,
    request: Request,
) -> Response {
    rename_account(store, dispatch, id, request).await
}

pub async fn rename_imap_id(
    store: Inject<Store>,
    dispatch: Inject<Dispatch>,
    request: Request,
) -> Response {
    rename_account(store, dispatch, "imap".into(), request).await
}

async fn rename_account(
    store: Inject<Store>,
    dispatch: Inject<Dispatch>,
    id: String,
    request: Request,
) -> Response {
    static CONTROL: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"[\p{Cc}\p{Cf}\p{Zl}\p{Zp}]").unwrap());
    let Some(name) = crate::drafts::json_input(&request).and_then(|input| {
        if input.as_object()?.len() != 1 {
            return None;
        }
        let name = input["name"].as_str()?;
        if CONTROL.is_match(name) {
            return None;
        }
        let name = name.trim_matches(crate::compose_markup::js_whitespace);
        (wire_json::units(name).take(81).count() <= 80).then(|| name.to_owned())
    }) else {
        return error(StatusCode::BAD_REQUEST, "Invalid account name.");
    };
    match tokio::task::spawn_blocking(move || {
        dispatch.while_running(|| store.rename_account(&id, &name))
    })
    .await
    {
        Ok(Some(Ok(true))) => json_body(r#"{"ok":true}"#.into()),
        Ok(Some(Ok(false))) => error(StatusCode::NOT_FOUND, "Account not found."),
        Ok(None) => error(StatusCode::SERVICE_UNAVAILABLE, crate::outbox::PAUSED),
        _ => unreadable_store(),
    }
}

pub async fn remove(
    store: Inject<Store>,
    dispatch: Inject<Dispatch>,
    Params(id): Params<String>,
) -> Response {
    remove_account(store, dispatch, id).await
}

pub async fn remove_imap_id(store: Inject<Store>, dispatch: Inject<Dispatch>) -> Response {
    remove_account(store, dispatch, "imap".into()).await
}

async fn remove_account(store: Inject<Store>, dispatch: Inject<Dispatch>, id: String) -> Response {
    match tokio::task::spawn_blocking(move || {
        let result = dispatch.while_running(|| store.remove_account(&id));
        if matches!(result, Some(Ok(Ok(())))) {
            let _ = dispatch.events.prune(&store);
            dispatch.events.changed();
        }
        result
    })
    .await
    {
        Ok(Some(Ok(Ok(())))) => json_body(r#"{"ok":true}"#.into()),
        Ok(Some(Ok(Err(message)))) => error(StatusCode::BAD_REQUEST, message),
        Ok(None) => error(StatusCode::SERVICE_UNAVAILABLE, crate::outbox::PAUSED),
        _ => unreadable_store(),
    }
}

async fn endpoint(
    account: &Value,
    host_key: &str,
    port_key: &str,
    default: u16,
) -> Result<(String, Vec<SocketAddr>)> {
    let settings = &account["credentials"];
    let host = string(&settings[host_key])?;
    ensure!(
        !host.is_empty()
            && host.len() <= 253
            && host
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || c == b'.' || c == b'-'),
        "Invalid mail hostname"
    );
    let port = match settings.get(port_key) {
        None => default,
        Some(value) => u16::try_from(value.as_u64().context("Invalid mail port")?)?,
    };
    ensure!(port != 0, "Invalid mail port");
    let addresses: Vec<_> =
        tokio::time::timeout(CONNECT, tokio::net::lookup_host((host.as_str(), port)))
            .await??
            .take(32)
            .collect();
    ensure!(!addresses.is_empty(), "Mail host has no address");
    Ok((host, addresses))
}

pub fn dispatch(
    store: Arc<Store>,
    settings: Arc<Settings>,
    desktop_online: Option<Arc<AtomicBool>>,
) -> Dispatch {
    let mut dispatch = Dispatch::default();
    let delivery_store = store.clone();
    let delivery_settings = settings.clone();
    dispatch.deliver = Some(Arc::new(move |payload| {
        let store = delivery_store.clone();
        let settings = delivery_settings.clone();
        Box::pin(async move {
            let lookup = payload.clone();
            let read = store.clone();
            match tokio::task::spawn_blocking(move || read.delivery_input(&lookup)).await {
                Ok(Ok((account, payload))) if is_imap(&account) => {
                    smtp::deliver(&account, &payload).await
                }
                Ok(Ok((account, payload))) if account["provider"] == "gmail" => {
                    gmail::deliver(&store, &settings, &account, &payload).await
                }
                Ok(Ok((account, payload))) if account["provider"] == "microsoft" => {
                    microsoft::deliver(&store, &settings, &account, &payload).await
                }
                _ => Delivery::Rejected,
            }
        })
    }));
    dispatch.remote_provider = Some(Arc::new(move |account, mail, action| {
        let store = store.clone();
        let settings = settings.clone();
        Box::pin(async move {
            if account["provider"] == "gmail" {
                return gmail::update(&store, &settings, &account, &mail, action).await
                    .map_err(|_| "The Gmail action could not be confirmed. Check your provider before trying again.".into());
            }
            if account["provider"] == "microsoft" {
                return microsoft::update(&store, &settings, &account, &mail, action).await
                    .map_err(|_| "The Microsoft action could not be confirmed. Check your provider before trying again.".into());
            }
            if !is_imap(&account) {
                return Err("Mail provider mutations are not available in this service.".into());
            }
            tokio::time::timeout(IO, imap::update(&account, &mail, action)).await
            .ok().and_then(Result::ok)
            .ok_or_else(|| "The IMAP action could not be confirmed. Check your provider before trying again.".into())
        })
    }));
    dispatch.online = Some(Arc::new(move || {
        desktop_online.as_ref().map_or_else(
            || {
                if_addrs::get_if_addrs()
                    .is_ok_and(|addresses| addresses.iter().any(|address| !address.is_loopback()))
            },
            |online| online.load(Ordering::SeqCst),
        )
    }));
    dispatch
}

async fn sync_one(
    store: Arc<Store>,
    settings: &Settings,
    dispatch: &Dispatch,
    account: Value,
) -> Result<bool> {
    let had_synced = had_synced(&store, &account).await;
    let fresh = if account["provider"] == "gmail" {
        gmail::sync(store.clone(), settings, &account).await?
    } else if account["provider"] == "microsoft" {
        microsoft::sync(store.clone(), settings, &account).await?
    } else if is_imap(&account) {
        imap::sync(store.clone(), &account).await?
    } else {
        anyhow::bail!("Unsupported mail provider")
    };
    Ok(finish_sync(store, settings, dispatch, &account, fresh, had_synced).await)
}

async fn had_synced(store: &Arc<Store>, account: &Value) -> bool {
    let store = store.clone();
    let account = account.clone();
    matches!(
        tokio::task::spawn_blocking(move || store.had_synced(&account)).await,
        Ok(Ok(true))
    )
}

async fn finish_sync(
    store: Arc<Store>,
    settings: &Settings,
    dispatch: &Dispatch,
    account: &Value,
    fresh: Vec<String>,
    had_synced: bool,
) -> bool {
    let failed = crate::sorting::sort_fresh(store.clone(), settings, account, fresh.clone())
        .await
        .is_err();
    let (arrivals, arrival_ids, agents) = if had_synced && !failed && !fresh.is_empty() {
        let read = store.clone();
        let account = account.clone();
        tokio::task::spawn_blocking(move || {
            let arrival_ids = read.unread_arrival_ids(&account, &fresh)?;
            let arrivals = read.arrival_notifications(&account, &fresh)?;
            let agents = if arrival_ids.is_empty() {
                Vec::new()
            } else {
                read.automation_agents().unwrap_or_default()
            };
            Ok::<_, anyhow::Error>((arrivals, arrival_ids, agents))
        })
        .await
        .ok()
        .and_then(Result::ok)
        .unwrap_or_default()
    } else {
        (Vec::new(), Vec::new(), Vec::new())
    };
    let ids = if agents.is_empty() {
        Vec::new()
    } else {
        arrival_ids
    };
    dispatch.events.mail(arrivals);
    crate::agent_provider::on_new_mail(store, dispatch, &agents, &ids).await;
    failed
}

pub async fn sync(
    store: Inject<Store>,
    dispatch: Inject<Dispatch>,
    settings: Inject<Settings>,
) -> Response {
    let store: Arc<Store> = store.into();
    match tokio::spawn(async move {
        let _work = match dispatch.admit() {
            Ok(work) => work,
            Err(message) => return error(StatusCode::SERVICE_UNAVAILABLE, message),
        };
        let read = store.clone();
        let Ok(Ok(accounts)) = tokio::task::spawn_blocking(move || read.provider_accounts()).await
        else {
            return unreadable_store();
        };
        let mut errors = Vec::new();
        for account in accounts {
            let email = string(&account["email"]).unwrap_or_default();
            match sync_one(store.clone(), &settings, &dispatch, account).await {
                Ok(false) => {}
                Ok(true) => errors
                    .push("AI sorting unavailable. Mail was synced using local sorting.".into()),
                Err(_) => errors.push(wire_json::literal(&format!(
                    "{email}: Mail synchronization could not be completed."
                ))),
            }
        }
        if !matches!(
            tokio::task::spawn_blocking(move || store.record_sync_time()).await,
            Ok(Ok(()))
        ) {
            return unreadable_store();
        }
        dispatch.events.changed();
        json_body(wire_json::encode(&json!({"errors":errors})))
    })
    .await
    {
        Ok(response) => response,
        Err(_) => unreadable_store(),
    }
}

pub async fn watch(store: Arc<Store>, dispatch: Arc<Dispatch>, settings: Arc<Settings>) {
    use std::collections::HashMap;
    let mut watches = HashMap::<String, (Value, tokio::task::JoinHandle<()>)>::new();
    loop {
        let read = store.clone();
        if let Ok(Ok(accounts)) =
            tokio::task::spawn_blocking(move || read.provider_accounts()).await
        {
            watches.retain(|id, (old, handle)| {
                let keep = !handle.is_finished()
                    && accounts
                        .iter()
                        .any(|account| &account["id"] == id && same_account(old, account));
                if !keep {
                    handle.abort();
                }
                keep
            });
            for account in accounts {
                let Some(id) = account["id"].as_str().map(str::to_owned) else {
                    continue;
                };
                let keys: &[&str] = if is_imap(&account) {
                    &["imapHost", "password"]
                } else if matches!(account["provider"].as_str(), Some("gmail" | "microsoft")) {
                    &["refreshToken"]
                } else {
                    continue;
                };
                if keys.iter().any(|&key| {
                    account["credentials"][key]
                        .as_str()
                        .is_none_or(str::is_empty)
                }) {
                    continue;
                }
                watches.entry(id).or_insert_with(|| {
                    let store = store.clone();
                    let dispatch = dispatch.clone();
                    let settings = settings.clone();
                    let watched = account.clone();
                    (
                        account,
                        laravel::task::spawn(async move {
                            if watched["provider"] == "gmail" {
                                gmail::watch(store, dispatch, settings, watched).await;
                                return;
                            }
                            if watched["provider"] == "microsoft" {
                                microsoft::watch(store, dispatch, settings, watched).await;
                                return;
                            }
                            let mut failures = 0u32;
                            loop {
                                let result = imap::watch_once(&watched, || async {
                                    let Ok(_work) = dispatch.admit() else { return };
                                    if sync_one(
                                        store.clone(),
                                        &settings,
                                        &dispatch,
                                        watched.clone(),
                                    )
                                    .await
                                    .is_ok()
                                    {
                                        let store = store.clone();
                                        let _ = tokio::task::spawn_blocking(move || {
                                            store.record_sync_time()
                                        })
                                        .await;
                                        dispatch.events.changed();
                                    }
                                })
                                .await;
                                let delay = if result.is_ok() {
                                    failures = 0;
                                    Duration::from_millis(100)
                                } else {
                                    let seconds = (1u64 << failures.min(5)).min(30);
                                    failures = failures.saturating_add(1);
                                    Duration::from_secs(seconds)
                                };
                                tokio::time::sleep(delay).await;
                            }
                        }),
                    )
                });
            }
        }
        tokio::time::sleep(Duration::from_secs(5)).await;
    }
}

pub fn same_account(a: &Value, b: &Value) -> bool {
    if a["provider"] == "microsoft" && b["provider"] == "microsoft" {
        return ["id", "provider", "email"]
            .into_iter()
            .all(|field| a[field] == b[field])
            && a["credentials"]["tenantId"] == b["credentials"]["tenantId"];
    }
    ["id", "provider", "email", "credentials"]
        .into_iter()
        .all(|field| a[field] == b[field])
}
