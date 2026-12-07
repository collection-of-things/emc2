use std::{sync::Arc, time::Duration};

use laravel::{
    container::Inject,
    http::{Request, Response, StatusCode},
};
use serde_json::json;

use crate::{drafts::json_input, outbox::Dispatch, store::Store, wire_json};

use super::handlers::{error, json_body, unreadable_store};

pub async fn compact(
    store: Inject<Store>,
    dispatch: Inject<Dispatch>,
    request: Request,
) -> Response {
    if json_input(&request) != Some(json!({"confirm":true})) {
        return error(StatusCode::BAD_REQUEST, "Confirm storage maintenance.");
    }
    let dispatch: Arc<Dispatch> = dispatch.into();
    match tokio::spawn(async move {
        let Some(_guard) = dispatch.start_maintenance() else {
            return error(
                StatusCode::CONFLICT,
                "Wait for paused mail work to finish before storage maintenance.",
            );
        };
        let holding = store.clone();
        if !matches!(
            tokio::task::spawn_blocking(move || holding.hold_outbox(false)).await,
            Ok(Ok(()))
        ) {
            return unreadable_store();
        }
        if tokio::time::timeout(Duration::from_secs(30), dispatch.wait_until_idle())
            .await
            .is_err()
        {
            return error(
                StatusCode::CONFLICT,
                "Storage maintenance is unavailable. Try again shortly.",
            );
        }
        match tokio::task::spawn_blocking(move || store.compact()).await {
            Ok(Ok(report)) => json_body(wire_json::encode(&report)),
            Ok(Err(err)) if err.to_string() == crate::store::maintenance::BUSY => {
                error(StatusCode::BAD_REQUEST, crate::store::maintenance::BUSY)
            }
            _ => unreadable_store(),
        }
    })
    .await
    {
        Ok(response) => response,
        Err(_) => unreadable_store(),
    }
}
