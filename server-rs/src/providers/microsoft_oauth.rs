use std::{
    collections::VecDeque,
    sync::{Mutex, OnceLock},
    time::{Duration, Instant},
};

use anyhow::{Result, ensure};
use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD};
use laravel::{
    container::Inject,
    http::{IntoResponse, Method, Request, Response, StatusCode},
    routing::Router,
};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use subtle::ConstantTimeEq;
use url::Url;

use crate::{
    app::Settings,
    drafts::json_input,
    http::handlers::{error, json_body, unreadable_store},
    outbox::Dispatch,
    store::Store,
    wire_json,
};

const MICROSOFT_SCOPES: [&str; 5] = [
    "offline_access",
    "openid",
    "User.Read",
    "Mail.ReadWrite",
    "Mail.Send",
];
const MICROSOFT_LOGIN_ORIGIN: &str = "https://login.microsoftonline.com";
const MICROSOFT_GRAPH_ORIGIN: &str = "https://graph.microsoft.com";
const UNCONFIGURED: &str = "Save your Microsoft client ID in Emc² Settings, then try again.";
const TARGET: &str = "Choose a connected Microsoft account.";
const EXPIRED: &str =
    "This sign-in link has expired or was already used. Start Microsoft sign-in again from Emc².";
const INVALID: &str = "Invalid or expired sign-in. Return to the app and try again.";

pub fn routes(route: &mut Router) {
    route.post("/api/oauth/microsoft/start", start);
    route.get("/api/oauth/microsoft", consent);
    route.get("/api/oauth/microsoft/callback", callback);
}

#[derive(Default)]
struct PendingMicrosoft {
    launches: Mutex<Tickets>,
    states: Mutex<Tickets>,
}

fn pending() -> &'static PendingMicrosoft {
    static PENDING: OnceLock<PendingMicrosoft> = OnceLock::new();
    PENDING.get_or_init(PendingMicrosoft::default)
}

#[derive(Default)]
struct Tickets(VecDeque<(String, Instant, MicrosoftConsent)>);

struct MicrosoftConsent {
    account: Option<String>,
    tenant_id: String,
    code_verifier: Option<String>,
}

impl Tickets {
    fn issue(
        &mut self,
        consent: MicrosoftConsent,
        lifetime: Duration,
        now: Instant,
    ) -> Option<String> {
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

    fn take(&mut self, key: &str, now: Instant) -> Option<MicrosoftConsent> {
        let index = self
            .0
            .iter()
            .position(|(ticket, _, _)| bool::from(ticket.as_bytes().ct_eq(key.as_bytes())))?;
        let (_, until, consent) = self.0.remove(index)?;
        (until >= now).then_some(consent)
    }
}

pub fn microsoft_tenant(tenant_id: Option<&str>) -> Result<String> {
    let raw = tenant_id.unwrap_or("").trim();
    let value = if raw.is_empty() { "common" } else { raw };
    ensure!(
        value.len() <= 128
            && !value.contains("..")
            && !value.starts_with('.')
            && !value.ends_with('.')
            && value
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'.' || b == b'-'),
        "Microsoft tenant ID must be a tenant GUID, domain name, or common, consumers, or organizations."
    );
    Ok(value.to_owned())
}

pub fn create_pkce() -> Result<(String, String)> {
    let mut bytes = [0_u8; 32];
    getrandom::fill(&mut bytes).map_err(|_| anyhow::anyhow!("PKCE generation failed"))?;
    let verifier = URL_SAFE_NO_PAD.encode(bytes);
    let mut hasher = Sha256::new();
    hasher.update(verifier.as_bytes());
    let challenge = URL_SAFE_NO_PAD.encode(hasher.finalize());
    Ok((verifier, challenge))
}

