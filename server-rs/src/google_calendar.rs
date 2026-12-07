use anyhow::{Context, Result, ensure};
use html5gum::{DefaultEmitter, Token, Tokenizer};
use laravel::{
    container::Inject,
    http::{Request, Response, StatusCode},
    routing::Params,
};
use serde_json::{Value, json};
use url::Url;

use crate::{
    app::Settings,
    calendar::{self, Range},
    drafts::{json_input, revision},
    http::handlers::{error, json_body, unreadable_store},
    outbox::Dispatch,
    providers::{gmail, string},
    store::Store,
    wire_json,
};

const API: &str = "https://www.googleapis.com/calendar/v3/";
const LIMIT: usize = 2 * 1024 * 1024;
const WRITE_FAILED: &str = "Google Calendar could not be checked. No automatic retry was made. Review the saved operation before trying again.";

pub struct OfferBusy {
    pub periods: Vec<(i64, i64)>,
    pub identities: Vec<(Value, Value)>,
}

pub async fn offer_busy(
    store: &Store,
    settings: &Settings,
    offer: &Value,
) -> Result<OfferBusy, calendar::Problem> {
    use crate::offers::{INVALID, iso};
    let unavailable = || {
        calendar::conflict(
            "An included Google calendar needs consent or is unavailable. No free times were confirmed. Reconnect explicitly in Calendar, or choose local-only mode.",
        )
    };
    let incomplete =
        || calendar::conflict("An included Google busy read failed. No free times were confirmed.");
    let offer_time = |key| calendar::timestamp(&offer[key], false).ok_or(INVALID);
    let buffer = offer["settings"]["bufferMinutes"].as_f64().ok_or(INVALID)? as i64 * 60_000;
    let (start, end) = (offer_time("from")? - buffer, offer_time("to")? + buffer);
    let (from, to) = (iso(start)?, iso(end)?);
    let selections = offer["google"].as_array().ok_or(INVALID)?;
    tokio::time::timeout(std::time::Duration::from_secs(60), async {
        let mut result = OfferBusy { periods: Vec::new(), identities: Vec::new() };
        for item in selections {
            let id = string(&item["accountId"]).map_err(|_| INVALID)?;
            let ids = item["calendarIds"].as_array().ok_or(INVALID)?;
            let (account, connection) = store.calendar_connection(&id).map_err(|_| incomplete())?;
            let account = account.filter(|account| account["provider"] == "gmail").ok_or_else(unavailable)?;
            let connection = connection.filter(|connection| connection["freeBusyAccess"] == true && ids.iter().all(|id|
                connection["calendars"].as_array().is_some_and(|list| list.iter().any(|calendar| calendar["id"] == *id))
            )).ok_or_else(unavailable)?;
            let access = gmail::authenticate(store, settings, &account).await.map_err(|_| incomplete())?;
            let identity = request(Url::parse("https://gmail.googleapis.com/gmail/v1/users/me/profile?fields=emailAddress").map_err(|_| incomplete())?, &access)
                .await.map_err(|_| incomplete())?;
            if !matches!((identity["emailAddress"].as_str(), account["email"].as_str()), (Some(a), Some(b)) if a.eq_ignore_ascii_case(b)) {
                return Err(calendar::conflict("Google account identity changed. No free times were confirmed."));
            }
            let request = gmail::client().map_err(|_| incomplete())?.post(endpoint(&["freeBusy"]).map_err(|_| incomplete())?).json(&json!({
                "timeMin":from,"timeMax":to,"calendarExpansionMax":50,"groupExpansionMax":1,
                "items":ids.iter().map(|id| json!({"id":id})).collect::<Vec<_>>(),
            }));
            let data = send(request, &access).await.map_err(|reason| calendar::conflict(match reason {
                "needs-consent" => "An included Google account needs consent. No free times were confirmed.",
                "api-disabled" => "Google Calendar API is disabled. No free times were confirmed.",
                _ => incomplete().1,
            }))?;
            if calendar::timestamp(&data["timeMin"], false) != Some(start) || calendar::timestamp(&data["timeMax"], false) != Some(end) {
                return Err(calendar::conflict("Google busy data did not confirm the requested window. No free times were confirmed."));
            }
            if data["groups"].as_object().is_some_and(|groups| !groups.is_empty()) {
                return Err(calendar::conflict("Included Google calendars changed or returned incomplete data. No free times were confirmed."));
            }
            for id in ids {
                let entry = &data["calendars"][id.as_str().ok_or(INVALID)?];
                if entry["errors"].as_array().is_some_and(|errors| !errors.is_empty()) { return Err(incomplete()); }
                let periods = entry["busy"].as_array().ok_or_else(incomplete)?;
                let invalid = || calendar::conflict("Google busy data is incomplete or exceeds the safe limit. No free times were confirmed.");
                for period in periods {
                    let bounds = || Some((calendar::timestamp(&period["start"], false)?,calendar::timestamp(&period["end"], false)?));
                    let (start,end) = bounds().filter(|(start,end)| end > start && period.as_object().is_some_and(|o| o.len() == 2)).ok_or_else(invalid)?;
                    if result.periods.len() >= 10_000 { return Err(invalid()); }
                    result.periods.push((start,end));
                }
            }
            result.identities.push((account,connection));
        }
        Ok(result)
    }).await.unwrap_or_else(|_| Err(incomplete()))
}

