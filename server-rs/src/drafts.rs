use anyhow::{Context, Result};
use base64::Engine;
use laravel::container::Inject;
use laravel::http::{Request, Response, StatusCode};
use laravel::prelude::Params;
use serde_json::{Map, Value};
use std::{cmp::Ordering, collections::HashSet, sync::LazyLock};
use uuid::{Uuid, Variant};

use crate::{
    compose_markup,
    http::handlers::{error, json_body, unreadable_store},
    mail_summary::COLLATION,
    outbox::{Dispatch, PAUSED},
    store::Store,
    wire_json,
};

pub enum Read {
    Found(Value),
    InvalidId,
    AccountMissing,
    Missing,
}

pub enum Delete {
    Deleted,
    InvalidId,
    AccountMissing,
    Missing,
    Locked,
    Stale,
    ConfirmUnknown,
}

pub const MAX_REVISION: u64 = 9_007_199_254_740_991;
pub const MAX_DRAFTS_PER_ACCOUNT: usize = 100;

pub enum Write {
    Saved(Value),
    InvalidId,
    AccountMissing,
    Missing,
    Limit,
    AttachmentChanged,
    Locked,
    Stale,
    CalendarPrepare,
    CalendarChanged,
    CalendarRecipients,
    UnknownCleared,
}

pub async fn create_draft(
    store: Inject<Store>,
    dispatch: Inject<Dispatch>,
    Params(account): Params<String>,
    request: Request,
) -> Response {
    write(store, dispatch, account, None, request).await
}

pub async fn save_draft(
    store: Inject<Store>,
    dispatch: Inject<Dispatch>,
    Params((account, id)): Params<(String, String)>,
    request: Request,
) -> Response {
    write(store, dispatch, account, Some(id), request).await
}

