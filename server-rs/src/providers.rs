mod imap;
mod mime;
mod smtp;

pub use mime::Incoming;

use std::{net::SocketAddr, sync::Arc, time::Duration};

use anyhow::{Context, Result, ensure};
use laravel::{
    container::Inject,
    http::{Response, StatusCode},
};
use serde_json::{Value, json};

use crate::{
    http::handlers::{error, json_body, unreadable_store},
    outbox::{Delivery, Dispatch},
    store::Store,
    wire_json,
};

const CONNECT: Duration = Duration::from_secs(15);
const IO: Duration = Duration::from_secs(30);
const IMAP_PROVIDERS: [&str; 5] = ["imap", "gmail-imap", "icloud", "fastmail", "yahoo"];

fn is_imap(account: &Value) -> bool {
    account["provider"]
        .as_str()
        .is_some_and(|provider| IMAP_PROVIDERS.contains(&provider))
}

pub fn string(value: &Value) -> Result<String> {
    Ok(String::from_utf16(
        &wire_json::units(value.as_str().context("Missing mail setting")?).collect::<Vec<_>>(),
    )?)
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

pub fn dispatch(store: Arc<Store>) -> Dispatch {
    let mut dispatch = Dispatch::default();
    dispatch.deliver = Some(Arc::new(move |payload| {
        let store = store.clone();
        Box::pin(async move {
            let lookup = payload.clone();
            match tokio::task::spawn_blocking(move || store.delivery_input(&lookup)).await {
                Ok(Ok((account, payload))) if is_imap(&account) => {
                    smtp::deliver(&account, &payload).await
                }
                _ => Delivery::Rejected,
            }
        })
    }));
    dispatch.remote_provider = Some(Arc::new(|account, mail, action| {
        Box::pin(async move {
            if !is_imap(&account) {
                return Err("Mail provider mutations are not available in this service.".into());
            }
            tokio::time::timeout(IO, imap::update(&account, &mail, action)).await
            .ok().and_then(Result::ok)
            .ok_or_else(|| "The IMAP action could not be confirmed. Check your provider before trying again.".into())
        })
    }));
    dispatch.online = Some(Arc::new(|| {
        if_addrs::get_if_addrs()
            .is_ok_and(|addresses| addresses.iter().any(|address| !address.is_loopback()))
    }));
    dispatch
}

async fn sync_one(store: Arc<Store>, account: Value) -> Result<()> {
    imap::sync(store, &account).await
}

pub async fn sync(store: Inject<Store>, dispatch: Inject<Dispatch>) -> Response {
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
            if !is_imap(&account) || sync_one(store.clone(), account).await.is_err() {
                errors.push(wire_json::literal(&format!(
                    "{email}: Mail synchronization could not be completed."
                )));
            }
        }
        if !matches!(
            tokio::task::spawn_blocking(move || store.record_sync_time()).await,
            Ok(Ok(()))
        ) {
            return unreadable_store();
        }
        json_body(wire_json::encode(&json!({"errors":errors})))
    })
    .await
    {
        Ok(response) => response,
        Err(_) => unreadable_store(),
    }
}

pub async fn watch(store: Arc<Store>, dispatch: Arc<Dispatch>) {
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
            for account in accounts.into_iter().filter(is_imap) {
                let Some(id) = account["id"].as_str().map(str::to_owned) else {
                    continue;
                };
                if ["imapHost", "password"].into_iter().any(|key| {
                    account["credentials"][key]
                        .as_str()
                        .is_none_or(str::is_empty)
                }) {
                    continue;
                }
                watches.entry(id).or_insert_with(|| {
                    let store = store.clone();
                    let dispatch = dispatch.clone();
                    let watched = account.clone();
                    (
                        account,
                        laravel::task::spawn(async move {
                            let mut failures = 0u32;
                            loop {
                                let result = imap::watch_once(&watched, || async {
                                    let Ok(_work) = dispatch.admit() else { return };
                                    if sync_one(store.clone(), watched.clone()).await.is_ok() {
                                        let store = store.clone();
                                        let _ = tokio::task::spawn_blocking(move || {
                                            store.record_sync_time()
                                        })
                                        .await;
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
    ["id", "provider", "email", "credentials"]
        .into_iter()
        .all(|field| a[field] == b[field])
}