pub struct Rsvp {
    pub event_id: String,
    pub fingerprint: Option<String>,
    pub request_id: String,
    pub answer: &'static str,
    reconcile: bool,
}

impl Rsvp {
    fn parse(request: &Request, invitation: bool) -> Option<Self> {
        let input = json_input(request)?;
        let selector = if invitation { "fingerprint" } else { "eventId" };
        let fields = input.as_object()?;
        if !fields.keys().all(|key| {
            key == selector || matches!(key.as_str(), "requestId" | "response" | "reconcile")
        }) || fields
            .get("reconcile")
            .is_some_and(|value| !value.is_boolean())
        {
            return None;
        }
        let selection = input[selector].as_str()?;
        if invitation && wire_json::units(selection).count() != 64
            || !invitation && wire_json::units(selection).count() > 200
        {
            return None;
        }
        let answer = match (invitation, input["response"].as_str()?) {
            (true, "ACCEPTED") | (false, "accepted") => "accepted",
            (true, "DECLINED") | (false, "declined") => "declined",
            (true, "TENTATIVE") | (false, "tentative") => "tentative",
            _ => return None,
        };
        let request_id = input["requestId"]
            .as_str()
            .filter(|id| crate::drafts::draft_id(id))?
            .to_owned();
        Some(Self {
            event_id: if invitation {
                String::new()
            } else {
                selection.to_owned()
            },
            fingerprint: invitation.then(|| selection.to_owned()),
            request_id,
            answer,
            reconcile: input["reconcile"] == true,
        })
    }
}

pub async fn rsvp(
    store: Inject<Store>,
    settings: Inject<Settings>,
    dispatch: Inject<Dispatch>,
    Params(id): Params<String>,
    request: Request,
) -> Response {
    respond(store, settings, dispatch, id, Rsvp::parse(&request, false)).await
}

pub async fn invitation_rsvp(
    store: Inject<Store>,
    settings: Inject<Settings>,
    dispatch: Inject<Dispatch>,
    Params(id): Params<String>,
    request: Request,
) -> Response {
    respond(store, settings, dispatch, id, Rsvp::parse(&request, true)).await
}

async fn respond(
    store: Inject<Store>,
    settings: Inject<Settings>,
    dispatch: Inject<Dispatch>,
    id: String,
    input: Option<Rsvp>,
) -> Response {
    let Some(input) = input else {
        return error(
            StatusCode::BAD_REQUEST,
            "Invalid calendar request. Check fields, times and time zone.",
        );
    };
    calendar::calendar_read(
        tokio::spawn(async move {
            Ok(respond_to_event(&store, &settings, &dispatch, &id, &input)
                .await
                .map(|value| (StatusCode::OK, value)))
        })
        .await,
    )
}

