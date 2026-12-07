use chrono::{DateTime, NaiveDate};
use laravel::{
    container::Inject,
    http::{Request, Response, StatusCode},
    routing::{Params, Router},
};
use serde_json::{Value, json};

use crate::{
    compose_markup::js_whitespace,
    drafts::{MAX_REVISION, json_input, revision},
    http::handlers::{error, json_body, unreadable_store},
    outbox::{Dispatch, PAUSED},
    store::Store,
    wire_json,
};

const INVALID: &str = "Invalid workspace request.";

#[derive(Clone, Copy)]
pub enum Action {
    CreateCommitment,
    EditCommitment,
    CreateProject,
    EditProject,
    CreateDecision,
}

#[derive(Debug)]
pub struct Rejected(pub StatusCode, pub &'static str);

impl std::fmt::Display for Rejected {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.1)
    }
}
impl std::error::Error for Rejected {}

pub fn routes(router: &mut Router) {
    router.post("/api/commitments", create_commitment);
    router.patch("/api/commitments/{id}", edit_commitment);
    router.post("/api/projects", create_project);
    router.patch("/api/projects/{id}", edit_project);
    router.post("/api/projects/{id}/decisions", create_decision);
}

async fn create_commitment(
    store: Inject<Store>,
    dispatch: Inject<Dispatch>,
    request: Request,
) -> Response {
    write(
        store,
        dispatch,
        request,
        Action::CreateCommitment,
        String::new(),
    )
    .await
}

async fn edit_commitment(
    store: Inject<Store>,
    dispatch: Inject<Dispatch>,
    Params(id): Params<String>,
    request: Request,
) -> Response {
    write(store, dispatch, request, Action::EditCommitment, id).await
}

async fn create_project(
    store: Inject<Store>,
    dispatch: Inject<Dispatch>,
    request: Request,
) -> Response {
    write(
        store,
        dispatch,
        request,
        Action::CreateProject,
        String::new(),
    )
    .await
}

async fn edit_project(
    store: Inject<Store>,
    dispatch: Inject<Dispatch>,
    Params(id): Params<String>,
    request: Request,
) -> Response {
    write(store, dispatch, request, Action::EditProject, id).await
}

async fn create_decision(
    store: Inject<Store>,
    dispatch: Inject<Dispatch>,
    Params(id): Params<String>,
    request: Request,
) -> Response {
    write(store, dispatch, request, Action::CreateDecision, id).await
}

async fn write(
    store: Inject<Store>,
    dispatch: Inject<Dispatch>,
    request: Request,
    action: Action,
    id: String,
) -> Response {
    let Some(input) = json_input(&request).and_then(|value| validate(value, action)) else {
        return error(StatusCode::BAD_REQUEST, INVALID);
    };
    let result = tokio::task::spawn_blocking(move || {
        dispatch.while_running(|| store.edit_workspace(&id, action, input))
    })
    .await;
    match result {
        Ok(Some(Ok(value))) => {
            let status = if matches!(action, Action::EditCommitment | Action::EditProject) {
                StatusCode::OK
            } else {
                StatusCode::CREATED
            };
            json_body(wire_json::encode(&value)).with_status(status)
        }
        Ok(Some(Err(err))) => match err.downcast_ref::<Rejected>() {
            Some(Rejected(status, message)) => error(*status, message),
            None => unreadable_store(),
        },
        Ok(None) => error(StatusCode::SERVICE_UNAVAILABLE, PAUSED),
        Err(_) => unreadable_store(),
    }
}

fn text(v: &mut Value) -> Option<()> {
    let s = v.as_str()?.trim_matches(js_whitespace);
    let size = wire_json::units(s).take(2001).count();
    if !(1..=2000).contains(&size) {
        return None;
    }
    *v = s.to_owned().into();
    Some(())
}

