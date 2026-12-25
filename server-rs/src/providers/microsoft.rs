use std::{
    collections::HashSet,
    sync::{Arc, OnceLock},
    time::Duration,
};

use anyhow::{Context, Result, ensure};
use base64::{Engine, engine::general_purpose::STANDARD};
use reqwest::{Client, Method, StatusCode};
use serde_json::{Value, json};
use url::Url;

use super::{IO, microsoft_oauth::microsoft_tenant, mime, string};
use crate::{
    app::Settings,
    mail_actions::RemoteIdentity,
    outbox::{Delivery, Dispatch},
    store::Store,
    wire_json,
};

const MICROSOFT_LOGIN_ORIGIN: &str = "https://login.microsoftonline.com";
const MICROSOFT_GRAPH_ORIGIN: &str = "https://graph.microsoft.com";
const MICROSOFT_SCOPES: &str = "offline_access openid User.Read Mail.ReadWrite Mail.Send";
const JSON_LIMIT: usize = 4 * 1024 * 1024;
const TOKEN_LIMIT: usize = 256 * 1024;
const SEND_MIME_BASE64_LIMIT: usize = 4 * 1024 * 1024;
const SEND_TIMEOUT: Duration = Duration::from_secs(60);

const INBOX_SELECT: &str = "id,conversationId,isRead,receivedDateTime,internetMessageId,from,toRecipients,ccRecipients,replyTo,subject,hasAttachments";
const SEARCH_SELECT: &str = "id,conversationId,isRead,receivedDateTime,parentFolderId,internetMessageId,from,toRecipients,ccRecipients,replyTo,subject,hasAttachments";
const IMMUTABLE_ID_PREFER: &str = "IdType=\"ImmutableId\"";

#[derive(Debug)]
struct ResponseTooLarge;

impl std::fmt::Display for ResponseTooLarge {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Microsoft Graph response exceeds its limit")
    }
}

impl std::error::Error for ResponseTooLarge {}

#[derive(Debug)]
struct GraphHttpError {
    status: StatusCode,
}

impl std::fmt::Display for GraphHttpError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Microsoft Graph request failed ({})", self.status)
    }
}

impl std::error::Error for GraphHttpError {}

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
        .context("Microsoft transport unavailable")
}

fn graph_id(value: &Value) -> Result<String> {
    let id = string(value)?;
    ensure!(
        !id.is_empty()
            && id.len() <= 512
            && !id
                .chars()
                .any(|c| c.is_ascii_control() || c.is_ascii_whitespace() || matches!(c, '/' | '?' | '#')),
        "Invalid Microsoft message identity"
    );
    Ok(id)
}

fn encode_segment(segment: &str) -> String {
    url::form_urlencoded::byte_serialize(segment.as_bytes()).collect()
}

fn is_safe_next_link(origin: &str, candidate: &str) -> bool {
    let Ok(base) = Url::parse(origin) else {
        return false;
    };
    let Ok(parsed) = Url::parse(candidate) else {
        return false;
    };
    parsed.scheme() == base.scheme()
        && parsed.host_str() == base.host_str()
        && parsed.port_or_known_default() == base.port_or_known_default()
        && parsed.path().starts_with("/v1.0/")
}

fn resolve_graph_url(origin: &str, path_or_url: &str) -> Result<String> {
    if path_or_url.starts_with("/v1.0/") {
        return Ok(format!("{origin}{path_or_url}"));
    }
    ensure!(
        is_safe_next_link(origin, path_or_url),
        "Refusing to follow an unexpected Microsoft Graph URL"
    );
    Ok(path_or_url.to_owned())
}

fn graph_received_ms(value: &Value) -> Option<i64> {
    let raw = value.as_str()?;
    raw.parse::<jiff::Timestamp>()
        .ok()
        .map(|ts| ts.as_millisecond())
}

async fn read_bounded(mut response: reqwest::Response, limit: usize) -> Result<Vec<u8>> {
    let status = response.status();
    if !status.is_success() {
        return Err(GraphHttpError { status }.into());
    }
    if matches!(status, StatusCode::NO_CONTENT | StatusCode::ACCEPTED) {
        return Ok(Vec::new());
    }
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
    Ok(body)
}

async fn refresh_token_at(
    http: &Client,
    login_origin: &str,
    client_id: &str,
    client_secret: Option<&str>,
    tenant_id: &str,
    refresh_token: &str,
) -> Result<(String, Option<String>, i64)> {
    let mut form: Vec<(&str, &str)> = vec![
        ("client_id", client_id),
        ("grant_type", "refresh_token"),
        ("refresh_token", refresh_token),
        ("scope", MICROSOFT_SCOPES),
    ];
    if let Some(secret) = client_secret.filter(|s| !s.is_empty()) {
        form.push(("client_secret", secret));
    }
    let response = http
        .post(format!(
            "{login_origin}/{}/oauth2/v2.0/token",
            encode_segment(tenant_id)
        ))
        .form(&form)
        .send()
        .await?;
    let bytes = read_bounded(response, TOKEN_LIMIT).await?;
    let data = wire_json::decode(&bytes)?;
    let access_token = string(&data["access_token"])?;
    ensure!(!access_token.is_empty(), "Microsoft did not return an access token");
    let new_refresh = data
        .get("refresh_token")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .map(str::to_owned);
    let expires_in = data["expires_in"].as_i64().unwrap_or(3600).max(60);
    let expires_at = jiff::Timestamp::now().as_millisecond() + expires_in * 1000;
    Ok((access_token, new_refresh, expires_at))
}