async fn respond_to_event(
    store: &Store,
    settings: &Settings,
    dispatch: &Dispatch,
    id: &str,
    input: &Rsvp,
) -> Result<Value, calendar::Problem> {
    let (account, connection, cached) = store.google_rsvp_target(id, input)?;
    let _work = dispatch
        .admit()
        .map_err(|message| (StatusCode::SERVICE_UNAVAILABLE, message))?;
    let access = checked_identity(store, settings, &account, &connection).await?;
    let (saved, _) =
        store.google_rsvp_operation(&account, &connection, &cached, id, input, false)?;
    if let Some(saved) = &saved
        && (saved["state"] == "complete" || !input.reconcile)
    {
        return Ok(saved.clone());
    }
    let fail = || calendar::conflict(WRITE_FAILED);
    let calendar_id = string(&cached["calendarId"]).map_err(|_| fail())?;
    let remote = string(&cached["remoteId"]).map_err(|_| fail())?;
    let account_id = string(&account["id"]).map_err(|_| fail())?;
    let mut url = endpoint(&["calendars", &calendar_id, "events", &remote]).map_err(|_| fail())?;
    let current = request(url.clone(), &access).await.map_err(|_| fail())?;
    let own = checked_attendee(&current, &cached, &account)?;
    let display = json!({"id":cached["calendarId"],"name":"Google Calendar"});
    let (operation, result) = if input.reconcile {
        let (saved, _) =
            store.google_rsvp_operation(&account, &connection, &cached, id, input, false)?;
        let saved =
            saved.ok_or_else(|| calendar::conflict("No submitted response to reconcile."))?;
        let result = if current["attendees"][own]["responseStatus"] == input.answer {
            event(&current, &account_id, &display)
        } else {
            None
        };
        (saved, result)
    } else {
        let mut attendees = current["attendees"].clone();
        attendees[own]["responseStatus"] = input.answer.into();
        let etag = reqwest::header::HeaderValue::from_str(current["etag"].as_str().unwrap())
            .map_err(|_| fail())?;
        url.query_pairs_mut().append_pair("sendUpdates", "all");
        let request = gmail::client()
            .map_err(|_| fail())?
            .patch(url)
            .header(reqwest::header::IF_MATCH, etag)
            .json(&json!({"attendees":attendees}));
        let (operation, created) =
            store.google_rsvp_operation(&account, &connection, &cached, id, input, true)?;
        let operation = operation.ok_or_else(fail)?;
        if !created {
            return Ok(operation);
        }
        let result = send(request, &access).await.ok().and_then(|updated| {
            let own = checked_attendee(&updated, &cached, &account).ok()?;
            if updated["attendees"][own]["responseStatus"] != input.answer {
                return None;
            }
            event(&updated, &account_id, &display)
        });
        (operation, result)
    };
    Ok(result
        .and_then(|event| {
            store
                .complete_google_operation(&account, &connection, &operation, event)
                .ok()
        })
        .unwrap_or(operation))
}

fn checked_attendee(
    current: &Value,
    cached: &Value,
    account: &Value,
) -> Result<usize, calendar::Problem> {
    let changed = || {
        calendar::conflict(
            "Google event identity or attendee list changed. Sync and review before responding.",
        )
    };
    let organizer = |address: &Value| address.as_str().map(str::to_lowercase);
    let attendees = current["attendees"].as_array().ok_or_else(changed)?;
    if current["id"] != cached["remoteId"]
        || current["iCalUID"] != cached["uid"]
        || (cached.get("sequence").is_some()
            && current["sequence"].as_i64().unwrap_or(0)
                != cached["sequence"].as_i64().unwrap_or(0))
        || organizer(&current["organizer"]["email"]) != organizer(&cached["organizer"])
        || current["status"] == "cancelled"
        || current["recurringEventId"]
            .as_str()
            .is_some_and(|value| !value.is_empty())
        || current["recurrence"]
            .as_array()
            .is_some_and(|value| !value.is_empty())
        || current["attendeesOmitted"] == true
        || current["etag"].as_str().is_none_or(str::is_empty)
        || attendees.len() > 50
    {
        return Err(changed());
    }
    let email = account["email"]
        .as_str()
        .filter(|email| !email.is_empty())
        .ok_or_else(changed)?;
    let mut matches = attendees.iter().enumerate().filter(|(_, person)| {
        person["self"] == true
            && person["email"]
                .as_str()
                .is_some_and(|value| value.eq_ignore_ascii_case(email))
    });
    let own = matches.next().ok_or_else(changed)?.0;
    if matches.next().is_some() {
        return Err(changed());
    }
    Ok(own)
}

