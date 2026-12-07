use std::{collections::HashSet, sync::LazyLock};

use chrono::{DateTime, NaiveDate, SecondsFormat, Utc};
use jiff::{Timestamp, tz::TimeZone};
use laravel::{
    container::Inject,
    http::{Request, Response, StatusCode},
    routing::{Params, Router},
};
use regex::Regex;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use uuid::Uuid;

use crate::{
    drafts::{MAX_REVISION, json_input, revision},
    http::handlers::{error, json_body, unreadable_store},
    mail_summary::COLLATION,
    outbox::{Dispatch, PAUSED},
    store::Store,
    wire_json,
};

const INVALID: &str = "Invalid calendar request. Check fields, times and time zone.";
const DAY: i64 = 86_400_000;

pub fn routes(router: &mut Router) {
    crate::invitations::routes(router);
    router.get("/api/calendar/events", list);
    router.post("/api/calendar/events", create);
    router.patch("/api/calendar/events/{id}", edit);
    router.delete("/api/calendar/events/{id}", delete);
    router.get("/api/calendar/work-sessions", list_sessions);
    router.get("/api/calendar/work-sessions/{id}", read_session);
    router.post("/api/calendar/work-sessions", create_session);
    router.patch("/api/calendar/work-sessions/{id}", edit_session);
    router.post("/api/calendar/work-sessions/{id}/finish", finish_session);
    router.delete("/api/calendar/work-sessions/{id}", remove_session);
    router.get("/api/calendar/operations", list_operations);
    router.patch("/api/calendar/google/{account_id}", select_calendars);
    router.post(
        "/api/calendar/events/{id}/google",
        crate::google_calendar::insert,
    );
    router.post(
        "/api/calendar/google/{account_id}/rsvp",
        crate::google_calendar::rsvp,
    );
    router.post(
        "/api/calendar/google/{account_id}/sync",
        crate::google_calendar::sync,
    );
    router.get("/api/calendar/offers", list_offers);
    crate::offers::routes(router);
    router.put("/api/calendar/availability", save_availability);
}

async fn list_offers(store: Inject<Store>, request: Request) -> Response {
    let Some(id) = query_id(&request, "sourceMailId") else {
        return error(
            StatusCode::BAD_REQUEST,
            "Invalid availability request. Check settings, dates and busy-data limits.",
        );
    };
    calendar_read(tokio::task::spawn_blocking(move || store.calendar_offers(&id)).await)
}

pub(crate) fn availability_settings(input: &Value) -> bool {
    static TIME: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"\A(?:[01][0-9]|2[0-3]):[0-5][0-9]\z").unwrap());
    static ZONE: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"\A[A-Za-z][A-Za-z0-9_+/-]*\z").unwrap());
    let Some(fields) = input.as_object().filter(|fields| fields.len() == 6) else {
        return false;
    };
    let integer = |value: &Value, min: u64, max: u64| {
        value
            .as_f64()
            .filter(|n| n.fract() == 0.0 && *n >= min as f64 && *n <= max as f64)
            .map(|n| n as u64)
    };
    let Some(days) = fields.get("days").and_then(Value::as_array) else {
        return false;
    };
    let mut seen = HashSet::new();
    if !(1..=7).contains(&days.len())
        || !days
            .iter()
            .all(|day| integer(day, 0, 6).is_some_and(|day| seen.insert(day)))
    {
        return false;
    }
    matches!((input["start"].as_str(), input["end"].as_str()),
        (Some(start), Some(end)) if TIME.is_match(start) && TIME.is_match(end) && start < end)
        && integer(&input["durationMinutes"], 5, 480).is_some()
        && integer(&input["bufferMinutes"], 0, 120).is_some()
        && input["timeZone"].as_str().is_some_and(|zone| {
            zone.len() <= 100 && ZONE.is_match(zone) && jiff::tz::db().get(zone).is_ok()
        })
}

async fn save_availability(
    store: Inject<Store>,
    dispatch: Inject<Dispatch>,
    request: Request,
) -> Response {
    let Some(input) = json_input(&request).filter(availability_settings) else {
        return error(
            StatusCode::BAD_REQUEST,
            "Check working days, hours, meeting length, buffer and IANA time zone.",
        );
    };
    match tokio::task::spawn_blocking(move || {
        dispatch.while_running(|| store.save_availability(&input).map(|()| input))
    })
    .await
    {
        Ok(Some(Ok(input))) => json_body(wire_json::encode(&input)),
        Ok(None) => error(StatusCode::SERVICE_UNAVAILABLE, PAUSED),
        _ => error(
            StatusCode::INTERNAL_SERVER_ERROR,
            "The mail store could not be written.",
        ),
    }
}

