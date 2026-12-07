use std::{
    collections::VecDeque,
    sync::Mutex,
    time::{Duration, Instant},
};

use laravel::{
    container::Inject,
    http::{IntoResponse, Method, Request, Response, StatusCode},
};
use serde_json::{Value, json};
use subtle::ConstantTimeEq;
use url::Url;

use super::gmail;
use crate::{
    app::Settings,
    drafts::json_input,
    http::handlers::{error, json_body, unreadable_store},
    outbox::Dispatch,
    store::Store,
    wire_json,
};

const UNCONFIGURED: &str =
    "Save your Google client ID and secret in Emc² Settings, then try again.";
const TARGET: &str = "Choose a connected Gmail account.";
const EXPIRED: &str =
    "This sign-in link has expired or was already used. Start Google sign-in again from Emc².";
const INVALID: &str = "Invalid or expired sign-in. Return to the app and try again.";
const SCOPES: [&str; 3] = [
    "https://www.googleapis.com/auth/calendar.events",
    "https://www.googleapis.com/auth/calendar.calendarlist.readonly",
    "https://www.googleapis.com/auth/calendar.freebusy",
];

pub fn calendar_access(scope: &str) -> (bool, bool) {
    let grants: Vec<_> = scope.split_whitespace().collect();
    (
        SCOPES[..2].iter().all(|scope| grants.contains(scope)),
        grants.iter().any(|value| {
            matches!(
                value.strip_prefix("https://www.googleapis.com/auth/"),
                Some(
                    "calendar"
                        | "calendar.readonly"
                        | "calendar.freebusy"
                        | "calendar.events.freebusy"
                )
            )
        }),
    )
}

#[derive(Default)]
pub struct Pending {
    launches: Mutex<Tickets>,
    states: Mutex<Tickets>,
}

#[derive(Default)]
struct Tickets(VecDeque<(String, Instant, Consent)>);

struct Consent {
    account: Option<String>,
    calendar: bool,
}

impl Tickets {
    fn issue(&mut self, consent: Consent, lifetime: Duration, now: Instant) -> Option<String> {
        let mut random = [0; 32];
        getrandom::fill(&mut random).ok()?;
        let key = hex::encode(random);
        self.0.retain(|(_, until, _)| *until >= now);
        if self.0.len() >= 8 {
            self.0.pop_front();
        }
        self.0.push_back((key.clone(), now + lifetime, consent));
        Some(key)
    }

    fn take(&mut self, key: &str, now: Instant) -> Option<Consent> {
        let index = self
            .0
            .iter()
            .position(|(ticket, _, _)| bool::from(ticket.as_bytes().ct_eq(key.as_bytes())))?;
        let (_, until, consent) = self.0.remove(index)?;
        (until >= now).then_some(consent)
    }
}

fn query(request: &Request, name: &str) -> Option<String> {
    let mut values = url::form_urlencoded::parse(request.uri().query()?.as_bytes())
        .filter(|(key, _)| key == name);
    let (_, value) = values.next()?;
    values.next().is_none().then(|| value.into_owned())
}

fn text(status: StatusCode, message: &str) -> Response {
    (status, message.to_owned())
        .into_response()
        .with_header("content-type", "text/plain; charset=utf-8")
}

fn cookie(state: &str, clear: bool, secure: bool) -> String {
    format!(
        "oauth_state={state}; Path=/api/oauth/google/callback; {}; HttpOnly{}; SameSite=Lax",
        if clear {
            "Expires=Thu, 01 Jan 1970 00:00:00 GMT"
        } else {
            "Max-Age=600"
        },
        if secure { "; Secure" } else { "" }
    )
}

async fn settings_for(
    store: Inject<Store>,
    target: Option<String>,
) -> anyhow::Result<(Value, Option<Value>)> {
    Ok(tokio::task::spawn_blocking(move || -> anyhow::Result<_> {
        let account = target
            .as_deref()
            .map(|id| store.provider_account(id))
            .transpose()?
            .flatten();
        Ok((store.provider_config()?, account))
    })
    .await??)
}

