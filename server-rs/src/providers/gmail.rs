use std::{
    collections::HashSet,
    sync::{Arc, OnceLock},
    time::Duration,
};

use anyhow::{Context, Result, ensure};
use base64::{
    Engine,
    engine::general_purpose::{URL_SAFE, URL_SAFE_NO_PAD},
};
use reqwest::{Client, RequestBuilder, StatusCode};
use serde_json::{Value, json};

use super::{IO, mime, string};
use crate::{
    app::Settings,
    mail_actions::RemoteIdentity,
    outbox::{Delivery, Dispatch},
    store::Store,
    wire_json,
};

const GOOGLE_TOKEN: &str = "https://oauth2.googleapis.com/token";
const GMAIL: &str = "https://gmail.googleapis.com/gmail/v1/users/me";
const JSON_LIMIT: usize = 2 * 1024 * 1024;

#[derive(Debug)]
struct ResponseTooLarge;

impl std::fmt::Display for ResponseTooLarge {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Google response exceeds its limit")
    }
}

impl std::error::Error for ResponseTooLarge {}

pub(crate) fn client() -> Result<&'static Client> {
    static CLIENT: OnceLock<Option<Client>> = OnceLock::new();
    CLIENT
        .get_or_init(|| {
            Client::builder()
                .https_only(true)
                .redirect(reqwest::redirect::Policy::none())
                .retry(reqwest::retry::never())
                .connect_timeout(super::CONNECT)
                .timeout(IO)
                .build()
                .ok()
        })
        .as_ref()
        .context("Google transport unavailable")
}

async fn read(request: RequestBuilder, limit: usize) -> Result<Value> {
    let mut response = request.send().await?.error_for_status()?;
    ensure!(
        response.status().is_success(),
        "Google request not confirmed"
    );
    if response
        .content_length()
        .is_some_and(|length| length > limit as u64)
    {
        return Err(ResponseTooLarge.into());
    }
    let mut body = Vec::new();
    while let Some(chunk) = response.chunk().await? {
        if chunk.len() > limit - body.len() {
            return Err(ResponseTooLarge.into());
        }
        body.extend_from_slice(&chunk);
    }
    Ok(wire_json::decode(&body)?)
}

async fn token(credentials: &(String, String), fields: &[(&str, &str)]) -> Result<Value> {
    let mut form = vec![
        ("client_id", credentials.0.as_str()),
        ("client_secret", credentials.1.as_str()),
    ];
    form.extend_from_slice(fields);
    read(client()?.post(GOOGLE_TOKEN).form(&form), JSON_LIMIT).await
}

pub async fn exchange(
    credentials: &(String, String),
    code: &str,
    redirect: &str,
) -> Result<(Value, Value)> {
    let tokens = token(
        credentials,
        &[
            ("grant_type", "authorization_code"),
            ("code", code),
            ("redirect_uri", redirect),
        ],
    )
    .await?;
    let access = string(&tokens["access_token"])?;
    let profile = read(
        client()?
            .get(format!("{GMAIL}/profile"))
            .bearer_auth(access),
        JSON_LIMIT,
    )
    .await?;
    Ok((profile, tokens))
}

pub(crate) async fn authenticate(
    store: &Store,
    settings: &Settings,
    account: &Value,
) -> Result<String> {
    let credentials = settings
        .google_credentials(&store.provider_config()?)
        .context("Google client is not configured")?;
    let refresh = string(&account["credentials"]["refreshToken"])?;
    ensure!(!refresh.is_empty(), "Missing Google refresh token");
    string(
        &token(
            &credentials,
            &[("grant_type", "refresh_token"), ("refresh_token", &refresh)],
        )
        .await?["access_token"],
    )
}

fn opaque(value: &Value) -> Result<String> {
    let id = string(value)?;
    ensure!(
        !id.is_empty()
            && id.len() <= 200
            && id
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_'),
        "Invalid Gmail message identity"
    );
    Ok(id)
}

async fn profile_revision(access: &str) -> Result<String> {
    revision_at(client()?, GMAIL, access).await
}

async fn revision_at(client: &Client, endpoint: &str, access: &str) -> Result<String> {
    let profile = read(
        client
            .get(format!("{endpoint}/profile?fields=historyId"))
            .bearer_auth(access)
            .timeout(Duration::from_secs(10)),
        JSON_LIMIT,
    )
    .await?;
    let revision = string(&profile["historyId"])?;
    ensure!(
        !revision.is_empty() && revision.bytes().all(|b| b.is_ascii_digit()),
        "Invalid Gmail mailbox revision"
    );
    Ok(revision)
}