pub async fn insert(
    store: Inject<Store>,
    settings: Inject<Settings>,
    dispatch: Inject<Dispatch>,
    Params(id): Params<String>,
    request: Request,
) -> Response {
    let Some(input) = json_input(&request).filter(|input| {
        input.as_object().is_some_and(|fields| {
            fields
                .keys()
                .all(|key| matches!(key.as_str(), "revision" | "reconcile"))
                && fields.get("reconcile").is_none_or(Value::is_boolean)
                && revision(&input["revision"]).is_some_and(|n| n > 0)
        })
    }) else {
        return error(
            StatusCode::BAD_REQUEST,
            "Invalid calendar request. Check fields, times and time zone.",
        );
    };
    let expected = revision(&input["revision"]).unwrap();
    let reconcile = input["reconcile"] == true;
    calendar::calendar_read(
        tokio::spawn(async move {
            let outcome = async {
                let (account, connection) = store.google_insert_account(&id)?;
                let _work = dispatch
                    .admit()
                    .map_err(|message| (StatusCode::SERVICE_UNAVAILABLE, message))?;
                let access = checked_identity(&store, &settings, &account, &connection).await?;
                let (operation, write) =
                    store.begin_google_insert(&account, &connection, &id, expected, reconcile)?;
                let Some(write) = write else {
                    return Ok((StatusCode::OK, operation));
                };
                let remote =
                    string(&operation["remoteId"]).map_err(|_| calendar::conflict(WRITE_FAILED))?;
                let mut url = endpoint(&["calendars", "primary", "events"])
                    .map_err(|_| calendar::conflict(WRITE_FAILED))?;
                let client = gmail::client().map_err(|_| calendar::conflict(WRITE_FAILED))?;
                let request = if reconcile {
                    url = endpoint(&["calendars", "primary", "events", &remote])
                        .map_err(|_| calendar::conflict(WRITE_FAILED))?;
                    client.get(url)
                } else {
                    url.query_pairs_mut()
                        .extend_pairs([("sendUpdates", "all"), ("conferenceDataVersion", "1")]);
                    client.post(url).json(&write)
                };
                let result = send(request, &access).await.ok().and_then(|value| {
                    if value["id"] != operation["remoteId"]
                        || (reconcile
                            && value["extendedProperties"]["private"]["emc2Operation"]
                                != operation["id"])
                    {
                        return None;
                    }
                    event(
                        &value,
                        account["id"].as_str()?,
                        &json!({"id":"primary","name":"Google Calendar"}),
                    )
                });
                let result = if let Some(event) = result {
                    store
                        .complete_google_operation(&account, &connection, &operation, event)
                        .unwrap_or(operation)
                } else {
                    operation
                };
                Ok((StatusCode::OK, result))
            }
            .await;
            Ok(outcome)
        })
        .await,
    )
}

async fn checked_identity(
    store: &Store,
    settings: &Settings,
    account: &Value,
    connection: &Value,
) -> Result<String, calendar::Problem> {
    let fail = || calendar::conflict(WRITE_FAILED);
    let access = gmail::authenticate(store, settings, account)
        .await
        .map_err(|_| fail())?;
    let identity = request(
        Url::parse("https://gmail.googleapis.com/gmail/v1/users/me/profile?fields=emailAddress")
            .map_err(|_| fail())?,
        &access,
    )
    .await
    .map_err(|_| fail())?;
    if !matches!((identity["emailAddress"].as_str(), account["email"].as_str()), (Some(a), Some(b)) if a.eq_ignore_ascii_case(b))
        || !store
            .google_connection_current(account, connection)
            .unwrap_or(false)
    {
        return Err(calendar::conflict(
            "Google identity changed. Reconnect the selected account.",
        ));
    }
    Ok(access)
}

