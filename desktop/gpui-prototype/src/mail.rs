use serde::{Deserialize, de::DeserializeOwned};
use std::{env, error::Error, fmt::Write, time::Duration};

type Result<T> = std::result::Result<T, Box<dyn Error + Send + Sync>>;

/// Talks to the per-run loopback service that the launcher owns.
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
    pub name: Option<String>,
    pub email: String,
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
    pub archived: bool,
    pub snoozed_until: Option<u64>,
    pub direction: Option<String>,
    pub inbox_tab: String,
    pub handled: Option<serde::de::IgnoredAny>,
}

/// Checks the Primary inbox criteria for the mail snapshot.
impl Summary {
    pub fn in_primary_inbox(&self) -> bool {
        !self.archived
            && self.snoozed_until.is_none()
            && self.direction.as_deref() != Some("sent")
            && self.handled.is_none()
            && self.inbox_tab == "primary"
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
    /// Connects only to the explicit launcher's authenticated loopback session.
    pub fn from_launcher() -> Result<Self> {
        let port: u16 = env::var("EMC2_PROTOTYPE_PORT")?.parse()?;
        let token = env::var("MAIL_DESKTOP_TOKEN")?;
        if port == 0 || token.len() != 64 || !token.bytes().all(|byte| byte.is_ascii_hexdigit()) {
            return Err("Use the GPUI preview or benchmark launcher.".into());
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
        let response: BodyResponse = self.get(
            &body_route(id)?,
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

fn body_route(id: &str) -> Result<String> {
    if matches!(id, "" | "." | "..") {
        return Err("Invalid message ID.".into());
    }
    let mut route = String::from("messages/");
    for byte in id.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'.' | b'_' | b'~') {
            route.push(char::from(byte));
        } else {
            write!(route, "%{byte:02X}").unwrap();
        }
    }
    route.push_str("/body");
    Ok(route)
}

#[cfg(test)]
mod tests {
    use super::body_route;

    #[test]
    fn message_ids_are_single_opaque_segments() {
        assert_eq!(body_route("mail-123").unwrap(), "messages/mail-123/body");
        assert_eq!(
            body_route("abc:inbox/1%?#+é").unwrap(),
            "messages/abc%3Ainbox%2F1%25%3F%23%2B%C3%A9/body"
        );
        for id in ["", ".", ".."] {
            assert!(body_route(id).is_err());
        }
    }
}