pub async fn update(
    store: &Store,
    settings: &Settings,
    account: &Value,
    mail: &Value,
    action: &str,
) -> Result<RemoteIdentity> {
    ensure!(mail["accountId"] == account["id"], "Gmail account changed");
    let remote = opaque(&mail["remoteId"])?;
    let access = authenticate(store, settings, account).await?;
    let (method, body) = match action {
        "trash" => ("trash", json!({})),
        "read" => ("modify", json!({"removeLabelIds":["UNREAD"]})),
        "unread" => ("modify", json!({"addLabelIds":["UNREAD"]})),
        "archive" => ("modify", json!({"removeLabelIds":["INBOX"]})),
        "inbox" => ("modify", json!({"addLabelIds":["INBOX"]})),
        _ => anyhow::bail!("Unsupported Gmail action"),
    };
    let result = read(
        client()?
            .post(format!("{GMAIL}/messages/{remote}/{method}"))
            .bearer_auth(access)
            .json(&body),
        JSON_LIMIT,
    )
    .await?;
    ensure!(opaque(&result["id"])? == remote, "Gmail identity changed");
    Ok(RemoteIdentity::default())
}

pub async fn deliver(
    store: &Store,
    settings: &Settings,
    account: &Value,
    payload: &Value,
) -> Delivery {
    let Ok((raw, _, _)) = mime::compose(account, payload) else {
        return Delivery::Rejected;
    };
    let Ok(access) = authenticate(store, settings, account).await else {
        return Delivery::Rejected;
    };
    let Ok(id) = string(&account["id"]) else {
        return Delivery::Rejected;
    };
    if !store
        .provider_account(&id)
        .ok()
        .flatten()
        .is_some_and(|current| super::same_account(&current, account))
    {
        return Delivery::Rejected;
    }
    let mut body = json!({"raw":URL_SAFE_NO_PAD.encode(raw)});
    if let Some(thread_id) = payload.get("threadId") {
        let Ok(thread_id) = opaque(thread_id) else {
            return Delivery::Rejected;
        };
        body["threadId"] = thread_id.into();
    }
    let Ok(client) = client() else {
        return Delivery::Rejected;
    };
    match client
        .post(format!("{GMAIL}/messages/send"))
        .bearer_auth(access)
        .json(&body)
        .send()
        .await
    {
        Ok(response) => send_outcome(response.status()),
        Err(_) => Delivery::Unknown,
    }
}

fn send_outcome(status: StatusCode) -> Delivery {
    if status.is_success() {
        Delivery::Sent(None)
    } else if matches!(status.as_u16(), 400 | 401 | 403 | 404 | 413 | 429) {
        Delivery::Rejected
    } else {
        Delivery::Unknown
    }
}

pub async fn sync(store: Arc<Store>, settings: &Settings, account: &Value) -> Result<Vec<String>> {
    let access = authenticate(&store, settings, account).await?;
    sync_with_access(store, account, &access).await
}

pub async fn thread(
    store: &Store,
    settings: &Settings,
    account: &Value,
    thread_id: &Value,
) -> Result<Vec<mime::Incoming>> {
    let thread_id = opaque(thread_id)?;
    ensure!(
        thread_id.len() <= 100,
        "Invalid Gmail conversation identity"
    );
    let access = authenticate(store, settings, account).await?;
    read_thread(client()?, GMAIL, account, &access, &thread_id).await
}

async fn read_thread(
    client: &Client,
    endpoint: &str,
    account: &Value,
    access: &str,
    thread_id: &str,
) -> Result<Vec<mime::Incoming>> {
    let result = read(
        client
            .get(format!("{endpoint}/threads/{thread_id}?format=minimal"))
            .bearer_auth(access),
        JSON_LIMIT,
    )
    .await?;
    let items = result
        .get("messages")
        .map(|value| value.as_array().context("Invalid Gmail message listing"))
        .transpose()?;
    let mut messages = Vec::new();
    let mut seen = HashSet::new();
    for item in items.into_iter().flatten() {
        ensure!(
            messages.len() < 100,
            "Gmail conversation exceeds the retrieval bound"
        );
        let id = opaque(&item["id"])?;
        ensure!(seen.insert(id.clone()), "Duplicate Gmail message");
        let message = read_raw(client, endpoint, access, &id).await?;
        ensure!(
            message["threadId"].as_str() == Some(thread_id)
                && message
                    .get("id")
                    .is_none_or(|value| value.as_str() == Some(&id)),
            "Gmail conversation identity changed"
        );
        messages.push(evidence(account, &id, &message, false)?);
    }
    Ok(messages)
}

async fn read_raw(client: &Client, endpoint: &str, access: &str, id: &str) -> Result<Value> {
    read(
        client
            .get(format!("{endpoint}/messages/{id}?format=raw"))
            .bearer_auth(access),
        mime::RAW_LIMIT * 4 / 3 + 65536,
    )
    .await
}

pub async fn search(
    store: &Store,
    settings: &Settings,
    account: &Value,
    query: &str,
    cached: &HashSet<String>,
) -> Result<crate::provider_search::Found> {
    let access = authenticate(store, settings, account).await?;
    read_search(client()?, GMAIL, account, &access, query, cached).await
}

pub async fn recover_content(
    store: &Store,
    settings: &Settings,
    account: &Value,
    mail: &Value,
) -> Result<mime::Incoming> {
    let id = opaque(&mail["remoteId"])?;
    let access = authenticate(store, settings, account).await?;
    let message = read_raw(client()?, GMAIL, &access, &id).await?;
    ensure!(
        message.get("id").is_none_or(|returned| returned == &id),
        "Email identity changed. Content was not loaded."
    );
    evidence(account, &id, &message, false)
}