pub async fn sync(
    store: Inject<Store>,
    settings: Inject<Settings>,
    dispatch: Inject<Dispatch>,
    Params(account_id): Params<String>,
    request: Request,
) -> Response {
    let range = json_input(&request)
        .filter(|input| input.as_object().is_some_and(|fields| fields.len() == 2))
        .ok_or((
            StatusCode::BAD_REQUEST,
            "Invalid calendar request. Check fields, times and time zone.",
        ))
        .and_then(|input| calendar::calendar_range(input["from"].as_str(), input["to"].as_str()));
    let range = match range {
        Ok(range) => range,
        Err((status, message)) => return error(status, message),
    };
    match tokio::spawn(async move {
        let read = store.clone();
        let Ok(Ok((account, connection))) =
            tokio::task::spawn_blocking(move || read.calendar_connection(&account_id)).await
        else {
            return unreadable_store();
        };
        let Some(account) = account.filter(|value| value["provider"] == "gmail") else {
            return error(StatusCode::NOT_FOUND, "Choose a Gmail account.");
        };
        let Some(connection) = connection.filter(|value| value["access"] == true) else {
            return error(
                StatusCode::CONFLICT,
                "Connect Google Calendar and grant calendar access first.",
            );
        };
        let Ok(_work) = dispatch.admit() else {
            return json_body(r#"{"ok":false}"#.into());
        };
        let result = tokio::time::timeout(std::time::Duration::from_secs(60), async {
            let access = gmail::authenticate(&store, &settings, &account)
                .await
                .map_err(|_| "sync-failed")?;
            fetch_window(&access, &connection, &range).await
        })
        .await
        .unwrap_or(Err("sync-failed"));
        match tokio::task::spawn_blocking(move || {
            store.save_calendar_window(&account, &connection, &range, result)
        })
        .await
        {
            Ok(Ok(ok)) => json_body(wire_json::encode(&json!({"ok":ok}))),
            _ => unreadable_store(),
        }
    })
    .await
    {
        Ok(response) => response,
        Err(_) => unreadable_store(),
    }
}

fn opaque(value: &Value) -> Option<String> {
    let value = string(value).ok()?;
    (!value.is_empty()
        && value.encode_utf16().count() <= 1024
        && !value
            .bytes()
            .any(|b| b <= b' ' || matches!(b, b'<' | b'>' | 127)))
    .then_some(value)
}

fn plain(value: &Value, limit: usize) -> String {
    let Ok(value) = string(value) else {
        return String::new();
    };
    let value = String::from_utf16_lossy(&value.encode_utf16().take(20000).collect::<Vec<_>>());
    let mut emitter = DefaultEmitter::default();
    emitter.naively_switch_states(true);
    let mut output = String::new();
    let mut hidden = 0usize;
    for token in Tokenizer::new_with_emitter(value.as_str(), emitter).flatten() {
        match token {
            Token::StartTag(tag) => match tag.name.as_slice() {
                b"script" | b"style" => hidden += 1,
                b"br" | b"p" | b"div" => output.push('\n'),
                _ => {}
            },
            Token::EndTag(tag) if matches!(tag.name.as_slice(), b"script" | b"style") => {
                hidden = hidden.saturating_sub(1)
            }
            Token::String(text) if hidden == 0 => {
                output.push_str(&String::from_utf8_lossy(&text.value))
            }
            _ => {}
        }
    }
    output.retain(|ch| !matches!(ch, '\0'..='\x08' | '\x0b'..='\x0c' | '\x0e'..='\x1f' | '\x7f' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}'));
    wire_json::from_units(
        output
            .trim_matches(crate::compose_markup::js_whitespace)
            .encode_utf16()
            .take(limit),
    )
}

fn https(value: &Value) -> Option<String> {
    let value = string(value).ok()?;
    let url = Url::parse(&value).ok()?;
    (value.encode_utf16().count() <= 2000
        && url.as_str().len() <= 2000
        && url.scheme() == "https"
        && url.username().is_empty()
        && url.password().is_none())
    .then(|| wire_json::literal(url.as_str()))
}

fn person(value: &Value) -> Option<Value> {
    let email = plain(&value["email"], 320);
    if !crate::contacts::valid_email(&email) {
        return None;
    }
    let mut result =
        json!({"email":email,"self":value["self"] == true,"organizer":value["organizer"] == true});
    let name = plain(&value["displayName"], 200);
    if !name.is_empty() {
        result["name"] = name.into();
    }
    if matches!(
        value["responseStatus"].as_str(),
        Some("accepted" | "tentative" | "declined" | "needsAction")
    ) {
        result["response"] = value["responseStatus"].clone();
    }
    Some(result)
}

fn event(value: &Value, account: &str, calendar: &Value) -> Option<Value> {
    let remote = opaque(&value["id"])?;
    if value["status"] == "cancelled" {
        return None;
    }
    let all_day = value["start"]["date"]
        .as_str()
        .is_some_and(|s| !s.is_empty());
    let key = if all_day { "date" } else { "dateTime" };
    let (start, end) = (&value["start"][key], &value["end"][key]);
    if start.as_str()?.len() > 64
        || end.as_str()?.len() > 64
        || calendar::timestamp(end, all_day)? <= calendar::timestamp(start, all_day)?
    {
        return None;
    }
    let title = plain(&value["summary"], 300);
    let attendees: Vec<_> = value["attendees"]
        .as_array()
        .into_iter()
        .flatten()
        .take(50)
        .filter_map(person)
        .collect();
    let id = format!(
        "google:{}",
        calendar::window_key(
            account,
            calendar["id"].as_str()?,
            &wire_json::literal(&remote)
        )
    );
    let mut result = json!({"id":id,"source":"google","accountId":account,"remoteId":wire_json::literal(&remote),
        "calendarId":calendar["id"],"calendarName":calendar["name"],"title":if title.is_empty() { "Untitled event".into() } else { title },
        "start":start,"end":end,"allDay":all_day,"attendees":attendees,"revision":1,
        "updatedAt":value["updated"].as_str().and_then(calendar::instant).map_or(0, |stamp| stamp.timestamp_millis())});
    if let Some(uid) = opaque(&value["iCalUID"]) {
        result["uid"] = wire_json::literal(&uid).into();
    }
    if let Some(owner) = person(&value["organizer"]) {
        result["organizer"] = owner["email"].clone();
    }
    if let Some(sequence) = value["sequence"]
        .as_i64()
        .filter(|n| n.unsigned_abs() <= 9_007_199_254_740_991)
    {
        result["sequence"] = sequence.into();
    }
    for (key, max) in [("location", 300), ("description", 5000)] {
        let text = plain(&value[key], max);
        if !text.is_empty() {
            result[key] = text.into();
        }
    }
    let video = value["conferenceData"]["entryPoints"]
        .as_array()
        .into_iter()
        .flatten()
        .find(|point| point["entryPointType"] == "video");
    if let Some(link) =
        https(&value["hangoutLink"]).or_else(|| video.and_then(|point| https(&point["uri"])))
    {
        result["meetLink"] = link.into();
    }
    if let Some(link) = https(&value["htmlLink"]) {
        result["htmlLink"] = link.into();
    }
    if let Some(response) = attendees
        .iter()
        .find(|person| person["self"] == true)
        .and_then(|person| person.get("response"))
    {
        result["myResponse"] = response.clone();
    }
    Some(result)
}

fn failure(status: reqwest::StatusCode, value: &Value) -> &'static str {
    let error = &value["error"];
    if matches!(error.as_str(), Some("invalid_grant" | "invalid_token")) {
        return "needs-consent";
    }
    let reasons = ["errors", "details"]
        .into_iter()
        .flat_map(|key| error[key].as_array().into_iter().flatten());
    if reasons.clone().any(|item| {
        matches!(
            item["reason"].as_str(),
            Some("accessNotConfigured" | "SERVICE_DISABLED")
        )
    }) {
        return "api-disabled";
    }
    if status.as_u16() == 401
        || status.as_u16() == 403
            && (error["status"] == "PERMISSION_DENIED"
                || reasons
                    .into_iter()
                    .any(|item| item["reason"] == "insufficientPermissions"))
    {
        return "needs-consent";
    }
    "sync-failed"
}

async fn request(url: Url, access: &str) -> std::result::Result<Value, &'static str> {
    send(gmail::client().map_err(|_| "sync-failed")?.get(url), access).await
}