pub async fn start(
    settings: Inject<Settings>,
    store: Inject<Store>,
    dispatch: Inject<Dispatch>,
    pending: Inject<Pending>,
    request: Request,
) -> Response {
    if !settings.oauth_origin_known {
        return error(
            StatusCode::SERVICE_UNAVAILABLE,
            "Google sign-in requires APP_URL when SERVER_PORT is 0.",
        );
    }
    let input = if request.content().is_none_or(|body| body.is_empty()) {
        Some(json!({}))
    } else {
        json_input(&request)
    };
    let Some(fields) = input
        .and_then(|value| value.as_object().cloned())
        .filter(|fields| {
            fields
                .keys()
                .all(|key| matches!(key.as_str(), "calendar" | "accountId"))
        })
    else {
        return error(StatusCode::BAD_REQUEST, "Invalid Google sign-in request.");
    };
    let calendar = match fields.get("calendar") {
        None => false,
        Some(Value::Bool(value)) => *value,
        _ => return error(StatusCode::BAD_REQUEST, "Invalid Google sign-in request."),
    };
    let account = match fields.get("accountId") {
        None => None,
        Some(Value::String(value)) if wire_json::units(value).take(201).count() <= 200 => {
            match super::string(&Value::from(value.as_str())) {
                Ok(value) => (!value.is_empty()).then_some(value),
                Err(_) => return error(StatusCode::BAD_REQUEST, TARGET),
            }
        }
        _ => return error(StatusCode::BAD_REQUEST, "Invalid Google sign-in request."),
    };
    let Ok((config, target)) = settings_for(store, account.clone()).await else {
        return unreadable_store();
    };
    if account.is_some() && target.is_none_or(|a| a["provider"] != "gmail") {
        return error(StatusCode::BAD_REQUEST, TARGET);
    }
    if settings.google_credentials(&config).is_none() {
        return error(StatusCode::BAD_REQUEST, UNCONFIGURED);
    }
    match dispatch.while_running(|| {
        pending.launches.lock().unwrap().issue(
            Consent { account, calendar },
            Duration::from_secs(120),
            Instant::now(),
        )
    }) {
        Some(Some(ticket)) => {
            json_body(json!({"url":format!("/api/oauth/google?launch={ticket}")}).to_string())
        }
        Some(None) => error(
            StatusCode::INTERNAL_SERVER_ERROR,
            "Google sign-in could not be started.",
        ),
        None => error(
            StatusCode::SERVICE_UNAVAILABLE,
            "Mail is paused for an application update. Try again shortly.",
        ),
    }
}

pub async fn consent(
    settings: Inject<Settings>,
    store: Inject<Store>,
    dispatch: Inject<Dispatch>,
    pending: Inject<Pending>,
    request: Request,
) -> Response {
    if request.method() != Method::GET {
        return text(StatusCode::BAD_REQUEST, EXPIRED);
    }
    let Some(Some(consent)) = dispatch.while_running(|| {
        pending
            .launches
            .lock()
            .unwrap()
            .take(&query(&request, "launch")?, Instant::now())
    }) else {
        return text(StatusCode::BAD_REQUEST, EXPIRED);
    };
    let Ok((config, target)) = settings_for(store, consent.account.clone()).await else {
        return unreadable_store();
    };
    if consent.account.is_some() && target.as_ref().is_none_or(|a| a["provider"] != "gmail") {
        return text(StatusCode::BAD_REQUEST, TARGET);
    }
    let Some((client, _)) = settings.google_credentials(&config) else {
        return text(StatusCode::BAD_REQUEST, UNCONFIGURED);
    };
    let scopes = if consent.calendar {
        format!(
            "https://www.googleapis.com/auth/gmail.modify {}",
            SCOPES.join(" ")
        )
    } else {
        "https://www.googleapis.com/auth/gmail.modify".to_owned()
    };
    let Some(Some(state)) = dispatch.while_running(|| {
        pending
            .states
            .lock()
            .unwrap()
            .issue(consent, Duration::from_secs(600), Instant::now())
    }) else {
        return text(
            StatusCode::SERVICE_UNAVAILABLE,
            "Google sign-in could not be started.",
        );
    };
    let mut auth = Url::parse("https://accounts.google.com/o/oauth2/v2/auth").unwrap();
    {
        let mut params = auth.query_pairs_mut();
        params
            .append_pair("access_type", "offline")
            .append_pair("prompt", "consent")
            .append_pair("state", &state)
            .append_pair("include_granted_scopes", "true")
            .append_pair("response_type", "code")
            .append_pair("client_id", &client)
            .append_pair("redirect_uri", &redirect(&settings))
            .append_pair("scope", &scopes);
        if let Some(email) = target
            .as_ref()
            .and_then(|target| super::string(&target["email"]).ok())
        {
            params.append_pair("login_hint", &email);
        }
    }
    (StatusCode::FOUND, "Found")
        .into_response()
        .with_header("location", auth.as_str())
        .with_header(
            "set-cookie",
            cookie(&state, false, settings.app_url.starts_with("https:")),
        )
        .with_header("referrer-policy", "no-referrer")
}

