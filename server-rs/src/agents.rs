use std::collections::HashSet;

use laravel::{
    container::Inject,
    http::{Request, Response, StatusCode},
    routing::{Params, Router},
};
use serde_json::{Value, json};
use url::{Host, Url};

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
    SaveProvider(String, Value),
    RemoveProvider(String, Value),
    SaveAutomation(String, Value),
}

pub fn routes(router: &mut Router) {
    router.get("/api/agent/grants", list);
    router.post("/api/agent/grants", create);
    router.patch("/api/agent/grants/{id}", edit);
    router.delete("/api/agent/grants/{id}", delete);
    router.post("/api/agent/proposals/{id}/reject", reject);
    router.post("/api/agent/proposals/{id}/approve", approve);
    crate::agent_provider::routes(router);
    router.get("/api/agent/grants/{id}/provider", provider);
    router.put("/api/agent/grants/{id}/provider", save_provider);
    router.delete("/api/agent/grants/{id}/provider", remove_provider);
    router.get("/api/agent/grants/{id}/automation", automation);
    router.put("/api/agent/grants/{id}/automation", save_automation);
}

async fn provider(store: Inject<Store>, Params(id): Params<String>) -> Response {
    read_settings(store, id, "agentProvider").await
}

async fn automation(store: Inject<Store>, Params(id): Params<String>) -> Response {
    read_settings(store, id, "agentAutomation").await
}

async fn read_settings(store: Inject<Store>, id: String, kind: &'static str) -> Response {
    settings_response(tokio::task::spawn_blocking(move || store.agent_settings(&id, kind)).await)
}

fn settings_response(result: Result<anyhow::Result<Value>, tokio::task::JoinError>) -> Response {
    match result {
        Ok(Ok(value)) => json_body(wire_json::encode(&value)),
        Ok(Err(result)) if result.is::<Rejected>() => {
            let rejected = result.downcast::<Rejected>().unwrap();
            error(rejected.0, rejected.1)
        }
        _ => error(
            StatusCode::INTERNAL_SERVER_ERROR,
            "Agent provider operation failed. No result was confirmed.",
        ),
    }
}

async fn save_provider(
    store: Inject<Store>,
    dispatch: Inject<Dispatch>,
    Params(id): Params<String>,
    request: Request,
) -> Response {
    change_settings(
        store,
        dispatch,
        Change::SaveProvider(id, json_input(&request).unwrap_or_default()),
    )
    .await
}

async fn remove_provider(
    store: Inject<Store>,
    dispatch: Inject<Dispatch>,
    Params(id): Params<String>,
    request: Request,
) -> Response {
    change_settings(
        store,
        dispatch,
        Change::RemoveProvider(id, json_input(&request).unwrap_or_default()),
    )
    .await
}

async fn save_automation(
    store: Inject<Store>,
    dispatch: Inject<Dispatch>,
    Params(id): Params<String>,
    request: Request,
) -> Response {
    change_settings(
        store,
        dispatch,
        Change::SaveAutomation(id, json_input(&request).unwrap_or_default()),
    )
    .await
}

async fn change_settings(
    store: Inject<Store>,
    dispatch: Inject<Dispatch>,
    change: Change,
) -> Response {
    settings_response(
        tokio::task::spawn_blocking(move || {
            dispatch
                .while_running(|| store.change_agent(change))
                .unwrap_or_else(|| Err(Rejected(StatusCode::SERVICE_UNAVAILABLE, PAUSED).into()))
        })
        .await,
    )
}

fn bounded_text(value: &Value, min: usize, max: usize) -> Option<&str> {
    value
        .as_str()
        .filter(|s| (min..=max).contains(&wire_json::units(s).take(max + 1).count()))
}

pub fn settings_revision(value: &Value) -> bool {
    value.as_str().is_some_and(crate::drafts::draft_id)
}

pub fn provider_input(input: &Value) -> Option<(&str, Option<&str>, &str, &str)> {
    let fields = input.as_object()?;
    if fields.keys().any(|field| {
        !matches!(
            field.as_str(),
            "provider" | "baseURL" | "model" | "apiKey" | "revision"
        )
    }) || !fields
        .get("revision")
        .is_some_and(|value| value.is_null() || settings_revision(value))
    {
        return None;
    }
    let provider = input["provider"].as_str()?;
    preset(provider)?;
    let base = match fields.get("baseURL") {
        Some(value) => Some(bounded_text(value, 1, 2000)?),
        None => None,
    };
    let model = fields.get("model")?.as_str()?.trim_matches(js_whitespace);
    if !(1..=200).contains(&wire_json::units(model).take(201).count())
        || model.chars().any(|c| c.is_ascii_control())
    {
        return None;
    }
    let key = match fields.get("apiKey") {
        Some(value) => bounded_text(value, 0, 4096)?,
        None => "",
    };
    Some((provider, base, model, key))
}

pub fn preset(provider: &str) -> Option<&'static str> {
    Some(match provider {
        "openai" => "https://api.openai.com/v1",
        "deepseek" => "https://api.deepseek.com/v1",
        "anthropic" => "https://api.anthropic.com",
        "openrouter" => "https://openrouter.ai/api/v1",
        "groq" => "https://api.groq.com/openai/v1",
        "mistral" => "https://api.mistral.ai/v1",
        "xai" => "https://api.x.ai/v1",
        "custom" => "",
        _ => return None,
    })
}