pub fn microsoft_oauth_error(
    error_code: Option<&str>,
    description: Option<&str>,
    subcode: Option<&str>,
) -> &'static str {
    let code = error_code.unwrap_or("").to_ascii_lowercase();
    let desc = description.unwrap_or("").to_ascii_lowercase();
    let sub = subcode.unwrap_or("").to_ascii_lowercase();
    let combined = format!("{code} {sub} {desc}");

    if combined.contains("aadsts90094")
        || combined.contains("admin_consent")
        || combined.contains("consent_required")
        || combined.contains("need admin approval")
        || (combined.contains("administrator") && combined.contains("consent"))
    {
        return "Your organization requires administrator approval before Emc² can access Microsoft mail. Ask your Microsoft 365 administrator to approve this app, then try again.";
    }
    if combined.contains("aadsts53003")
        || combined.contains("aadsts53000")
        || combined.contains("conditional access")
    {
        return "Your organization's Conditional Access policy blocked Microsoft sign-in. Contact your Microsoft 365 administrator.";
    }
    if combined.contains("aadsts50020")
        || combined.contains("aadsts500200")
        || combined.contains("not found in the directory")
    {
        return "This Microsoft account is not permitted by the configured tenant. Check the Microsoft tenant setting in Emc² Settings or sign in with an account from that organization.";
    }
    if combined.contains("aadsts700016")
        || combined.contains("aadsts7000218")
        || combined.contains("aadsts50011")
        || code == "unauthorized_client"
        || code == "invalid_client"
    {
        return "Microsoft sign-in setup does not match your Entra ID app registration. Check the client ID, tenant, redirect URI, and client secret in Emc² Settings.";
    }
    if code == "invalid_grant"
        || combined.contains("aadsts65001")
        || combined.contains("aadsts700082")
        || combined.contains("aadsts50173")
        || combined.contains("aadsts50076")
        || code == "interaction_required"
    {
        return "Microsoft sign-in expired or access was revoked. Reconnect with Microsoft in Emc² Settings.";
    }
    if code == "access_denied" || sub == "cancel" {
        return "Microsoft sign-in was cancelled.";
    }
    "Microsoft connection failed. Reconnect and try again."
}

fn query(request: &Request, name: &str) -> Option<String> {
    let mut values = url::form_urlencoded::parse(request.uri().query()?.as_bytes())
        .filter(|(key, _)| key == name);
    let (_, value) = values.next()?;
    values.next().is_none().then(|| value.into_owned())
}

fn cookie_value(request: &Request, name: &str) -> Option<String> {
    let prefix = format!("{name}=");
    request.header("cookie")?.split(';').find_map(|part| {
        part.trim()
            .strip_prefix(&prefix)
            .map(str::to_owned)
    })
}

fn text(status: StatusCode, message: &str) -> Response {
    (status, message.to_owned())
        .into_response()
        .with_header("content-type", "text/plain; charset=utf-8")
}

fn cookie_header(state: &str, clear: bool, secure: bool) -> String {
    format!(
        "microsoft_oauth_state={state}; Path=/api/oauth/microsoft/callback; {}; HttpOnly{}; SameSite=Lax",
        if clear {
            "Expires=Thu, 01 Jan 1970 00:00:00 GMT"
        } else {
            "Max-Age=600"
        },
        if secure { "; Secure" } else { "" }
    )
}

fn redirect_uri(settings: &Settings) -> String {
    format!("{}/api/oauth/microsoft/callback", settings.app_url)
}

async fn settings_for(
    store: Inject<Store>,
    target: Option<String>,
) -> Result<(Value, Option<Value>)> {
    Ok(tokio::task::spawn_blocking(move || -> Result<_> {
        let account = target
            .as_deref()
            .map(|id| store.provider_account(id))
            .transpose()?
            .flatten();
        Ok((store.provider_config()?, account))
    })
    .await??)
}

