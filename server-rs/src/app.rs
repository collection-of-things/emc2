use anyhow::{Context, Result, ensure};
use laravel::Application;
use laravel::config::Env;
use laravel::http::middleware::{HandleCors, PreventRequestForgery, SpoofMethods, TrustHosts};
use serde_json::{Value, json};
use std::{env, sync::Arc};
use url::Url;

use crate::{
    http::middleware::desktop_session,
    routes,
    store::{Bootstrap, Store, inbox_autopilot},
    wire_json,
};

pub struct Settings {
    pub desktop_token: String,
    pub origins: Vec<String>,
    pub csrf: String,
    pub app_url: String,
    pub oauth_origin_known: bool,
    google_client_id: Option<String>,
    google_client_secret: Option<String>,
    jev_api_key: Option<String>,
    jev_provider: Option<String>,
}

impl Settings {
    pub fn from_env(port: u16) -> Result<Self> {
        let desktop_token = env::var("MAIL_DESKTOP_TOKEN").unwrap_or_default();
        ensure!(
            !desktop_token.is_empty(),
            "A desktop session token is required"
        );
        let explicit_url = env::var("APP_URL").ok().filter(|s| !s.is_empty());
        let oauth_origin_known = explicit_url.is_some() || port != 0;
        let app_url = explicit_url.unwrap_or_else(|| format!("http://127.0.0.1:{port}"));
        let origin = Url::parse(&app_url)
            .context("Invalid APP_URL")?
            .origin()
            .ascii_serialization();
        let mut origins = vec![origin, "http://127.0.0.1:3001".into()];
        if let Ok(origin) = env::var("MAIL_RENDERER_ORIGIN")
            && !origin.is_empty()
        {
            origins.push(origin);
        }
        let mut csrf = [0; 32];
        getrandom::fill(&mut csrf).map_err(|_| anyhow::anyhow!("Cannot generate a CSRF token"))?;
        Ok(Self {
            desktop_token,
            origins,
            csrf: hex::encode(csrf),
            app_url,
            oauth_origin_known,
            google_client_id: env::var("GOOGLE_CLIENT_ID")
                .ok()
                .map(|id| wire_json::literal(&id)),
            google_client_secret: env::var("GOOGLE_CLIENT_SECRET")
                .ok()
                .map(|value| wire_json::literal(&value)),
            jev_api_key: env::var("TYPESAFE_API_KEY").ok(),
            jev_provider: env::var("TYPESAFE_PROVIDER").ok(),
        })
    }

    pub fn google_credentials(&self, saved: &Value) -> Option<(String, String)> {
        let read = |explicit, key| {
            let value = setting(explicit, saved, key).filter(|value| !value.is_empty())?;
            crate::providers::string(&Value::from(value)).ok()
        };
        Some((
            read(&self.google_client_id, "GOOGLE_CLIENT_ID")?,
            read(&self.google_client_secret, "GOOGLE_CLIENT_SECRET")?,
        ))
    }

    pub fn bootstrap(&self, rows: Bootstrap) -> Result<Value> {
        let saved = &rows.config;
        let google_id =
            setting(&self.google_client_id, saved, "GOOGLE_CLIENT_ID").filter(|s| !s.is_empty());
        let google_secret = setting(&self.google_client_secret, saved, "GOOGLE_CLIENT_SECRET");
        let jev_key = setting(&self.jev_api_key, saved, "TYPESAFE_API_KEY");
        let provider = jev_provider(setting(&self.jev_provider, saved, "TYPESAFE_PROVIDER"));
        let inherited_provider = jev_provider(self.jev_provider.as_deref());
        let stored_provider = jev_provider(saved["TYPESAFE_PROVIDER"].as_str());
        ensure!(
            !self.jev_api_key.as_deref().is_some_and(|s| !s.is_empty())
                || inherited_provider == provider,
            "Change the inherited provider and credential together"
        );
        ensure!(
            self.jev_api_key.is_some()
                || !jev_key.is_some_and(|s| !s.is_empty())
                || provider == stored_provider,
            "The saved decision-model key belongs to another provider"
        );
        Ok(json!({
            "draftCount": rows.draft_count,
            "draftToken": rows.draft_token.to_string(),
            "composePreferences": rows.compose.filter(|value| !value.is_null()).unwrap_or_else(|| json!({"templates": [], "signatures": {}})),
            "privacyWords": rows.privacy.filter(|value| !value.is_null()).unwrap_or_else(|| json!({"hidden": [], "visible": []})),
            "csrf": self.csrf,
            "accounts": rows.accounts,
            "labels": rows.labels,
            "rules": rows.rules,
            "googleConfigured": google_id.is_some() && google_secret.is_some_and(|s| !s.is_empty()),
            "googleClientId": google_id,
            "jevConfigured": jev_key.is_some_and(|s| !s.is_empty()),
            "jevProvider": provider,
            "inboxAutopilot": inbox_autopilot(rows.autopilot),
            "lastSync": rows.last_sync,
            "syncing": false,
        }))
    }
}

fn jev_provider(value: Option<&str>) -> &str {
    match value {
        Some("vercel") => "vercel",
        Some("openrouter") => "openrouter",
        _ => "typesafe",
    }
}

fn setting<'a>(explicit: &'a Option<String>, saved: &'a Value, name: &str) -> Option<&'a str> {
    explicit.as_deref().or_else(|| saved[name].as_str())
}

pub fn configure(settings: Settings, store: Store) -> Application {
    let store = Arc::new(store);
    let settings = Arc::new(settings);
    Application::configure()
        .replace_env(Env::default())
        .with_envs([("APP_DEBUG", "false"), ("CACHE_STORE", "memory")])
        .with_services(move |services| {
            services.instance(crate::providers::dispatch(store.clone(), settings.clone()));
            services.instance(crate::providers::oauth::Pending::default());
            services
                .instance_as::<Settings>(settings)
                .instance_as::<Store>(store);
        })
        .booted(|app| async move {
            let dispatch = app.resolve::<crate::outbox::Dispatch>().await?;
            if dispatch.deliver.is_some() {
                let store = app.resolve::<Store>().await?;
                laravel::task::spawn(crate::outbox::Dispatch::run(
                    store.clone(),
                    dispatch.clone(),
                ));
                let settings = app.resolve::<Settings>().await?;
                laravel::task::spawn(crate::providers::watch(store, dispatch, settings));
            }
            Ok(())
        })
        .with_middleware(|middleware, _| {
            middleware
                .remove::<HandleCors>()
                .remove::<PreventRequestForgery>()
                .remove::<SpoofMethods>()
                .remove::<TrustHosts>()
                .append(desktop_session);
        })
        .with_routing(|routing, _| {
            routing.routes(routes::api);
        })
        .create()
}