pub async fn recover_attachment(
    store: &Store,
    settings: &Settings,
    account: &Value,
    mail: &Value,
    file: &Value,
) -> Result<Vec<u8>> {
    use crate::{
        attachments::{MAX, provider_filename},
        workspace_edits::Rejected,
    };
    let id = opaque(&mail["remoteId"])?;
    let access = authenticate(store, settings, account).await?;
    let client = client()?;
    let message_url = format!("{GMAIL}/messages/{id}");
    let mut fields = "filename,headers,body(attachmentId,size)".to_owned();
    for _ in 0..16 {
        fields = format!("filename,headers,body(attachmentId,size),parts({fields})");
    }
    let mut metadata_url = url::Url::parse(&message_url)?;
    metadata_url
        .query_pairs_mut()
        .append_pair("format", "full")
        .append_pair("fields", &format!("id,payload({fields})"));
    let metadata = read(client.get(metadata_url).bearer_auth(&access), JSON_LIMIT).await?;
    let header = metadata["payload"]["headers"]
        .as_array()
        .and_then(|headers| {
            headers.iter().find(|header| {
                header["name"]
                    .as_str()
                    .is_some_and(|name| name.eq_ignore_ascii_case("message-id"))
            })
        })
        .map(|header| &header["value"]);
    ensure!(
        metadata["id"] == id && (mail["messageId"].is_null() || header == Some(&mail["messageId"])),
        Rejected(StatusCode::BAD_REQUEST, "Email identity changed.")
    );
    let mut parts = vec![&metadata["payload"]];
    let mut selected = None;
    let ambiguous = || {
        Rejected(
            StatusCode::BAD_REQUEST,
            "Attachment part identity is ambiguous. Sync before downloading.",
        )
    };
    while let Some(part) = parts.pop() {
        if let Some(children) = part["parts"].as_array() {
            parts.extend(children);
        }
        let identity = &part["body"]["attachmentId"];
        if !identity.is_null()
            && part["filename"]
                .as_str()
                .is_some_and(|filename| file["filename"] == provider_filename(filename))
            && part["body"]["size"] == file["size"]
            && (file["remotePart"].is_null() || file["remotePart"] == *identity)
        {
            ensure!(selected.replace(identity).is_none(), ambiguous());
        }
    }
    let part = selected.ok_or_else(ambiguous)?;
    let part = string(part)?;
    ensure!(
        !part.is_empty()
            && part.len() <= 4096
            && part
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'-' | b'_')),
        ambiguous()
    );
    let attachment = read(
        client
            .get(format!("{message_url}/attachments/{part}"))
            .bearer_auth(&access),
        MAX.div_ceil(3) * 4 + 65536,
    )
    .await?;
    let data = attachment["data"]
        .as_str()
        .context("Attachment data unavailable")?;
    let bytes = URL_SAFE_NO_PAD
        .decode(data)
        .or_else(|_| URL_SAFE.decode(data))?;
    ensure!(
        bytes.len() <= MAX,
        Rejected(StatusCode::BAD_REQUEST, "Attachment byte limit exceeded.")
    );
    Ok(bytes)
}

async fn read_search(
    client: &Client,
    endpoint: &str,
    account: &Value,
    access: &str,
    query: &str,
    cached: &HashSet<String>,
) -> Result<crate::provider_search::Found> {
    use crate::provider_search::{Found, LIMIT};
    let account_id = string(&account["id"])?;
    let mut ids = Vec::new();
    let mut seen = HashSet::new();
    let mut pages = HashSet::new();
    let mut token = String::new();
    loop {
        ensure!(
            pages.len() < LIMIT && pages.insert(token.clone()),
            "Gmail search exceeded its retrieval bound."
        );
        let mut url = url::Url::parse(&format!("{endpoint}/messages"))?;
        url.query_pairs_mut()
            .append_pair("q", query)
            .append_pair("maxResults", &(LIMIT - ids.len()).to_string());
        if !token.is_empty() {
            url.query_pairs_mut().append_pair("pageToken", &token);
        }
        let page = read(client.get(url).bearer_auth(access), JSON_LIMIT).await?;
        let items = page
            .get("messages")
            .map(|items| items.as_array().context("Invalid Gmail message listing"))
            .transpose()?;
        for item in items.into_iter().flatten() {
            let id = opaque(&item["id"])?;
            ensure!(
                ids.len() < LIMIT && seen.insert(id.clone()),
                "Invalid Gmail search listing"
            );
            ids.push(id);
        }
        token = page
            .get("nextPageToken")
            .map(string)
            .transpose()?
            .unwrap_or_default();
        if token.is_empty() || ids.len() >= LIMIT {
            break;
        }
    }
    let mut messages = Vec::new();
    for id in &ids {
        if cached.contains(&format!("{account_id}:{id}")) {
            continue;
        }
        let message = read_raw(client, endpoint, access, id).await?;
        ensure!(
            message
                .get("id")
                .is_none_or(|value| value.as_str() == Some(id)),
            "Gmail message identity changed"
        );
        messages.push(evidence(account, id, &message, false)?);
    }
    Ok(Found {
        messages,
        examined: ids.len(),
        complete: token.is_empty(),
        mailboxes: None,
    })
}