async fn send(
    request: reqwest::RequestBuilder,
    access: &str,
) -> std::result::Result<Value, &'static str> {
    let mut response = request
        .bearer_auth(access)
        .timeout(std::time::Duration::from_secs(10))
        .send()
        .await
        .map_err(|_| "sync-failed")?;
    let status = response.status();
    let mut bytes = Vec::new();
    while let Some(chunk) = response.chunk().await.map_err(|_| "sync-failed")? {
        if chunk.len() > LIMIT - bytes.len() {
            return Err("sync-failed");
        }
        bytes.extend_from_slice(&chunk);
    }
    let value = wire_json::decode(&bytes);
    if !status.is_success() {
        return Err(failure(status, &value.unwrap_or_default()));
    }
    value.map_err(|_| "sync-failed")
}

fn endpoint(segments: &[&str]) -> Result<Url> {
    let mut url = Url::parse(API)?;
    ensure!(
        segments.iter().all(|item| !matches!(*item, "." | "..")),
        "Invalid calendar path"
    );
    url.path_segments_mut()
        .map_err(|_| anyhow::anyhow!("Invalid calendar base"))?
        .pop_if_empty()
        .extend(segments);
    Ok(url)
}

fn next_page(
    data: &Value,
    previous: &Option<String>,
) -> std::result::Result<Option<String>, &'static str> {
    if data["nextPageToken"].is_null() || data["nextPageToken"] == "" {
        return Ok(None);
    }
    let token = opaque(&data["nextPageToken"]).ok_or("sync-failed")?;
    if previous.as_ref() == Some(&token) {
        return Err("sync-failed");
    }
    Ok(Some(token))
}

