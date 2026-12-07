use std::{
    collections::HashMap,
    sync::{Arc, LazyLock, Mutex},
    time::Duration,
};

use regex::Regex;

use super::*;
use crate::drafts::json_input;

const CONNECTION_ERROR: &str =
    "The mail connection could not be verified. Check the account settings and try again.";

#[derive(Default)]
pub struct AccountSync(Mutex<HashMap<String, &'static str>>);

impl AccountSync {
    pub(super) fn request(
        self: Arc<Self>,
        store: Arc<Store>,
        dispatch: Arc<Dispatch>,
        settings: Arc<Settings>,
        account: Value,
    ) -> &'static str {
        let id = account["id"].as_str().unwrap_or_default().to_owned();
        {
            let mut jobs = self.0.lock().unwrap();
            if let Some(status) = jobs.get(&id) {
                return status;
            }
            jobs.insert(id.clone(), "queued");
        }
        tokio::spawn(async move {
            let work = loop {
                match dispatch.admit() {
                    Ok(work) => break Some(work),
                    Err(crate::outbox::PAUSED) => break None,
                    Err(_) => tokio::time::sleep(Duration::from_millis(100)).await,
                }
            };
            if let Some(_work) = work {
                self.0.lock().unwrap().insert(id.clone(), "running");
                let lookup = store.clone();
                let key = id.clone();
                if let Ok(Ok(Some(current))) =
                    tokio::task::spawn_blocking(move || lookup.provider_account(&key)).await
                    && same_account(&current, &account)
                {
                    let succeeded = sync_one(store.clone(), &settings, &dispatch, account.clone())
                        .await
                        .is_ok();
                    let _ = tokio::task::spawn_blocking(move || {
                        if !succeeded {
                            store.record_reconnect_failure(&account, CONNECTION_ERROR)?;
                        }
                        store.record_sync_time()
                    })
                    .await;
                    dispatch.events.changed();
                }
            }
            self.0.lock().unwrap().remove(&id);
        });
        "queued"
    }
}

fn input(input: Value) -> Result<Value, &'static str> {
    static EMAIL: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"^(?:[A-Za-z0-9_+'-]+\.)*[A-Za-z0-9_+'-]*[A-Za-z0-9_+-]@(?:[A-Za-z0-9][A-Za-z0-9-]*\.)+[A-Za-z]{2,}$").unwrap()
    });
    const INVALID: &str = "Invalid IMAP account settings.";
    let provider = input["provider"].as_str().ok_or(INVALID)?;
    let email = input["email"]
        .as_str()
        .filter(|v| EMAIL.is_match(v))
        .ok_or(INVALID)?;
    let mut password = input["password"]
        .as_str()
        .filter(|v| (1..=1000).contains(&wire_json::units(v).count()))
        .ok_or(INVALID)?
        .to_owned();
    let username = input
        .get("username")
        .map(|value| {
            value
                .as_str()
                .filter(|v| wire_json::units(v).count() <= 320)
                .ok_or(INVALID)
        })
        .transpose()?;
    let hostname = |key: &str| {
        input
            .get(key)
            .map(|v| {
                v.as_str()
                    .filter(|host| {
                        !host.is_empty()
                            && host.len() <= 253
                            && host
                                .bytes()
                                .all(|b| b.is_ascii_alphanumeric() || b".-".contains(&b))
                    })
                    .ok_or(INVALID)
            })
            .transpose()
    };
    let port = |key: &str, default| -> Result<u16, &'static str> {
        input.get(key).map_or(Ok(default), |v| {
            let p = v
                .as_f64()
                .filter(|v| v.fract() == 0.0 && (1.0..=65535.0).contains(v))
                .ok_or(INVALID)?;
            Ok(p as u16)
        })
    };
    let imap = hostname("imapHost")?;
    let smtp = hostname("smtpHost")?;
    let imap_port = port("imapPort", 993)?;
    let smtp_port = port("smtpPort", 465)?;
    if !matches!(smtp_port, 465 | 587) {
        return Err(INVALID);
    }
    let (imap, smtp, imap_port, smtp_port) = match provider {
        "gmail-imap" => {
            password.retain(|c| c != ' ');
            if password.len() != 16 || !password.bytes().all(|b| b.is_ascii_lowercase()) {
                return Err(
                    "Enter the 16-letter Google app password. Do not use your regular Google password.",
                );
            }
            ("imap.gmail.com", "smtp.gmail.com", 993, 465)
        }
        "icloud" => ("imap.mail.me.com", "smtp.mail.me.com", 993, 587),
        "fastmail" => ("imap.fastmail.com", "smtp.fastmail.com", 993, 465),
        "yahoo" => ("imap.mail.yahoo.com", "smtp.mail.yahoo.com", 993, 465),
        "imap" => match (imap, smtp) {
            (Some(imap), Some(smtp)) => (imap, smtp, imap_port, smtp_port),
            _ => return Err("Enter both IMAP and SMTP server names."),
        },
        _ => return Err(INVALID),
    };
    let mut credentials = json!({"provider":provider,"email":email,"password":password,"imapHost":imap,"smtpHost":smtp,"imapPort":imap_port,"smtpPort":smtp_port});
    if let Some(username) = if provider == "imap" {
        username
    } else {
        Some(email)
    } {
        credentials["username"] = username.into();
    }
    Ok(json!({"provider":provider,"email":email,"credentials":credentials}))
}