pub type Problem = (StatusCode, &'static str);
pub type Outcome = Result<(StatusCode, Value), Problem>;

pub enum Change {
    Create(String, Value),
    Edit(String, u64, Value),
    Delete(String, u64),
}

pub enum SessionChange {
    Create(String, String, u64, SessionTimes),
    Edit(String, u64, u64, SessionTimes),
    Transition(String, u64, &'static str),
}

pub struct SessionTimes {
    pub start: String,
    pub end: String,
    pub busy: bool,
    pub zone: String,
    time_zone: TimeZone,
    interval: (i64, i64),
}

pub const PARENT_UNAVAILABLE: &str = "Task is closed or its source/account is unavailable or changed. Scheduling is paused; local finish and removal remain available.";

pub fn conflict(message: &'static str) -> Problem {
    (StatusCode::CONFLICT, message)
}

pub fn session_metadata(event: &Value) -> Result<&Value, Problem> {
    let meta = &event["workSession"];
    if meta.as_object().is_some_and(|fields| fields.len() == 4)
        && meta["commitmentId"]
            .as_str()
            .is_some_and(|id| bounded(id, 300))
        && meta["busy"].is_boolean()
        && matches!(
            meta["status"].as_str(),
            Some("planned" | "finished" | "removed")
        )
        && meta["creationInput"].as_str().is_some_and(|hash| {
            hash.len() == 64
                && hash
                    .bytes()
                    .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
        })
        && event["source"] == "local"
        && event["allDay"] == false
        && ["accountId", "sourceMailId"]
            .iter()
            .all(|field| event[field].as_str().is_some_and(|val| !val.is_empty()))
        && event["attendees"].as_array().is_some_and(Vec::is_empty)
        && [
            "remoteId",
            "calendarId",
            "calendarName",
            "htmlLink",
            "meetLink",
            "uid",
            "organizer",
            "sequence",
            "myResponse",
            "cancelled",
        ]
        .iter()
        .all(|field| event.get(field).is_none())
        && span(event).is_some_and(|(start, end)| start < end)
    {
        return Ok(meta);
    }
    Err(conflict(
        "Work session metadata is unavailable. Scheduling is paused; review saved work.",
    ))
}

fn bounded(value: &str, max: usize) -> bool {
    !value.is_empty() && wire_json::units(value).take(max + 1).count() <= max
}

impl SessionTimes {
    fn parse(input: &Value) -> Option<Self> {
        let start = instant(input["start"].as_str()?)?;
        let end = instant(input["end"].as_str()?)?;
        let zone = input["timeZone"]
            .as_str()
            .filter(|zone| bounded(zone, 100) && !zone.starts_with(['+', '-']))?;
        Some(Self {
            start: start.to_rfc3339_opts(SecondsFormat::Millis, true),
            end: end.to_rfc3339_opts(SecondsFormat::Millis, true),
            busy: input["busy"].as_bool()?,
            zone: zone.into(),
            time_zone: jiff::tz::db().get(zone).ok()?,
            interval: (start.timestamp_millis(), end.timestamp_millis()),
        })
    }

    pub fn check(&self, events: Vec<Value>, exclude: Option<&str>) -> Result<(), Problem> {
        let (start, end) = self.interval;
        if start >= end {
            return Err((
                StatusCode::BAD_REQUEST,
                "The event must end after it starts.",
            ));
        }
        if end - start > 14 * DAY {
            return Err((StatusCode::BAD_REQUEST, "Events can last at most 14 days."));
        }
        let mut busy_events = Vec::new();
        for event in events {
            let busy = if event.get("workSession").is_some() {
                let metadata = session_metadata(&event)?;
                metadata["status"] == "planned" && metadata["busy"] == true
            } else {
                event["cancelled"] != true && event["myResponse"] != "declined"
            };
            if busy && event["id"].as_str() != exclude {
                busy_events.push(event);
            }
        }
        if busy_events.len() > 10_000 {
            return Err(conflict(
                "Too many local events to check availability safely.",
            ));
        }
        let mut overlaps = false;
        for event in busy_events {
            let bounds = if event["allDay"] == true {
                (
                    self.day_start(&event["start"])?,
                    self.day_start(&event["end"])?,
                )
            } else {
                let Some(bounds) = span(&event) else { continue };
                bounds
            };
            overlaps |= bounds.0 < end && bounds.1 > start;
        }
        if self.busy && overlaps {
            return Err(conflict(
                "This time overlaps a busy local event. Google calendars are excluded. Choose another time or Free.",
            ));
        }
        Ok(())
    }

    fn day_start(&self, value: &Value) -> Result<i64, Problem> {
        day_start(&self.time_zone, value)
    }
}

pub(crate) fn day_start(zone: &TimeZone, value: &Value) -> Result<i64, Problem> {
    let nominal = timestamp(value, true).ok_or((StatusCode::BAD_REQUEST, INVALID))?;
    let day = value.as_str().unwrap();
    let local = |millis| -> Result<_, Problem> {
        Ok(Timestamp::from_millisecond(millis)
            .map_err(|_| (StatusCode::BAD_REQUEST, INVALID))?
            .to_zoned_datetime(zone.clone())
            .date()
            .to_string())
    };
    let (mut lo, mut hi) = (nominal - 36 * 3_600_000, nominal + 36 * 3_600_000);
    while hi - lo > 1 {
        let mid = lo + (hi - lo) / 2;
        if local(mid)?.as_str() < day {
            lo = mid;
        } else {
            hi = mid;
        }
    }
    if local(hi)? != day {
        return Err((
            StatusCode::BAD_REQUEST,
            "This calendar date does not exist in the chosen time zone.",
        ));
    }
    Ok(hi)
}

async fn list_sessions(store: Inject<Store>, request: Request) -> Response {
    let Some(id) = query_id(&request, "commitmentId") else {
        return error(StatusCode::BAD_REQUEST, INVALID);
    };
    calendar_read(tokio::task::spawn_blocking(move || store.calendar_sessions(&id)).await)
}

fn query_id(request: &Request, field: &str) -> Option<String> {
    let query = request.uri().query().unwrap_or_default();
    let mut pairs = url::form_urlencoded::parse(query.as_bytes());
    let (_, id) = pairs
        .next()
        .filter(|(name, id)| name == field && bounded(id, 300))?;
    pairs.next().is_none().then(|| wire_json::literal(&id))
}

async fn list_operations(store: Inject<Store>, request: Request) -> Response {
    let Some(id) = query_id(&request, "eventId") else {
        return error(StatusCode::BAD_REQUEST, INVALID);
    };
    calendar_read(tokio::task::spawn_blocking(move || store.calendar_operations(&id)).await)
}

async fn select_calendars(
    store: Inject<Store>,
    dispatch: Inject<Dispatch>,
    Params(account): Params<String>,
    request: Request,
) -> Response {
    let Some(selected) = json_input(&request).and_then(|mut input| {
        let fields = input.as_object_mut()?;
        if fields.len() != 1 {
            return None;
        }
        let Value::Array(ids) = fields.shift_remove("selectedIds")? else {
            return None;
        };
        if ids.len() > 20
            || ids
                .iter()
                .any(|id| !id.as_str().is_some_and(|id| bounded(id, 1024)))
        {
            return None;
        }
        let mut seen = HashSet::new();
        Some(
            ids.into_iter()
                .filter(|id| seen.insert(id.as_str().unwrap().to_owned()))
                .collect::<Vec<_>>(),
        )
    }) else {
        return error(StatusCode::BAD_REQUEST, INVALID);
    };
    calendar_write(
        tokio::task::spawn_blocking(move || {
            dispatch.while_running(|| store.select_calendars(&account, selected))
        })
        .await,
    )
}

async fn read_session(store: Inject<Store>, Params(id): Params<String>) -> Response {
    calendar_read(tokio::task::spawn_blocking(move || store.calendar_session(&id)).await)
}

pub(crate) fn calendar_read(
    result: Result<anyhow::Result<Outcome>, tokio::task::JoinError>,
) -> Response {
    match result {
        Ok(Ok(Ok((status, value)))) => json_body(wire_json::encode(&value)).with_status(status),
        Ok(Ok(Err((status, message)))) => error(status, message),
        _ => unreadable_store(),
    }
}

async fn create_session(
    store: Inject<Store>,
    dispatch: Inject<Dispatch>,
    request: Request,
) -> Response {
    let parsed = json_input(&request).and_then(|input| {
        if input.as_object()?.len() != 7 {
            return None;
        }
        let id = input["id"]
            .as_str()
            .filter(|id| crate::drafts::draft_id(id))?
            .to_owned();
        let parent = input["commitmentId"]
            .as_str()
            .filter(|id| bounded(id, 300))?
            .to_owned();
        Some(SessionChange::Create(
            id,
            parent,
            session_revision(&input["commitmentRevision"])?,
            SessionTimes::parse(&input)?,
        ))
    });
    write_session(store, dispatch, parsed).await
}

async fn edit_session(
    store: Inject<Store>,
    dispatch: Inject<Dispatch>,
    Params(id): Params<String>,
    request: Request,
) -> Response {
    let parsed = json_input(&request).and_then(|input| {
        if input.as_object()?.len() != 6 {
            return None;
        }
        Some(SessionChange::Edit(
            id,
            session_revision(&input["revision"])?,
            session_revision(&input["commitmentRevision"])?,
            SessionTimes::parse(&input)?,
        ))
    });
    write_session(store, dispatch, parsed).await
}

fn session_revision(value: &Value) -> Option<u64> {
    revision(value).filter(|revision| *revision < MAX_REVISION)
}

fn transition(id: String, status: &'static str, request: &Request) -> Option<SessionChange> {
    let input = json_input(request)?;
    (input.as_object()?.len() == 1).then_some(())?;
    Some(SessionChange::Transition(
        id,
        session_revision(&input["revision"])?,
        status,
    ))
}

async fn finish_session(
    store: Inject<Store>,
    dispatch: Inject<Dispatch>,
    Params(id): Params<String>,
    request: Request,
) -> Response {
    write_session(store, dispatch, transition(id, "finished", &request)).await
}

async fn remove_session(
    store: Inject<Store>,
    dispatch: Inject<Dispatch>,
    Params(id): Params<String>,
    request: Request,
) -> Response {
    write_session(store, dispatch, transition(id, "removed", &request)).await
}

async fn write_session(
    store: Inject<Store>,
    dispatch: Inject<Dispatch>,
    change: Option<SessionChange>,
) -> Response {
    let Some(change) = change else {
        return error(StatusCode::BAD_REQUEST, INVALID);
    };
    calendar_write(
        tokio::task::spawn_blocking(move || {
            dispatch.while_running(|| store.change_session(change))
        })
        .await,
    )
}

fn calendar_write(
    result: Result<Option<anyhow::Result<Outcome>>, tokio::task::JoinError>,
) -> Response {
    match result {
        Ok(None) => error(StatusCode::SERVICE_UNAVAILABLE, PAUSED),
        Ok(Some(Ok(Ok((status, value))))) => {
            json_body(wire_json::encode(&value)).with_status(status)
        }
        Ok(Some(Ok(Err((status, message))))) => error(status, message),
        _ => error(
            StatusCode::INTERNAL_SERVER_ERROR,
            "The mail store could not be written.",
        ),
    }
}

pub struct Range {
    pub from: String,
    pub to: String,
    start: i64,
    end: i64,
}

pub(crate) fn instant(value: &str) -> Option<DateTime<Utc>> {
    static ISO: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"^[0-9]{4}-[0-9]{2}-[0-9]{2}T(?:[01][0-9]|2[0-3]):[0-5][0-9]:[0-5][0-9](?:\.[0-9]+)?(?:Z|[+-](?:[01][0-9]|2[0-3]):[0-5][0-9])$").unwrap()
    });
    if !ISO.is_match(value) {
        return None;
    }
    DateTime::parse_from_rfc3339(value)
        .ok()
        .map(|date| date.to_utc())
}

