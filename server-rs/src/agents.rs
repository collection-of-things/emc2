use std::collections::HashSet;

use laravel::{
    container::Inject,
    http::{Request, Response, StatusCode},
    routing::{Params, Router},
};
use serde_json::{Value, json};

use crate::{
    compose_markup::js_whitespace,
    drafts::json_input,
    http::handlers::{error, json_body, unreadable_store},
    outbox::{Dispatch, PAUSED},
    store::Store,
    wire_json,
    workspace_edits::Rejected,
};

const TOOLS: &[&str] = &[
    "list_accounts",
    "list_emails",
    "search_emails",
    "read_email",
    "get_thread",
    "reply_to_email",
    "archive_email",
    "mark_read",
    "propose_draft",
    "list_projects",
    "list_commitments",
    "create_project",
    "track_commitment",
    "mark_handled",
    "manage_inbox_rules",
];

pub enum Change {
    Create(Value),
    Edit(String, Value),
    Delete(String),
    Reject(String, String),
}

pub fn routes(router: &mut Router) {
    router.get("/api/agent/grants", list);
    router.post("/api/agent/grants", create);
    router.patch("/api/agent/grants/{id}", edit);
    router.delete("/api/agent/grants/{id}", delete);
    router.post("/api/agent/proposals/{id}/reject", reject);
}

async fn list(store: Inject<Store>) -> Response {
    match tokio::task::spawn_blocking(move || store.agent_grants()).await {
        Ok(Ok(value)) => json_body(wire_json::encode(&value)),
        _ => unreadable_store(),
    }
}

fn parse(mut input: Value, create: bool) -> Option<Value> {
    let fields = input.as_object_mut()?;
    if fields
        .keys()
        .any(|key| !matches!(key.as_str(), "name" | "accountIds" | "tools"))
    {
        return None;
    }
    if let Some(name) = fields.get_mut("name") {
        let text = name.as_str()?.trim_matches(js_whitespace);
        if !(1..=2000).contains(&wire_json::units(text).count()) {
            return None;
        }
        *name = text.into();
    } else if create {
        return None;
    }
    for (key, max) in [("accountIds", 200), ("tools", 20)] {
        if let Some(array) = fields.get_mut(key) {
            let values = array.as_array_mut()?;
            if values.len() > max || !create && values.is_empty() {
                return None;
            }
            for value in values.iter() {
                let text = value.as_str()?;
                if key == "accountIds" && !(1..=300).contains(&wire_json::units(text).count())
                    || key == "tools" && !TOOLS.contains(&text)
                {
                    return None;
                }
            }
            if !create {
                let mut seen = HashSet::new();
                values.retain(|value| seen.insert(value.as_str().unwrap().to_owned()));
            }
        } else if create {
            let defaults = if key == "tools" {
                json!(&TOOLS[..5])
            } else {
                json!([])
            };
            fields.insert(key.into(), defaults);
        }
    }
    Some(input)
}

async fn create(store: Inject<Store>, dispatch: Inject<Dispatch>, request: Request) -> Response {
    let change = json_input(&request)
        .and_then(|input| parse(input, true))
        .map(Change::Create);
    change_grant(store, dispatch, change, StatusCode::CREATED).await
}

async fn edit(
    store: Inject<Store>,
    dispatch: Inject<Dispatch>,
    Params(id): Params<String>,
    request: Request,
) -> Response {
    let change = json_input(&request)
        .and_then(|input| parse(input, false))
        .map(|input| Change::Edit(id, input));
    change_grant(store, dispatch, change, StatusCode::OK).await
}

async fn delete(
    store: Inject<Store>,
    dispatch: Inject<Dispatch>,
    Params(id): Params<String>,
) -> Response {
    change_grant(store, dispatch, Some(Change::Delete(id)), StatusCode::OK).await
}

async fn reject(
    store: Inject<Store>,
    dispatch: Inject<Dispatch>,
    Params(id): Params<String>,
    request: Request,
) -> Response {
    let change = json_input(&request).and_then(|input| {
        let digest = input["digest"].as_str()?;
        (input.as_object()?.len() == 1 && wire_json::units(digest).count() == 64)
            .then(|| Change::Reject(id, digest.into()))
    });
    change_grant(store, dispatch, change, StatusCode::OK).await
}

async fn change_grant(
    store: Inject<Store>,
    dispatch: Inject<Dispatch>,
    change: Option<Change>,
    status: StatusCode,
) -> Response {
    let Some(change) = change else {
        return error(StatusCode::BAD_REQUEST, "Invalid assistant request.");
    };
    match tokio::task::spawn_blocking(move || dispatch.while_running(|| store.change_agent(change)))
        .await
    {
        Ok(Some(Ok(result))) => {
            let mut response = json_body(wire_json::encode(&result));
            *response.status_mut() = status;
            response
        }
        Ok(Some(Err(error_result))) if error_result.is::<Rejected>() => {
            let rejected = error_result.downcast::<Rejected>().unwrap();
            error(rejected.0, rejected.1)
        }
        Ok(None) => error(StatusCode::SERVICE_UNAVAILABLE, PAUSED),
        _ => unreadable_store(),
    }
}
