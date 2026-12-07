use std::collections::HashSet;

use chrono::{DateTime, SecondsFormat};
use jiff::{Timestamp, civil::DateTime as Civil, tz::TimeZone};
use laravel::{
    container::Inject,
    http::{Request, Response, StatusCode},
    routing::{Params, Router},
};
use serde_json::{Value, json};

use crate::{
    app::Settings,
    calendar::{self, Problem},
    drafts, google_calendar,
    http::handlers::error,
    outbox::Dispatch,
    store::Store,
    wire_json,
};

pub const INVALID: Problem = (
    StatusCode::BAD_REQUEST,
    "Invalid availability request. Check settings, dates and busy-data limits.",
);
const DAY: i64 = 86_400_000;
const MINUTE: i64 = 60_000;

pub fn routes(router: &mut Router) {
    router.post("/api/calendar/offers/check", check);
    router.post("/api/calendar/offers/{id}/draft", draft);
    router.post("/api/calendar/offers/{id}/book", book);
}

fn valid_text(value: &Value, limit: usize) -> bool {
    value.as_str().is_some_and(|text| {
        !text.is_empty() && wire_json::units(text).take(limit + 1).count() <= limit
    })
}

fn selection(value: &Value) -> bool {
    let Some(items) = value.as_array().filter(|items| items.len() <= 10) else {
        return false;
    };
    let (mut accounts, mut total) = (HashSet::new(), 0);
    items.iter().all(|item| {
        let Some(fields) = item.as_object().filter(|fields| fields.len() == 2) else {
            return false;
        };
        let Some(ids) = fields
            .get("calendarIds")
            .and_then(Value::as_array)
            .filter(|ids| (1..=20).contains(&ids.len()))
        else {
            return false;
        };
        total += ids.len();
        let mut seen = HashSet::new();
        total <= 50
            && valid_text(&item["accountId"], 200)
            && accounts.insert(item["accountId"].as_str())
            && ids
                .iter()
                .all(|id| valid_text(id, 1024) && seen.insert(id.as_str()))
    })
}

fn index(value: &Value) -> Option<usize> {
    let n = value.as_f64()?;
    (n.fract() == 0.0 && (0.0..=199.0).contains(&n)).then_some(n as usize)
}

fn input(request: &Request, keys: &[&str]) -> Option<Value> {
    let input = drafts::json_input(request)?;
    let fields = input.as_object()?;
    (fields.len() == keys.len() + 2
        && keys.iter().all(|name| fields.contains_key(*name))
        && valid_text(&input["sourceMailId"], 300)
        && input["fingerprint"]
            .as_str()
            .is_some_and(|text| wire_json::units(text).count() == 64))
    .then_some(input)
}

async fn check(
    store: Inject<Store>,
    settings: Inject<Settings>,
    dispatch: Inject<Dispatch>,
    request: Request,
) -> Response {
    let Some(input) = input(&request, &["id", "firstDay", "lastDay", "google"]).filter(|input| {
        input["id"].as_str().is_some_and(drafts::draft_id)
            && selection(&input["google"])
            && ["firstDay", "lastDay"]
                .iter()
                .all(|key| calendar::timestamp(&input[*key], true).is_some())
    }) else {
        return error(INVALID.0, INVALID.1);
    };
    let input = json!({"sourceMailId":input["sourceMailId"],"fingerprint":input["fingerprint"],"id":input["id"],
        "firstDay":input["firstDay"],"lastDay":input["lastDay"],"google":input["google"].as_array().unwrap().iter()
            .map(|item| json!({"accountId":item["accountId"],"calendarIds":item["calendarIds"]})).collect::<Vec<_>>()});
    calendar::calendar_read(
        tokio::spawn(async move {
            let preview = match store.prepare_offer_check(&input)? {
                Ok(Ok(value)) => return Ok(Ok((StatusCode::OK, value))),
                Ok(Err(value)) => value,
                Err(problem) => return Ok(Err(problem)),
            };
            let _work = match dispatch.admit() {
                Ok(work) => work,
                Err(message) => return Ok(Err((StatusCode::SERVICE_UNAVAILABLE, message))),
            };
            let busy = match google_calendar::offer_busy(&store, &settings, &preview).await {
                Ok(busy) => busy,
                Err(problem) => return Ok(Err(problem)),
            };
            store.save_offer_check(&input, &preview, &busy)
        })
        .await,
    )
}

async fn draft(
    store: Inject<Store>,
    dispatch: Inject<Dispatch>,
    Params(id): Params<String>,
    request: Request,
) -> Response {
    let Some(input) = input(&request, &["selected"]) else {
        return error(INVALID.0, INVALID.1);
    };
    let Some(mut selected) = input["selected"]
        .as_array()
        .filter(|items| (1..=10).contains(&items.len()))
        .and_then(|items| items.iter().map(index).collect::<Option<Vec<_>>>())
    else {
        return error(INVALID.0, INVALID.1);
    };
    selected.sort_unstable();
    if selected.windows(2).any(|items| items[0] == items[1]) {
        return error(INVALID.0, INVALID.1);
    }
    calendar::calendar_read(
        tokio::task::spawn_blocking(move || {
            dispatch
                .while_running(|| store.prepare_offer_draft(&id, &input, &selected))
                .unwrap_or(Ok(Err((
                    StatusCode::SERVICE_UNAVAILABLE,
                    crate::outbox::PAUSED,
                ))))
        })
        .await,
    )
}