pub(crate) fn timestamp(value: &Value, all_day: bool) -> Option<i64> {
    let value = value.as_str()?;
    if all_day {
        if value.len() != 10 || value < "0001-01-01" {
            return None;
        }
        let date = NaiveDate::parse_from_str(value, "%Y-%m-%d").ok()?;
        return (date.format("%Y-%m-%d").to_string() == value).then(|| {
            date.and_hms_opt(0, 0, 0)
                .unwrap()
                .and_utc()
                .timestamp_millis()
        });
    }
    Some(instant(value)?.timestamp_millis())
}

fn span(event: &Value) -> Option<(i64, i64)> {
    let all_day = event["allDay"].as_bool()?;
    let padding = if all_day { DAY / 2 } else { 0 };
    Some((
        timestamp(&event["start"], all_day)? - padding,
        timestamp(&event["end"], all_day)? + padding,
    ))
}

fn parse_range(request: &Request) -> Result<Range, Problem> {
    let (mut from, mut to) = (None, None);
    for (key, value) in
        url::form_urlencoded::parse(request.uri().query().unwrap_or_default().as_bytes())
    {
        match key.as_ref() {
            "from" if from.is_none() => from = Some(value),
            "to" if to.is_none() => to = Some(value),
            _ => return Err((StatusCode::BAD_REQUEST, INVALID)),
        }
    }
    calendar_range(from.as_deref(), to.as_deref())
}