pub struct Window {
    pub calendars: Vec<Value>,
    pub selected: Vec<Value>,
    pub events: Vec<Value>,
}

async fn fetch_window(
    access: &str,
    connection: &Value,
    range: &Range,
) -> std::result::Result<Window, &'static str> {
    let mut calendars: Vec<Value> = Vec::new();
    let mut page: Option<String> = None;
    for _ in 0..5 {
        let mut url = endpoint(&["users", "me", "calendarList"]).map_err(|_| "sync-failed")?;
        url.query_pairs_mut().append_pair("maxResults", "100");
        if let Some(token) = &page {
            url.query_pairs_mut().append_pair("pageToken", token);
        }
        let data = request(url, access).await?;
        for item in data["items"].as_array().into_iter().flatten() {
            let Some(id) = opaque(&item["id"]).map(|id| wire_json::literal(&id)) else {
                continue;
            };
            if item["deleted"] == true || calendars.iter().any(|old| old["id"] == id) {
                continue;
            }
            let name = plain(
                if item["summaryOverride"]
                    .as_str()
                    .is_some_and(|s| !s.is_empty())
                {
                    &item["summaryOverride"]
                } else {
                    &item["summary"]
                },
                300,
            );
            calendars.push(json!({"id":id,"name":if name.is_empty() {"Calendar".into()} else {name},"selected":item["selected"] == true || item["primary"] == true}));
            if calendars.len() > 500 {
                return Err("sync-failed");
            }
        }
        page = next_page(&data, &page)?;
        if page.is_none() {
            break;
        }
    }
    if page.is_some() {
        return Err("sync-failed");
    }
    let selected: Vec<_> = match connection.get("selectedIds") {
        Some(ids) => ids
            .as_array()
            .ok_or("sync-failed")?
            .iter()
            .filter(|id| calendars.iter().any(|calendar| &calendar["id"] == *id))
            .cloned()
            .collect(),
        None => calendars
            .iter()
            .filter(|item| item["selected"] == true)
            .take(20)
            .map(|item| item["id"].clone())
            .collect(),
    };
    if selected.len() > 20 {
        return Err("sync-failed");
    }
    let (mut events, mut count) = (serde_json::Map::new(), 0);
    for calendar in calendars
        .iter()
        .filter(|calendar| selected.contains(&calendar["id"]))
    {
        let id = string(&calendar["id"]).map_err(|_| "sync-failed")?;
        let mut page: Option<String> = None;
        for _ in 0..10 {
            let mut url = endpoint(&["calendars", &id, "events"]).map_err(|_| "sync-failed")?;
            url.query_pairs_mut().extend_pairs([
                ("timeMin", range.from.as_str()),
                ("timeMax", range.to.as_str()),
                ("singleEvents", "true"),
                ("showDeleted", "false"),
                ("maxResults", "250"),
                ("maxAttendees", "50"),
            ]);
            if let Some(token) = &page {
                url.query_pairs_mut().append_pair("pageToken", token);
            }
            let data = request(url, access).await?;
            for item in data["items"].as_array().into_iter().flatten() {
                count += 1;
                if count > 5000 {
                    return Err("sync-failed");
                }
                if let Some(event) = event(
                    item,
                    connection["accountId"].as_str().ok_or("sync-failed")?,
                    calendar,
                ) {
                    let id = event["id"]
                        .as_str()
                        .context("Missing event ID")
                        .map_err(|_| "sync-failed")?
                        .to_owned();
                    events.insert(id, event);
                }
            }
            page = next_page(&data, &page)?;
            if page.is_none() {
                break;
            }
        }
        if page.is_some() {
            return Err("sync-failed");
        }
    }
    Ok(Window {
        calendars,
        selected,
        events: events.into_iter().map(|(_, event)| event).collect(),
    })
}
