use std::sync::LazyLock;
use std::time::Duration;

use laravel::{
    axum::{body::to_bytes, extract::Request},
    container::Inject,
    http::{Response, StatusCode, middleware::LimitBody},
    routing::{Params, Router},
};
use serde_json::Value;
use serde_json::json;
use sha2::{Digest, Sha256};
use tokio::sync::Semaphore;

use crate::{
    app::Settings,
    http::handlers::{error, json_body, unreadable_store},
    outbox::Dispatch,
    providers::{gmail, imap, is_imap, microsoft},
    store::Store,
    wire_json,
    workspace_edits::Rejected,
};

pub(crate) const MAX: usize = 25 * 1024 * 1024;
static BYTE_WORK: Semaphore = Semaphore::const_new(1);

pub(crate) fn provider_filename(value: &str) -> String {
    wire_json::from_units(
        value
            .replace(
                |c: char| c.is_ascii_control() || matches!(c, '/' | '\\'),
                "_",
            )
            .encode_utf16()
            .take(255),
    )
}

fn valid_metadata(filename: &str, media_type: &str) -> bool {
    static MEDIA: LazyLock<regex::Regex> = LazyLock::new(|| {
        regex::Regex::new(r"^[A-Za-z0-9_!#$&^.+-]+/[A-Za-z0-9_!#$&^.+-]+$").unwrap()
    });
    (1..=255).contains(&wire_json::units(filename).count())
        && !matches!(filename, "." | "..")
        && !filename
            .chars()
            .any(|c| c <= '\u{1f}' || matches!(c, '\u{7f}' | '/' | '\\' | ':'))
        && media_type.len() <= 127
        && MEDIA.is_match(media_type)
}

pub fn routes(router: &mut Router) {
    router.post(
        "/api/messages/{id}/attachments/{attachment_id}/download",
        download,
    );
    router
        .post("/api/accounts/{account_id}/attachments", upload)
        .middleware(LimitBody::none());
}