async fn start(
    settings: Inject<Settings>,
    store: Inject<Store>,
    dispatch: Inject<Dispatch>,
    request: Request,
) -> Response {
    if !settings.oauth_origin_known {
        return error(
            StatusCode::SERVICE_UNAVAILABLE,
            "Microsoft sign-in requires APP_URL when SERVER_PORT is 0.",
        );
    }
    let input = if request.content().is_none_or(|body| body.is_empty()) {
        Some(json!({}))
    } else {
        json_input(&request)
    };
    let Some(fields) = input
        .and_then(|value| value.as_object().cloned())
        .filter(|fields| fields.keys().all(|key| key == "accountId"))
    else {
        return error(
            StatusCode::BAD_REQUEST,
            "Invalid Microsoft sign-in request.",
        );
    };
    let account = match fields.get("accountId") {
        None => None,
        Some(Value::String(value)) if wire_json::units(value).take(201).count() <= 200 => {
            match super::string(&Value::from(value.as_str())) {
                Ok(value) => (!value.is_empty()).then_some(value),
                Err(_) => return error(StatusCode::BAD_REQUEST, TARGET),
            }
        }
        _ => {
            return error(
                StatusCode::BAD_REQUEST,
                "Invalid Microsoft sign-in request.",
            );
        }
    };
    let Ok((config, target)) = settings_for(store, account.clone()).await else {
        return unreadable_store();
    };
    if account.is_some()
        && target
            .as_ref()
            .is_none_or(|a| a["provider"] != "microsoft")
    {
        return error(StatusCode::BAD_REQUEST, TARGET);
    }
    let Some((_client_id, _secret, configured_tenant)) = settings.microsoft_credentials(&config)
    else {
        return error(StatusCode::BAD_REQUEST, UNCONFIGURED);
    };
    let tenant_raw = target
        .as_ref()
        .and_then(|a| a["credentials"]["tenantId"].as_str())
        .or(configured_tenant.as_deref());
    let tenant_id = match microsoft_tenant(tenant_raw) {
        Ok(t) => t,
        Err(err) => return error(StatusCode::BAD_REQUEST, &err.to_string()),
    };
    match dispatch.while_running(|| {
        pending().launches.lock().unwrap().issue(
            MicrosoftConsent {
                account,
                tenant_id,
                code_verifier: None,
            },
            Duration::from_secs(120),
            Instant::now(),
        )
    }) {
        Some(Some(ticket)) => json_body(
            json!({ "url": format!("/api/oauth/microsoft?launch={ticket}") }).to_string(),
        ),
        Some(None) => error(
            StatusCode::INTERNAL_SERVER_ERROR,
            "Microsoft sign-in could not be started.",
        ),
        None => error(
            StatusCode::SERVICE_UNAVAILABLE,
            "Mail is paused for an application update. Try again shortly.",
        ),
    }
}