pub async fn connect(
    store: Inject<Store>,
    dispatch: Inject<Dispatch>,
    settings: Inject<Settings>,
    queue: Inject<AccountSync>,
    request: Request,
) -> Response {
    let account = match json_input(&request)
        .ok_or("Invalid IMAP account settings.")
        .and_then(input)
    {
        Ok(account) => account,
        Err(message) => return error(StatusCode::BAD_REQUEST, message),
    };
    let store: Arc<Store> = store.into();
    let dispatch: Arc<Dispatch> = dispatch.into();
    let settings = settings.into();
    let queue: Arc<AccountSync> = queue.into();
    async fn perform(
        store: Arc<Store>,
        dispatch: Arc<Dispatch>,
        account: Value,
    ) -> Result<Value, Response> {
        let _work = dispatch
            .admit()
            .map_err(|message| error(StatusCode::SERVICE_UNAVAILABLE, message))?;
        let lookup = store.clone();
        let candidate = account.clone();
        match tokio::task::spawn_blocking(move || lookup.check_imap_account(&candidate)).await {
            Ok(Ok(Ok(()))) => {}
            Ok(Ok(Err(message))) => return Err(error(StatusCode::BAD_REQUEST, message)),
            _ => return Err(unreadable_store()),
        }
        if imap::verify(&account).await.is_err() || smtp::verify(&account).await.is_err() {
            return Err(error(StatusCode::BAD_REQUEST, CONNECTION_ERROR));
        }
        match tokio::task::spawn_blocking(move || store.connect_imap(account)).await {
            Ok(Ok(Ok(account))) => Ok(account),
            Ok(Ok(Err(message))) => Err(error(StatusCode::BAD_REQUEST, message)),
            _ => Err(unreadable_store()),
        }
    }
    match perform(store.clone(), dispatch.clone(), account).await {
        Ok(account) => {
            queue.request(store, dispatch, settings, account);
            json_body(r#"{"ok":true}"#.into())
        }
        Err(response) => response,
    }
}

pub async fn reconnect(
    store: Inject<Store>,
    dispatch: Inject<Dispatch>,
    settings: Inject<Settings>,
    queue: Inject<AccountSync>,
    Params(id): Params<String>,
    request: Request,
) -> Response {
    let valid = request.content().is_none_or(|body| body.is_empty())
        || json_input(&request)
            .is_some_and(|input| input.as_object().is_some_and(|map| map.is_empty()));
    let store: Arc<Store> = store.into();
    let lookup = store.clone();
    let account = match tokio::task::spawn_blocking(move || lookup.provider_account(&id)).await {
        Ok(Ok(Some(account))) => account,
        Ok(Ok(None)) => return error(StatusCode::NOT_FOUND, "Account not found."),
        _ => return unreadable_store(),
    };
    if !valid {
        return error(
            StatusCode::BAD_REQUEST,
            "Retry uses the saved account credentials. Do not include account data.",
        );
    }
    let queue: Arc<AccountSync> = queue.into();
    let running = dispatch.clone();
    let Some(status) = dispatch
        .while_running(|| queue.request(store, running.into(), settings.into(), account.clone()))
    else {
        return error(StatusCode::SERVICE_UNAVAILABLE, crate::outbox::PAUSED);
    };
    let mut result = json!({"status":status});
    for key in ["error", "syncFailure"] {
        if let Some(value) = account.get(key) {
            result[key] = value.clone();
        }
    }
    let mut response = json_body(wire_json::encode(&result));
    *response.status_mut() = StatusCode::ACCEPTED;
    response
}
