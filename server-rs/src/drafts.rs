use anyhow::{Context, Result};
use laravel::container::Inject;
use laravel::http::{Response, StatusCode};
use laravel::prelude::Params;
use serde_json::{Map, Value};
use std::cmp::Ordering;
use uuid::{Uuid, Variant};

use crate::{
    http::handlers::{error, json_body, unreadable_store},
    mail_summary::COLLATION,
    store::Store,
    wire_json,
};

pub enum Read {
    Found(Value),
    InvalidId,
    AccountMissing,
    Missing,
}

pub async fn list_drafts(store: Inject<Store>, Params(account): Params<String>) -> Response {
    respond(store, account, None).await
}

pub async fn read_draft(
    store: Inject<Store>,
    Params((account, id)): Params<(String, String)>,
) -> Response {
    respond(store, account, Some(id)).await
}

async fn respond(store: Inject<Store>, account: String, id: Option<String>) -> Response {
    if account.is_empty() || account.encode_utf16().count() > 200 {
        return error(StatusCode::BAD_REQUEST, "Invalid draft request.");
    }
    match tokio::task::spawn_blocking(move || store.drafts(&account, id.as_deref())).await {
        Ok(Ok(Read::Found(data))) => json_body(wire_json::encode(&data)),
        Ok(Ok(Read::InvalidId)) => error(StatusCode::BAD_REQUEST, "Invalid draft request."),
        Ok(Ok(Read::AccountMissing)) => error(StatusCode::NOT_FOUND, "Account not found."),
        Ok(Ok(Read::Missing)) => error(StatusCode::NOT_FOUND, "Draft not found."),
        _ => unreadable_store(),
    }
}

pub fn draft_id(id: &str) -> bool {
    id == "ffffffff-ffff-ffff-ffff-ffffffffffff"
        || (id.len() == 36
            && Uuid::parse_str(id).is_ok_and(|id| {
                id.is_nil()
                    || ((1..=8).contains(&id.get_version_num())
                        && id.get_variant() == Variant::RFC4122)
            }))
}

pub fn compare(a: &Value, b: &Value) -> Ordering {
    b["updatedAt"]
        .as_f64()
        .zip(a["updatedAt"].as_f64())
        .and_then(|(b, a)| b.partial_cmp(&a))
        .unwrap_or(Ordering::Equal)
        .then_with(|| {
            COLLATION.compare(
                a["id"].as_str().unwrap_or_default(),
                b["id"].as_str().unwrap_or_default(),
            )
        })
}

pub fn normalize_to(mut draft: Value) -> Value {
    if let Some(to) = draft.get_mut("to").filter(|to| !to.is_array()) {
        *to = Value::Array(vec![std::mem::take(to)]);
    } else if draft.get("to").is_none() {
        draft["to"] = Value::Array(vec![Value::Null]);
    }
    draft
}

pub fn summary(draft: Value) -> Result<Value> {
    let mut draft = normalize_to(draft);
    let draft = draft.as_object_mut().context("Invalid draft record")?;
    let mut summary: Map<_, _> = [
        "id",
        "accountId",
        "revision",
        "updatedAt",
        "to",
        "cc",
        "subject",
        "sendUnknown",
    ]
    .into_iter()
    .filter_map(|key| draft.shift_remove(key).map(|value| (key.into(), value)))
    .collect();
    let body = draft
        .get("body")
        .and_then(Value::as_str)
        .context("Invalid draft body")?;
    summary.insert("preview".into(), Value::String(preview(body)));
    let attachments = draft
        .get("attachments")
        .and_then(Value::as_array)
        .map_or(0, Vec::len);
    summary.insert("attachmentCount".into(), attachments.into());
    Ok(Value::Object(summary))
}

fn preview(body: &str) -> String {
    let mut result = Vec::with_capacity(200);
    let mut space = false;
    for unit in wire_json::units(body) {
        if matches!(unit, 0x09..=0x0d | 0x20 | 0xa0 | 0x1680 | 0x2000..=0x200a | 0x2028 | 0x2029 | 0x202f | 0x205f | 0x3000 | 0xfeff)
        {
            space = !result.is_empty();
        } else {
            if space {
                result.push(0x20);
                space = false;
            }
            result.push(unit);
            if result.len() >= 200 {
                break;
            }
        }
    }
    wire_json::from_units(result.into_iter().take(200))
}
