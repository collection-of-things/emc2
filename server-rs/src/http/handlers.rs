use laravel::container::Inject;
use laravel::http::{IntoResponse, Json, Request, Response, StatusCode};
use serde_json::{Value, json};

use crate::{app::Settings, store::Store, wire_json};

pub async fn bootstrap(settings: Inject<Settings>, store: Inject<Store>) -> Response {
    match tokio::task::spawn_blocking(move || settings.bootstrap(store.bootstrap()?)).await {
        Ok(Ok(status)) => json_body(wire_json::encode(&status)),
        _ => unreadable_store(),
    }
}

pub async fn mail_state(
    settings: Inject<Settings>,
    store: Inject<Store>,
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
        status["unreadArrivals"] = json!(0);
        status["mailArrivals"] = json!([]);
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

fn json_body(body: String) -> Response {
    body.into_response()
        .with_header("content-type", "application/json")
}

fn unreadable_store() -> Response {
    error(
        StatusCode::INTERNAL_SERVER_ERROR,
        "The mail store could not be read.",
    )
}

pub fn error(status: StatusCode, message: &str) -> Response {
    (status, Json(json!({ "error": message }))).into_response()
}