async fn download(
    store: Inject<Store>,
    dispatch: Inject<Dispatch>,
    settings: Inject<Settings>,
    Params((id, attachment_id)): Params<(String, String)>,
) -> Response {
    let bad = |message| error(StatusCode::BAD_REQUEST, message);
    let Ok(_bytes_work) = BYTE_WORK.try_acquire() else {
        return error(
            StatusCode::TOO_MANY_REQUESTS,
            "Too many requests. Try again shortly.",
        );
    };
    let (mail, account) = match tokio::task::spawn_blocking({
        let store = store.clone();
        move || store.content_source(&id)
    })
    .await
    {
        Ok(Ok(Some(source))) => source,
        Ok(Ok(None)) => return bad("Message not found."),
        _ => return unreadable_store(),
    };
    let attachment_id = wire_json::literal(&attachment_id);
    let Some(file) = mail["attachments"]
        .as_array()
        .and_then(|files| files.iter().find(|file| file["id"] == attachment_id))
        .cloned()
    else {
        return bad("Attachment metadata unavailable. The message may not have been parsed.");
    };
    if file["unavailable"] != true {
        return json_body(r#"{"ok":true}"#.into());
    }
    let Some(account) = account else {
        return bad("Account not found.");
    };
    if file["sizeIsEstimate"] != true && file["size"].as_u64().is_some_and(|size| size > MAX as u64)
    {
        return bad("Download supports attachments up to 25 MiB.");
    }
    let _work = match dispatch.admit() {
        Ok(work) => work,
        Err(message) => return error(StatusCode::SERVICE_UNAVAILABLE, message),
    };
    let result = tokio::time::timeout(Duration::from_secs(60), async {
        if account["provider"] == "gmail" {
            gmail::recover_attachment(&store, &settings, &account, &mail, &file).await
        } else if account["provider"] == "microsoft" {
            microsoft::recover_attachment(&store, &settings, &account, &mail, &file).await
        } else if is_imap(&account) {
            imap::recover_attachment(&account, &mail, &file).await
        } else {
            Err(Rejected(StatusCode::BAD_REQUEST, "Unsupported mail provider.").into())
        }
    })
    .await;
    let bytes = match result {
        Ok(Ok(bytes)) => bytes,
        Ok(Err(err)) if err.is::<Rejected>() => {
            let Rejected(status, message) = err.downcast().unwrap();
            return error(status, message);
        }
        _ => return bad("Attachment download failed."),
    };
    if let Err(message) = validate_download(&mail, &file, &bytes) {
        return bad(message);
    }
    match tokio::task::spawn_blocking(move || {
        store.cache_downloaded_attachment(&account, &mail, &file, &bytes)
    })
    .await
    {
        Ok(Ok(Ok(()))) => json_body(r#"{"ok":true}"#.into()),
        Ok(Ok(Err(message))) => bad(message),
        _ => unreadable_store(),
    }
}

fn validate_download(mail: &Value, file: &Value, bytes: &[u8]) -> Result<(), &'static str> {
    if bytes.len() > MAX {
        return Err("Attachment byte limit exceeded.");
    }
    if file["sizeIsEstimate"] != true && file["size"].as_u64() != Some(bytes.len() as u64) {
        return Err("Attachment size changed.");
    }
    if let Some(index) = file["sourceIndex"].as_u64() {
        let account = mail["accountId"]
            .as_str()
            .ok_or("Attachment identity changed.")?;
        let remote = mail["remoteId"]
            .as_str()
            .ok_or("Attachment identity changed.")?;
        let mut hash = Sha256::new();
        hash.update(format!("{account}:{remote}:{index}:"));
        hash.update(bytes);
        if file["id"] != hex::encode(hash.finalize()) {
            return Err("Attachment identity changed.");
        }
    }
    Ok(())
}

async fn upload(
    store: Inject<Store>,
    dispatch: Inject<Dispatch>,
    Params(id): Params<String>,
    request: Request,
) -> Response {
    let bad = |message| error(StatusCode::BAD_REQUEST, message);
    if !request
        .headers()
        .get("content-type")
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.split(';').next())
        .is_some_and(|value| {
            value
                .trim()
                .eq_ignore_ascii_case("application/octet-stream")
        })
    {
        return bad("Upload raw attachment bytes.");
    }
    let lookup = store.clone();
    let account = match tokio::task::spawn_blocking(move || lookup.provider_account(&id)).await {
        Ok(Ok(Some(account))) => account,
        Ok(Ok(None)) => return bad("Account not found."),
        _ => return unreadable_store(),
    };
    let mut filename = None;
    let mut content_type = None;
    for (key, value) in
        url::form_urlencoded::parse(request.uri().query().unwrap_or_default().as_bytes())
    {
        match key.as_ref() {
            "filename" if filename.is_none() => filename = Some(wire_json::literal(&value)),
            "contentType" if content_type.is_none() => content_type = Some(value.into_owned()),
            _ => return bad("Invalid attachment metadata."),
        }
    }
    let Some((filename, content_type)) = filename
        .zip(content_type)
        .filter(|(filename, media)| valid_metadata(filename, media))
    else {
        return bad("Invalid attachment metadata.");
    };
    let metadata = json!({"filename":filename,"contentType":content_type,"size":0});
    let Some(declared) = request
        .headers()
        .get("content-length")
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.parse::<usize>().ok())
        .filter(|&size| size <= MAX)
    else {
        return bad("Attachment upload must declare at most 25 MiB.");
    };
    let _work = match dispatch.admit() {
        Ok(work) => work,
        Err(message) => return error(StatusCode::SERVICE_UNAVAILABLE, message),
    };
    let Ok(_bytes_work) = BYTE_WORK.try_acquire() else {
        return error(
            StatusCode::TOO_MANY_REQUESTS,
            "Too many requests. Try again shortly.",
        );
    };
    let bytes = match tokio::time::timeout(
        std::time::Duration::from_secs(60),
        to_bytes(request.into_body(), declared),
    )
    .await
    {
        Ok(Ok(bytes)) if bytes.len() == declared => bytes,
        _ => return bad("Attachment upload identity or length changed."),
    };
    match tokio::task::spawn_blocking(move || store.upload_attachment(&account, &metadata, &bytes))
        .await
    {
        Ok(Ok(Ok(file))) => {
            let mut response = json_body(wire_json::encode(&file));
            *response.status_mut() = StatusCode::CREATED;
            response
        }
        Ok(Ok(Err(message))) => bad(message),
        _ => unreadable_store(),
    }
}
