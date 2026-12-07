use laravel::container::Inject;
use laravel::http::{IntoResponse, Json, Request, Response, StatusCode};
use laravel::prelude::Params;
use serde_json::{Value, json};

use crate::{
    app::Settings,
    store::{MailBody, Store},
    wire_json,
};

pub async fn csrf(settings: Inject<Settings>) -> Json<Value> {
    Json(json!({"csrf": settings.csrf}))
}

pub async fn mail_attachment(
    store: Inject<Store>,
    Params((id, attachment_id)): Params<(String, String)>,
) -> Response {
    match tokio::task::spawn_blocking(move || store.mail_attachment(&id, &attachment_id)).await {
        Ok(Ok(Ok((filename, bytes)))) => {
            let mut encoded = String::new();
            for byte in filename.bytes() {
                if byte.is_ascii_alphanumeric() || b"-_.!~*'()".contains(&byte) {
                    encoded.push(byte as char);
                } else {
                    use std::fmt::Write;
                    write!(encoded, "%{byte:02X}").unwrap();
                }
            }
            bytes
                .into_response()
                .with_header("content-type", "application/octet-stream")
                .with_header(
                    "content-disposition",
                    format!("attachment; filename*=UTF-8''{encoded}"),
                )
                .with_header("x-content-type-options", "nosniff")
                .with_header("content-security-policy", "default-src 'none'; sandbox")
        }
        Ok(Ok(Err((status, message)))) => error(status, message),
        _ => unreadable_store(),
    }
}

pub async fn mail_body(
    store: Inject<Store>,
    Params(id): Params<String>,
    request: Request,
) -> Response {
    let pairs: Vec<_> =
        url::form_urlencoded::parse(request.uri().query().unwrap_or_default().as_bytes()).collect();
    let parse = |key: &str| {
        let mut values = pairs.iter().filter(|(name, _)| name == key);
        match (values.next(), values.next()) {
            (None, _) => Err("Invalid input: expected string, received undefined"),
            (_, Some(_)) => Err("Invalid input: expected string, received array"),
            (Some((_, value)), None) if value.is_empty() => {
                Err("Too small: expected string to have >=1 characters")
            }
            (Some((_, value)), None) => Ok(value.to_string()),
        }
    };
    let (account, version) = match (parse("accountId"), parse("contentVersion")) {
        (Ok(account), Ok(version)) => (account, version),
        (Err(first), Err(second)) => {
            return error(StatusCode::BAD_REQUEST, &format!("{first}; {second}"));
        }
        (Err(message), _) | (_, Err(message)) => return error(StatusCode::BAD_REQUEST, message),
    };
    match tokio::task::spawn_blocking(move || store.mail_body(&id, &account, &version)).await {
        Ok(Ok(MailBody::Found { mail, version })) => json_body(wire_json::encode(
            &json!({"mail": mail, "contentVersion": version}),
        )),
        Ok(Ok(MailBody::Missing)) => error(StatusCode::NOT_FOUND, "Message not found."),
        Ok(Ok(MailBody::Changed)) => error(
            StatusCode::CONFLICT,
            "Email changed. Reload before opening its content.",
        ),
        _ => unreadable_store(),
    }
}

pub async fn bootstrap(settings: Inject<Settings>, store: Inject<Store>) -> Response {
    match tokio::task::spawn_blocking(move || settings.bootstrap(store.bootstrap()?)).await {
        Ok(Ok(status)) => json_body(wire_json::encode(&status)),
        _ => unreadable_store(),
    }
}

pub async fn mail_state(
    settings: Inject<Settings>,
    store: Inject<Store>,
    dispatch: Inject<crate::outbox::Dispatch>,
    request: Request,
) -> Response {
    let mut cursors =
        url::form_urlencoded::parse(request.uri().query().unwrap_or_default().as_bytes())
            .filter(|(key, _)| key == "mailCursor");
    let cursor = cursors
        .next()
        .map(|(_, value)| value.into_owned())
        .filter(|_| cursors.next().is_none());
    match tokio::task::spawn_blocking(move || {
        let state = store.mail_state(cursor.as_deref())?;
        let mut status = settings.bootstrap(state.status)?;
        dispatch.events.state(&store, &mut status)?;
        status["mailCursor"] = Value::String(state.cursor);
        status["mailMode"] = json!(if state.messages.is_some() {
            "snapshot"
        } else {
            "delta"
        });
        status["removedMailIds"] = json!([]);
        let mut body = wire_json::encode(&status);
        body.pop();
        body.push_str(",\"messages\":");
        body.push_str(state.messages.as_deref().unwrap_or("[]"));
        body.push('}');
        Ok::<_, anyhow::Error>(body)
    })
    .await
    {
        Ok(Ok(body)) => json_body(body).with_header("vary", "Accept-Encoding"),
        _ => unreadable_store(),
    }
}

pub fn json_body(body: String) -> Response {
    body.into_response()
        .with_header("content-type", "application/json")
}

pub fn unreadable_store() -> Response {
    error(
        StatusCode::INTERNAL_SERVER_ERROR,
        "The mail store could not be read.",
    )
}

pub fn error(status: StatusCode, message: &str) -> Response {
    (status, Json(json!({ "error": message }))).into_response()
}