pub(crate) fn calendar_range(from: Option<&str>, to: Option<&str>) -> Result<Range, Problem> {
    let parse = |value: Option<&str>| {
        value
            .and_then(instant)
            .ok_or((StatusCode::BAD_REQUEST, INVALID))
    };
    let from = parse(from)?;
    let to = parse(to)?;
    let (start, end) = (from.timestamp_millis(), to.timestamp_millis());
    if end <= start || end - start > 62 * DAY {
        return Err((StatusCode::BAD_REQUEST, "Request at most 62 days."));
    }
    Ok(Range {
        from: from.to_rfc3339_opts(SecondsFormat::Millis, true),
        to: to.to_rfc3339_opts(SecondsFormat::Millis, true),
        start,
        end,
    })
}

pub fn window_id(account: &str, range: &Range) -> String {
    window_key(account, &range.from, &range.to)
}

pub fn window_key(account: &str, from: &str, to: &str) -> String {
    hex::encode(Sha256::digest(wire_json::encode(&json!([
        account, from, to
    ]))))
}

pub fn visible_events(events: &mut Vec<Value>, range: &Range) -> Result<(), Problem> {
    for event in events
        .iter()
        .filter(|event| event.get("workSession").is_some())
    {
        session_metadata(event)?;
    }
    events.retain(|event| {
        event["workSession"]["status"] != "removed"
            && span(event).is_some_and(|(start, end)| start < range.end && end > range.start)
    });
    Ok(())
}