async fn book(
    store: Inject<Store>,
    settings: Inject<Settings>,
    dispatch: Inject<Dispatch>,
    Params(id): Params<String>,
    request: Request,
) -> Response {
    let Some(input) = input(&request, &["slot"]) else {
        return error(INVALID.0, INVALID.1);
    };
    let Some(slot) = index(&input["slot"]) else {
        return error(INVALID.0, INVALID.1);
    };
    calendar::calendar_read(
        tokio::spawn(async move {
            let offer = match store.prepare_offer_booking(&id, &input, slot)? {
                Ok(Ok(value)) => return Ok(Ok((StatusCode::OK, value))),
                Ok(Err(value)) => value,
                Err(problem) => return Ok(Err(problem)),
            };
            let _work = match dispatch.admit() {
                Ok(work) => work,
                Err(message) => return Ok(Err((StatusCode::SERVICE_UNAVAILABLE, message))),
            };
            let busy = match google_calendar::offer_busy(&store, &settings, &offer).await {
                Ok(busy) => busy,
                Err(problem) => return Ok(Err(problem)),
            };
            store.save_offer_booking(&id, &input, slot, &busy)
        })
        .await,
    )
}

pub fn zone(settings: &Value) -> Result<TimeZone, Problem> {
    if !calendar::availability_settings(settings) {
        return Err(INVALID);
    }
    TimeZone::get(settings["timeZone"].as_str().unwrap()).map_err(|_| INVALID)
}

pub fn iso(ms: i64) -> Result<String, Problem> {
    Ok(DateTime::from_timestamp_millis(ms)
        .ok_or(INVALID)?
        .to_rfc3339_opts(SecondsFormat::Millis, true))
}

pub fn range(input: &Value, working: &Value) -> Result<(String, String), Problem> {
    let first = calendar::timestamp(&input["firstDay"], true).ok_or(INVALID)?;
    let last = calendar::timestamp(&input["lastDay"], true).ok_or(INVALID)?;
    if !(0..31 * DAY).contains(&(last - first)) {
        return Err((StatusCode::BAD_REQUEST, "Choose at most 31 local dates."));
    }
    let zone = zone(working)?;
    let next: Value = iso(last + DAY)?[..10].into();
    Ok((
        iso(calendar::day_start(&zone, &input["firstDay"])?)?,
        iso(calendar::day_start(&zone, &next)?)?,
    ))
}

pub fn slots(offer: &Value, mut periods: Vec<(i64, i64)>) -> Result<Vec<Value>, Problem> {
    let working = &offer["settings"];
    let zone = zone(working)?;
    let stamp = |field| calendar::timestamp(&offer[field], false).ok_or(INVALID);
    let (from, to) = (stamp("from")?, stamp("to")?);
    if from >= to || to - from > 32 * DAY || periods.len() > 10_000 {
        return Err(INVALID);
    }
    let date = |ms| {
        Timestamp::from_millisecond(ms)
            .map(|ts| ts.to_zoned_datetime(zone.clone()).date())
            .map_err(|_| INVALID)
    };
    let (first, last) = (date(from)?, date(to - 1)?);
    let minutes = |field| working[field].as_f64().unwrap() as i64 * MINUTE;
    let (duration, buffer) = (minutes("durationMinutes"), minutes("bufferMinutes"));
    for period in &mut periods {
        period.0 -= buffer;
        period.1 += buffer;
    }
    periods.sort_unstable();
    let open = working["start"].as_str().unwrap();
    let close = working["end"].as_str().unwrap();
    let civil = |date, time| {
        format!("{date}T{time}:00")
            .parse::<Civil>()
            .map_err(|_| INVALID)
    };
    let resolve = |civil| {
        zone.to_ambiguous_zoned_datetime(civil)
            .unambiguous()
            .ok()
            .map(|time| time.timestamp().as_millisecond())
    };
    let mut slots = Vec::new();
    let mut busy = 0;
    let mut busy_end = i64::MIN;
    let mut day = first;
    for _ in 0..31 {
        if day > last {
            return Ok(slots);
        }
        let weekday = i64::from(day.weekday().to_sunday_zero_offset());
        if working["days"]
            .as_array()
            .unwrap()
            .iter()
            .any(|n| n.as_f64() == Some(weekday as f64))
        {
            let (mut wall, close) = (civil(day, open)?, civil(day, close)?);
            if resolve(wall).is_some() && resolve(close).is_some() {
                while wall < close {
                    let end_wall = wall
                        .checked_add(jiff::Span::new().minutes(duration / MINUTE))
                        .map_err(|_| INVALID)?;
                    if end_wall > close {
                        break;
                    }
                    if let (Some(start), Some(end)) = (resolve(wall), resolve(end_wall))
                        && end - start == duration
                        && start >= from
                        && end <= to
                    {
                        while busy < periods.len() && periods[busy].0 < end {
                            busy_end = busy_end.max(periods[busy].1);
                            busy += 1;
                        }
                        if busy_end <= start {
                            slots.push(json!({"start":iso(start)?,"end":iso(end)?}));
                            if slots.len() == 200 {
                                return Ok(slots);
                            }
                        }
                    }
                    wall = end_wall;
                }
            }
        }
        if day == last {
            return Ok(slots);
        }
        day = day.tomorrow().map_err(|_| INVALID)?;
    }
    Err(INVALID)
}

pub fn slot_label(slot: &Value, name: &str, zone: &TimeZone) -> Result<String, Problem> {
    let endpoint = |field| -> Result<String, Problem> {
        let stamp = calendar::timestamp(&slot[field], false).ok_or(INVALID)?;
        let time = Timestamp::from_millisecond(stamp)
            .map_err(|_| INVALID)?
            .to_zoned_datetime(zone.clone());
        Ok(format!(
            "{} UTC{}",
            time.strftime("%a, %b %-d, %Y, %I:%M\u{202f}%p"),
            time.strftime("%:z")
        ))
    };
    Ok(format!(
        "{} to {} ({name})",
        endpoint("start")?,
        endpoint("end")?
    ))
}