pub fn provider_endpoint(value: &str) -> Option<String> {
    let url = Url::parse(value).ok()?;
    if url.scheme() != "https"
        || !url.username().is_empty()
        || url.password().is_some()
        || value
            .chars()
            .any(|c| js_whitespace(c) || c.is_control() || matches!(c, '\\' | '?' | '#'))
    {
        return None;
    }
    match url.host()? {
        Host::Domain(host)
            if host.trim_end_matches('.').contains('.')
                && !matches!(
                    host.trim_end_matches('.').rsplit('.').next()?,
                    "localhost" | "local" | "internal"
                ) => {}
        Host::Ipv4(ip) if crate::logos::public(ip.into()) => {}
        Host::Ipv6(ip) if crate::logos::public(ip.into()) => {}
        _ => return None,
    }
    Some(url.as_str().trim_end_matches('/').into())
}

pub fn automation_input(input: &Value) -> Option<Value> {
    let fields = input.as_object()?;
    if fields.len() != 5
        || !fields
            .get("revision")
            .is_some_and(|value| value.is_null() || settings_revision(value))
    {
        return None;
    }
    let enabled = input["enabled"].as_bool()?;
    let scope = input["scope"]
        .as_str()
        .filter(|value| matches!(*value, "important" | "all"))?;
    let instruction = input["instruction"].as_str()?.trim_matches(js_whitespace);
    if wire_json::units(instruction).take(2001).count() > 2000 {
        return None;
    }
    let limit = crate::drafts::revision(&input["dailyLimit"]).filter(|limit| *limit <= 200)?;
    Some(json!({"enabled":enabled,"scope":scope,"instruction":instruction,"dailyLimit":limit}))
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

async fn approve(
    store: Inject<Store>,
    dispatch: Inject<Dispatch>,
    Params(id): Params<String>,
    request: Request,
) -> Response {
    let input = json_input(&request).unwrap_or_default();
    let Some(digest) = input["digest"]
        .as_str()
        .filter(|text| {
            input.as_object().is_some_and(|o| o.len() == 1) && wire_json::units(text).count() == 64
        })
        .map(str::to_owned)
    else {
        return error(StatusCode::BAD_REQUEST, "Invalid assistant request.");
    };
    match tokio::spawn(async move {
        let _work = dispatch
            .admit()
            .map_err(|message| Rejected(StatusCode::SERVICE_UNAVAILABLE, message))?;
        let proposal = store.consume_agent_proposal(&id, &digest)?;
        let result = execute_proposal(&store, &dispatch, &proposal).await;
        store.finish_agent_proposal(proposal, result)
    })
    .await
    {
        Ok(Ok(value)) => json_body(wire_json::encode(&value)),
        Ok(Err(problem)) => match problem.downcast::<Rejected>() {
            Ok(Rejected(code, message)) => error(code, message),
            Err(_) => unreadable_store(),
        },
        Err(_) => unreadable_store(),
    }
}

async fn execute_proposal(
    store: &Store,
    dispatch: &Dispatch,
    proposal: &Value,
) -> anyhow::Result<Option<Value>> {
    use crate::mail_actions::{Outcome, RemoteWork};
    use crate::providers::string;
    use anyhow::{Context, ensure};
    store.verify_agent_proposal(proposal)?;
    let account = string(&proposal["accountId"])?;
    if matches!(proposal["action"].as_str(), Some("draft" | "send")) {
        let mut content = proposal["payload"].clone();
        ensure!(
            content["accountId"] == proposal["accountId"],
            "Account changed"
        );
        let fields = content
            .as_object_mut()
            .context("Invalid proposal payload")?;
        fields.shift_remove("accountId");
        ensure!(
            !fields.contains_key("html") && !fields.contains_key("invitation"),
            "Invalid proposal content"
        );
        if let Some(to) = fields.get("to").filter(|to| to.is_string()) {
            fields.insert("to".into(), json!([to]));
        }
        let (fields, _) =
            crate::drafts::draft_content(content, false).context("Invalid draft content")?;
        let crate::drafts::Write::Saved(draft) = store.write_draft(&account, None, 0, fields)?
        else {
            anyhow::bail!("No draft saved");
        };
        return Ok(Some(draft["id"].clone()));
    }
    let id = string(&proposal["payload"]["mailId"])?;
    ensure!(
        proposal["sourceMailId"] == proposal["payload"]["mailId"],
        "Source changed"
    );
    let action = if proposal["action"] == "read" {
        "read"
    } else {
        "archive"
    };
    let result = match store.prepare_remote_action(&id, action)? {
        RemoteWork::Already(result) => result,
        RemoteWork::Update {
            account: current,
            mail,
        } => {
            ensure!(current["id"] == proposal["accountId"], "Account changed");
            store.verify_agent_proposal(proposal)?;
            let provider = dispatch
                .remote_provider
                .as_ref()
                .context("Provider unavailable")?;
            let identity = provider(current.clone(), mail.clone(), action)
                .await
                .map_err(anyhow::Error::msg)?;
            store.save_remote_action(&id, action, &current, &mail, identity)?
        }
    };
    ensure!(
        matches!(result, Outcome::Saved(_)),
        "Action did not complete"
    );
    Ok(None)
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