pub(crate) async fn authenticate(
    store: &Store,
    settings: &Settings,
    account: &Value,
    force_refresh: bool,
) -> Result<String> {
    authenticate_at(client()?, MICROSOFT_LOGIN_ORIGIN, store, settings, account, force_refresh)
        .await
}

async fn authenticate_at(
    http: &Client,
    login_origin: &str,
    store: &Store,
    settings: &Settings,
    account: &Value,
    force_refresh: bool,
) -> Result<String> {
    let account_id = string(&account["id"])?;
    let current = store
        .provider_account(&account_id)?
        .filter(|latest| latest["provider"] == "microsoft")
        .unwrap_or_else(|| account.clone());
    let now_ms = jiff::Timestamp::now().as_millisecond();
    if !force_refresh
        && let Some(token) = current["credentials"]["accessToken"]
            .as_str()
            .filter(|s| !s.is_empty())
        && current["credentials"]["accessTokenExpiresAt"]
            .as_i64()
            .is_some_and(|exp| exp > now_ms + 60_000)
    {
        return Ok(token.to_owned());
    }
    let (client_id, client_secret, configured_tenant) = settings
        .microsoft_credentials(&store.provider_config()?)
        .context("Microsoft client is not configured")?;
    let refresh = string(&current["credentials"]["refreshToken"])?;
    ensure!(!refresh.is_empty(), "Missing Microsoft refresh token");
    let tenant_raw = current["credentials"]["tenantId"]
        .as_str()
        .filter(|s| !s.is_empty())
        .or(configured_tenant.as_deref());
    let tenant_id = microsoft_tenant(tenant_raw)?;
    let (access, new_refresh, expires_at) = refresh_token_at(
        http,
        login_origin,
        &client_id,
        client_secret.as_deref(),
        &tenant_id,
        &refresh,
    )
    .await?;
    let _ = store.update_microsoft_tokens(&current, &access, new_refresh.as_deref(), expires_at);
    Ok(access)
}

async fn graph_bytes(
    http: &Client,
    origin: &str,
    access: &str,
    method: Method,
    path_or_url: &str,
    headers: &[(&str, &str)],
    body: Option<Vec<u8>>,
    limit: usize,
    timeout: Duration,
) -> Result<Vec<u8>> {
    let url = resolve_graph_url(origin, path_or_url)?;
    let mut req = http
        .request(method, url)
        .bearer_auth(access)
        .header("Prefer", IMMUTABLE_ID_PREFER)
        .timeout(timeout);
    for (k, v) in headers {
        req = req.header(*k, *v);
    }
    if let Some(body) = body {
        req = req.body(body);
    }
    let response = req.send().await?;
    read_bounded(response, limit).await
}

async fn graph_json(
    http: &Client,
    origin: &str,
    access: &str,
    method: Method,
    path_or_url: &str,
    headers: &[(&str, &str)],
    body: Option<Vec<u8>>,
) -> Result<Value> {
    let mut all_headers = vec![("Accept", "application/json")];
    all_headers.extend_from_slice(headers);
    let bytes = graph_bytes(
        http,
        origin,
        access,
        method,
        path_or_url,
        &all_headers,
        body,
        JSON_LIMIT,
        IO,
    )
    .await?;
    if bytes.is_empty() {
        return Ok(Value::Null);
    }
    Ok(wire_json::decode(&bytes)?)
}

fn is_unauthorized(err: &anyhow::Error) -> bool {
    err.downcast_ref::<GraphHttpError>()
        .is_some_and(|e| e.status == StatusCode::UNAUTHORIZED)
}

async fn with_auth_retry<T, F, Fut>(
    store: &Store,
    settings: &Settings,
    account: &Value,
    op: F,
) -> Result<T>
where
    F: Fn(String) -> Fut,
    Fut: std::future::Future<Output = Result<T>>,
{
    let access = authenticate(store, settings, account, false).await?;
    match op(access).await {
        Err(err) if is_unauthorized(&err) => {
            let refreshed = authenticate(store, settings, account, true).await?;
            op(refreshed).await
        }
        other => other,
    }
}

pub async fn update(
    store: &Store,
    settings: &Settings,
    account: &Value,
    mail: &Value,
    action: &str,
) -> Result<RemoteIdentity> {
    ensure!(
        mail["accountId"] == account["id"],
        "Microsoft account changed"
    );
    let remote = graph_id(&mail["remoteId"])?;
    let http = client()?;
    with_auth_retry(store, settings, account, |access| {
        let remote = remote.clone();
        async move { update_at(http, MICROSOFT_GRAPH_ORIGIN, &access, &remote, action).await }
    })
    .await
}