pub fn sort_events(events: &mut [Value]) {
    events.sort_by(|a, b| {
        span(a)
            .map(|span| span.0)
            .cmp(&span(b).map(|span| span.0))
            .then_with(|| {
                COLLATION.compare(
                    a["id"].as_str().unwrap_or_default(),
                    b["id"].as_str().unwrap_or_default(),
                )
            })
    });
}

fn checked_fields(mut input: Value) -> Result<Value, Problem> {
    let invalid = (StatusCode::BAD_REQUEST, INVALID);
    if !input.as_object().ok_or(invalid)?.keys().all(|key| {
        matches!(
            key.as_str(),
            "title"
                | "start"
                | "end"
                | "allDay"
                | "accountId"
                | "location"
                | "description"
                | "meetLink"
                | "attendees"
                | "sourceMailId"
        )
    }) {
        return Err(invalid);
    }
    let trim = |value: &str| {
        value
            .trim_matches(|ch: char| ch == '\u{feff}' || ch.is_whitespace())
            .to_owned()
    };
    let title = trim(input["title"].as_str().ok_or(invalid)?);
    if title.is_empty() || wire_json::units(&title).take(301).count() > 300 {
        return Err(invalid);
    }
    input["title"] = title.into();
    let all_day = input["allDay"].as_bool().ok_or(invalid)?;
    for (field, limit) in [
        ("accountId", 200),
        ("sourceMailId", 300),
        ("location", 300),
        ("description", 5000),
        ("meetLink", 2000),
    ] {
        if let Some(value) = input.get(field) {
            let value = value.as_str().ok_or(invalid)?;
            let value = if field == "location" {
                trim(value)
            } else {
                value.to_owned()
            };
            if wire_json::units(&value).take(limit + 1).count() > limit
                || (matches!(field, "accountId" | "sourceMailId") && value.is_empty())
                || (field == "meetLink"
                    && !url::Url::parse(&value).is_ok_and(|url| url.scheme() == "https"))
            {
                return Err(invalid);
            }
            if value.is_empty() {
                input.as_object_mut().unwrap().shift_remove(field);
            } else {
                input[field] = value.into();
            }
        }
    }
    let (start, end) = match (
        timestamp(&input["start"], all_day),
        timestamp(&input["end"], all_day),
    ) {
        (Some(start), Some(end)) => (start, end),
        _ => {
            return Err((
                StatusCode::BAD_REQUEST,
                if all_day {
                    "All-day events need start and end dates."
                } else {
                    "Timed events need start and end times."
                },
            ));
        }
    };
    if end <= start {
        return Err((
            StatusCode::BAD_REQUEST,
            "The event must end after it starts.",
        ));
    }
    if end - start > 14 * DAY {
        return Err((StatusCode::BAD_REQUEST, "Events can last at most 14 days."));
    }
    let mut attendees = Vec::new();
    let mut seen = HashSet::new();
    if let Some(value) = input.get("attendees") {
        let values = value
            .as_array()
            .filter(|values| values.len() <= 50)
            .ok_or(invalid)?;
        for value in values {
            let email = value
                .as_str()
                .filter(|email| crate::contacts::valid_email(email))
                .ok_or(invalid)?;
            if seen.insert(email.to_ascii_lowercase()) {
                attendees.push(json!({"email":email}));
            }
        }
    }
    input["attendees"] = attendees.into();
    Ok(input)
}