fn redirect(settings: &Settings) -> String {
    format!("{}/api/oauth/google/callback", settings.app_url)
}

pub async fn callback(
    settings: Inject<Settings>,
    store: Inject<Store>,
    dispatch: Inject<Dispatch>,
    pending: Inject<Pending>,
    sync: Inject<super::accounts::AccountSync>,
    request: Request,
) -> Response {
    if request.method() != Method::GET {
        return text(StatusCode::BAD_REQUEST, INVALID);
    }
    let state = query(&request, "state").unwrap_or_default();
    let consent = pending.states.lock().unwrap().take(&state, Instant::now());
    let secure = consent.is_some() && settings.app_url.starts_with("https:");
    let respond = |status, message: &str| {
        text(status, message)
            .with_header("set-cookie", cookie("", true, secure))
            .with_header("referrer-policy", "no-referrer")
    };
    let mut cookies = request
        .headers()
        .get_all("cookie")
        .iter()
        .filter_map(|value| value.to_str().ok())
        .flat_map(|value| value.split(';'))
        .filter_map(|value| value.trim().strip_prefix("oauth_state="));
    let Some(consent) = consent.filter(|_| {
        cookies
            .next()
            .is_some_and(|cookie| bool::from(cookie.as_bytes().ct_eq(state.as_bytes())))
            && cookies.next().is_none()
    }) else {
        return respond(StatusCode::BAD_REQUEST, INVALID);
    };
    let _work = match dispatch.admit() {
        Ok(work) => work,
        Err(message) => return respond(StatusCode::SERVICE_UNAVAILABLE, message),
    };
    let refuse = |message: &str| {
        dispatch.events.oauth(Some(message));
        respond(
            StatusCode::BAD_REQUEST,
            &format!("{message} Return to Emc² to try again."),
        )
    };
    let failed = || refuse("Google connection failed. Reconnect and try again.");
    if query(&request, "error").is_some() {
        return refuse("Google sign-in was cancelled.");
    }
    let Some(code) = query(&request, "code").filter(|code| !code.is_empty() && code.len() <= 4096)
    else {
        return failed();
    };
    let Ok((config, _)) = settings_for(store.clone(), None).await else {
        return failed();
    };
    let Some(credentials) = settings.google_credentials(&config) else {
        return failed();
    };
    let Ok((profile, tokens)) = gmail::exchange(&credentials, &code, &redirect(&settings)).await
    else {
        return failed();
    };
    let Ok(address) = super::string(&profile["emailAddress"]) else {
        return failed();
    };
    if address.parse::<lettre::Address>().is_err() || address.len() > 320 {
        return failed();
    }
    let write = store.clone();
    let result = tokio::task::spawn_blocking(move || {
        write.connect_gmail(
            consent.account.as_deref(),
            &address,
            tokens["refresh_token"].as_str(),
            tokens["scope"].as_str().unwrap_or_default(),
            consent.calendar,
        )
    })
    .await;
    match result {
        Ok(Ok(Ok(account))) => {
            dispatch.events.oauth(None);
            std::sync::Arc::<super::accounts::AccountSync>::from(sync).request(
                store.into(),
                dispatch.clone().into(),
                settings.into(),
                account,
            );
            respond(
                StatusCode::OK,
                "Account connected. You can close this tab and return to Emc².",
            )
        }
        Ok(Ok(Err(message))) => refuse(message),
        _ => failed(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tickets_are_bounded_expiring_and_consumed_once() {
        let now = Instant::now();
        let mut tickets = Tickets::default();
        let mut issue = || {
            tickets
                .issue(
                    Consent {
                        account: None,
                        calendar: false,
                    },
                    Duration::from_secs(2),
                    now,
                )
                .unwrap()
        };
        let evicted = issue();
        let active = issue();
        let expired = issue();
        for _ in 0..6 {
            issue();
        }
        assert!(tickets.take(&evicted, now).is_none());
        assert!(tickets.take(&active, now).is_some());
        assert!(tickets.take(&active, now).is_none());
        assert!(
            tickets
                .take(&expired, now + Duration::from_secs(3))
                .is_none()
        );
    }
}