async fn update_at(
    http: &Client,
    origin: &str,
    access: &str,
    remote: &str,
    action: &str,
) -> Result<RemoteIdentity> {
    let encoded = encode_segment(remote);
    match action {
        "read" | "unread" => {
            let body = serde_json::to_vec(&json!({ "isRead": action == "read" }))?;
            graph_bytes(
                http,
                origin,
                access,
                Method::PATCH,
                &format!("/v1.0/me/messages/{encoded}"),
                &[("Content-Type", "application/json")],
                Some(body),
                JSON_LIMIT,
                IO,
            )
            .await?;
            Ok(RemoteIdentity::default())
        }
        "archive" | "inbox" | "trash" => {
            let destination = match action {
                "archive" => "archive",
                "inbox" => "inbox",
                _ => "deleteditems",
            };
            let body = serde_json::to_vec(&json!({ "destinationId": destination }))?;
            let moved = graph_json(
                http,
                origin,
                access,
                Method::POST,
                &format!("/v1.0/me/messages/{encoded}/move"),
                &[("Content-Type", "application/json")],
                Some(body),
            )
            .await?;
            let next_id = moved["id"]
                .as_str()
                .filter(|id| !id.is_empty() && *id != remote && action != "trash")
                .map(|id| wire_json::literal(id).into());
            Ok(RemoteIdentity {
                remote_id: next_id,
                mailbox: None,
            })
        }
        _ => anyhow::bail!("Unsupported Microsoft action"),
    }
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
    let encoded = STANDARD.encode(&raw);
    if encoded.len() > SEND_MIME_BASE64_LIMIT {
        return Delivery::Rejected;
    }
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
    let Ok(http) = client() else {
        return Delivery::Rejected;
    };
    let Ok(mut access) = authenticate(store, settings, account, false).await else {
        return Delivery::Rejected;
    };
    for attempt in 0..2 {
        match send_mime_at(http, MICROSOFT_GRAPH_ORIGIN, &access, &encoded).await {
            Ok(StatusCode::UNAUTHORIZED) if attempt == 0 => {
                let Ok(refreshed) = authenticate(store, settings, account, true).await else {
                    return Delivery::Rejected;
                };
                access = refreshed;
            }
            Ok(status) => return send_outcome(status),
            Err(_) => return Delivery::Unknown,
        }
    }
    Delivery::Rejected
}

async fn send_mime_at(
    http: &Client,
    origin: &str,
    access: &str,
    base64_mime: &str,
) -> Result<StatusCode> {
    let url = resolve_graph_url(origin, "/v1.0/me/sendMail")?;
    let response = http
        .post(url)
        .bearer_auth(access)
        .header("Content-Type", "text/plain")
        .timeout(SEND_TIMEOUT)
        .body(base64_mime.to_owned())
        .send()
        .await?;
    Ok(response.status())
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
    let http = client()?;
    with_auth_retry(&store, settings, account, |access| {
        let store = store.clone();
        let account = account.clone();
        async move { sync_inbox_at(http, MICROSOFT_GRAPH_ORIGIN, store, &account, &access).await }
    })
    .await
}