fn evidence(
    account: &Value,
    id: &str,
    message: &Value,
    sent_import: bool,
) -> Result<mime::Incoming> {
    let labels = message["labelIds"]
        .as_array()
        .map(Vec::as_slice)
        .unwrap_or_default();
    let has_label = |label: &str| labels.iter().any(|value| value == label);
    ensure!(
        !sent_import || has_label("SENT"),
        "Gmail Sent evidence changed"
    );
    let encoded = message["raw"]
        .as_str()
        .context("Gmail source unavailable")?;
    let raw = URL_SAFE_NO_PAD
        .decode(encoded)
        .or_else(|_| URL_SAFE.decode(encoded))?;
    let mut incoming = mime::parse(account, id, &raw, !sent_import && has_label("UNREAD"))?;
    if let Some(date) = message["internalDate"]
        .as_str()
        .and_then(|date| date.parse::<i64>().ok())
    {
        incoming.mail["date"] = date.into();
    }
    if let Some(thread) = message.get("threadId") {
        incoming.mail["threadId"] = opaque(thread)?.into();
    }
    incoming.mail["labelIds"] = json!(labels);
    incoming.mail["direction"] = if sent_import || has_label("SENT") && !has_label("INBOX") {
        "sent"
    } else {
        "received"
    }
    .into();
    Ok(incoming)
}

pub async fn sent(
    store: &Store,
    settings: &Settings,
    account: &Value,
    bound: usize,
) -> Result<(Vec<mime::Incoming>, bool)> {
    let access = authenticate(store, settings, account).await?;
    read_sent(client()?, GMAIL, account, &access, bound).await
}

async fn read_sent(
    client: &Client,
    endpoint: &str,
    account: &Value,
    access: &str,
    bound: usize,
) -> Result<(Vec<mime::Incoming>, bool)> {
    let mut messages = Vec::new();
    let mut ids = HashSet::new();
    let mut pages = HashSet::new();
    let mut token = String::new();
    loop {
        let mut url = url::Url::parse(&format!("{endpoint}/messages"))?;
        url.query_pairs_mut()
            .append_pair("labelIds", "SENT")
            .append_pair("maxResults", &(bound - messages.len()).to_string());
        if !token.is_empty() {
            url.query_pairs_mut().append_pair("pageToken", &token);
        }
        let page = read(client.get(url).bearer_auth(access), JSON_LIMIT).await?;
        let items = page
            .get("messages")
            .map(|value| value.as_array().context("Invalid Gmail message listing"))
            .transpose()?;
        for item in items.into_iter().flatten() {
            ensure!(
                messages.len() < bound,
                "Gmail Sent listing exceeded its bound"
            );
            let id = opaque(&item["id"])?;
            ensure!(ids.insert(id.clone()), "Duplicate Gmail message");
            let mut message = read_raw(client, endpoint, access, &id).await?;
            ensure!(
                message
                    .get("id")
                    .is_none_or(|value| value.as_str() == Some(&id)),
                "Gmail message identity changed"
            );
            if message.get("threadId").is_none()
                && let Some(thread) = item.get("threadId")
            {
                message["threadId"] = thread.clone();
            }
            messages.push(evidence(account, &id, &message, true)?);
        }
        token = page
            .get("nextPageToken")
            .map(string)
            .transpose()?
            .unwrap_or_default();
        if token.is_empty() || messages.len() == bound {
            return Ok((messages, !token.is_empty()));
        }
        ensure!(
            token.len() <= 4096 && pages.len() < 99 && pages.insert(token.clone()),
            "Invalid Gmail pagination"
        );
    }
}

async fn sync_with_access(store: Arc<Store>, account: &Value, access: &str) -> Result<Vec<String>> {
    sync_inbox(client()?, GMAIL, store, account, access).await
}

