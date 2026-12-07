use std::sync::LazyLock;

use laravel::{
    axum::{body::to_bytes, extract::Request},
    container::Inject,
    http::{Response, StatusCode, middleware::LimitBody},
    routing::{Params, Router},
};
use serde_json::json;

use crate::{
    http::handlers::{error, json_body, unreadable_store},
    outbox::Dispatch,
    store::Store,
    wire_json,
};

const MAX: usize = 25 * 1024 * 1024;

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
    router
        .post("/api/accounts/{account_id}/attachments", upload)
        .middleware(LimitBody::none());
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
