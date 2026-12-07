use laravel::{
    container::Inject,
    http::{Request, Response, StatusCode},
    routing::{Params, Router},
};
use serde_json::Value;

use crate::{
    drafts::json_input,
    http::handlers::{error, json_body, unreadable_store},
    outbox::{Dispatch, PAUSED},
    store::Store,
    wire_json,
    workspace_edits::Rejected,
};

pub fn routes(router: &mut Router) {
    router.get("/api/calendar/invitations/{id}", review);
    router.post("/api/calendar/invitations/{id}/apply", apply);
}

fn result(value: anyhow::Result<Value>) -> Response {
    match value {
        Ok(value) => json_body(wire_json::encode(&value)),
        Err(problem) => match problem.downcast::<Rejected>() {
            Ok(Rejected(status, message)) => error(status, message),
            Err(_) => unreadable_store(),
        },
    }
}

async fn review(store: Inject<Store>, Params(id): Params<String>) -> Response {
    match tokio::task::spawn_blocking(move || store.review_invitation(&id)).await {
        Ok(value) => result(value),
        Err(_) => unreadable_store(),
    }
}

async fn apply(
    store: Inject<Store>,
    dispatch: Inject<Dispatch>,
    Params(id): Params<String>,
    request: Request,
) -> Response {
    let digest = |value: &Value| {
        value
            .as_str()
            .is_some_and(|value| wire_json::units(value).count() == 64)
    };
    let Some(input) = json_input(&request).filter(|input| {
        input.as_object().is_some_and(|fields| {
            fields
                .keys()
                .all(|key| matches!(key.as_str(), "fingerprint" | "reviewToken"))
                && digest(&input["fingerprint"])
                && fields.get("reviewToken").is_none_or(digest)
        })
    }) else {
        return error(StatusCode::BAD_REQUEST, "Invalid invitation request.");
    };
    match tokio::task::spawn_blocking(move || {
        dispatch.while_running(|| store.apply_invitation(&id, &input))
    })
    .await
    {
        Ok(Some(value)) => result(value),
        Ok(None) => error(StatusCode::SERVICE_UNAVAILABLE, PAUSED),
        Err(_) => unreadable_store(),
    }
}