async fn sync_inbox(
    client: &Client,
    endpoint: &str,
    store: Arc<Store>,
    account: &Value,
    access: &str,
) -> Result<Vec<String>> {
    let revision = revision_at(client, endpoint, access).await?;
    let cached = Arc::new(
        tokio::task::spawn_blocking({
            let store = store.clone();
            let account = account.clone();
            move || store.cached_provider_mail(&account)
        })
        .await??,
    );
    let account_id = &account["id"];
    let labels = read(
        client.get(format!("{endpoint}/labels")).bearer_auth(access),
        JSON_LIMIT,
    )
    .await?;
    let mut label_ids = HashSet::new();
    let mut label_records = Vec::new();
    for label in labels["labels"]
        .as_array()
        .context("Gmail labels unavailable")?
    {
        let id = opaque(&label["id"])?;
        ensure!(label_ids.insert(id), "Duplicate Gmail label");
        if label["name"].is_string() && matches!(label["type"].as_str(), Some("user" | "system")) {
            label_records.push(json!({"id":label["id"],"accountId":account_id,"name":label["name"],"type":label["type"]}));
        }
    }
    let mut seen = HashSet::new();
    let mut fresh = Vec::new();
    let mut pages = HashSet::new();
    let mut page_token = None::<String>;
    loop {
        let mut params = vec![("labelIds", "INBOX"), ("maxResults", "100")];
        if let Some(token) = page_token.as_deref() {
            params.push(("pageToken", token));
        }
        let mut url = url::Url::parse(&format!("{endpoint}/messages"))?;
        url.query_pairs_mut().extend_pairs(params);
        let page = read(client.get(url).bearer_auth(access), JSON_LIMIT).await?;
        ensure!(
            page.get("messages").is_none_or(Value::is_array),
            "Invalid Gmail listing"
        );
        for entry in page["messages"].as_array().into_iter().flatten() {
            let id = opaque(&entry["id"])?;
            ensure!(seen.insert(id.clone()), "Duplicate Gmail message");
            let exists = cached.contains_key(&id);
            let format = if exists {
                "metadata&fields=id,threadId,labelIds"
            } else {
                "raw"
            };
            let mut too_large = false;
            let message = match read(
                client
                    .get(format!("{endpoint}/messages/{id}?format={format}"))
                    .bearer_auth(access),
                if exists {
                    JSON_LIMIT
                } else {
                    mime::RAW_LIMIT * 4 / 3 + 65536
                },
            )
            .await
            {
                Ok(message) => message,
                Err(error) if !exists && error.is::<ResponseTooLarge>() => {
                    too_large = true;
                    match read(
                        client
                            .get(format!(
                                "{endpoint}/messages/{id}?format=metadata&metadataHeaders=From&metadataHeaders=To&metadataHeaders=Cc&metadataHeaders=Subject&metadataHeaders=Date&metadataHeaders=Message-ID"
                            ))
                            .bearer_auth(access),
                        JSON_LIMIT,
                    )
                    .await
                    {
                        Ok(meta) => meta,
                        Err(_) => continue,
                    }
                }
                Err(error) => return Err(error),
            };
            ensure!(opaque(&message["id"])? == id, "Gmail identity changed");
            let labels = message["labelIds"]
                .as_array()
                .context("Gmail message labels unavailable")?;
            ensure!(
                labels.iter().any(|value| value == "INBOX"),
                "Gmail mailbox changed"
            );
            let unread = labels.iter().any(|value| value == "UNREAD");
            let mut incoming = if exists {
                mime::Incoming {
                    mail: json!({}),
                    attachments: Vec::new(),
                }
            } else if too_large {
                let mut raw_headers = String::new();
                if let Some(headers) = message["payload"]["headers"].as_array() {
                    for h in headers {
                        if let (Some(name), Some(val)) = (h["name"].as_str(), h["value"].as_str()) {
                            raw_headers.push_str(name);
                            raw_headers.push_str(": ");
                            raw_headers.push_str(&val.replace(['\r', '\n'], " "));
                            raw_headers.push_str("\r\n");
                        }
                    }
                }
                raw_headers.push_str("\r\n");
                let mut incoming = mime::parse_headers(account, &id, raw_headers.as_bytes(), unread)?;
                if let Some(date) = message["internalDate"]
                    .as_str()
                    .and_then(|value| value.parse::<i64>().ok())
                {
                    incoming.mail["date"] = date.into();
                }
                incoming
            } else {
                let encoded = message["raw"]
                    .as_str()
                    .context("Gmail source unavailable")?;
                let raw = URL_SAFE_NO_PAD
                    .decode(encoded)
                    .or_else(|_| URL_SAFE.decode(encoded))?;
                let mut incoming = if raw.len() > mime::RAW_LIMIT {
                    match mime::parse_headers(account, &id, &raw[..raw.len().min(65536)], unread) {
                        Ok(headers_only) => headers_only,
                        Err(_) => continue,
                    }
                } else {
                    mime::parse(account, &id, &raw, unread)?
                };
                if let Some(date) = message["internalDate"]
                    .as_str()
                    .and_then(|value| value.parse::<i64>().ok())
                {
                    incoming.mail["date"] = date.into();
                }
                incoming
            };
            incoming.mail["labelIds"] = message["labelIds"].clone();
            if let Some(thread_id) = message.get("threadId") {
                incoming.mail["threadId"] = opaque(thread_id)?.into();
            }
            let store = store.clone();
            let account = account.clone();
            let cached = cached.clone();
            fresh.extend(
                tokio::task::spawn_blocking(move || {
                    store.save_provider_batch(&account, vec![(id, unread, Some(incoming))], &cached)
                })
                .await??,
            );
        }
        let Some(token) = page.get("nextPageToken") else {
            break;
        };
        let token = string(token)?;
        if token.is_empty() {
            break;
        }
        ensure!(
            token.len() <= 4096 && pages.len() < 10_000 && pages.insert(token.clone()),
            "Invalid Gmail pagination"
        );
        page_token = Some(token);
    }
    if revision_at(client, endpoint, access).await? != revision {
        if !fresh.is_empty() {
            return Ok(fresh);
        }
        anyhow::bail!("Gmail mailbox changed");
    }
    let account = account.clone();
    tokio::task::spawn_blocking(move || {
        store.finish_provider_sync(
            &account,
            &cached,
            |id| seen.contains(id),
            Some(&label_records),
        )
    })
    .await??;
    Ok(fresh)
}

