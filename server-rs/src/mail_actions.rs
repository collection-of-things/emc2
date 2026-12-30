use std::{future::Future, pin::Pin, sync::Arc};

use laravel::container::Inject;
use laravel::http::{Request, Response, StatusCode};
use laravel::prelude::Params;
use serde_json::{Value, json};

use crate::{
    compose_markup, drafts,
    http::handlers::{error, json_body},
    outbox::Dispatch,
    store::Store,
    wire_json,
};

pub mod batch;

pub enum Action {
    Pin(bool),
    Handle(Option<String>),
    Unhandle,
    Snooze(Option<u64>),
    Remote(&'static str),
}

pub enum Outcome {
    Saved(Option<Value>),
    Missing,
    Conflict,
    RemoteChanged,
    Unavailable,
    Invalid(&'static str),
}

pub type RemoteProvider = Arc<
    dyn Fn(
            Value,
            Value,
            &'static str,
        ) -> Pin<Box<dyn Future<Output = Result<RemoteIdentity, String>> + Send>>
        + Send
        + Sync,
>;

#[derive(Default)]
pub struct RemoteIdentity {
    pub remote_id: Option<Value>,
    pub mailbox: Option<Value>,
}

pub enum RemoteWork {
    Already(Outcome),
    Update { account: Value, mail: Value },
}

pub async fn delete_rule(
    store: Inject<Store>,
    dispatch: Inject<Dispatch>,
    Params(id): Params<String>,
) -> Response {
    match tokio::task::spawn_blocking(move || dispatch.while_running(|| store.delete_rule(&id)))
        .await
    {
        Ok(Some(Ok(()))) => json_body(r#"{"ok":true}"#.into()),
        Ok(None) => error(StatusCode::SERVICE_UNAVAILABLE, crate::outbox::PAUSED),
        _ => error(
            StatusCode::INTERNAL_SERVER_ERROR,
            "The mail store could not be written.",
        ),
    }
}

pub async fn apply(
    store: Inject<Store>,
    dispatch: Inject<Dispatch>,
    Params(id): Params<String>,
    request: Request,
) -> Response {
    apply_action(store, dispatch, id, request).await
}

pub async fn apply_batch_id(
    store: Inject<Store>,
    dispatch: Inject<Dispatch>,
    request: Request,
) -> Response {
    apply_action(store, dispatch, "batch".into(), request).await
}

async fn apply_action(
    store: Inject<Store>,
    dispatch: Inject<Dispatch>,
    id: String,
    request: Request,
) -> Response {
    let Some(action) = drafts::json_input(&request).and_then(action) else {
        return error(StatusCode::BAD_REQUEST, "Invalid mail action.");
    };
    if let Action::Remote(action) = action {
        return match tokio::spawn(remote(store, dispatch, id, action)).await {
            Ok(response) => response,
            Err(_) => error(
                StatusCode::INTERNAL_SERVER_ERROR,
                "The mail action was interrupted.",
            ),
        };
    }
    match tokio::task::spawn_blocking(move || {
        dispatch.while_running(|| store.apply_mail_action(&id, action))
    })
    .await
    {
        Ok(Some(Ok(Outcome::Saved(Some(undo))))) => {
            json_body(wire_json::encode(&json!({"ok":true,"undo":undo})))
        }
        result => respond(result),
    }
}

async fn remote(
    store: Inject<Store>,
    dispatch: Inject<Dispatch>,
    id: String,
    action: &'static str,
) -> Response {
    let _attempt = match dispatch.admit_wait(std::time::Duration::from_secs(5)).await {
        Ok(attempt) => attempt,
        Err(message) => return error(StatusCode::SERVICE_UNAVAILABLE, message),
    };
    let before = store.clone();
    let before_id = id.clone();
    let work =
        tokio::task::spawn_blocking(move || before.prepare_remote_action(&before_id, action)).await;
    let (account, mail) = match work {
        Ok(Ok(RemoteWork::Update { account, mail })) => (account, mail),
        Ok(Ok(RemoteWork::Already(outcome))) => return respond(Ok(Some(Ok(outcome)))),
        _ => {
            return error(
                StatusCode::INTERNAL_SERVER_ERROR,
                "The mail store could not be read.",
            );
        }
    };
    let Some(provider) = &dispatch.remote_provider else {
        return respond(Ok(Some(Ok(Outcome::Unavailable))));
    };
    let identity = match provider(account.clone(), mail.clone(), action).await {
        Ok(identity) => identity,
        Err(message) => return error(StatusCode::BAD_REQUEST, &message),
    };
    respond(
        tokio::task::spawn_blocking(move || {
            Some(store.save_remote_action(&id, action, &account, &mail, identity))
        })
        .await,
    )
}

pub async fn undo(
    store: Inject<Store>,
    dispatch: Inject<Dispatch>,
    Params(id): Params<String>,
    request: Request,
) -> Response {
    let Some((account, token)) = drafts::json_input(&request).and_then(|value| {
        if value.as_object()?.len() != 2 || id.is_empty() || id.encode_utf16().count() > 500 {
            return None;
        }
        let account = value.get("accountId")?.as_str()?;
        let token = value.get("token")?.as_str()?;
        if account.is_empty()
            || wire_json::units(account).take(501).count() > 500
            || token.is_empty()
            || token.len() > 4096
        {
            return None;
        }
        Some((account.to_owned(), token.to_owned()))
    }) else {
        return error(StatusCode::BAD_REQUEST, "Invalid undo request.");
    };
    respond(
        tokio::task::spawn_blocking(move || {
            dispatch.while_running(|| store.undo_mail_action(&id, &account, &token))
        })
        .await,
    )
}

fn respond(result: Result<Option<anyhow::Result<Outcome>>, tokio::task::JoinError>) -> Response {
    match result {
        Ok(Some(Ok(Outcome::Saved(_)))) => json_body(r#"{"ok":true}"#.into()),
        Ok(Some(Ok(Outcome::Missing))) => error(StatusCode::NOT_FOUND, "Message not found."),
        Ok(Some(Ok(Outcome::Conflict))) => error(
            StatusCode::CONFLICT,
            "Undo unavailable: the email changed or this action is no longer current.",
        ),
        Ok(Some(Ok(Outcome::Unavailable))) => error(
            StatusCode::SERVICE_UNAVAILABLE,
            "Mail provider mutations are not available in this service.",
        ),
        Ok(Some(Ok(Outcome::RemoteChanged))) => error(
            StatusCode::CONFLICT,
            "The message changed while the provider action was in progress. Reload before continuing.",
        ),
        Ok(Some(Ok(Outcome::Invalid(message)))) => error(StatusCode::BAD_REQUEST, message),
        Ok(None) => error(
            StatusCode::SERVICE_UNAVAILABLE,
            "Mail is paused for an application update. Try again shortly.",
        ),
        _ => error(
            StatusCode::INTERNAL_SERVER_ERROR,
            "The mail store could not be written.",
        ),
    }
}

fn action(value: Value) -> Option<Action> {
    let fields = value.as_object()?;
    let name = fields.get("action")?.as_str()?;
    Some(match name {
        "pin" | "unpin" if fields.len() == 1 => Action::Pin(name == "pin"),
        "handle"
            if fields
                .keys()
                .all(|k| matches!(k.as_str(), "action" | "reason")) =>
        {
            let reason = if let Some(reason) = fields.get("reason") {
                let reason = reason.as_str()?.trim_matches(compose_markup::js_whitespace);
                if reason.is_empty() || wire_json::units(reason).take(501).count() > 500 {
                    return None;
                }
                Some(reason.to_owned())
            } else {
                None
            };
            Action::Handle(reason)
        }
        "unhandle" if fields.len() == 1 => Action::Unhandle,
        "snooze" => Action::Snooze(Some(drafts::revision(fields.get("until")?)?)),
        "unsnooze" => Action::Snooze(None),
        "read" => Action::Remote("read"),
        "unread" => Action::Remote("unread"),
        "archive" => Action::Remote("archive"),
        "inbox" => Action::Remote("inbox"),
        "trash" => Action::Remote("trash"),
        _ => return None,
    })
}