async fn consent(
    settings: Inject<Settings>,
    store: Inject<Store>,
    dispatch: Inject<Dispatch>,
    request: Request,
) -> Response {
    if request.method() != Method::GET {
        return text(StatusCode::BAD_REQUEST, EXPIRED);
    }
    let Some(Some(mut consent)) = dispatch.while_running(|| {
        pending()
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
    if consent.account.is_some()
        && target
            .as_ref()
            .is_none_or(|a| a["provider"] != "microsoft")
    {
        return text(StatusCode::BAD_REQUEST, TARGET);
    }
    let Some((client_id, _secret, _configured_tenant)) = settings.microsoft_credentials(&config)
    else {
        return text(StatusCode::BAD_REQUEST, UNCONFIGURED);
    };
    let Ok((verifier, challenge)) = create_pkce() else {
        return text(
            StatusCode::INTERNAL_SERVER_ERROR,
            "Microsoft sign-in could not be started.",
        );
    };
    let tenant_id = consent.tenant_id.clone();
    let prompt = if consent.account.is_some() {
        "consent"
    } else {
        "select_account"
    };
    consent.code_verifier = Some(verifier);

    let Some(Some(state)) = dispatch.while_running(|| {
        pending()
            .states
            .lock()
            .unwrap()
            .issue(consent, Duration::from_secs(600), Instant::now())
    }) else {
        return text(
            StatusCode::SERVICE_UNAVAILABLE,
            "Microsoft sign-in could not be started.",
        );
    };

    let mut auth = Url::parse(&format!(
        "{MICROSOFT_LOGIN_ORIGIN}/{tenant_id}/oauth2/v2.0/authorize"
    ))
    .expect("valid microsoft authorize url");
    {
        let mut params = auth.query_pairs_mut();
        params
            .append_pair("client_id", &client_id)
            .append_pair("response_type", "code")
            .append_pair("redirect_uri", &redirect_uri(&settings))
            .append_pair("response_mode", "query")
            .append_pair("scope", &MICROSOFT_SCOPES.join(" "))
            .append_pair("state", &state)
            .append_pair("code_challenge", &challenge)
            .append_pair("code_challenge_method", "S256")
            .append_pair("prompt", prompt);
        if let Some(email) = target.as_ref().and_then(|a| a["email"].as_str()) {
            params.append_pair("login_hint", email);
        }
    }
    (StatusCode::FOUND, "")
        .into_response()
        .with_header("location", auth.as_str())
        .with_header(
            "set-cookie",
            cookie_header(&state, false, settings.app_url.starts_with("https:")),
        )
        .with_header("referrer-policy", "no-referrer")
}

async fn callback(
    settings: Inject<Settings>,
    store: Inject<Store>,
    dispatch: Inject<Dispatch>,
    request: Request,
) -> Response {
    let clear = cookie_header("", true, settings.app_url.starts_with("https:"));
    let state = query(&request, "state").unwrap_or_default();
    let cookie = cookie_value(&request, "microsoft_oauth_state").unwrap_or_default();
    let consent = pending()
        .states
        .lock()
        .unwrap()
        .take(&state, Instant::now());
    let valid_cookie = !state.is_empty() && bool::from(state.as_bytes().ct_eq(cookie.as_bytes()));
    let Some(consent) = consent.filter(|c| valid_cookie && c.code_verifier.is_some()) else {
        return text(StatusCode::BAD_REQUEST, INVALID).with_header("set-cookie", clear);
    };
    let _work = match dispatch.admit() {
        Ok(work) => work,
        Err(message) => {
            return text(StatusCode::SERVICE_UNAVAILABLE, message).with_header("set-cookie", clear);
        }
    };

    if let Some(err_code) = query(&request, "error") {
        let msg = microsoft_oauth_error(
            Some(&err_code),
            query(&request, "error_description").as_deref(),
            query(&request, "error_subcode").as_deref(),
        );
        dispatch.events.oauth(Some(msg));
        return text(
            StatusCode::BAD_REQUEST,
            &format!("{msg} Return to Emc² to try again."),
        )
        .with_header("set-cookie", clear);
    }

    let Some(code) = query(&request, "code").filter(|c| !c.is_empty()) else {
        let msg = "Microsoft connection failed. Reconnect and try again.";
        dispatch.events.oauth(Some(msg));
        return text(
            StatusCode::BAD_REQUEST,
            &format!("{msg} Return to Emc² to try again."),
        )
        .with_header("set-cookie", clear);
    };

    let Ok((config, _target)) = settings_for(store.clone(), consent.account.clone()).await else {
        return unreadable_store().with_header("set-cookie", clear);
    };
    let Some((client_id, client_secret, _)) = settings.microsoft_credentials(&config) else {
        dispatch.events.oauth(Some(UNCONFIGURED));
        return text(
            StatusCode::BAD_REQUEST,
            &format!("{UNCONFIGURED} Return to Emc² to try again."),
        )
        .with_header("set-cookie", clear);
    };

    let verifier = consent.code_verifier.unwrap_or_default();
    let exchanged = exchange_and_profile(
        &client_id,
        client_secret.as_deref(),
        &consent.tenant_id,
        &code,
        &verifier,
        &redirect_uri(&settings),
    )
    .await;

    let (email, microsoft_oid, access_token, refresh_token, expires_at) = match exchanged {
        Ok(tuple) => tuple,
        Err(msg) => {
            dispatch.events.oauth(Some(&msg));
            return text(
                StatusCode::BAD_REQUEST,
                &format!("{msg} Return to Emc² to try again."),
            )
            .with_header("set-cookie", clear);
        }
    };

    let save_store = store.clone();
    let target = consent.account.clone();
    let tenant = consent.tenant_id.clone();
    match tokio::task::spawn_blocking(move || {
        save_store.connect_microsoft(
            target.as_deref(),
            &email,
            microsoft_oid.as_deref(),
            &access_token,
            refresh_token.as_deref(),
            expires_at,
            &tenant,
        )
    })
    .await
    {
        Ok(Ok(Ok(_account))) => {
            dispatch.events.changed();
            dispatch.events.oauth(None);
            text(
                StatusCode::OK,
                "Account connected. You can close this tab and return to Emc².",
            )
            .with_header("set-cookie", clear)
        }
        Ok(Ok(Err(msg))) => {
            dispatch.events.oauth(Some(msg));
            text(
                StatusCode::BAD_REQUEST,
                &format!("{msg} Return to Emc² to try again."),
            )
            .with_header("set-cookie", clear)
        }
        _ => {
            let msg = "Microsoft connection failed. Reconnect and try again.";
            dispatch.events.oauth(Some(msg));
            text(
                StatusCode::BAD_REQUEST,
                &format!("{msg} Return to Emc² to try again."),
            )
            .with_header("set-cookie", clear)
        }
    }
}

async fn exchange_and_profile(
    client_id: &str,
    client_secret: Option<&str>,
    tenant_id: &str,
    code: &str,
    code_verifier: &str,
    redirect: &str,
) -> std::result::Result<(String, Option<String>, String, Option<String>, i64), String> {
    let http = reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(Duration::from_secs(30))
        .build()
        .map_err(|_| "Microsoft connection failed. Reconnect and try again.".to_owned())?;

    let mut form: Vec<(&str, &str)> = vec![
        ("client_id", client_id),
        ("grant_type", "authorization_code"),
        ("code", code),
        ("redirect_uri", redirect),
        ("code_verifier", code_verifier),
        ("scope", "offline_access openid User.Read Mail.ReadWrite Mail.Send"),
    ];
    if let Some(secret) = client_secret.filter(|s| !s.is_empty()) {
        form.push(("client_secret", secret));
    }

    let token_res = http
        .post(format!(
            "{MICROSOFT_LOGIN_ORIGIN}/{tenant_id}/oauth2/v2.0/token"
        ))
        .form(&form)
        .send()
        .await
        .map_err(|_| "Microsoft connection failed. Reconnect and try again.".to_owned())?;
    let status = token_res.status();
    let bytes = token_res
        .bytes()
        .await
        .map_err(|_| "Microsoft connection failed. Reconnect and try again.".to_owned())?;
    if bytes.len() > 256 * 1024 {
        return Err("Microsoft connection failed. Reconnect and try again.".to_owned());
    }
    let data: Value = serde_json::from_slice(&bytes).unwrap_or_else(|_| json!({}));
    if !status.is_success() {
        return Err(microsoft_oauth_error(
            data["error"].as_str(),
            data["error_description"].as_str(),
            data["suberror"].as_str(),
        )
        .to_owned());
    }
    let access_token = data["access_token"]
        .as_str()
        .filter(|s| !s.is_empty())
        .ok_or_else(|| "Microsoft connection failed. Reconnect and try again.".to_owned())?
        .to_owned();
    let refresh_token = data["refresh_token"]
        .as_str()
        .filter(|s| !s.is_empty())
        .map(str::to_owned);
    let expires_in = data["expires_in"].as_i64().unwrap_or(3600).max(60);
    let expires_at = jiff::Timestamp::now().as_millisecond() + expires_in * 1000;

    let profile_res = http
        .get(format!(
            "{MICROSOFT_GRAPH_ORIGIN}/v1.0/me?$select=id,mail,userPrincipalName"
        ))
        .bearer_auth(&access_token)
        .send()
        .await
        .map_err(|_| "Microsoft connection failed. Reconnect and try again.".to_owned())?;
    if !profile_res.status().is_success() {
        return Err("Microsoft connection failed. Reconnect and try again.".to_owned());
    }
    let profile_bytes = profile_res
        .bytes()
        .await
        .map_err(|_| "Microsoft connection failed. Reconnect and try again.".to_owned())?;
    if profile_bytes.len() > 256 * 1024 {
        return Err("Microsoft connection failed. Reconnect and try again.".to_owned());
    }
    let profile: Value = serde_json::from_slice(&profile_bytes).unwrap_or_else(|_| json!({}));
    let microsoft_oid = profile["id"]
        .as_str()
        .map(str::trim)
        .filter(|s| !s.is_empty() && s.len() <= 128)
        .map(str::to_owned);
    let email = profile["mail"]
        .as_str()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .or_else(|| {
            profile["userPrincipalName"]
                .as_str()
                .map(str::trim)
                .filter(|s| !s.is_empty())
        })
        .filter(|s| s.contains('@') && !s.contains(char::is_whitespace))
        .ok_or_else(|| "Microsoft connection failed. Reconnect and try again.".to_owned())?
        .to_owned();

    Ok((email, microsoft_oid, access_token, refresh_token, expires_at))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn microsoft_tenant_and_pkce_and_error_mapping() {
        assert_eq!(microsoft_tenant(None).unwrap(), "common");
        assert_eq!(microsoft_tenant(Some("  ")).unwrap(), "common");
        assert_eq!(microsoft_tenant(Some("organizations")).unwrap(), "organizations");
        assert_eq!(
            microsoft_tenant(Some("contoso.onmicrosoft.com")).unwrap(),
            "contoso.onmicrosoft.com"
        );
        assert!(microsoft_tenant(Some("../evil")).is_err());
        assert!(microsoft_tenant(Some(".leading")).is_err());
        assert!(microsoft_tenant(Some("bad/path")).is_err());

        let (verifier, challenge) = create_pkce().unwrap();
        assert!(verifier.len() >= 43);
        let mut h = Sha256::new();
        h.update(verifier.as_bytes());
        assert_eq!(challenge, URL_SAFE_NO_PAD.encode(h.finalize()));

        assert!(
            microsoft_oauth_error(Some("consent_required"), None, None)
                .contains("administrator approval")
        );
        assert!(
            microsoft_oauth_error(None, Some("AADSTS53003 blocked"), None)
                .contains("Conditional Access")
        );
        assert!(
            microsoft_oauth_error(Some("access_denied"), None, None).contains("cancelled")
        );
    }
}
