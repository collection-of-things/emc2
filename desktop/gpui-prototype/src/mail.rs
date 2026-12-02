use serde::{Deserialize, de::DeserializeOwned};
use std::{env, error::Error, time::Duration};

type Result<T> = std::result::Result<T, Box<dyn Error + Send + Sync>>;

/// Talks to the per-run loopback service that the prototype launcher owns.
#[derive(Clone)]
pub struct MailApi {
    port: u16,
    token: String,
    client: ureq::Agent,
}

/// The response uses the same mail-summary snapshot as the React interface.
#[derive(Deserialize)]
pub struct Snapshot {
    pub messages: Vec<Summary>,
    pub accounts: Vec<Account>,
}

#[derive(Deserialize)]
pub struct Account {
    pub name: String,
}

/// Stores envelope data. The body arrives only when a message is opened.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Summary {
    pub id: String,
    pub account_id: String,
    pub content_version: String,
    pub sender: String,
    pub address: String,
    pub subject: String,
    pub preview: String,
    pub date: u64,
    pub unread: bool,
    pub relevance: u8,
    pub archived: bool,
    pub snoozed_until: Option<u64>,
    pub direction: Option<String>,
    pub inbox_tab: String,
    pub inbox_tab_override: Option<String>,
    pub handled: Option<serde::de::IgnoredAny>,
    #[serde(default)]
    pub pinned: bool,
}

/// Checks the same Primary criteria for the synthetic inbox.
impl Summary {
    pub fn needs_attention(&self) -> bool {
        !self.archived
            && self.snoozed_until.is_none()
            && self.direction.as_deref() != Some("sent")
            && self.handled.is_none()
            && self.inbox_tab == "primary"
            && (self.unread
                || self.relevance == 3
                || self.pinned
                || self.inbox_tab_override.as_deref() == Some("primary"))
    }
}

#[derive(Deserialize)]
pub struct Body {
    pub body: String,
    pub html: Option<String>,
}

#[derive(Deserialize)]
struct BodyResponse {
    mail: Body,
}

impl MailApi {
    /// A launch without the synthetic service cannot reach an existing profile.
    pub fn from_launcher() -> Result<Self> {
        let port: u16 = env::var("EMC2_PROTOTYPE_PORT")?.parse()?;
        let token = env::var("MAIL_DESKTOP_TOKEN")?;
        if port == 0 || token.len() != 64 || !token.bytes().all(|byte| byte.is_ascii_hexdigit()) {
            return Err("Use the synthetic inbox launcher.".into());
        }
        let client = ureq::Agent::config_builder()
            .proxy(None)
            .max_redirects(0)
            .timeout_global(Some(Duration::from_secs(10)))
            .build()
            .new_agent();
        Ok(Self {
            port,
            token,
            client,
        })
    }

    /// Loads the mailbox index during startup.
    pub fn snapshot(&self) -> Result<Snapshot> {
        self.get("state", &[])
    }

    /// Fetches a body tied to the exact summary the inbox displayed.
    pub fn body(&self, id: &str, account: &str, version: &str) -> Result<Body> {
        if !id
            .strip_prefix("mail-")
            .is_some_and(|value| value.bytes().all(|byte| byte.is_ascii_digit()))
        {
            return Err("Unexpected synthetic message ID.".into());
        }
        let response: BodyResponse = self.get(
            &format!("messages/{id}/body"),
            &[("accountId", account), ("contentVersion", version)],
        )?;
        Ok(response.mail)
    }

    /// Uses GET and the same per-run desktop token as the baseline.
    fn get<T: DeserializeOwned>(&self, route: &str, query: &[(&str, &str)]) -> Result<T> {
        Ok(self
            .client
            .get(format!("http://127.0.0.1:{}/api/{route}", self.port))
            .header("X-Desktop-Token", &self.token)
            .query_pairs(query.iter().copied())
            .call()?
            .body_mut()
            .with_config()
            .limit(12 * 1024 * 1024)
            .read_json()?)
    }
}