fn ids(v: &Value, min: usize) -> Option<()> {
    let items = v.as_array()?;
    ((min..=200).contains(&items.len())
        && items.iter().all(|v| {
            v.as_str()
                .is_some_and(|s| (1..=300).contains(&wire_json::units(s).take(301).count()))
        }))
    .then_some(())
}

fn time(value: &Value) -> Option<i64> {
    let number = value.as_f64()?;
    ((0.0..=253_402_300_799_999.0).contains(&number) && number.fract() == 0.0)
        .then_some(number as i64)
}

fn date(value: &Value) -> Option<NaiveDate> {
    let raw = value.as_str()?;
    let parsed = NaiveDate::parse_from_str(raw, "%Y-%m-%d").ok()?;
    (raw >= "0001-01-01" && raw.len() == 10 && parsed.to_string() == raw).then_some(parsed)
}

pub(crate) fn validate(mut value: Value, action: Action) -> Option<Value> {
    use Action::*;
    let fields = value.as_object_mut()?;
    let (required, optional): (&[&str], &[&str]) = match action {
        CreateCommitment => (
            &["accountId", "sourceMailId", "text", "reason", "status"],
            &[
                "dueAt",
                "dueDate",
                "followUpAt",
                "evidenceMailIds",
                "projectId",
            ],
        ),
        EditCommitment => (
            &["revision"],
            &[
                "text",
                "reason",
                "status",
                "dueAt",
                "dueDate",
                "followUpAt",
                "evidenceMailIds",
                "projectId",
            ],
        ),
        CreateProject => (&["name", "sourceMailIds"], &["confirmAccountIds"]),
        EditProject => (
            &["revision"],
            &["name", "sourceMailIds", "confirmAccountIds"],
        ),
        CreateDecision => (&["text", "sourceMailIds"], &[]),
    };
    if required.iter().any(|field| !fields.contains_key(*field))
        || fields
            .keys()
            .any(|field| !required.contains(&field.as_str()) && !optional.contains(&field.as_str()))
        || (fields.contains_key("dueAt") && fields.contains_key("dueDate"))
    {
        return None;
    }
    let edit = matches!(action, EditCommitment | EditProject);
    for (field, v) in fields {
        match field.as_str() {
            "sourceMailIds" => ids(v, 1)?,
            "evidenceMailIds" | "confirmAccountIds" => ids(v, 0)?,
            "status" => {
                if !matches!(
                    v.as_str()?,
                    "needs-reply" | "needs-work" | "waiting" | "done" | "cancelled"
                ) {
                    return None;
                }
            }
            "revision" => {
                revision(v).filter(|revision| (1..MAX_REVISION).contains(revision))?;
            }
            "dueAt" | "followUpAt" => {
                if !edit || !v.is_null() {
                    *v = time(v)?.into();
                }
            }
            "dueDate" => {
                if !edit || !v.is_null() {
                    date(v)?;
                }
            }
            "projectId" if edit && v.is_null() => {}
            _ => text(v)?,
        }
    }
    if matches!(action, CreateCommitment) && value.get("evidenceMailIds").is_none() {
        value["evidenceMailIds"] = json!([]);
    }
    Some(value)
}

pub fn deadlines(value: &mut Value) -> Option<()> {
    let fields = value.as_object_mut()?;
    if let Some(due_date) = fields.get("dueDate") {
        if due_date.is_null() {
            fields.insert("dueAt".into(), Value::Null);
        } else {
            let millis = date(due_date)?
                .and_hms_opt(12, 0, 0)?
                .and_utc()
                .timestamp_millis();
            fields.insert("dueAt".into(), millis.into());
        }
    } else if let Some(due_at) = fields.get("dueAt") {
        let date = if due_at.is_null() {
            Value::Null
        } else {
            DateTime::from_timestamp_millis(time(due_at)?)?
                .date_naive()
                .to_string()
                .into()
        };
        fields.insert("dueDate".into(), date);
    }
    Some(())
}