async fn write(
    store: Inject<Store>,
    dispatch: Inject<Dispatch>,
    account: String,
    id: Option<String>,
    request: Request,
) -> Response {
    let creating = id.is_none();
    let Some((content, revision)) =
        json_input(&request).and_then(|value| draft_content(value, !creating))
    else {
        return error(StatusCode::BAD_REQUEST, "Invalid draft request.");
    };
    let result = match tokio::task::spawn_blocking(move || {
        dispatch.while_running(|| {
            let result = store.write_draft(&account, id.as_deref(), revision, content);
            if matches!(result, Ok(Write::Saved(_))) {
                dispatch.events.changed();
            }
            result
        })
    })
    .await
    {
        Ok(Some(result)) => Ok(result),
        Ok(None) => return error(StatusCode::SERVICE_UNAVAILABLE, PAUSED),
        Err(err) => Err(err),
    };
    match result {
        Ok(Ok(Write::Saved(value))) => {
            let response = json_body(wire_json::encode(&value));
            if creating {
                response.with_status(StatusCode::CREATED)
            } else {
                response
            }
        }
        Ok(Ok(Write::InvalidId)) => error(StatusCode::BAD_REQUEST, "Invalid draft request."),
        Ok(Ok(Write::AccountMissing)) => error(StatusCode::NOT_FOUND, "Account not found."),
        Ok(Ok(Write::Missing)) => error(StatusCode::NOT_FOUND, "Draft not found."),
        Ok(Ok(Write::Limit)) => error(
            StatusCode::CONFLICT,
            "Draft limit reached. Explicitly delete a draft before creating another.",
        ),
        Ok(Ok(Write::AttachmentChanged)) => error(
            StatusCode::BAD_REQUEST,
            "Attachment identity changed or belongs to another account. Choose the file again.",
        ),
        Ok(Ok(Write::Locked)) => error(
            StatusCode::CONFLICT,
            "Review this draft in the Outbox before editing or deleting it.",
        ),
        Ok(Ok(Write::Stale)) => error(
            StatusCode::CONFLICT,
            "Draft changed. Read it before saving again.",
        ),
        Ok(Ok(Write::CalendarPrepare)) => error(
            StatusCode::BAD_REQUEST,
            "Prepare calendar drafts from their event or source email.",
        ),
        Ok(Ok(Write::CalendarChanged)) => error(
            StatusCode::CONFLICT,
            "Calendar details cannot be changed in the composer. Prepare from the event again.",
        ),
        Ok(Ok(Write::CalendarRecipients)) => error(
            StatusCode::CONFLICT,
            "Calendar recipients are bound to this reviewed invitation.",
        ),
        Ok(Ok(Write::UnknownCleared)) => error(
            StatusCode::CONFLICT,
            "Unknown send status cannot be cleared by editing.",
        ),
        _ => error(
            StatusCode::INTERNAL_SERVER_ERROR,
            "The mail store could not be written.",
        ),
    }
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
    if !account_id(&account) {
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

pub async fn delete_draft(
    store: Inject<Store>,
    dispatch: Inject<Dispatch>,
    Params((account, id)): Params<(String, String)>,
    request: Request,
) -> Response {
    let Some((revision, confirm_unknown)) = delete_input(&request) else {
        return error(StatusCode::BAD_REQUEST, "Invalid draft request.");
    };
    let result = match tokio::task::spawn_blocking(move || {
        dispatch.while_running(|| {
            let result = store.delete_draft(&account, &id, revision, confirm_unknown);
            if matches!(result, Ok(Delete::Deleted)) {
                dispatch.events.changed();
            }
            result
        })
    })
    .await
    {
        Ok(Some(result)) => Ok(result),
        Ok(None) => return error(StatusCode::SERVICE_UNAVAILABLE, PAUSED),
        Err(err) => Err(err),
    };
    match result {
        Ok(Ok(Delete::Deleted)) => json_body(r#"{"ok":true}"#.into()),
        Ok(Ok(Delete::InvalidId)) => error(StatusCode::BAD_REQUEST, "Invalid draft request."),
        Ok(Ok(Delete::AccountMissing)) => error(StatusCode::NOT_FOUND, "Account not found."),
        Ok(Ok(Delete::Missing)) => error(StatusCode::NOT_FOUND, "Draft not found."),
        Ok(Ok(Delete::Locked)) => error(
            StatusCode::CONFLICT,
            "Review this draft in the Outbox before editing or deleting it.",
        ),
        Ok(Ok(Delete::Stale)) => error(
            StatusCode::CONFLICT,
            "Draft changed. Read it before deleting.",
        ),
        Ok(Ok(Delete::ConfirmUnknown)) => error(
            StatusCode::CONFLICT,
            "Confirm discarding a draft whose send status is unknown.",
        ),
        _ => error(
            StatusCode::INTERNAL_SERVER_ERROR,
            "The mail store could not be written.",
        ),
    }
}

fn delete_input(request: &Request) -> Option<(u64, bool)> {
    let value = json_input(request)?;
    let fields = value.as_object()?;
    if fields
        .keys()
        .any(|key| !matches!(key.as_str(), "revision" | "confirmUnknown"))
    {
        return None;
    }
    let confirm = match fields.get("confirmUnknown") {
        None => false,
        Some(Value::Bool(true)) => true,
        _ => return None,
    };
    Some((revision(fields.get("revision")?)?, confirm))
}

pub fn json_input(request: &Request) -> Option<Value> {
    let mime = request.header("content-type")?.split(';').next()?.trim();
    if !mime.eq_ignore_ascii_case("application/json") {
        return None;
    }
    let bytes = request.content()?;
    (bytes.len() <= 2 * 1024 * 1024)
        .then(|| wire_json::decode(bytes).ok())
        .flatten()
}

pub(crate) fn draft_content(mut value: Value, saving: bool) -> Option<(Map<String, Value>, u64)> {
    let fields = value.as_object_mut()?;
    let revision = if saving {
        revision(&fields.shift_remove("revision")?).filter(|revision| *revision < MAX_REVISION)?
    } else {
        0
    };
    let ordered = [
        "invitation",
        "to",
        "bcc",
        "cc",
        "attachments",
        "subject",
        "body",
        "html",
        "inReplyTo",
        "threadId",
        "references",
        "sendUnknown",
        "replyReminderAt",
    ];
    if fields.keys().any(|key| !ordered.contains(&key.as_str())) {
        return None;
    }
    let to = strings(fields.get("to")?, 10_000)?;
    if to
        .iter()
        .map(|item| wire_json::units(item.as_str().unwrap()).count())
        .sum::<usize>()
        + to.len().saturating_sub(1)
        > 10_000
    {
        return None;
    }
    let body = bounded(fields.get("body")?, 1_000_000)?;
    bounded(fields.get("subject")?, 998)?;
    for (name, limit) in [("bcc", 320), ("cc", 320), ("references", 998)] {
        if let Some(value) = fields.get(name) {
            strings(value, limit)?;
        }
    }
    for (name, limit) in [("threadId", 100), ("inReplyTo", 998)] {
        if let Some(value) = fields.get(name) {
            bounded(value, limit)?;
        }
    }
    if let Some(value) = fields.get("html")
        && !compose_markup::matches(value.as_str()?, body)
    {
        return None;
    }
    if let Some(value) = fields.get("sendUnknown") {
        value.as_bool()?;
    }
    if let Some(value) = fields.get("replyReminderAt") {
        let timestamp = value.as_u64()?;
        if timestamp == 0 || timestamp > 8_640_000_000_000_000 {
            return None;
        }
    }
    if let Some(value) = fields.get("attachments") {
        attachments(value)?;
    }
    if let Some(value) = fields.get("invitation") {
        invitation(value)?;
    }
    Some((
        ordered
            .into_iter()
            .filter_map(|key| {
                fields
                    .shift_remove(key)
                    .map(|value| (key.to_owned(), value))
            })
            .collect(),
        revision,
    ))
}

pub fn validate_backup_content(value: Value) -> Option<()> {
    draft_content(value, false).map(|_| ())
}

fn bounded(value: &Value, limit: usize) -> Option<&str> {
    let value = value.as_str()?;
    (wire_json::units(value).take(limit + 1).count() <= limit).then_some(value)
}

fn strings(value: &Value, limit: usize) -> Option<&[Value]> {
    let values = value.as_array()?;
    (values.len() <= 100 && values.iter().all(|item| bounded(item, limit).is_some()))
        .then_some(values)
}

pub fn attachments(value: &Value) -> Option<()> {
    static MEDIA_TYPE: LazyLock<regex::Regex> = LazyLock::new(|| {
        regex::Regex::new(r"^[A-Za-z0-9_!#$&^.+-]+/[A-Za-z0-9_!#$&^.+-]+$").unwrap()
    });
    const MAX_TOTAL: u64 = 25 * 1024 * 1024;
    let values = value.as_array()?;
    if values.len() > 20 {
        return None;
    }
    let (mut total, mut inline) = (0, 0);
    for value in values {
        let file = value.as_object()?;
        let filename = bounded(file.get("filename")?, 255)?;
        let content_type = bounded(file.get("contentType")?, 127)?;
        if filename.is_empty()
            || matches!(filename, "." | "..")
            || filename
                .chars()
                .any(|c| c <= '\u{1f}' || matches!(c, '\u{7f}' | '/' | '\\' | ':'))
            || !MEDIA_TYPE.is_match(content_type)
        {
            return None;
        }
        if let Some(content) = file.get("content") {
            if file.len() != 3 {
                return None;
            }
            let decoded = base64::engine::general_purpose::STANDARD
                .decode(bounded(content, 699_052)?.as_bytes())
                .ok()?;
            let size = decoded.len() as u64;
            if size > 524_288 {
                return None;
            }
            inline += size;
            total += size;
        } else {
            if file.len() != 4 || !draft_id(file.get("id")?.as_str()?) {
                return None;
            }
            let size = file.get("size")?.as_f64()?;
            if !(0.0..=MAX_TOTAL as f64).contains(&size) || size.fract() != 0.0 {
                return None;
            }
            total += size as u64;
        }
    }
    (total <= MAX_TOTAL && inline <= 1_048_576).then_some(())
}

pub(crate) fn invitation(value: &Value) -> Option<()> {
    let invite = value.as_object()?;
    if invite.keys().any(|key| {
        !matches!(
            key.as_str(),
            "uid"
                | "sequence"
                | "method"
                | "organizer"
                | "attendees"
                | "title"
                | "start"
                | "end"
                | "allDay"
                | "location"
                | "notes"
                | "meetLink"
        )
    }) {
        return None;
    }
    let method = invite.get("method")?.as_str()?;
    if !matches!(method, "REQUEST" | "CANCEL" | "REPLY") {
        return None;
    }
    let sequence = invite.get("sequence")?.as_f64()?;
    if !(0.0..=2_147_483_647.0).contains(&sequence) || sequence.fract() != 0.0 {
        return None;
    }
    if invite_text(invite.get("uid")?, 255, false)?.is_empty()
        || invite_text(invite.get("title")?, 300, false)?.is_empty()
    {
        return None;
    }
    calendar_email(invite.get("organizer")?)?;
    let attendees = invite.get("attendees")?.as_array()?;
    if attendees.is_empty() || attendees.len() > 50 || (method == "REPLY" && attendees.len() != 1) {
        return None;
    }
    let mut identities = HashSet::new();
    for item in attendees {
        if item.as_object()?.len() != 2
            || !identities.insert(calendar_email(item.get("email")?)?.to_ascii_lowercase())
        {
            return None;
        }
        let response = item.get("response")?.as_str()?;
        if !matches!(
            response,
            "NEEDS-ACTION" | "ACCEPTED" | "TENTATIVE" | "DECLINED"
        ) || (method == "REPLY" && response == "NEEDS-ACTION")
        {
            return None;
        }
    }
    let all_day = invite.get("allDay")?.as_bool()?;
    if calendar_date(invite.get("end")?, all_day)? <= calendar_date(invite.get("start")?, all_day)?
    {
        return None;
    }
    if let Some(value) = invite.get("location") {
        invite_text(value, 300, false)?;
    }
    if let Some(value) = invite.get("notes") {
        invite_text(value, 5000, true)?;
    }
    if let Some(value) = invite.get("meetLink") {
        let value = invite_text(value, 2000, false)?;
        let url = url::Url::parse(value).ok()?;
        if value
            .chars()
            .any(|c| compose_markup::js_whitespace(c) || matches!(c, '<' | '>' | '"' | '\\'))
            || url.scheme() != "https"
            || !url.has_host()
            || !url.username().is_empty()
            || url.password().is_some()
        {
            return None;
        }
    }
    Some(())
}

fn invite_text(value: &Value, max: usize, allow_lf: bool) -> Option<&str> {
    let text = bounded(value, max)?;
    char::decode_utf16(wire_json::units(text))
        .all(|item| item.is_ok_and(|ch| !ch.is_control() || (allow_lf && ch == '\n')))
        .then_some(text)
}

fn calendar_email(value: &Value) -> Option<&str> {
    static EMAIL: LazyLock<regex::Regex> = LazyLock::new(|| {
        regex::Regex::new(r"(?i)^[a-z0-9_+-][a-z0-9._+-]*@(?:[a-z0-9][a-z0-9-]*\.)+[a-z]{2,}$")
            .unwrap()
    });
    let value = bounded(value, 320)?;
    (EMAIL.is_match(value) && !value.contains("..")).then_some(value)
}

fn calendar_date(value: &Value, all_day: bool) -> Option<&str> {
    static DATE: LazyLock<regex::Regex> =
        LazyLock::new(|| regex::Regex::new(r"^([0-9]{4})-([0-9]{2})-([0-9]{2})$").unwrap());
    static TIME: LazyLock<regex::Regex> = LazyLock::new(|| {
        regex::Regex::new(
            r"^([0-9]{4})-([0-9]{2})-([0-9]{2})T([0-9]{2}):([0-9]{2}):([0-9]{2})(?:\.000)?Z$",
        )
        .unwrap()
    });
    let text = value.as_str()?;
    let captures = if all_day {
        DATE.captures(text)
    } else {
        TIME.captures(text)
    }?;
    let year = captures[1].parse::<u16>().ok()?;
    let month = captures[2].parse::<u8>().ok()?;
    let day = captures[3].parse::<u8>().ok()?;
    let leap = year % 4 == 0 && (year % 100 != 0 || year % 400 == 0);
    let days = match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 if leap => 29,
        2 => 28,
        _ => return None,
    };
    if year == 0 || !(1..=days).contains(&day) {
        return None;
    }
    if !all_day && (&captures[4] > "23" || &captures[5] > "59" || &captures[6] > "59") {
        return None;
    }
    Some(if all_day { text } else { &text[..19] })
}

pub fn revision(value: &Value) -> Option<u64> {
    let value = value.as_f64()?;
    ((1.0..=MAX_REVISION as f64).contains(&value) && value.fract() == 0.0).then_some(value as u64)
}

pub fn account_id(account: &str) -> bool {
    !account.is_empty() && account.encode_utf16().count() <= 200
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