pub async fn fetch_history_page(
    store: &Store,
    settings: &Settings,
    account: &Value,
    folder: &str,
    cursor: Option<&Value>,
    known_ids: &HashSet<String>,
) -> Result<crate::store::history_import::HistoryPage> {
    const HISTORY_BATCH: usize = 10;
    let access = authenticate(store, settings, account).await?;
    let http = client()?;
    let account_id = string(&account["id"])?;
    let saved_token = cursor
        .filter(|c| c["kind"] == "gmail")
        .and_then(|c| c["token"].as_str())
        .map(str::to_owned);
    let mut rejected_token = cursor
        .filter(|c| c["kind"] == "gmail")
        .and_then(|c| c["rejectedToken"].as_str())
        .map(str::to_owned);

    let list_page = |token: Option<&str>| {
        let mut url = url::Url::parse(&format!("{GMAIL}/messages")).expect("static gmail url");
        {
            let mut pairs = url.query_pairs_mut();
            pairs.append_pair("maxResults", "10");
            if folder == "sent" {
                pairs.append_pair("labelIds", "SENT");
            } else {
                pairs.append_pair("q", "in:archive");
            }
            if let Some(tok) = token {
                pairs.append_pair("pageToken", tok);
            }
        }
        read(http.get(url).bearer_auth(&access), JSON_LIMIT)
    };

    let mut from_token = saved_token;
    let page = match list_page(from_token.as_deref()).await {
        Ok(p) => p,
        Err(err) => {
            let msg = err.to_string().to_ascii_lowercase();
            let invalid_token = msg.contains("page") && msg.contains("token");
            if from_token.is_none() || from_token == rejected_token || !invalid_token {
                return Err(err);
            }
            rejected_token = from_token.take();
            list_page(None).await?
        }
    };

    let items = page["messages"]
        .as_array()
        .map(Vec::as_slice)
        .unwrap_or(&[]);
    let next_token = page["nextPageToken"]
        .as_str()
        .filter(|s| !s.is_empty())
        .map(str::to_owned);
    let mut seen_ids = HashSet::new();
    ensure!(
        items.len() <= HISTORY_BATCH
            && next_token.as_deref().is_none_or(|t| {
                from_token.as_deref() != Some(t) && rejected_token.as_deref() != Some(t)
            }),
        "Gmail history returned an invalid page."
    );

    let mut messages = Vec::new();
    let mut skipped_oversized = 0_u64;
    for entry in items {
        let id = opaque(&entry["id"]).context("Gmail history email identity is unavailable.")?;
        ensure!(seen_ids.insert(id.clone()), "Gmail history returned an invalid page.");
        if known_ids.contains(&format!("{account_id}:{id}")) {
            continue;
        }
        let message = match read(
            http.get(format!("{GMAIL}/messages/{id}?format=raw"))
                .bearer_auth(&access),
            mime::RAW_LIMIT * 4 / 3 + 65536,
        )
        .await
        {
            Ok(m) => m,
            Err(err) if err.is::<ResponseTooLarge>() => {
                skipped_oversized += 1;
                continue;
            }
            Err(err) => return Err(err),
        };
        if let Some(returned) = message.get("id") {
            ensure!(
                opaque(returned)? == id,
                "Gmail history email source or identity is unavailable."
            );
        }
        let encoded = message["raw"]
            .as_str()
            .context("Gmail history email source or identity is unavailable.")?;
        let labels = message["labelIds"]
            .as_array()
            .map(Vec::as_slice)
            .unwrap_or(&[]);
        if folder == "sent" {
            if !labels.iter().any(|l| l == "SENT") {
                continue;
            }
        } else if labels
            .iter()
            .any(|l| matches!(l.as_str(), Some("INBOX" | "DRAFT" | "SPAM" | "TRASH")))
        {
            continue;
        }
        let raw = URL_SAFE_NO_PAD
            .decode(encoded)
            .or_else(|_| URL_SAFE.decode(encoded))?;
        if raw.len() > mime::RAW_LIMIT {
            skipped_oversized += 1;
            continue;
        }
        let unread = labels.iter().any(|l| l == "UNREAD");
        let mut incoming = mime::parse(account, &id, &raw, unread)?;
        if let Some(date) = message["internalDate"]
            .as_str()
            .and_then(|v| v.parse::<i64>().ok())
        {
            incoming.mail["date"] = date.into();
        }
        incoming.mail["labelIds"] = message["labelIds"].clone();
        if let Some(thread_id) = message.get("threadId") {
            incoming.mail["threadId"] = opaque(thread_id)?.into();
        }
        let is_sent_only =
            labels.iter().any(|l| l == "SENT") && !labels.iter().any(|l| l == "INBOX");
        incoming.mail["direction"] = if is_sent_only { "sent" } else { "received" }.into();
        messages.push(incoming);
    }

    let next = next_token.map(|tok| {
        let mut obj = serde_json::Map::new();
        obj.insert("kind".into(), "gmail".into());
        obj.insert("token".into(), tok.into());
        if let Some(rej) = rejected_token {
            obj.insert("rejectedToken".into(), rej.into());
        }
        Value::Object(obj)
    });

    Ok(crate::store::history_import::HistoryPage {
        messages,
        examined: items.len() as u64,
        skipped_oversized,
        next,
    })
}