async fn sync_inbox_at(
    http: &Client,
    origin: &str,
    store: Arc<Store>,
    account: &Value,
    access: &str,
) -> Result<Vec<String>> {
    let cached = Arc::new(
        tokio::task::spawn_blocking({
            let store = store.clone();
            let account = account.clone();
            move || store.cached_provider_mail(&account)
        })
        .await??,
    );
    let mut seen = HashSet::new();
    let mut fresh = Vec::new();
    let mut pages = HashSet::new();
    let mut next_url = Some(format!(
        "/v1.0/me/mailFolders/inbox/messages?$select={INBOX_SELECT}&$top=100&$orderby=receivedDateTime%20desc"
    ));

    while let Some(url) = next_url.take() {
        ensure!(
            pages.len() < 10_000 && pages.insert(url.clone()),
            "Invalid Microsoft pagination"
        );
        let page = graph_json(http, origin, access, Method::GET, &url, &[], None).await?;
        ensure!(
            page.get("value").is_none_or(Value::is_array),
            "Invalid Microsoft listing"
        );
        for item in page["value"].as_array().into_iter().flatten() {
            let id = graph_id(&item["id"])?;
            if !seen.insert(id.clone()) {
                continue;
            }
            let unread = item["isRead"].as_bool() != Some(true);
            let exists = cached.contains_key(&id);
            let mut incoming = if exists {
                mime::Incoming {
                    mail: json!({}),
                    attachments: Vec::new(),
                }
            } else {
                let raw = match graph_bytes(
                    http,
                    origin,
                    access,
                    Method::GET,
                    &format!("/v1.0/me/messages/{}/$value", encode_segment(&id)),
                    &[],
                    None,
                    mime::RAW_LIMIT,
                    IO,
                )
                .await
                {
                    Ok(bytes) => bytes,
                    Err(err) if err.is::<ResponseTooLarge>() => continue,
                    Err(err) => return Err(err),
                };
                let mut parsed = mime::parse(account, &id, &raw, unread)?;
                if let Some(date) = graph_received_ms(&item["receivedDateTime"]) {
                    parsed.mail["date"] = date.into();
                }
                parsed
            };
            incoming.mail["labelIds"] = json!(["INBOX"]);
            if let Some(conv) = item["conversationId"].as_str().filter(|s| !s.is_empty()) {
                incoming.mail["threadId"] = wire_json::literal(conv).into();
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
        if let Some(link) = page["@odata.nextLink"].as_str().filter(|s| !s.is_empty()) {
            ensure!(
                is_safe_next_link(origin, link),
                "Invalid Microsoft pagination"
            );
            next_url = Some(link.to_owned());
        }
    }

    let account = account.clone();
    tokio::task::spawn_blocking(move || {
        store.finish_provider_sync(&account, &cached, |id| seen.contains(id), None)
    })
    .await??;
    Ok(fresh)
}

async fn inbox_signature_at(http: &Client, origin: &str, access: &str) -> Result<String> {
    let folder = graph_json(
        http,
        origin,
        access,
        Method::GET,
        "/v1.0/me/mailFolders/inbox?$select=totalItemCount,unreadItemCount",
        &[],
        None,
    )
    .await?;
    let latest = graph_json(
        http,
        origin,
        access,
        Method::GET,
        "/v1.0/me/mailFolders/inbox/messages?$select=id,isRead,receivedDateTime&$top=1&$orderby=receivedDateTime%20desc",
        &[],
        None,
    )
    .await?;
    let total = folder["totalItemCount"].as_i64().unwrap_or(-1);
    let unread = folder["unreadItemCount"].as_i64().unwrap_or(-1);
    let head = latest["value"]
        .as_array()
        .and_then(|v| v.first())
        .map(|item| {
            format!(
                "{}:{}:{}",
                item["id"].as_str().unwrap_or(""),
                item["isRead"].as_bool().unwrap_or(false),
                item["receivedDateTime"].as_str().unwrap_or("")
            )
        })
        .unwrap_or_default();
    Ok(format!("{total}:{unread}:{head}"))
}

pub async fn watch(
    store: Arc<Store>,
    dispatch: Arc<Dispatch>,
    settings: Arc<Settings>,
    account: Value,
) {
    let mut last_signature = None::<String>;
    let mut failures = 0u32;
    loop {
        tokio::time::sleep(Duration::from_secs((15u64 << failures).min(300))).await;
        let Ok(_attempt) = dispatch.admit() else {
            continue;
        };
        let result = async {
            let http = client()?;
            let signature = with_auth_retry(&store, &settings, &account, |access| async move {
                inbox_signature_at(http, MICROSOFT_GRAPH_ORIGIN, &access).await
            })
            .await?;
            if last_signature.as_ref() != Some(&signature) {
                let had_synced = super::had_synced(&store, &account).await;
                let fresh = sync(store.clone(), &settings, &account).await?;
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
                last_signature = Some(signature);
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

pub async fn sent(
    store: &Store,
    settings: &Settings,
    account: &Value,
    bound: usize,
) -> Result<(Vec<mime::Incoming>, bool)> {
    let http = client()?;
    with_auth_retry(store, settings, account, |access| {
        let account = account.clone();
        async move { read_sent_at(http, MICROSOFT_GRAPH_ORIGIN, &account, &access, bound).await }
    })
    .await
}

async fn read_sent_at(
    http: &Client,
    origin: &str,
    account: &Value,
    access: &str,
    bound: usize,
) -> Result<(Vec<mime::Incoming>, bool)> {
    ensure!((1..=100).contains(&bound), "Invalid Sent bound");
    let mut messages = Vec::new();
    let mut ids = HashSet::new();
    let mut pages = HashSet::new();
    let mut next_url = Some(format!(
        "/v1.0/me/mailFolders/sentitems/messages?$select={INBOX_SELECT}&$top={}&$orderby=receivedDateTime%20desc",
        bound.min(50)
    ));
    let mut truncated = false;

    while let Some(url) = next_url.take() {
        ensure!(
            pages.len() < 100 && pages.insert(url.clone()),
            "Sent listing exceeded its retrieval bound"
        );
        let page = graph_json(http, origin, access, Method::GET, &url, &[], None).await?;
        let items = page
            .get("value")
            .map(|v| v.as_array().context("Invalid Microsoft message listing"))
            .transpose()?
            .map(Vec::as_slice)
            .unwrap_or(&[]);
        for (index, item) in items.iter().enumerate() {
            let id = graph_id(&item["id"])?;
            ensure!(ids.insert(id.clone()), "Duplicate Microsoft message");
            let raw = match graph_bytes(
                http,
                origin,
                access,
                Method::GET,
                &format!("/v1.0/me/messages/{}/$value", encode_segment(&id)),
                &[],
                None,
                mime::RAW_LIMIT,
                IO,
            )
            .await
            {
                Ok(bytes) => bytes,
                Err(err) if err.is::<ResponseTooLarge>() => continue,
                Err(err) => return Err(err),
            };
            let mut parsed = mime::parse(account, &id, &raw, false)?;
            if let Some(date) = graph_received_ms(&item["receivedDateTime"]) {
                parsed.mail["date"] = date.into();
            }
            if let Some(conv) = item["conversationId"].as_str().filter(|s| !s.is_empty()) {
                parsed.mail["threadId"] = wire_json::literal(conv).into();
            }
            parsed.mail["labelIds"] = json!(["SENT"]);
            parsed.mail["direction"] = "sent".into();
            messages.push(parsed);
            if messages.len() >= bound {
                truncated = index + 1 < items.len()
                    || page["@odata.nextLink"]
                        .as_str()
                        .is_some_and(|s| !s.is_empty());
                return Ok((messages, truncated));
            }
        }
        if let Some(link) = page["@odata.nextLink"].as_str().filter(|s| !s.is_empty()) {
            ensure!(
                is_safe_next_link(origin, link),
                "Sent listing exceeded its retrieval bound"
            );
            next_url = Some(link.to_owned());
        }
    }
    Ok((messages, truncated))
}

pub async fn recover_content(
    store: &Store,
    settings: &Settings,
    account: &Value,
    mail: &Value,
) -> Result<mime::Incoming> {
    let id = graph_id(&mail["remoteId"])?;
    let unread = mail["unread"] == true;
    let http = client()?;
    with_auth_retry(store, settings, account, |access| {
        let id = id.clone();
        let account = account.clone();
        async move {
            let raw = graph_bytes(
                http,
                MICROSOFT_GRAPH_ORIGIN,
                &access,
                Method::GET,
                &format!("/v1.0/me/messages/{}/$value", encode_segment(&id)),
                &[],
                None,
                mime::RAW_LIMIT,
                IO,
            )
            .await?;
            mime::parse(&account, &id, &raw, unread)
        }
    })
    .await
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
    let id = graph_id(&mail["remoteId"])?;
    let http = client()?;
    with_auth_retry(store, settings, account, |access| {
        let id = id.clone();
        let file = file.clone();
        async move {
            let encoded = encode_segment(&id);
            let ambiguous = || {
                Rejected(
                    StatusCode::BAD_REQUEST,
                    "Attachment part identity is ambiguous. Sync before downloading.",
                )
            };
            let mut exact = None;
            let mut by_metadata = None;
            let mut metadata_ambiguous = false;
            let mut next_path = Some(format!(
                "/v1.0/me/messages/{encoded}/attachments?$select=id,name,contentType,size,isInline"
            ));
            let mut pages = 0usize;
            while let Some(path) = next_path.take() {
                pages += 1;
                ensure!(pages <= 20, ambiguous());
                let list = graph_json(
                    http,
                    MICROSOFT_GRAPH_ORIGIN,
                    &access,
                    Method::GET,
                    &path,
                    &[],
                    None,
                )
                .await?;
                for att in list["value"].as_array().into_iter().flatten() {
                    if att["isInline"] == true {
                        continue;
                    }
                    let att_id = &att["id"];
                    if !att_id.is_null()
                        && att["name"]
                            .as_str()
                            .is_some_and(|name| file["filename"] == provider_filename(name))
                        && (file["size"].is_null() || att["size"] == file["size"])
                    {
                        if !file["remotePart"].is_null() && file["remotePart"] == *att_id {
                            ensure!(exact.replace(att_id.clone()).is_none(), ambiguous());
                        }
                        if by_metadata.replace(att_id.clone()).is_some() {
                            metadata_ambiguous = true;
                        }
                    }
                }
                if let Some(link) = list["@odata.nextLink"].as_str()
                    && !link.is_empty()
                {
                    ensure!(
                        is_safe_next_link(MICROSOFT_GRAPH_ORIGIN, link),
                        "Invalid Microsoft pagination link"
                    );
                    next_path = Some(link.to_string());
                }
            }
            let selected = match exact {
                Some(id) => Some(id),
                None if !metadata_ambiguous => by_metadata,
                None => None,
            };
            let att_id = graph_id(&selected.ok_or_else(ambiguous)?)?;
            let bytes = graph_bytes(
                http,
                MICROSOFT_GRAPH_ORIGIN,
                &access,
                Method::GET,
                &format!(
                    "/v1.0/me/messages/{encoded}/attachments/{}/$value",
                    encode_segment(&att_id)
                ),
                &[],
                None,
                MAX,
                IO,
            )
            .await?;
            ensure!(
                bytes.len() <= MAX,
                Rejected(StatusCode::BAD_REQUEST, "Attachment byte limit exceeded.")
            );
            Ok(bytes)
        }
    })
    .await
}

pub async fn search(
    store: &Store,
    settings: &Settings,
    account: &Value,
    query: &str,
    cached: &HashSet<String>,
) -> Result<crate::provider_search::Found> {
    let http = client()?;
    with_auth_retry(store, settings, account, |access| {
        let account = account.clone();
        let query = query.to_owned();
        let cached = cached.clone();
        async move {
            read_search_at(http, MICROSOFT_GRAPH_ORIGIN, &account, &access, &query, &cached).await
        }
    })
    .await
}

async fn read_search_at(
    http: &Client,
    origin: &str,
    account: &Value,
    access: &str,
    search_kql: &str,
    cached: &HashSet<String>,
) -> Result<crate::provider_search::Found> {
    use crate::provider_search::{Found, LIMIT};
    let account_id = string(&account["id"])?;
    let inbox_id = graph_json(
        http,
        origin,
        access,
        Method::GET,
        "/v1.0/me/mailFolders/inbox?$select=id",
        &[],
        None,
    )
    .await
    .ok()
    .and_then(|v| v["id"].as_str().map(str::to_owned));
    let sent_id = graph_json(
        http,
        origin,
        access,
        Method::GET,
        "/v1.0/me/mailFolders/sentitems?$select=id",
        &[],
        None,
    )
    .await
    .ok()
    .and_then(|v| v["id"].as_str().map(str::to_owned));

    let query_part = if search_kql.is_empty() {
        "$orderby=receivedDateTime%20desc".to_owned()
    } else {
        format!("$search={}", encode_segment(search_kql))
    };
    let mut next_url = Some(format!(
        "/v1.0/me/messages?{query_part}&$select={SEARCH_SELECT}&$top={}",
        LIMIT.min(50)
    ));
    let mut items = Vec::new();
    let mut seen = HashSet::new();
    let mut pages = HashSet::new();
    let mut complete = true;

    while let Some(url) = next_url.take() {
        ensure!(
            pages.len() < LIMIT && pages.insert(url.clone()),
            "Microsoft search exceeded its retrieval bound."
        );
        let page = graph_json(
            http,
            origin,
            access,
            Method::GET,
            &url,
            &[("ConsistencyLevel", "eventual")],
            None,
        )
        .await?;
        for item in page["value"].as_array().into_iter().flatten() {
            let id = graph_id(&item["id"])?;
            ensure!(
                seen.insert(id),
                "Microsoft search returned an unavailable email identity."
            );
            items.push(item.clone());
            if items.len() >= LIMIT {
                break;
            }
        }
        let has_next = page["@odata.nextLink"]
            .as_str()
            .filter(|s| !s.is_empty());
        if items.len() >= LIMIT {
            complete = has_next.is_none();
            break;
        }
        if let Some(link) = has_next {
            ensure!(
                is_safe_next_link(origin, link),
                "Microsoft search exceeded its retrieval bound."
            );
            next_url = Some(link.to_owned());
        }
    }

    let mut messages = Vec::new();
    for item in &items {
        let id = graph_id(&item["id"])?;
        if cached.contains(&format!("{account_id}:{id}")) {
            continue;
        }
        let parent = item["parentFolderId"].as_str();
        let in_inbox = inbox_id.as_deref().is_some() && parent == inbox_id.as_deref();
        let in_sent = sent_id.as_deref().is_some() && parent == sent_id.as_deref();
        let mut labels = Vec::new();
        if in_inbox {
            labels.push("INBOX");
        }
        if in_sent {
            labels.push("SENT");
        }
        let raw = match graph_bytes(
            http,
            origin,
            access,
            Method::GET,
            &format!("/v1.0/me/messages/{}/$value", encode_segment(&id)),
            &[],
            None,
            mime::RAW_LIMIT,
            IO,
        )
        .await
        {
            Ok(bytes) => bytes,
            Err(err) if err.is::<ResponseTooLarge>() => continue,
            Err(err) => return Err(err),
        };
        let unread = item["isRead"].as_bool() != Some(true);
        let mut parsed = mime::parse(account, &id, &raw, unread)?;
        if let Some(date) = graph_received_ms(&item["receivedDateTime"]) {
            parsed.mail["date"] = date.into();
        }
        if let Some(conv) = item["conversationId"].as_str().filter(|s| !s.is_empty()) {
            parsed.mail["threadId"] = wire_json::literal(conv).into();
        }
        parsed.mail["labelIds"] = json!(labels);
        parsed.mail["direction"] = if in_sent && !in_inbox {
            "sent"
        } else {
            "received"
        }
        .into();
        messages.push(parsed);
    }

    Ok(Found {
        messages,
        examined: items.len(),
        complete,
        mailboxes: None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};

    async fn serve_sequence(
        responses: Vec<(&'static str, &'static str, &'static str, Vec<u8>)>,
    ) -> (String, tokio::task::JoinHandle<Vec<String>>) {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let origin = format!("http://{}", listener.local_addr().unwrap());
        let handle = tokio::spawn(async move {
            let mut paths = Vec::new();
            for (expected_method, status, content_type, body) in responses {
                let (mut socket, _) = listener.accept().await.unwrap();
                let mut reader = BufReader::new(&mut socket);
                let mut req_line = String::new();
                reader.read_line(&mut req_line).await.unwrap();
                let parts: Vec<_> = req_line.split_whitespace().collect();
                assert_eq!(parts.first().copied(), Some(expected_method));
                paths.push(parts.get(1).copied().unwrap_or("").to_owned());
                let mut content_length = 0usize;
                loop {
                    let mut line = String::new();
                    reader.read_line(&mut line).await.unwrap();
                    if line == "\r\n" || line.is_empty() {
                        break;
                    }
                    if let Some((k, v)) = line.split_once(':')
                        && k.eq_ignore_ascii_case("content-length")
                    {
                        content_length = v.trim().parse().unwrap_or(0);
                    }
                }
                if content_length > 0 {
                    let mut discard = vec![0u8; content_length];
                    tokio::io::AsyncReadExt::read_exact(&mut reader, &mut discard)
                        .await
                        .unwrap();
                }
                let header = format!(
                    "HTTP/1.1 {status}\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    body.len()
                );
                socket.write_all(header.as_bytes()).await.unwrap();
                socket.write_all(&body).await.unwrap();
            }
            paths
        });
        (origin, handle)
    }

    #[test]
    fn next_link_validation_blocks_foreign_origins() {
        assert!(is_safe_next_link(
            "https://graph.microsoft.com",
            "https://graph.microsoft.com/v1.0/me/mailFolders/inbox/messages?$skip=100"
        ));
        assert!(!is_safe_next_link(
            "https://graph.microsoft.com",
            "https://evil.example/v1.0/me/messages"
        ));
        assert!(!is_safe_next_link(
            "https://graph.microsoft.com",
            "https://graph.microsoft.com/beta/me/messages"
        ));
    }

    #[tokio::test]
    async fn microsoft_sync_fetches_inbox_and_persists_messages() {
        let dir = tempfile::tempdir().unwrap();
        let store = Arc::new(Store::open_test(dir.path(), &[7u8; 32]).unwrap());
        let account = store
            .connect_microsoft(
                None,
                "user@example.test",
                Some("oid-1"),
                "access-1",
                Some("refresh-1"),
                jiff::Timestamp::now().as_millisecond() + 3_600_000,
                "common",
            )
            .unwrap()
            .unwrap();
        let raw_mime = b"From: sender@example.test\r\nTo: user@example.test\r\nSubject: Hello Outlook\r\nMessage-ID: <ms-1@example.test>\r\n\r\nSynthetic Microsoft body".to_vec();
        let page = serde_json::to_vec(&json!({
            "value": [{
                "id": "AAMkMSG1",
                "conversationId": "AAQkCONV1",
                "isRead": false,
                "receivedDateTime": "2026-12-10T10:00:00Z"
            }]
        }))
        .unwrap();
        let (origin, server) = serve_sequence(vec![
            ("GET", "200 OK", "application/json", page),
            ("GET", "200 OK", "text/plain", raw_mime),
        ])
        .await;
        let http = Client::builder().build().unwrap();
        let fresh = sync_inbox_at(&http, &origin, store.clone(), &account, "access-1")
            .await
            .unwrap();
        let paths = server.await.unwrap();
        assert_eq!(fresh.len(), 1);
        assert!(paths[0].starts_with("/v1.0/me/mailFolders/inbox/messages?"));
        assert_eq!(paths[1], "/v1.0/me/messages/AAMkMSG1/$value");
        let cached = store.cached_provider_mail(&account).unwrap();
        assert!(cached.contains_key("AAMkMSG1"));
    }

    #[tokio::test]
    async fn microsoft_update_returns_moved_remote_id() {
        let (origin, server) = serve_sequence(vec![
            ("PATCH", "200 OK", "application/json", b"{}".to_vec()),
            (
                "POST",
                "201 Created",
                "application/json",
                serde_json::to_vec(&json!({ "id": "AAMkMOVED2" })).unwrap(),
            ),
        ])
        .await;
        let http = Client::builder().build().unwrap();
        let read_res = update_at(&http, &origin, "access-1", "AAMkMSG1", "read")
            .await
            .unwrap();
        assert!(read_res.remote_id.is_none());
        let archive_res = update_at(&http, &origin, "access-1", "AAMkMSG1", "archive")
            .await
            .unwrap();
        assert_eq!(archive_res.remote_id, Some(json!("AAMkMOVED2")));
        let paths = server.await.unwrap();
        assert_eq!(paths[0], "/v1.0/me/messages/AAMkMSG1");
        assert_eq!(paths[1], "/v1.0/me/messages/AAMkMSG1/move");
    }

    #[tokio::test]
    async fn microsoft_send_posts_base64_mime() {
        let (origin, server) = serve_sequence(vec![(
            "POST",
            "202 Accepted",
            "text/plain",
            Vec::new(),
        )])
        .await;
        let http = Client::builder().build().unwrap();
        let status = send_mime_at(&http, &origin, "access-1", "RnJvbTogdGVzdA==")
            .await
            .unwrap();
        assert!(matches!(send_outcome(status), Delivery::Sent(None)));
        let paths = server.await.unwrap();
        assert_eq!(paths[0], "/v1.0/me/sendMail");
    }

    #[tokio::test]
    async fn microsoft_token_refresh_persists_rotated_tokens_without_breaking_same_account() {
        let dir = tempfile::tempdir().unwrap();
        let store = Arc::new(Store::open_test(dir.path(), &[9u8; 32]).unwrap());
        let account = store
            .connect_microsoft(
                None,
                "user@example.test",
                Some("oid-1"),
                "expired-access",
                Some("refresh-old"),
                0,
                "common",
            )
            .unwrap()
            .unwrap();
        let token_body = serde_json::to_vec(&json!({
            "access_token": "fresh-access",
            "refresh_token": "refresh-rotated",
            "expires_in": 3600
        }))
        .unwrap();
        let (origin, server) = serve_sequence(vec![(
            "POST",
            "200 OK",
            "application/json",
            token_body,
        )])
        .await;
        let http = Client::builder().build().unwrap();
        let (access, new_refresh, expires_at) = refresh_token_at(
            &http,
            &origin,
            "client-id",
            Some("client-secret"),
            "common",
            "refresh-old",
        )
        .await
        .unwrap();
        assert_eq!(access, "fresh-access");
        assert_eq!(new_refresh.as_deref(), Some("refresh-rotated"));
        store
            .update_microsoft_tokens(&account, &access, new_refresh.as_deref(), expires_at)
            .unwrap();
        let updated = store
            .provider_account(account["id"].as_str().unwrap())
            .unwrap()
            .unwrap();
        assert_eq!(updated["credentials"]["accessToken"], "fresh-access");
        assert_eq!(updated["credentials"]["refreshToken"], "refresh-rotated");
        assert!(super::super::same_account(&updated, &account));
        let paths = server.await.unwrap();
        assert_eq!(paths[0], "/common/oauth2/v2.0/token");
    }

    #[tokio::test]
    async fn microsoft_sent_and_search_parse_messages_with_labels() {
        let account = json!({
            "id": "ms-1",
            "provider": "microsoft",
            "email": "user@example.test"
        });
        let raw_mime = b"From: user@example.test\r\nTo: peer@example.test\r\nSubject: Sent check\r\nMessage-ID: <ms-sent@example.test>\r\n\r\nSent body".to_vec();
        let sent_page = serde_json::to_vec(&json!({
            "value": [{
                "id": "AAMkSENT1",
                "conversationId": "AAQkCONV9",
                "isRead": true,
                "receivedDateTime": "2026-12-10T11:00:00Z"
            }]
        }))
        .unwrap();
        let (origin, server) = serve_sequence(vec![
            ("GET", "200 OK", "application/json", sent_page),
            ("GET", "200 OK", "text/plain", raw_mime.clone()),
            (
                "GET",
                "200 OK",
                "application/json",
                serde_json::to_vec(&json!({ "id": "folder-inbox" })).unwrap(),
            ),
            (
                "GET",
                "200 OK",
                "application/json",
                serde_json::to_vec(&json!({ "id": "folder-sent" })).unwrap(),
            ),
            (
                "GET",
                "200 OK",
                "application/json",
                serde_json::to_vec(&json!({
                    "value": [{
                        "id": "AAMkSEARCH1",
                        "conversationId": "AAQkCONV9",
                        "isRead": false,
                        "parentFolderId": "folder-inbox",
                        "receivedDateTime": "2026-12-10T12:00:00Z"
                    }]
                }))
                .unwrap(),
            ),
            ("GET", "200 OK", "text/plain", raw_mime),
        ])
        .await;
        let http = Client::builder().build().unwrap();
        let (sent_msgs, truncated) = read_sent_at(&http, &origin, &account, "access-1", 10)
            .await
            .unwrap();
        assert!(!truncated);
        assert_eq!(sent_msgs.len(), 1);
        assert_eq!(sent_msgs[0].mail["direction"], "sent");
        assert_eq!(sent_msgs[0].mail["labelIds"], json!(["SENT"]));

        let found = read_search_at(
            &http,
            &origin,
            &account,
            "access-1",
            "\"subject:\\\"Sent\\\"\"",
            &HashSet::new(),
        )
        .await
        .unwrap();
        assert!(found.complete);
        assert_eq!(found.examined, 1);
        assert_eq!(found.messages.len(), 1);
        assert_eq!(found.messages[0].mail["labelIds"], json!(["INBOX"]));
        assert_eq!(found.messages[0].mail["direction"], "received");
        let _ = server.await.unwrap();
    }
}