async fn list(store: Inject<Store>, request: Request) -> Response {
    let range = match parse_range(&request) {
        Ok(range) => range,
        Err((status, message)) => return error(status, message),
    };
    calendar_read(tokio::task::spawn_blocking(move || store.calendar_events(&range)).await)
}

async fn create(store: Inject<Store>, dispatch: Inject<Dispatch>, request: Request) -> Response {
    let Some(mut input) = json_input(&request).filter(Value::is_object) else {
        return error(StatusCode::BAD_REQUEST, INVALID);
    };
    let id = if let Some(value) = input.as_object_mut().unwrap().shift_remove("id") {
        let Some(id) = value.as_str().filter(|id| {
            id.len() == 36
                && Uuid::parse_str(id).is_ok_and(|id| {
                    id.is_nil()
                        || id.is_max()
                        || (id.get_variant() == uuid::Variant::RFC4122
                            && (1..=8).contains(&id.get_version_num()))
                })
        }) else {
            return error(StatusCode::BAD_REQUEST, INVALID);
        };
        id.to_owned()
    } else {
        Uuid::new_v4().to_string()
    };
    match checked_fields(input) {
        Ok(fields) => change(store, dispatch, Change::Create(id, fields)).await,
        Err((status, message)) => error(status, message),
    }
}

async fn edit(
    store: Inject<Store>,
    dispatch: Inject<Dispatch>,
    Params(id): Params<String>,
    request: Request,
) -> Response {
    let Some(mut input) = json_input(&request).filter(Value::is_object) else {
        return error(StatusCode::BAD_REQUEST, INVALID);
    };
    let Some(expected) = input
        .as_object_mut()
        .unwrap()
        .shift_remove("revision")
        .as_ref()
        .and_then(revision)
    else {
        return error(StatusCode::BAD_REQUEST, INVALID);
    };
    match checked_fields(input) {
        Ok(fields) => change(store, dispatch, Change::Edit(id, expected, fields)).await,
        Err((status, message)) => error(status, message),
    }
}

async fn delete(
    store: Inject<Store>,
    dispatch: Inject<Dispatch>,
    Params(id): Params<String>,
    request: Request,
) -> Response {
    let Some(expected) = json_input(&request)
        .filter(|value| value.as_object().is_some_and(|object| object.len() == 1))
        .and_then(|value| revision(&value["revision"]))
    else {
        return error(StatusCode::BAD_REQUEST, INVALID);
    };
    change(store, dispatch, Change::Delete(id, expected)).await
}

async fn change(store: Inject<Store>, dispatch: Inject<Dispatch>, input: Change) -> Response {
    match tokio::task::spawn_blocking(move || {
        dispatch.while_running(|| store.change_calendar(input))
    })
    .await
    {
        Ok(Some(Ok(Ok((status, body))))) => json_body(wire_json::encode(&body)).with_status(status),
        Ok(Some(Ok(Err((status, message))))) => error(status, message),
        Ok(None) => error(StatusCode::SERVICE_UNAVAILABLE, PAUSED),
        _ => error(
            StatusCode::INTERNAL_SERVER_ERROR,
            "The mail store could not be written.",
        ),
    }
}