pub async fn watch(
    store: Arc<Store>,
    dispatch: Arc<Dispatch>,
    settings: Arc<Settings>,
    account: Value,
) {
    let mut history = None;
    let mut failures = 0;
    loop {
        tokio::time::sleep(Duration::from_secs((15u64 << failures).min(300))).await;
        let Ok(_attempt) = dispatch.admit() else {
            continue;
        };
        let result = async {
            let access = authenticate(&store, &settings, &account).await?;
            let revision = profile_revision(&access).await?;
            if history.as_ref() != Some(&revision) {
                let had_synced = super::had_synced(&store, &account).await;
                let fresh = sync_with_access(store.clone(), &account, &access).await?;
                super::finish_sync(
                    store.clone(),
                    &settings,
                    &dispatch,
                    &account,
                    fresh,
                    had_synced,
                )
                .await;
                let store = store.clone();
                tokio::task::spawn_blocking(move || store.record_sync_time()).await??;
                dispatch.events.changed();
                history = Some(revision);
            }
            anyhow::Ok(())
        }
        .await;
        failures = if result.is_ok() {
            0
        } else {
            (failures + 1).min(5)
        };
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};

    #[tokio::test]
    async fn gmail_search_pages_without_refetching_cached_messages() {
        let account = json!({"id":"synthetic","provider":"gmail","email":"reader@example.test"});
        let peer = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let endpoint = format!("http://{}", peer.local_addr().unwrap());
        let raw = URL_SAFE_NO_PAD
            .encode(b"From: sender@example.test\r\nSubject: Search evidence\r\n\r\nSynthetic body");
        let server = tokio::spawn(async move {
            for (path, data) in [
                (
                    "/messages?q=invoice&maxResults=100",
                    json!({"messages":[{"id":"cached"}],"nextPageToken":"next"}),
                ),
                (
                    "/messages?q=invoice&maxResults=99&pageToken=next",
                    json!({"messages":[{"id":"fresh"}]}),
                ),
                (
                    "/messages/fresh?format=raw",
                    json!({"id":"fresh","labelIds":["UNREAD","INBOX"],"raw":raw}),
                ),
            ] {
                let (connection, _) = peer.accept().await.unwrap();
                let mut stream = BufReader::new(connection);
                let mut line = String::new();
                stream.read_line(&mut line).await.unwrap();
                assert_eq!(line.trim_end(), format!("GET {path} HTTP/1.1"));
                while line != "\r\n" {
                    line.clear();
                    assert_ne!(stream.read_line(&mut line).await.unwrap(), 0);
                }
                let body = data.to_string();
                stream.write_all(format!("HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len()).as_bytes()).await.unwrap();
            }
        });
        let result = read_search(
            &Client::new(),
            &endpoint,
            &account,
            "synthetic",
            "invoice",
            &HashSet::from(["synthetic:cached".into()]),
        )
        .await
        .unwrap();
        server.await.unwrap();
        assert_eq!(result.examined, 2);
        assert!(result.complete);
        assert_eq!(result.messages.len(), 1);
        assert_eq!(result.messages[0].mail["id"], "synthetic:fresh");
        assert_eq!(result.messages[0].mail["unread"], true);
    }

    #[tokio::test]
    async fn gmail_thread_only_imports_messages_bound_to_that_thread() {
        let account = json!({"id":"synthetic","provider":"gmail","email":"reader@example.test"});
        let profile = tempfile::tempdir().unwrap();
        let store = Store::synthetic_provider_store(profile.path(), &account);
        let peer = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let endpoint = format!("http://{}", peer.local_addr().unwrap());
        let raw = URL_SAFE_NO_PAD.encode(b"From: sender@example.test\r\nTo: reader@example.test\r\nSubject: Conversation\r\n\r\nSynthetic body");
        let server = tokio::spawn(async move {
            for remote_thread in ["thread-1", "thread-2"] {
                for (path, data) in [
                    (
                        "/threads/thread-1?format=minimal",
                        json!({"messages":[{"id":"msg-1"}]}),
                    ),
                    (
                        "/messages/msg-1?format=raw",
                        json!({"id":"msg-1","threadId":remote_thread,"labelIds":["SENT"],"raw":raw,"internalDate":"1700000000000"}),
                    ),
                ] {
                    let (connection, _) = peer.accept().await.unwrap();
                    let mut stream = BufReader::new(connection);
                    let mut line = String::new();
                    stream.read_line(&mut line).await.unwrap();
                    assert_eq!(line.trim_end(), format!("GET {path} HTTP/1.1"));
                    while line != "\r\n" {
                        line.clear();
                        assert_ne!(stream.read_line(&mut line).await.unwrap(), 0);
                    }
                    let body = data.to_string();
                    stream.write_all(format!("HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len()).as_bytes()).await.unwrap();
                }
            }
        });
        let client = Client::new();
        let messages = read_thread(&client, &endpoint, &account, "synthetic", "thread-1")
            .await
            .unwrap();
        store.save_conversation(&account, messages).unwrap();
        let (_, mail) = store.conversation_source("synthetic:msg-1").unwrap();
        assert_eq!(mail["direction"], "sent");
        assert_eq!(mail["archived"], true);
        assert_eq!(mail["date"], 1_700_000_000_000_i64);
        assert_eq!(mail["reason"], "Conversation evidence");
        assert!(
            read_thread(&client, &endpoint, &account, "synthetic", "thread-1")
                .await
                .is_err()
        );
        server.await.unwrap();
    }

    #[tokio::test]
    async fn gmail_sync_reads_a_synthetic_inbox_and_persists_labels() {
        let profile = tempfile::tempdir().unwrap();
        let account = json!({"id":"synthetic","provider":"gmail","email":"reader@example.test"});
        let store = Arc::new(Store::synthetic_provider_store(profile.path(), &account));
        let peer = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let endpoint = format!("http://{}", peer.local_addr().unwrap());
        let raw = URL_SAFE_NO_PAD.encode(b"From: sender@example.test\r\nTo: reader@example.test\r\nSubject: Synthetic Gmail\r\n\r\nSynthetic body");
        let server = tokio::spawn(async move {
            for (path, data) in [
                ("/profile?fields=historyId", json!({"historyId":"17"})),
                (
                    "/labels",
                    json!({"labels":[{"id":"INBOX","name":"Inbox","type":"system"}]}),
                ),
                (
                    "/messages?labelIds=INBOX&maxResults=100",
                    json!({"messages":[{"id":"too-big"},{"id":"msg-1"}]}),
                ),
                (
                    "/messages/too-big?format=raw",
                    json!({"id":"too-big","labelIds":["INBOX"],"raw":URL_SAFE_NO_PAD.encode(vec![b'x'; mime::RAW_LIMIT + 1])}),
                ),
                (
                    "/messages/msg-1?format=raw",
                    json!({"id":"msg-1","threadId":"thread-1","labelIds":["INBOX","UNREAD"],"raw":raw}),
                ),
                ("/profile?fields=historyId", json!({"historyId":"17"})),
            ] {
                let (connection, _) = peer.accept().await.unwrap();
                let mut stream = BufReader::new(connection);
                let mut line = String::new();
                stream.read_line(&mut line).await.unwrap();
                assert_eq!(line.trim_end(), format!("GET {path} HTTP/1.1"));
                let mut authenticated = false;
                loop {
                    line.clear();
                    assert_ne!(stream.read_line(&mut line).await.unwrap(), 0);
                    if line == "\r\n" {
                        break;
                    }
                    authenticated |= line
                        .trim_end()
                        .eq_ignore_ascii_case("authorization: Bearer synthetic");
                }
                assert!(authenticated);
                let body = data.to_string();
                let response = format!(
                    "HTTP/1.1 200 OK\r\nConnection: close\r\nContent-Length: {}\r\n\r\n{body}",
                    body.len()
                );
                stream
                    .get_mut()
                    .write_all(response.as_bytes())
                    .await
                    .unwrap();
            }
        });
        let client = Client::builder()
            .no_proxy()
            .timeout(Duration::from_secs(2))
            .build()
            .unwrap();
        sync_inbox(&client, &endpoint, store.clone(), &account, "synthetic")
            .await
            .unwrap();
        server.await.unwrap();
        assert_eq!(
            store.cached_provider_mail(&account).unwrap()["msg-1"],
            "synthetic:msg-1"
        );
        assert_eq!(
            store.provider_account("synthetic").unwrap().unwrap()["hasSynced"],
            true
        );
        assert_eq!(
            store.bootstrap().unwrap().labels,
            vec![json!({"id":"INBOX","accountId":"synthetic","name":"Inbox","type":"system"})]
        );
    }

    #[test]
    fn gmail_delivery_does_not_retry_or_mark_ambiguous_failures_rejected() {
        assert!(matches!(send_outcome(StatusCode::OK), Delivery::Sent(None)));
        assert!(matches!(
            send_outcome(StatusCode::TOO_MANY_REQUESTS),
            Delivery::Rejected
        ));
        assert!(matches!(
            send_outcome(StatusCode::BAD_GATEWAY),
            Delivery::Unknown
        ));
        assert!(opaque(&json!("../other/user")).is_err());
    }
}
