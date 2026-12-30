use aes_gcm::aead::{AeadInPlace, KeyInit};
use aes_gcm::{Aes256Gcm, Nonce, Tag};
use anyhow::{Context, Result, anyhow, ensure};
use base64::Engine;
use base64::engine::general_purpose::{STANDARD, STANDARD_NO_PAD, URL_SAFE, URL_SAFE_NO_PAD};
use rusqlite::{Connection, OpenFlags, OptionalExtension, TransactionBehavior, params};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    env, fs,
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    time::{SystemTime, UNIX_EPOCH},
};
use uuid::Uuid;
use zeroize::Zeroizing;

use crate::{calendar, contacts, drafts, mail_actions, mail_summary, outbox, wire_json};

mod accounts;
mod agents;
pub(crate) use agents::Preparation;
pub mod attention_triage;
mod attachments;
mod google_calendar;
pub mod auto_labels;
pub mod history_import;
mod imap_folders;
mod invitations;
mod notification_policy;
pub mod maintenance;
mod mcp;
mod messages;
mod offers;
mod reply_reminders;
mod rules;
mod workspace_backup;
mod workspace_edits;

pub struct Store {
    cipher: Aes256Gcm,
    undo_cipher: Aes256Gcm,
    path: PathBuf,
    state: Mutex<Reader>,
    mailbox: Mutex<Connection>,
}

struct Reader {
    db: Connection,
    data_version: i64,
    draft_token: Uuid,
    generation: Uuid,
    messages: Option<Arc<str>>,
}

pub struct MailState {
    pub status: Bootstrap,
    pub cursor: String,
    pub messages: Option<Arc<str>>,
}

pub enum MailBody {
    Found { mail: Value, version: String },
    Missing,
    Changed,
}

pub struct Bootstrap {
    pub accounts: Vec<Value>,
    pub labels: Vec<Value>,
    pub auto_labels: Vec<Value>,
    pub auto_label_runs: Vec<Value>,
    pub rules: Vec<Value>,
    pub compose: Option<Value>,
    pub privacy: Option<Value>,
    pub autopilot: Option<Value>,
    pub reply_reminder_preferences: Option<Value>,
    pub config: Value,
    pub draft_count: i64,
    pub draft_token: Uuid,
    pub last_sync: Value,
}

impl Store {
    pub fn from_env() -> Result<Self> {
        let directory = env::var_os("MAIL_DATA_DIR")
            .filter(|value| !value.is_empty())
            .context("An existing MAIL_DATA_DIR is required")?;
        let directory = Path::new(&directory);
        let key = Zeroizing::new(match env::var("MAIL_DATA_KEY") {
            Ok(key) if !key.is_empty() => {
                let key = Zeroizing::new(key);
                STANDARD
                    .decode(key.as_bytes())
                    .or_else(|_| STANDARD_NO_PAD.decode(key.as_bytes()))
                    .or_else(|_| URL_SAFE.decode(key.as_bytes()))
                    .or_else(|_| URL_SAFE_NO_PAD.decode(key.as_bytes()))
                    .map_err(|_| anyhow!("The existing mail store key is invalid"))?
            }
            Err(env::VarError::NotUnicode(_)) => {
                return Err(anyhow!("The existing mail store key is invalid"));
            }
            _ => {
                match fs::symlink_metadata(directory.join("key.protected")) {
                    Ok(_) => {
                        return Err(anyhow!("The protected mail store requires MAIL_DATA_KEY"));
                    }
                    Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                    Err(_) => return Err(anyhow!("The existing mail store key is unavailable")),
                }
                fs::read(directory.join("key"))
                    .map_err(|_| anyhow!("The existing mail store key is unavailable"))?
            }
        });
        if env::var("MAIL_DESKTOP_SIDECAR").as_deref() == Ok("1") {
            ensure!(key.len() == 32, "The existing mail store key is invalid");
            let path = directory.join("mail.sqlite");
            let mut opts = fs::OpenOptions::new();
            opts.write(true).create_new(true);
            #[cfg(unix)]
            {
                use std::os::unix::fs::OpenOptionsExt;
                opts.mode(0o600);
            }
            let needs_init = match opts.open(&path) {
                Ok(_) => true,
                Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {
                    fs::metadata(&path).map(|m| m.len() == 0).unwrap_or(false)
                }
                Err(error) => return Err(error.into()),
            };
            if needs_init {
                let db = Connection::open_with_flags(&path, OpenFlags::SQLITE_OPEN_READ_WRITE)?;
                db.execute_batch(
                    "PRAGMA journal_mode=WAL; PRAGMA synchronous=FULL; PRAGMA secure_delete=ON;
                     CREATE TABLE IF NOT EXISTS records (kind TEXT, id TEXT, value TEXT NOT NULL, PRIMARY KEY(kind,id));
                     CREATE TABLE IF NOT EXISTS attachment_chunks (id TEXT, seq INTEGER, value TEXT NOT NULL, PRIMARY KEY(id,seq));",
                )?;
            }
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                let _ = fs::set_permissions(&path, fs::Permissions::from_mode(0o600));
            }
        }
        Self::open(directory, &key)
    }

    #[cfg(test)]
    pub(crate) fn open_test(directory: &Path, key: &[u8]) -> Result<Self> {
        let path = directory.join("mail.sqlite");
        let db = Connection::open(&path)?;
        db.execute_batch(
            "PRAGMA journal_mode=WAL; PRAGMA synchronous=FULL;
             CREATE TABLE IF NOT EXISTS records (kind TEXT, id TEXT, value TEXT NOT NULL, PRIMARY KEY(kind,id));
             CREATE TABLE IF NOT EXISTS attachment_chunks (id TEXT, seq INTEGER, value TEXT NOT NULL, PRIMARY KEY(id,seq));",
        )?;
        drop(db);
        Self::open(directory, key)
    }

    fn open(directory: &Path, key: &[u8]) -> Result<Self> {
        let cipher = Aes256Gcm::new_from_slice(key)
            .map_err(|_| anyhow!("The existing mail store key is invalid"))?;
        let path = directory.join("mail.sqlite");
        let open = || -> Result<Connection> {
            let db = Connection::open_with_flags(&path, OpenFlags::SQLITE_OPEN_READ_ONLY)
                .map_err(|_| anyhow!("The existing mail store could not be opened read-only"))?;
            db.busy_timeout(std::time::Duration::from_secs(5))?;
            db.execute_batch("PRAGMA temp_store = MEMORY; PRAGMA cache_size = -16000;")?;
            Ok(db)
        };
        let db = open()?;
        let data_version = data_version(&db)?;
        let first = db
            .query_row("SELECT value FROM records LIMIT 1", [], |row| {
                row.get::<_, String>(0)
            })
            .optional()?;
        if let Some(first) = first {
            authenticate(&cipher, &first).map_err(|_| {
                anyhow!("The existing mail store key could not authenticate the database")
            })?;
        }
        let mut undo_key = Zeroizing::new([0; 32]);
        getrandom::fill(&mut *undo_key).map_err(|_| anyhow!("Cannot generate a local undo key"))?;
        Ok(Self {
            cipher,
            undo_cipher: Aes256Gcm::new_from_slice(&*undo_key).expect("fixed key size"),
            mailbox: Mutex::new(open()?),
            path,
            state: Mutex::new(Reader {
                db,
                data_version,
                draft_token: Uuid::new_v4(),
                generation: Uuid::new_v4(),
                messages: None,
            }),
        })
    }

    pub fn bootstrap(&self) -> Result<Bootstrap> {
        Ok(self.read(None, None)?.0.status)
    }

    pub fn provider_accounts(&self) -> Result<Vec<Value>> {
        all(&self.cipher, &self.reader()?.db, "account")
    }

    fn unread_arrivals<T>(
        &self,
        account: &Value,
        fresh: &[String],
        project: impl Fn(&str, &Value) -> T,
    ) -> Result<Vec<T>> {
        let mut reader = self.reader()?;
        let db = reader.db.transaction()?;
        let id = crate::providers::string(&account["id"])?;
        if !get(&self.cipher, &db, "account", &id)?
            .is_some_and(|current| crate::providers::same_account(&current, account))
        {
            return Ok(Vec::new());
        }
        let mut result = Vec::new();
        for id in fresh {
            if let Some(mail) = get(&self.cipher, &db, "mail", id)?
                && mail["accountId"] == account["id"]
                && mail["unread"] == true
                && mail["handled"].is_null()
            {
                result.push(project(id, &mail));
            }
        }
        Ok(result)
    }

    pub fn unread_arrival_ids(&self, account: &Value, fresh: &[String]) -> Result<Vec<String>> {
        self.unread_arrivals(account, fresh, |id, _| id.to_owned())
    }

    pub fn arrival_notifications(&self, account: &Value, fresh: &[String]) -> Result<Vec<Value>> {
        let mut reader = self.reader()?;
        let db = reader.db.transaction()?;
        let id = crate::providers::string(&account["id"])?;
        if !get(&self.cipher, &db, "account", &id)?
            .is_some_and(|current| crate::providers::same_account(&current, account))
        {
            return Ok(Vec::new());
        }
        let policy = get(&self.cipher, &db, "notificationPolicy", &id)?
            .unwrap_or_else(crate::notification_policy::default_policy);
        if policy["mode"] == "off" {
            return Ok(Vec::new());
        }
        let (rules, known) = if policy["mode"] == "attention" {
            let rules = all(&self.cipher, &db, "rule")?;
            let mut known = std::collections::HashSet::new();
            let mut stmt = db.prepare_cached("SELECT value FROM records WHERE kind = 'mail'")?;
            let mut rows = stmt.query([])?;
            while let Some(row) = rows.next()? {
                let mail = decrypt(&self.cipher, row.get_ref(0)?.as_str()?)?;
                if mail["accountId"] == account["id"] && mail["direction"] == "sent" {
                    let to = mail["to"].as_str().unwrap_or("");
                    let cc = mail["cc"].as_str().unwrap_or("");
                    mail_summary::collect_correspondent_addresses(to, cc, &mut known);
                }
            }
            (rules, known)
        } else {
            (Vec::new(), std::collections::HashSet::new())
        };
        let now_ms = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_millis() as i64)
            .unwrap_or(0);
        let mut result = Vec::new();
        for mail_id in fresh {
            if let Some(mail) = get(&self.cipher, &db, "mail", mail_id)?
                && mail["accountId"] == account["id"]
                && mail["unread"] == true
                && mail["handled"].is_null()
                && crate::notification_policy::is_eligible(&policy, &mail, now_ms, || {
                    mail_summary::is_primary_attention(&mail, &rules, &known)
                })
            {
                result.push(crate::events::notification(&mail));
            }
        }
        Ok(result)
    }

    pub fn missing_mail_ids<'a>(
        &self,
        ids: impl Iterator<Item = &'a str>,
    ) -> Result<std::collections::HashSet<&'a str>> {
        let mut reader = self.reader()?;
        let db = reader.db.transaction()?;
        let mut select =
            db.prepare_cached("SELECT 1 FROM records WHERE kind = 'mail' AND id = ?")?;
        let mut missing = std::collections::HashSet::new();
        for id in ids {
            if !select.exists([id])? {
                missing.insert(id);
            }
        }
        Ok(missing)
    }

    pub fn had_synced(&self, account: &Value) -> Result<bool> {
        let id = crate::providers::string(&account["id"])?;
        let Some(current) = self.provider_account(&id)? else {
            return Ok(false);
        };
        if !crate::providers::same_account(&current, account) {
            return Ok(false);
        }
        match current["hasSynced"].as_bool() {
            Some(value) => Ok(value),
            None => Ok(!self.cached_provider_mail(account)?.is_empty()),
        }
    }

    pub fn logo_directory(&self) -> &Path {
        self.path.parent().expect("store directory")
    }

    pub fn logo_domains(&self) -> Result<Vec<String>> {
        let reader = self.reader()?;
        let mut stmt = reader
            .db
            .prepare_cached("SELECT value FROM records WHERE kind = 'mail'")?;
        let mut rows = stmt.query([])?;
        let mut domains = std::collections::BTreeSet::new();
        while let Some(row) = rows.next()? {
            let mail = decrypt(&self.cipher, &row.get::<_, String>(0)?)?;
            if let Some(domain) = crate::logos::domain(mail["address"].as_str().unwrap_or_default())
            {
                domains.insert(domain);
                if domains.len() > 300 {
                    domains.pop_last();
                }
            }
        }
        Ok(domains.into_iter().collect())
    }

    pub fn contacts(&self) -> Result<contacts::ContactList> {
        self.contact_rows(false)
    }

    pub fn suggestion_contacts(&self) -> Result<contacts::ContactList> {
        self.contact_rows(true)
    }

    fn contact_rows(&self, for_suggestions: bool) -> Result<contacts::ContactList> {
        let mut reader = self.reader()?;
        let db = reader.db.transaction()?;
        let ids: std::collections::HashSet<_> = all(&self.cipher, &db, "account")?
            .into_iter()
            .filter_map(|account| account["id"].as_str().map(str::to_owned))
            .collect();
        let connected = |item: &Value| {
            item["accountId"]
                .as_str()
                .is_some_and(|id| ids.contains(id))
        };
        let mut saved: Vec<_> = all(&self.cipher, &db, "contact")?
            .into_iter()
            .filter(connected)
            .collect();
        let mut recent: Vec<_> = all(&self.cipher, &db, "recentRecipient")?
            .into_iter()
            .filter(connected)
            .collect();
        // Older rows can include Bcc and carry no evidence of To/Cc use.
        recent.retain_mut(|row| {
            let eligible = row.as_object_mut().and_then(|row| row.shift_remove("toOrCc"))
                == Some(Value::Bool(true));
            !for_suggestions || eligible
        });
        let mut hidden: Vec<_> = all(&self.cipher, &db, "hiddenSuggestion")?
            .into_iter()
            .filter(connected)
            .collect();
        contacts::sort_saved(&mut saved);
        contacts::sort_recent(&mut recent);
        hidden.sort_by(|a, b| {
            mail_summary::COLLATION
                .compare(
                    a["email"].as_str().unwrap_or_default(),
                    b["email"].as_str().unwrap_or_default(),
                )
                .then_with(|| {
                    mail_summary::COLLATION.compare(
                        a["id"].as_str().unwrap_or_default(),
                        b["id"].as_str().unwrap_or_default(),
                    )
                })
        });
        Ok(contacts::ContactList {
            saved,
            recent,
            hidden,
        })
    }

    pub fn change_contact(&self, change: contacts::Change) -> Result<contacts::Outcome> {
        use contacts::Change;
        use laravel::http::StatusCode;
        let mut writer = self.open_writer()?;
        let db = writer.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let missing = (StatusCode::NOT_FOUND, "Contact not found.");
        let (id, account, fields, mut contact, status) = match change {
            Change::Import(input) => return self.import_contacts(db, input),
            Change::Hide { account, email } => {
                let source_exists = get(&self.cipher, &db, "account", &account)?.is_some()
                    && all(&self.cipher, &db, "contact")?
                        .into_iter()
                        .chain(all(&self.cipher, &db, "recentRecipient")?)
                        .any(|item| {
                            item["accountId"].as_str() == Some(account.as_str())
                                && item["email"]
                                    .as_str()
                                    .is_some_and(|other| other.eq_ignore_ascii_case(&email))
                        });
                if !source_exists {
                    return Ok(Err(missing));
                }
                if let Some(existing) = all(&self.cipher, &db, "hiddenSuggestion")?
                    .into_iter()
                    .find(|item| {
                        item["email"]
                            .as_str()
                            .is_some_and(|other| other.eq_ignore_ascii_case(&email))
                    })
                {
                    db.commit()?;
                    return Ok(Ok((StatusCode::OK, existing)));
                }
                let id = Uuid::new_v4().to_string();
                let row = json!({"id":id,"accountId":account,"email":email});
                self.put_record(&db, "hiddenSuggestion", &id, &row)?;
                db.commit()?;
                return Ok(Ok((StatusCode::OK, row)));
            }
            Change::Restore { id } => {
                if get(&self.cipher, &db, "hiddenSuggestion", &id)?.is_none() {
                    return Ok(Err(missing));
                }
                remove_record(&db, "hiddenSuggestion", &id)?;
                db.commit()?;
                return Ok(Ok((StatusCode::OK, json!({"ok":true}))));
            }
            Change::Delete { id, recent } => {
                let kind = if recent { "recentRecipient" } else { "contact" };
                if get(&self.cipher, &db, kind, &id)?.is_none() {
                    return Ok(Err(missing));
                }
                remove_record(&db, kind, &id)?;
                db.commit()?;
                return Ok(Ok((StatusCode::OK, json!({"ok":true}))));
            }
            Change::Create { account, fields } => {
                if get(&self.cipher, &db, "account", &account)?.is_none() {
                    return Ok(Err((StatusCode::NOT_FOUND, "Account not found.")));
                }
                let id = Uuid::new_v4().to_string();
                let contact = json!({"kind":"saved","id":id,"accountId":account});
                (id, account, fields, contact, StatusCode::CREATED)
            }
            Change::Update { id, fields } => {
                let Some(contact) = get(&self.cipher, &db, "contact", &id)? else {
                    return Ok(Err(missing));
                };
                let account = contact["accountId"]
                    .as_str()
                    .context("Missing account ID")?
                    .to_owned();
                (id, account, fields, contact, StatusCode::OK)
            }
        };
        let existing: Vec<_> = all(&self.cipher, &db, "contact")?
            .into_iter()
            .filter(|item| item["accountId"] == account)
            .collect();
        let email = fields["email"].as_str().context("Missing address")?;
        if existing.iter().any(|item| {
            item["id"] != id
                && item["email"]
                    .as_str()
                    .is_some_and(|other| other.eq_ignore_ascii_case(email))
        }) {
            return Ok(Err((
                StatusCode::CONFLICT,
                "This account already has a contact with that address.",
            )));
        }
        if status == StatusCode::CREATED && existing.len() >= 1000 {
            return Ok(Err((
                StatusCode::CONFLICT,
                "Contact limit reached for this account. Delete a contact before adding another.",
            )));
        }
        contact["name"] = fields["name"].clone();
        contact["email"] = fields["email"].clone();
        contact["updatedAt"] = now_millis()?.into();
        self.put_record(&db, "contact", &id, &contact)?;
        db.commit()?;
        Ok(Ok((status, contact)))
    }

    fn import_contacts(
        &self,
        db: rusqlite::Transaction<'_>,
        input: contacts::Import,
    ) -> Result<contacts::Outcome> {
        use laravel::http::StatusCode;
        if get(&self.cipher, &db, "account", &input.account)?.is_none() {
            return Ok(Err((StatusCode::NOT_FOUND, "Account not found.")));
        }
        let mut existing: Vec<_> = all(&self.cipher, &db, "contact")?
            .into_iter()
            .filter(|item| item["accountId"] == input.account)
            .collect();
        existing.sort_by(|a, b| {
            mail_summary::COLLATION.compare(
                a["id"].as_str().unwrap_or_default(),
                b["id"].as_str().unwrap_or_default(),
            )
        });
        let mut hash = Sha256::new();
        for (i, item) in existing.iter().enumerate() {
            if i > 0 {
                hash.update(b"\n");
            }
            for field in ["id", "email", "name"] {
                hash.update(
                    String::from_utf16_lossy(
                        &wire_json::units(item[field].as_str().unwrap_or_default())
                            .collect::<Vec<_>>(),
                    )
                    .as_bytes(),
                );
                hash.update(b"\0");
            }
            if item["updatedAt"].is_number() {
                hash.update(item["updatedAt"].to_string().as_bytes());
            }
        }
        let revision = hex::encode(hash.finalize());
        if input
            .revision
            .as_ref()
            .is_some_and(|value| value != &revision)
        {
            return Ok(Err((
                StatusCode::CONFLICT,
                "Contacts changed since this preview. Preview the file again.",
            )));
        }
        let addresses: std::collections::HashMap<_, _> = existing
            .iter()
            .filter_map(|item| Some((item["email"].as_str()?.to_lowercase(), item)))
            .collect();
        let mut fresh = Vec::new();
        let mut changes = Vec::new();
        let mut updates = Vec::new();
        let mut unchanged = 0;
        let mut found = std::collections::HashSet::new();
        for fields in input.contacts {
            let email = fields["email"]
                .as_str()
                .context("Missing address")?
                .to_lowercase();
            if let Some(other) = addresses.get(&email) {
                if fields["name"] != "" && fields["name"] != other["name"] {
                    changes.push(json!({"email":other["email"],"name":fields["name"],"previousName":other["name"]}));
                    if input.update_names && input.revision.is_some() {
                        let mut contact = (*other).clone();
                        contact["name"] = fields["name"].clone();
                        contact["updatedAt"] = now_millis()?.into();
                        updates.push(contact);
                    }
                } else {
                    unchanged += 1;
                }
            } else {
                fresh.push(fields);
            }
            found.insert(email);
        }
        if existing.len() + fresh.len() > 1000 {
            return Ok(Err((
                StatusCode::CONFLICT,
                "This import exceeds the 1000-contact limit for this account. Choose a smaller export or remove contacts first.",
            )));
        }
        if input.revision.is_some() {
            for item in &fresh {
                let id = Uuid::new_v4().to_string();
                let contact = json!({"kind":"saved","id":id,"accountId":input.account,"name":item["name"],"email":item["email"],"updatedAt":now_millis()?});
                self.put_record(&db, "contact", &id, &contact)?;
            }
            for item in updates {
                self.put_record(
                    &db,
                    "contact",
                    item["id"].as_str().context("Missing contact ID")?,
                    &item,
                )?;
            }
            db.commit()?;
        }
        let missing = existing
            .iter()
            .filter(|row| {
                row["email"]
                    .as_str()
                    .is_none_or(|value| !found.contains(&value.to_lowercase()))
            })
            .count();
        Ok(Ok((
            StatusCode::OK,
            json!({
                "added":fresh.len(),"changed":changes.len(),"updated":if input.update_names { changes.len() } else { 0 },
                "unchanged":unchanged,"missing":missing,"skipped":input.skipped,"sample":&fresh[..fresh.len().min(5)],
                "changes":changes,"revision":revision
            }),
        )))
    }

    fn record_recent_recipients(&self, payload: &Value) -> Result<()> {
        let account = payload["accountId"]
            .as_str()
            .context("Missing account ID")?;
        let mut writer = self.open_writer()?;
        let db = writer.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let accounts = all(&self.cipher, &db, "account")?;
        if !accounts.iter().any(|item| item["id"] == account) {
            return Ok(());
        }
        let mut recent: Vec<_> = all(&self.cipher, &db, "recentRecipient")?
            .into_iter()
            .filter(|item| item["accountId"] == account)
            .collect();
        let mut last = recent
            .iter()
            .filter_map(|item| item["lastSentAt"].as_u64())
            .max()
            .unwrap_or(0);
        for email in ["to", "cc"]
            .iter()
            .flat_map(|key| payload[key].as_array().into_iter().flatten())
            .filter_map(Value::as_str)
            .map(str::trim)
            .filter(|email| !email.is_empty())
        {
            if accounts.iter().any(|item| {
                item["email"]
                    .as_str()
                    .is_some_and(|own| own.eq_ignore_ascii_case(email))
            }) {
                continue;
            }
            last = now_millis()?.max(last.saturating_add(1));
            let found = recent.iter().position(|item| {
                item["email"]
                    .as_str()
                    .is_some_and(|address| address.eq_ignore_ascii_case(email))
            });
            let mut recipient = found.map(|index| recent.swap_remove(index)).unwrap_or_else(|| json!({
                "kind":"recent","id":Uuid::new_v4().to_string(),"accountId":account,"email":email
            }));
            recipient["toOrCc"] = true.into();
            recipient["lastSentAt"] = last.into();
            self.put_record(
                &db,
                "recentRecipient",
                recipient["id"].as_str().context("Missing recipient ID")?,
                &recipient,
            )?;
            recent.push(recipient);
        }
        contacts::sort_recent(&mut recent);
        for item in recent.iter().skip(200) {
            remove_record(
                &db,
                "recentRecipient",
                item["id"].as_str().context("Missing recipient ID")?,
            )?;
        }
        db.commit()?;
        Ok(())
    }

    pub fn save_availability(&self, value: &Value) -> Result<()> {
        let db = self.open_writer()?;
        self.put_record(&db, "availability", "working", value)
    }

    pub fn calendar_events(&self, range: &calendar::Range) -> Result<calendar::Outcome> {
        let mut reader = self.reader()?;
        let db = reader.db.transaction()?;
        let mut events = all(&self.cipher, &db, "calendarEvent")?;
        if let Err(problem) = calendar::visible_events(&mut events, range) {
            return Ok(Err(problem));
        }
        let mut google = Vec::new();
        for account in all(&self.cipher, &db, "account")?
            .into_iter()
            .filter(|a| a["provider"] == "gmail")
        {
            let id = account["id"].as_str().context("Missing account ID")?;
            let connection = get(&self.cipher, &db, "googleCalendar", id)?;
            let saved = connection.as_ref().unwrap_or(&Value::Null);
            let cache = get(
                &self.cipher,
                &db,
                "googleCalendarWindow",
                &calendar::window_id(id, range),
            )?;
            let window = cache.as_ref().unwrap_or(&Value::Null);
            if let Some(cached) = window["events"].as_array() {
                events.extend(cached.iter().cloned());
            }
            let access = saved["access"] == true;
            let status = if connection.is_none() {
                "not-connected"
            } else if saved["error"] == "api-disabled" {
                "api-disabled"
            } else if !access {
                "needs-consent"
            } else {
                "connected"
            };
            let mut item = json!({
                "accountId":id,"status":status,
                "calendars":saved.get("calendars").cloned().unwrap_or_else(|| json!([])),
                "syncedAt":window["syncedAt"].as_u64().unwrap_or_default(),
                "stale":cache.is_none() || window["stale"] == true || !access || !saved["error"].is_null()
            });
            if let Some(selected) = saved.get("selectedIds") {
                item["selectedIds"] = selected.clone();
            }
            if let Some(error) = saved.get("error").or_else(|| window.get("error")) {
                item["error"] = error.clone();
            }
            google.push(item);
        }
        calendar::sort_events(&mut events);
        Ok(Ok((
            laravel::http::StatusCode::OK,
            json!({"events":events,"google":google}),
        )))
    }

    pub fn calendar_operations(&self, event: &str) -> Result<calendar::Outcome> {
        let mut reader = self.reader()?;
        let db = reader.db.transaction()?;
        let mut operations = Vec::new();
        for op in all(&self.cipher, &db, "calendarOperation")? {
            if op["eventId"] != event
                || !op["kind"]
                    .as_str()
                    .is_some_and(|kind| kind.starts_with("google-"))
            {
                continue;
            }
            if let Some(account) = op["accountId"].as_str()
                && get(&self.cipher, &db, "account", account)?.is_some()
            {
                operations.push(Value::Object(
                    [
                        "id",
                        "state",
                        "kind",
                        "requestId",
                        "response",
                        "result",
                        "sourceMailId",
                        "sourceFingerprint",
                    ]
                    .into_iter()
                    .filter_map(|key| op.get(key).map(|value| (key.into(), value.clone())))
                    .collect(),
                ));
            }
        }
        Ok(Ok((
            laravel::http::StatusCode::OK,
            Value::Array(operations),
        )))
    }

    pub fn select_calendars(
        &self,
        account: &str,
        selected: Vec<Value>,
    ) -> Result<calendar::Outcome> {
        use laravel::http::StatusCode;
        let mut writer = self.open_writer()?;
        let db = writer.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let current = get(&self.cipher, &db, "account", account)?;
        let Some(mut connection) =
            get(&self.cipher, &db, "googleCalendar", account)?.filter(|value| {
                value["access"] == true
                    && current.is_some_and(|account| account["provider"] == "gmail")
            })
        else {
            return Ok(Err(calendar::conflict("Connect Google Calendar first.")));
        };
        let calendars = connection["calendars"]
            .as_array()
            .context("Invalid calendar list")?;
        if selected
            .iter()
            .any(|id| !calendars.iter().any(|calendar| &calendar["id"] == id))
        {
            return Ok(Err((
                StatusCode::BAD_REQUEST,
                "Choose calendars from this account.",
            )));
        }
        connection["selectedIds"] = selected.into();
        connection["generation"] = Uuid::new_v4().to_string().into();
        self.put_record(&db, "googleCalendar", account, &connection)?;
        for window in all(&self.cipher, &db, "googleCalendarWindow")? {
            if window["accountId"] == account {
                let from = window["from"]
                    .as_str()
                    .context("Missing calendar window start")?;
                let to = window["to"]
                    .as_str()
                    .context("Missing calendar window end")?;
                remove_record(
                    &db,
                    "googleCalendarWindow",
                    &calendar::window_key(account, from, to),
                )?;
            }
        }
        db.commit()?;
        Ok(Ok((StatusCode::OK, json!({"ok":true}))))
    }

    fn session_parent(&self, db: &Connection, id: &str) -> Result<Option<Value>> {
        let Some(parent) = get(&self.cipher, db, "commitment", id)? else {
            return Ok(None);
        };
        let (Some(account), Some(source)) = (
            parent["accountId"].as_str(),
            parent["sourceMailId"].as_str(),
        ) else {
            return Ok(None);
        };
        if matches!(parent["status"].as_str(), Some("done" | "cancelled"))
            || get(&self.cipher, db, "account", account)?.is_none()
            || !get(&self.cipher, db, "mail", source)?
                .is_some_and(|mail| mail["accountId"] == account)
        {
            return Ok(None);
        }
        Ok(Some(parent))
    }

    pub fn calendar_sessions(&self, id: &str) -> Result<calendar::Outcome> {
        use laravel::http::StatusCode;
        let mut reader = self.reader()?;
        let db = reader.db.transaction()?;
        let parent = self.session_parent(&db, id)?;
        let mut sessions = Vec::new();
        for event in all(&self.cipher, &db, "calendarEvent")? {
            if event.get("workSession").is_none() {
                continue;
            }
            let metadata = match calendar::session_metadata(&event) {
                Ok(metadata) => metadata,
                Err(problem) => return Ok(Err(problem)),
            };
            if metadata["commitmentId"] == id && metadata["status"] != "removed" {
                sessions.push(event);
            }
        }
        calendar::sort_events(&mut sessions);
        let available = parent.as_ref().is_some_and(|parent| {
            sessions
                .iter()
                .all(|session| session_binding(session, parent))
        });
        let mut result = json!({"sessions":sessions,"available":available});
        if !available {
            result["reason"] = if parent.is_none() {
                calendar::PARENT_UNAVAILABLE
            } else {
                "Session source/account changed. Review saved work before scheduling."
            }
            .into();
        }
        Ok(Ok((StatusCode::OK, result)))
    }

    pub fn calendar_session(&self, id: &str) -> Result<calendar::Outcome> {
        Ok(self
            .saved_session(&self.reader()?.db, id, None)?
            .map(|event| (laravel::http::StatusCode::OK, event)))
    }

    fn saved_session(
        &self,
        db: &Connection,
        id: &str,
        expected: Option<u64>,
    ) -> Result<Result<Value, calendar::Problem>> {
        let Some(event) = get(&self.cipher, db, "calendarEvent", id)?
            .filter(|event| event.get("workSession").is_some())
        else {
            return Ok(Err((
                laravel::http::StatusCode::NOT_FOUND,
                "Work session not found.",
            )));
        };
        if let Err(problem) = calendar::session_metadata(&event) {
            return Ok(Err(problem));
        }
        if expected.is_some() && drafts::revision(&event["revision"]) != expected {
            return Ok(Err(calendar::conflict(
                "Work session changed. Read its saved state before continuing.",
            )));
        }
        Ok(Ok(event))
    }

    pub fn change_session(&self, change: calendar::SessionChange) -> Result<calendar::Outcome> {
        use calendar::{SessionChange, conflict};
        use laravel::http::StatusCode;
        let mut writer = self.open_writer()?;
        let db = writer.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let (id, status, mut event) = match change {
            SessionChange::Create(id, commitment, expected, times) => {
                let creation = hex::encode(Sha256::digest(wire_json::encode(&json!([
                    id,
                    commitment,
                    expected,
                    times.start,
                    times.end,
                    times.busy,
                    times.zone
                ]))));
                if let Some(event) = get(&self.cipher, &db, "calendarEvent", &id)? {
                    if event.get("workSession").is_some() {
                        match calendar::session_metadata(&event) {
                            Ok(metadata) if metadata["creationInput"] == creation => {
                                return Ok(Ok((StatusCode::OK, event)));
                            }
                            Err(problem) => return Ok(Err(problem)),
                            _ => {}
                        }
                    }
                    return Ok(Err(conflict(
                        "This UUID already belongs to different saved work. Read the saved record.",
                    )));
                }
                let parent = match self.scheduling_parent(&db, &commitment, expected, None)? {
                    Ok(parent) => parent,
                    Err(problem) => return Ok(Err(problem)),
                };
                if let Err(problem) = times.check(all(&self.cipher, &db, "calendarEvent")?, None) {
                    return Ok(Err(problem));
                }
                let title = wire_json::from_units(
                    wire_json::units(parent["text"].as_str().context("Invalid task title")?)
                        .take(300),
                );
                let event = json!({
                    "id":id,"source":"local","title":title,"accountId":parent["accountId"],
                    "sourceMailId":parent["sourceMailId"],"start":times.start,"end":times.end,
                    "allDay":false,"attendees":[],"revision":1,
                    "workSession":{"commitmentId":parent["id"],"status":"planned","busy":times.busy,"creationInput":creation}
                });
                (id, StatusCode::CREATED, event)
            }
            SessionChange::Edit(id, expected, parent_revision, times) => {
                let mut event = match self.saved_session(&db, &id, Some(expected))? {
                    Ok(event) => event,
                    Err(problem) => return Ok(Err(problem)),
                };
                if event["workSession"]["status"] != "planned" {
                    return Ok(Err(conflict(
                        "Only a planned session can move. Removed sessions cannot be restored.",
                    )));
                }
                if let Err(problem) = self.scheduling_parent(
                    &db,
                    event["workSession"]["commitmentId"].as_str().unwrap(),
                    parent_revision,
                    Some(&event),
                )? {
                    return Ok(Err(problem));
                }
                if let Err(problem) =
                    times.check(all(&self.cipher, &db, "calendarEvent")?, Some(&id))
                {
                    return Ok(Err(problem));
                }
                event["start"] = times.start.into();
                event["end"] = times.end.into();
                event["workSession"]["busy"] = times.busy.into();
                event["revision"] = (expected + 1).into();
                (id, StatusCode::OK, event)
            }
            SessionChange::Transition(id, expected, status) => {
                let mut event = match self.saved_session(&db, &id, Some(expected))? {
                    Ok(event) => event,
                    Err(problem) => return Ok(Err(problem)),
                };
                let current = &event["workSession"]["status"];
                if current == "removed" || status == "finished" && current != "planned" {
                    return Ok(Err(conflict(
                        "This session is already finished or removed. Read its saved state.",
                    )));
                }
                event["workSession"]["status"] = status.into();
                event["revision"] = (expected + 1).into();
                (id, StatusCode::OK, event)
            }
        };
        event["updatedAt"] = now_millis()?.into();
        self.put_record(&db, "calendarEvent", &id, &event)?;
        db.commit()?;
        Ok(Ok((status, event)))
    }

    fn scheduling_parent(
        &self,
        db: &Connection,
        commitment: &str,
        revision: u64,
        binding: Option<&Value>,
    ) -> Result<Result<Value, calendar::Problem>> {
        use calendar::conflict;
        let Some(parent) = self
            .session_parent(db, commitment)?
            .filter(|parent| binding.is_none_or(|event| session_binding(event, parent)))
        else {
            return Ok(Err(conflict(calendar::PARENT_UNAVAILABLE)));
        };
        if drafts::revision(&parent["revision"]) != Some(revision) {
            return Ok(Err(conflict(
                "Task changed. Refresh and review it before scheduling.",
            )));
        }
        Ok(Ok(parent))
    }

    pub fn change_calendar(&self, change: calendar::Change) -> Result<calendar::Outcome> {
        use calendar::Change;
        use laravel::http::StatusCode;
        let mut writer = self.open_writer()?;
        let db = writer.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let fields = [
            "title",
            "start",
            "end",
            "allDay",
            "accountId",
            "location",
            "description",
            "meetLink",
            "sourceMailId",
            "attendees",
        ];
        let (id, input, expected) = match change {
            Change::Create(id, input) => (id, Some(input), None),
            Change::Edit(id, expected, input) => (id, Some(input), Some(expected)),
            Change::Delete(id, expected) => (id, None, Some(expected)),
        };
        let current = get(&self.cipher, &db, "calendarEvent", &id)?;
        if expected.is_some() && current.is_none() {
            return Ok(Err((StatusCode::NOT_FOUND, "Event not found.")));
        }
        if current
            .as_ref()
            .is_some_and(|event| event.get("workSession").is_some())
        {
            let message = if expected.is_none() {
                "Use the work session controls for this saved UUID."
            } else {
                "Use the work session controls. Sessions cannot be changed through ordinary events."
            };
            return Ok(Err((StatusCode::CONFLICT, message)));
        }
        if let Some(input) = &input {
            let account = input["accountId"].as_str();
            if let Some(account) = account
                && get(&self.cipher, &db, "account", account)?.is_none()
            {
                return Ok(Err((
                    StatusCode::BAD_REQUEST,
                    "Choose a connected account.",
                )));
            }
            if let Some(source) = input["sourceMailId"].as_str() {
                let mail = get(&self.cipher, &db, "mail", source)?;
                if mail.is_none()
                    && !current
                        .as_ref()
                        .is_some_and(|event| event["sourceMailId"] == source)
                {
                    return Ok(Err((
                        StatusCode::BAD_REQUEST,
                        "The linked email is no longer available.",
                    )));
                }
                let source_account = mail
                    .as_ref()
                    .or(current.as_ref())
                    .and_then(|value| value["accountId"].as_str());
                if account.is_none() || source_account != account {
                    return Ok(Err((
                        StatusCode::BAD_REQUEST,
                        "The linked email belongs to another account.",
                    )));
                }
            }
        }
        let (status, mut event) = match (current, expected, input) {
            (Some(event), None, Some(input)) => {
                if event["revision"] == 1
                    && fields
                        .iter()
                        .all(|field| event.get(field) == input.get(field))
                {
                    return Ok(Ok((StatusCode::OK, event)));
                }
                return Ok(Err((
                    StatusCode::CONFLICT,
                    "This event was already saved with different details. Refresh the calendar.",
                )));
            }
            (Some(mut event), Some(expected), input) => {
                if event["source"] != "local" {
                    return Ok(Err((
                        StatusCode::CONFLICT,
                        if input.is_some() {
                            "Edit synced events in their own calendar."
                        } else {
                            "Delete synced events in their own calendar."
                        },
                    )));
                }
                if drafts::revision(&event["revision"]) != Some(expected) {
                    return Ok(Err((
                        StatusCode::CONFLICT,
                        if input.is_some() {
                            "Event changed. Refresh before saving."
                        } else {
                            "Event changed. Refresh before deleting."
                        },
                    )));
                }
                let Some(input) = input else {
                    remove_record(&db, "calendarEvent", &id)?;
                    db.commit()?;
                    return Ok(Ok((StatusCode::OK, json!({"ok":true}))));
                };
                if event["uid"].as_str().is_some_and(|uid| !uid.is_empty())
                    && input["accountId"] != event["accountId"]
                {
                    return Ok(Err((
                        StatusCode::CONFLICT,
                        "An invited event cannot change accounts.",
                    )));
                }
                let object = event.as_object_mut().context("Invalid event record")?;
                for field in fields {
                    if let Some(value) = input.get(field) {
                        object.insert(field.into(), value.clone());
                    } else {
                        object.shift_remove(field);
                    }
                }
                event["revision"] = (expected + 1).into();
                (StatusCode::OK, event)
            }
            (None, None, Some(mut input)) => {
                input["id"] = json!(id);
                input["source"] = "local".into();
                input["revision"] = 1.into();
                (StatusCode::CREATED, input)
            }
            _ => anyhow::bail!("Invalid calendar change"),
        };
        event["updatedAt"] = now_millis()?.into();
        self.put_record(&db, "calendarEvent", &id, &event)?;
        db.commit()?;
        Ok(Ok((status, event)))
    }

    pub fn delete_rule(&self, id: &str) -> Result<()> {
        let mut writer = self.open_writer()?;
        let db = writer.transaction_with_behavior(TransactionBehavior::Immediate)?;
        if let Some(rule) = get(&self.cipher, &db, "rule", id)? {
            remove_record(&db, "rule", id)?;
            let rules = all(&self.cipher, &db, "rule")?;
            for mut mail in all(&self.cipher, &db, "mail")? {
                if mail_summary::matches_rule(&mail, &rule) {
                    mail_summary::sort_incoming(&mut mail, &rules);
                    self.put_record(
                        &db,
                        "mail",
                        mail["id"].as_str().context("Missing mail ID")?,
                        &mail,
                    )?;
                }
            }
        }
        db.commit()?;
        Ok(())
    }

    pub fn provider_config(&self) -> Result<Value> {
        Ok(get(&self.cipher, &self.reader()?.db, "config", "connection")?.unwrap_or_default())
    }

    pub fn mcp_context(&self, bearer: &str) -> Result<crate::mcp::Access> {
        let mut reader = self.reader()?;
        let db = reader.db.transaction()?;
        let settings = first(&self.cipher, &db, "mcp")?.unwrap_or_else(crate::mcp::defaults);
        if settings["enabled"] != true {
            return Ok(crate::mcp::Access::Disabled);
        }
        let agents = all(&self.cipher, &db, "agent")?;
        let agent = agents
            .into_iter()
            .find(|grant| crate::mcp::token_matches(bearer, &grant["token"]));
        if agent.is_none() && !crate::mcp::token_matches(bearer, &settings["token"]) {
            return Ok(crate::mcp::Access::Unauthorized);
        }
        Ok(crate::mcp::Access::Authorized)
    }

    pub fn mcp_settings(&self) -> Result<Value> {
        Ok(first(&self.cipher, &self.reader()?.db, "mcp")?.unwrap_or_else(crate::mcp::defaults))
    }

    pub fn update_mcp_settings(&self, input: &Value) -> Result<Value> {
        let mut writer = self.open_writer()?;
        let db = writer.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let mut settings = first(&self.cipher, &db, "mcp")?.unwrap_or_else(crate::mcp::defaults);
        for field in ["enabled", "allowSending"] {
            if let Some(value) = input.get(field) {
                settings[field] = value.clone();
            }
        }
        let has_token = settings["token"]
            .as_str()
            .is_some_and(|token| !token.is_empty());
        if (!has_token && settings["enabled"] == true)
            || (has_token && input["regenerateToken"] == true)
        {
            let mut token = [0; 32];
            getrandom::fill(&mut token).map_err(|_| anyhow!("Cannot generate an MCP token"))?;
            settings["token"] = hex::encode(token).into();
        }
        self.put_record(&db, "mcp", "settings", &settings)?;
        db.commit()?;
        Ok(settings)
    }

    pub fn compose_preferences(&self) -> Result<Value> {
        Ok(first(&self.cipher, &self.reader()?.db, "compose")?
            .unwrap_or_else(crate::http::settings::empty_compose))
    }

    pub fn save_compose(&self, mut input: Value) -> Result<Option<Value>> {
        let mut writer = self.open_writer()?;
        let db = writer.transaction_with_behavior(TransactionBehavior::Immediate)?;
        for id in input["signatures"]
            .as_object()
            .context("Invalid signatures")?
            .keys()
        {
            if get(&self.cipher, &db, "account", id)?.is_none() {
                return Ok(None);
            }
        }
        if input.get("undoSendSeconds").is_none()
            && let Some(previous) = get(&self.cipher, &db, "compose", "preferences")?
            && let Some(delay) = previous.get("undoSendSeconds")
        {
            input["undoSendSeconds"] = delay.clone();
        }
        self.put_record(&db, "compose", "preferences", &input)?;
        db.commit()?;
        Ok(Some(input))
    }

    pub fn save_privacy_words(&self, input: &Value) -> Result<()> {
        self.put_record(&self.open_writer()?, "privacyWords", "words", input)
    }

    pub fn update_provider_config(
        &self,
        update: impl FnOnce(&mut serde_json::Map<String, Value>) -> Result<()>,
    ) -> Result<Result<()>> {
        let mut writer = self.open_writer()?;
        let db = writer.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let mut config = match get(&self.cipher, &db, "config", "connection")? {
            None => serde_json::Map::new(),
            Some(Value::Object(config)) => config,
            _ => anyhow::bail!("Invalid stored connection settings"),
        };
        if let Err(error) = update(&mut config) {
            return Ok(Err(error));
        }
        self.put_record(&db, "config", "connection", &Value::Object(config))?;
        db.commit()?;
        Ok(Ok(()))
    }

    pub fn provider_account(&self, id: &str) -> Result<Option<Value>> {
        get(&self.cipher, &self.reader()?.db, "account", id)
    }

    pub fn workspace(&self, proposals_only: bool) -> Result<Value> {
        let mut mailbox = self
            .mailbox
            .lock()
            .map_err(|_| anyhow!("The mailbox reader is unavailable"))?;
        let db = mailbox.transaction()?;
        let mut proposals = all(&self.cipher, &db, "proposal")?;
        let has_source = proposals
            .iter()
            .any(|p| p["sourceMailId"].as_str().is_some_and(|id| !id.is_empty()));
        let mail = if has_source {
            self.workspace_envelopes(&db)?
        } else {
            Vec::new()
        };
        let conversations = crate::workspace::Conversations::new(&mail);
        let mut fingerprints = std::collections::HashMap::new();
        for proposal in &mut proposals {
            let source = proposal["sourceMailId"]
                .as_str()
                .filter(|id| !id.is_empty());
            if let Some(source) = source
                && !fingerprints.contains_key(source)
                && let Some(members) = conversations.members(source)
            {
                let messages = self.conversation_messages(&db, &members)?;
                let hash = crate::workspace::fingerprint(&messages);
                for mail in members {
                    fingerprints.insert(
                        mail["id"].as_str().context("Invalid mail ID")?,
                        hash.clone(),
                    );
                }
            }
            let changed = source.is_some_and(|id| {
                fingerprints
                    .get(id)
                    .is_none_or(|hash| proposal["sourceFingerprint"] != *hash)
            });
            let legacy_app = proposal["origin"].as_str().is_none_or(str::is_empty)
                && proposal["action"] == "draft"
                && proposal["createdAt"]
                    .as_f64()
                    .is_some_and(|time| time < 1794070125000.0)
                && proposal["agentId"].is_string()
                && get(
                    &self.cipher,
                    &db,
                    "agentProvider",
                    &crate::providers::string(&proposal["agentId"])?,
                )?
                .is_some();
            if legacy_app {
                proposal["origin"] = "app".into();
            }
            proposal["sourceChanged"] = changed.into();
        }
        let result = if proposals_only {
            Value::Array(proposals)
        } else {
            let mut commitments = all(&self.cipher, &db, "commitment")?;
            let mut exists =
                db.prepare_cached("SELECT 1 FROM records WHERE kind = 'mail' AND id = ?")?;
            for item in &mut commitments {
                let available = if item["sourceMailId"].is_string() {
                    exists.exists([crate::providers::string(&item["sourceMailId"])?])?
                } else {
                    false
                };
                item["sourceUnavailable"] = (!available).into();
            }
            json!({
                "commitments": commitments,
                "projects": all(&self.cipher, &db, "project")?,
                "decisions": all(&self.cipher, &db, "decision")?,
                "coverage": all(&self.cipher, &db, "coverage")?,
                "proposals": proposals,
            })
        };
        db.commit()?;
        Ok(result)
    }

    fn workspace_envelopes(&self, db: &Connection) -> Result<Vec<Value>> {
        let mut select = db.prepare_cached("SELECT value FROM records WHERE kind = 'mail'")?;
        let mut rows = select.query([])?;
        let mut messages = Vec::new();
        while let Some(row) = rows.next()? {
            let mail = decrypt(&self.cipher, row.get_ref(0)?.as_str()?)?;
            messages.push(Value::Object(
                [
                    "id",
                    "accountId",
                    "date",
                    "threadId",
                    "messageId",
                    "inReplyTo",
                    "references",
                ]
                .into_iter()
                .filter_map(|key| Some((key.into(), mail.get(key)?.clone())))
                .collect(),
            ));
        }
        Ok(messages)
    }

    fn conversation_messages(&self, db: &Connection, members: &[&Value]) -> Result<Vec<Value>> {
        members
            .iter()
            .map(|mail| {
                let key = crate::providers::string(&mail["id"])?;
                get(&self.cipher, db, "mail", &key)?.context("Message not found")
            })
            .collect()
    }

    pub fn conversation(&self, id: &str) -> Result<Option<Value>> {
        let mut mailbox = self
            .mailbox
            .lock()
            .map_err(|_| anyhow!("The mailbox reader is unavailable"))?;
        let db = mailbox.transaction()?;
        let result = self.conversation_in(&db, id)?;
        db.commit()?;
        Ok(result)
    }

    fn conversation_in(&self, db: &Connection, id: &str) -> Result<Option<Value>> {
        let Some(source) = get(&self.cipher, db, "mail", id)? else {
            return Ok(None);
        };
        let account = crate::providers::string(&source["accountId"])?;
        let mail = self.workspace_envelopes(db)?;
        let index = crate::workspace::Conversations::new(&mail);
        let members = index
            .members(&wire_json::literal(id))
            .context("Message not found")?;
        let messages = self.conversation_messages(db, &members)?;
        let observed: std::collections::HashSet<_> = messages
            .iter()
            .filter_map(|m| m["messageId"].as_str())
            .collect();
        let mut missing = std::collections::HashSet::new();
        let mut gaps = vec![Value::from(
            "Local evidence only. Inbox and bounded Sent imports do not prove conversation completeness.",
        )];
        for message in &messages {
            let refs = message["references"].as_array().into_iter().flatten();
            for reference in std::iter::once(&message["inReplyTo"])
                .chain(refs)
                .filter_map(Value::as_str)
            {
                if !reference.is_empty()
                    && !observed.contains(reference)
                    && missing.insert(reference)
                {
                    gaps.push(format!("Referenced message unavailable: {reference}").into());
                }
            }
        }
        let coverage = get(&self.cipher, db, "coverage", &account)?;
        if let Some(value) = &coverage {
            if let Some(message) = value["error"].as_str().filter(|value| !value.is_empty()) {
                gaps.push(message.into());
            }
            if value["truncated"] == true {
                gaps.push(
                    format!("Sent evidence is limited to {} messages.", value["bound"]).into(),
                );
            }
        } else {
            gaps.push("Sent evidence has not been imported.".into());
        }
        let mut result =
            json!({"accountId": source["accountId"], "messages": messages, "gaps": gaps});
        if let Some(coverage) = coverage {
            result["coverage"] = coverage;
        }
        Ok(Some(result))
    }

    pub fn saved_views(&self) -> Result<Vec<Value>> {
        all(&self.cipher, &self.reader()?.db, "savedView")
    }

    pub fn change_saved_view(
        &self,
        change: crate::saved_views::Change,
    ) -> Result<crate::saved_views::Outcome> {
        use crate::saved_views::Change;
        use laravel::http::StatusCode;
        let mut writer = self.open_writer()?;
        let db = writer.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let (status, value) = match change {
            Change::Create(mut view) => {
                let count: i64 = db.query_row(
                    "SELECT count(*) FROM records WHERE kind = 'savedView'",
                    [],
                    |row| row.get(0),
                )?;
                if count >= 100 {
                    return Ok(Err((
                        StatusCode::CONFLICT,
                        "Saved view limit reached. Delete a view before adding another.",
                    )));
                }
                let id = Uuid::new_v4().to_string();
                view["id"] = id.clone().into();
                view["revision"] = 1.into();
                self.put_record(&db, "savedView", &id, &view)?;
                (StatusCode::CREATED, view)
            }
            change => {
                let (id, rev, name) = match change {
                    Change::Rename(id, rev, name) => (id, rev, Some(name)),
                    Change::Delete(id, rev) => (id, rev, None),
                    Change::Create(_) => unreachable!(),
                };
                let Some(mut view) = get(&self.cipher, &db, "savedView", &id)? else {
                    return Ok(Err((
                        StatusCode::NOT_FOUND,
                        "This saved view no longer exists. Reopen Commands to refresh.",
                    )));
                };
                if drafts::revision(&view["revision"]) != Some(rev) {
                    return Ok(Err((
                        StatusCode::CONFLICT,
                        "This saved view changed. Reopen Commands before editing it.",
                    )));
                }
                if let Some(name) = name {
                    view["name"] = name.into();
                    view["revision"] = (rev + 1).into();
                    self.put_record(&db, "savedView", &id, &view)?;
                    (StatusCode::OK, view)
                } else {
                    remove_record(&db, "savedView", &id)?;
                    (StatusCode::OK, json!({"ok":true}))
                }
            }
        };
        db.commit()?;
        Ok(Ok((status, value)))
    }

    pub fn rename_account(&self, id: &str, name: &str) -> Result<bool> {
        let mut writer = self.open_writer()?;
        let db = writer.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let Some(mut account) = get(&self.cipher, &db, "account", id)? else {
            return Ok(false);
        };
        let fields = account.as_object_mut().context("Invalid account record")?;
        if name.is_empty() {
            fields.shift_remove("name");
        } else {
            fields.insert("name".into(), name.into());
        }
        self.put_record(&db, "account", id, &account)?;
        db.commit()?;
        Ok(true)
    }

    pub fn remove_account(&self, id: &str) -> Result<Result<(), &'static str>> {
        let mut writer = self.open_writer()?;
        let db = writer.transaction_with_behavior(TransactionBehavior::Immediate)?;
        if get(&self.cipher, &db, "account", id)?.is_none() {
            return Ok(Err("Account not found."));
        }
        let account_id = wire_json::literal(id);
        for kind in [
            "outbox",
            "draft",
            "upload",
            "attachmentHold",
            "attachment",
            "contact",
            "recentRecipient",
            "hiddenSuggestion",
            "googleCalendarWindow",
            "calendarOffer",
            "calendarOperation",
            "rule",
            "proposal",
            "mail",
            "label",
            "replyReminder",
            "historyImport",
            "autoLabel",
            "autoLabelRun",
            "commitment",
            "workspaceMailState",
        ] {
            let keys = {
                let mut select =
                    db.prepare_cached("SELECT id, value FROM records WHERE kind = ?")?;
                let mut rows = select.query([kind])?;
                let mut keys = Vec::new();
                while let Some(row) = rows.next()? {
                    let value = decrypt(&self.cipher, row.get_ref(1)?.as_str()?)?;
                    let matches_account = if kind == "replyReminder" {
                        value["source"]["accountId"] == account_id
                    } else {
                        value["accountId"] == account_id
                    };
                    if matches_account {
                        if kind == "outbox" && value["state"] == "submitting" {
                            return Ok(Err(
                                "Wait for this account's send to finish before removing it.",
                            ));
                        }
                        keys.push(row.get::<_, String>(0)?);
                    }
                }
                keys
            };
            for key in keys {
                if kind == "mail" {
                    remove_record(&db, "mailSummary", &key)?;
                    remove_record(&db, "attentionTriage", &key)?;
                }
                if kind == "upload" {
                    db.execute("DELETE FROM attachment_chunks WHERE id = ?", [&key])?;
                }
                remove_record(&db, kind, &key)?;
            }
        }
        db.execute(
            "DELETE FROM records WHERE kind = 'mailSummary' AND NOT EXISTS (SELECT 1 FROM records m WHERE m.kind = 'mail' AND m.id = records.id)",
            [],
        )?;
        let projects = {
            let mut select = db.prepare_cached("SELECT id, value FROM records WHERE kind = 'project'")?;
            let mut rows = select.query([])?;
            let mut out = Vec::new();
            while let Some(row) = rows.next()? {
                out.push((
                    row.get::<_, String>(0)?,
                    decrypt(&self.cipher, row.get_ref(1)?.as_str()?)?,
                ));
            }
            out
        };
        let mut removed_projects = std::collections::HashSet::new();
        for (project_id, mut project) in projects {
            if let Some(ids) = project["accountIds"].as_array_mut() {
                let before = ids.len();
                ids.retain(|entry| entry != &account_id);
                if ids.len() != before {
                    if ids.is_empty() {
                        remove_record(&db, "project", &project_id)?;
                        removed_projects.insert(project_id);
                    } else {
                        self.put_record(&db, "project", &project_id, &project)?;
                    }
                }
            }
        }
        if !removed_projects.is_empty() {
            let decisions = {
                let mut select =
                    db.prepare_cached("SELECT id, value FROM records WHERE kind = 'decision'")?;
                let mut rows = select.query([])?;
                let mut out = Vec::new();
                while let Some(row) = rows.next()? {
                    let value = decrypt(&self.cipher, row.get_ref(1)?.as_str()?)?;
                    if value["projectId"]
                        .as_str()
                        .is_some_and(|pid| removed_projects.contains(pid))
                    {
                        out.push(row.get::<_, String>(0)?);
                    }
                }
                out
            };
            for decision_id in decisions {
                remove_record(&db, "decision", &decision_id)?;
            }
        }
        for kind in ["account", "coverage", "googleCalendar", "notificationPolicy"] {
            remove_record(&db, kind, id)?;
        }
        if let Some(mut preferences) = first(&self.cipher, &db, "compose")?
            && let Some(signatures) = preferences["signatures"].as_object_mut()
            && signatures
                .shift_remove(wire_json::literal(id).as_str())
                .is_some()
        {
            self.put_record(&db, "compose", "preferences", &preferences)?;
        }
        for mut grant in all(&self.cipher, &db, "agent")? {
            if let Some(ids) = grant["accountIds"].as_array_mut()
                && ids.iter().any(|value| value == &account_id)
            {
                ids.retain(|value| value != &account_id);
                let key = crate::providers::string(&grant["id"])?;
                self.put_record(&db, "agent", &key, &grant)?;
            }
        }
        db.commit()?;
        crate::history_import::abort_account_jobs(id);
        Ok(Ok(()))
    }

    pub fn connect_microsoft(
        &self,
        target: Option<&str>,
        email: &str,
        microsoft_oid: Option<&str>,
        access: &str,
        refresh: Option<&str>,
        expires_at: i64,
        tenant_id: &str,
    ) -> Result<Result<Value, &'static str>> {
        let mut writer = self.open_writer()?;
        let db = writer.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let accounts = all(&self.cipher, &db, "account")?;
        let matches: Vec<_> = accounts
            .into_iter()
            .filter(|account| {
                account["email"]
                    .as_str()
                    .is_some_and(|old| old.eq_ignore_ascii_case(email))
            })
            .collect();
        if let Some(target) = target
            && !matches
                .iter()
                .any(|a| a["id"] == target && a["provider"] == "microsoft")
        {
            return Ok(Err("Sign in with the Microsoft account you chose in Emc²."));
        }
        if matches.iter().any(|a| a["provider"] != "microsoft") {
            return Ok(Err(
                "This email is already connected using another connection method. Keep that connection, or disconnect it before switching. Disconnecting removes its local mail cache.",
            ));
        }
        let mut account = matches.into_iter().next().unwrap_or_else(|| json!({}));
        if let Some(existing_oid) = account["credentials"]["microsoftOid"]
            .as_str()
            .filter(|s| !s.is_empty())
            && microsoft_oid != Some(existing_oid)
        {
            return Ok(Err(
                "Sign in with the same Microsoft account identity that was originally connected.",
            ));
        }
        let id = account["id"]
            .as_str()
            .map(str::to_owned)
            .unwrap_or_else(|| Uuid::new_v4().to_string());
        let refresh = refresh
            .filter(|value| !value.is_empty())
            .map(wire_json::literal)
            .or_else(|| {
                account["credentials"]["refreshToken"]
                    .as_str()
                    .filter(|value| !value.is_empty())
                    .map(str::to_owned)
            });
        let Some(refresh) = refresh else {
            return Ok(Err(
                "Microsoft did not return offline access. Reconnect and grant consent.",
            ));
        };
        let fields = account
            .as_object_mut()
            .context("Invalid Microsoft account")?;
        fields.insert("id".into(), id.clone().into());
        fields.insert("email".into(), wire_json::literal(email).into());
        fields.insert("provider".into(), "microsoft".into());
        fields.shift_remove("error");
        fields.shift_remove("syncFailure");
        fields.shift_remove("syncWarning");
        let mut creds = json!({
            "refreshToken": refresh,
            "accessToken": wire_json::literal(access),
            "accessTokenExpiresAt": expires_at,
            "tenantId": wire_json::literal(tenant_id),
        });
        if let Some(oid) = microsoft_oid
            && let Some(obj) = creds.as_object_mut()
        {
            obj.insert("microsoftOid".into(), wire_json::literal(oid).into());
        }
        fields.insert("credentials".into(), creds);
        self.put_record(&db, "account", &id, &account)?;
        db.commit()?;
        Ok(Ok(account))
    }

    pub fn update_microsoft_tokens(
        &self,
        account: &Value,
        access: &str,
        refresh: Option<&str>,
        expires_at: i64,
    ) -> Result<()> {
        let id = crate::providers::string(&account["id"])?;
        let email = crate::providers::string(&account["email"])?;
        let mut writer = self.open_writer()?;
        let db = writer.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let Some(mut stored) = get(&self.cipher, &db, "account", &id)? else {
            return Ok(());
        };
        if stored["provider"] != "microsoft"
            || !stored["email"]
                .as_str()
                .is_some_and(|old| old.eq_ignore_ascii_case(&email))
        {
            return Ok(());
        }
        let creds = stored
            .get_mut("credentials")
            .and_then(Value::as_object_mut)
            .context("Invalid Microsoft credentials")?;
        creds.insert("accessToken".into(), wire_json::literal(access).into());
        creds.insert("accessTokenExpiresAt".into(), expires_at.into());
        if let Some(refresh) = refresh.filter(|s| !s.is_empty()) {
            creds.insert("refreshToken".into(), wire_json::literal(refresh).into());
        }
        self.put_record(&db, "account", &id, &stored)?;
        db.commit()?;
        Ok(())
    }

    pub fn connect_gmail(
        &self,
        target: Option<&str>,
        email: &str,
        refresh: Option<&str>,
        scope: &str,
        calendar: bool,
    ) -> Result<Result<Value, &'static str>> {
        let mut writer = self.open_writer()?;
        let db = writer.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let accounts = all(&self.cipher, &db, "account")?;
        let matches: Vec<_> = accounts
            .into_iter()
            .filter(|account| {
                account["email"]
                    .as_str()
                    .is_some_and(|old| old.eq_ignore_ascii_case(email))
            })
            .collect();
        if let Some(target) = target
            && !matches
                .iter()
                .any(|a| a["id"] == target && a["provider"] == "gmail")
        {
            return Ok(Err("Sign in with the Gmail account you chose in Emc²."));
        }
        if matches.iter().any(|a| a["provider"] != "gmail") {
            return Ok(Err(
                "This email is already connected using another connection method. Keep that connection, or disconnect it before switching. Disconnecting removes its local mail cache.",
            ));
        }
        let mut account = matches.into_iter().next().unwrap_or_else(|| json!({}));
        let id = account["id"]
            .as_str()
            .map(str::to_owned)
            .unwrap_or_else(|| Uuid::new_v4().to_string());
        let refresh = refresh
            .filter(|value| !value.is_empty())
            .map(wire_json::literal)
            .or_else(|| {
                account["credentials"]["refreshToken"]
                    .as_str()
                    .filter(|value| !value.is_empty())
                    .map(str::to_owned)
            });
        let Some(refresh) = refresh else {
            return Ok(Err(
                "Google did not return offline access. Reconnect and grant consent.",
            ));
        };
        account["id"] = id.clone().into();
        account["email"] = wire_json::literal(email).into();
        account["provider"] = "gmail".into();
        account["credentials"] = json!({"refreshToken":refresh});
        self.put_record(&db, "account", &id, &account)?;
        let old = get(&self.cipher, &db, "googleCalendar", &id)?;
        let (access, free_busy) = crate::providers::oauth::calendar_access(scope);
        if old.is_some() || calendar || access {
            let mut value = old.unwrap_or_else(|| json!({"calendars":[]}));
            value["accountId"] = id.clone().into();
            value["access"] = access.into();
            value["freeBusyAccess"] = free_busy.into();
            value["generation"] = Uuid::new_v4().to_string().into();
            if access {
                value
                    .as_object_mut()
                    .context("Invalid calendar record")?
                    .shift_remove("error");
            } else {
                value["error"] = "needs-consent".into();
            }
            self.put_record(&db, "googleCalendar", &id, &value)?;
        }
        db.commit()?;
        Ok(Ok(account))
    }

    #[cfg(test)]
    pub fn synthetic_provider_store(directory: &Path, account: &Value) -> Self {
        let db = Connection::open(directory.join("mail.sqlite")).unwrap();
        db.execute_batch("CREATE TABLE records (kind TEXT NOT NULL, id TEXT NOT NULL, value TEXT NOT NULL, PRIMARY KEY(kind,id));").unwrap();
        let store = Self::open(directory, &[7; 32]).unwrap();
        store
            .put_record(&db, "account", account["id"].as_str().unwrap(), account)
            .unwrap();
        store
    }

    pub fn delivery_input(&self, payload: &Value) -> Result<(Value, Value)> {
        let id = crate::providers::string(&payload["accountId"])?;
        let mut reader = self.reader()?;
        let db = reader.db.transaction()?;
        let account = get(&self.cipher, &db, "account", &id)?.context("Missing mail account")?;
        let mut result = payload.clone();
        if payload.get("calendarDraft").is_some() {
            result["calendarInvitation"] =
                self.calendar_delivery_invitation(&db, &account, payload)?;
        }
        if let Some(files) = result.get_mut("attachments").and_then(Value::as_array_mut) {
            for file in files {
                let Some(id) = file["id"].as_str() else {
                    continue;
                };
                let meta = get(&self.cipher, &db, "upload", id)?.context("Attachment changed")?;
                ensure!(
                    meta["complete"] == true
                        && meta["accountId"] == payload["accountId"]
                        && ["filename", "contentType", "size"]
                            .into_iter()
                            .all(|field| meta[field] == file[field]),
                    "Attachment changed"
                );
                file["content"] = STANDARD.encode(self.upload_bytes(&db, id, &meta)?).into();
            }
        }
        db.commit()?;
        Ok((account, result))
    }

    fn upload_bytes(&self, db: &Connection, id: &str, meta: &Value) -> Result<Vec<u8>> {
        let size = meta["size"].as_u64().context("Invalid attachment size")?;
        ensure!(size <= 25 * 1024 * 1024, "Attachment exceeds its limit");
        let size = size as usize;
        let mut bytes = Vec::with_capacity(size);
        let mut statement = db
            .prepare_cached("SELECT seq, value FROM attachment_chunks WHERE id = ? ORDER BY seq")?;
        let mut rows = statement.query([id])?;
        let mut seq = 0;
        while let Some(row) = rows.next()? {
            ensure!(
                row.get::<_, i64>(0)? == seq && seq < 401,
                "Attachment chunks changed"
            );
            let encoded = decrypt(&self.cipher, row.get_ref(1)?.as_str()?)?;
            let chunk =
                STANDARD.decode(encoded.as_str().context("Attachment bytes unavailable")?)?;
            ensure!(
                chunk.len() <= 65536 && bytes.len() + chunk.len() <= size,
                "Invalid attachment chunk"
            );
            bytes.extend(chunk);
            seq += 1;
        }
        ensure!(bytes.len() == size, "Incomplete attachment");
        Ok(bytes)
    }

    pub fn mail_attachment(
        &self,
        id: &str,
        attachment_id: &str,
    ) -> Result<Result<(String, Vec<u8>), (laravel::http::StatusCode, &'static str)>> {
        use laravel::http::StatusCode;
        let mut mailbox = self
            .mailbox
            .lock()
            .map_err(|_| anyhow!("The mailbox reader is unavailable"))?;
        let db = mailbox.transaction()?;
        let Some(mail) = get(&self.cipher, &db, "mail", id)? else {
            return Ok(Err((StatusCode::BAD_REQUEST, "Message not found.")));
        };
        let missing = (
            StatusCode::NOT_FOUND,
            "Attachment bytes unavailable. They were not downloaded within the import limit.",
        );
        let Some(metadata) = mail["attachments"].as_array().and_then(|files| {
            let attachment_id = wire_json::literal(attachment_id);
            files
                .iter()
                .find(|file| file["id"] == attachment_id && file["unavailable"] != true)
        }) else {
            return Ok(Err(missing));
        };
        let filename = crate::providers::string(&metadata["filename"])?;
        let bytes =
            if let Some(upload_id) = metadata["uploadId"].as_str().filter(|id| !id.is_empty()) {
                let Some(upload) = get(&self.cipher, &db, "upload", upload_id)?.filter(|upload| {
                    upload["complete"] == true && upload["accountId"] == mail["accountId"]
                }) else {
                    return Ok(Err((
                        StatusCode::NOT_FOUND,
                        "Attachment bytes unavailable.",
                    )));
                };
                self.upload_bytes(&db, upload_id, &upload)?
            } else {
                let Some(attachment) = get(
                    &self.cipher,
                    &db,
                    "attachment",
                    &format!("{id}:{attachment_id}"),
                )?
                .filter(|attachment| attachment["accountId"] == mail["accountId"]) else {
                    return Ok(Err(missing));
                };
                STANDARD.decode(
                    attachment["content"]
                        .as_str()
                        .context("Attachment bytes unavailable")?,
                )?
            };
        db.commit()?;
        Ok(Ok((filename, bytes)))
    }

    pub fn cached_provider_mail(
        &self,
        account: &Value,
    ) -> Result<std::collections::HashMap<String, String>> {
        let reader = self.reader()?;
        let mut statement = reader
            .db
            .prepare_cached("SELECT id, value FROM records WHERE kind = 'mail'")?;
        let mut rows = statement.query([])?;
        let mut remotes = std::collections::HashMap::new();
        while let Some(row) = rows.next()? {
            let mail = decrypt(&self.cipher, row.get_ref(1)?.as_str()?)?;
            if mail["accountId"] == account["id"]
                && (mail["direction"] != "sent"
                    || matches!(account["provider"].as_str(), Some("gmail" | "microsoft")))
            {
                ensure!(
                    remotes
                        .insert(crate::providers::string(&mail["remoteId"])?, row.get(0)?)
                        .is_none(),
                    "Duplicate cached provider identity"
                );
            }
        }
        Ok(remotes)
    }

    pub fn save_provider_batch(
        &self,
        account: &Value,
        batch: Vec<(String, bool, Option<crate::providers::Incoming>)>,
        cached: &std::collections::HashMap<String, String>,
    ) -> Result<Vec<String>> {
        let account_id = crate::providers::string(&account["id"])?;
        let mut writer = self.open_writer()?;
        let db = writer.transaction_with_behavior(TransactionBehavior::Immediate)?;
        ensure!(
            get(&self.cipher, &db, "account", &account_id)?
                .is_some_and(|current| crate::providers::same_account(&current, account)),
            "Account changed"
        );
        let rules = all(&self.cipher, &db, "rule")?;
        let mut fresh = Vec::new();
        let mut by_message_id: Option<std::collections::HashMap<String, String>> = None;
        for (remote, unread, incoming) in batch {
            let mut id = cached
                .get(&remote)
                .cloned()
                .unwrap_or_else(|| format!("{account_id}:{remote}"));
            let mut previous = get(&self.cipher, &db, "mail", &id)?;
            if previous.is_none() && cached.contains_key(&remote) {
                continue;
            }
            let mut rebound = false;
            if previous.is_none()
                && let Some((validity, _)) = remote.split_once(':')
                && let Some(inc) = incoming.as_ref()
                && let Some(mid) = inc.mail["messageId"].as_str().filter(|s| !s.is_empty())
            {
                let index = by_message_id.get_or_insert_with(|| {
                    let mut map = std::collections::HashMap::new();
                    for (old_remote, old_id) in cached {
                        if old_remote
                            .split_once(':')
                            .is_some_and(|(old_v, _)| old_v != validity)
                            && let Ok(Some(old_mail)) = get(&self.cipher, &db, "mail", old_id)
                            && let Some(old_mid) =
                                old_mail["messageId"].as_str().filter(|s| !s.is_empty())
                        {
                            map.entry(old_mid.to_owned())
                                .or_insert_with(|| old_id.clone());
                        }
                    }
                    map
                });
                if let Some(old_id) = index.remove(mid)
                    && let Some(mut old_mail) = get(&self.cipher, &db, "mail", &old_id)?
                {
                    old_mail["remoteId"] = wire_json::literal(&remote).into();
                    id = old_id;
                    previous = Some(old_mail);
                    rebound = true;
                }
            }
            ensure!(
                previous
                    .as_ref()
                    .is_none_or(|mail| mail["accountId"] == account["id"]
                        && mail["remoteId"] == wire_json::literal(&remote)),
                "Cached mail changed"
            );
            let mut mail = match (previous.as_ref(), incoming) {
                (Some(mail), metadata) => {
                    let mut mail = mail.clone();
                    if !rebound
                        && let Some(metadata) = metadata
                    {
                        for field in ["labelIds", "threadId"] {
                            if let Some(value) = metadata.mail.get(field) {
                                mail[field] = value.clone();
                            }
                        }
                    }
                    mail
                }
                (None, Some(incoming)) => {
                    ensure!(
                        incoming.mail["id"] == wire_json::literal(&id)
                            && incoming.mail["accountId"] == account["id"]
                            && incoming.mail["remoteId"] == wire_json::literal(&remote),
                        "Invalid incoming mail identity"
                    );
                    for (id, attachment) in incoming.attachments {
                        self.put_record(&db, "attachment", &id, &attachment)?;
                    }
                    let mut mail = incoming.mail;
                    fresh.push(id.clone());
                    mail_summary::sort_incoming(&mut mail, &rules);
                    mail["snoozedUntil"] = Value::Null;
                    mail
                }
                (None, None) => anyhow::bail!("Cached mail changed"),
            };
            mail["unread"] = unread.into();
            mail["archived"] = false.into();
            if matches!(account["provider"].as_str(), Some("gmail" | "microsoft"))
                && mail["direction"] == "sent"
            {
                mail["direction"] = "received".into();
            }
            mail.as_object_mut()
                .context("Invalid mail record")?
                .shift_remove("mailbox");
            if previous.as_ref() != Some(&mail) {
                self.put_record(&db, "mail", &id, &mail)?;
            }
        }
        db.commit()?;
        Ok(fresh)
    }

    pub fn decision_mail(&self, account: &Value, id: &str) -> Result<Option<Value>> {
        let reader = self.reader()?;
        let account_id = crate::providers::string(&account["id"])?;
        if !get(&self.cipher, &reader.db, "account", &account_id)?
            .is_some_and(|current| crate::providers::same_account(&current, account))
        {
            return Ok(None);
        }
        let rules = all(&self.cipher, &reader.db, "rule")?;
        Ok(get(&self.cipher, &reader.db, "mail", id)?.filter(|mail| {
            mail["accountId"] == account["id"] && !mail_summary::has_matching_rule(mail, &rules)
        }))
    }

    pub fn save_decision(
        &self,
        account: &Value,
        id: &str,
        source: &Value,
        fields: &Value,
    ) -> Result<()> {
        let mut writer = self.open_writer()?;
        let db = writer.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let account_id = crate::providers::string(&account["id"])?;
        if !get(&self.cipher, &db, "account", &account_id)?
            .is_some_and(|current| crate::providers::same_account(&current, account))
        {
            return Ok(());
        }
        let rules = all(&self.cipher, &db, "rule")?;
        if let Some(mut mail) = get(&self.cipher, &db, "mail", id)?.filter(|mail| {
            ["accountId", "remoteId", "address", "subject", "preview"]
                .iter()
                .all(|field| mail[*field] == source[*field])
                && !mail_summary::has_matching_rule(mail, &rules)
        }) {
            for field in ["category", "relevance", "reason"] {
                mail[field] = fields[field].clone();
            }
            self.put_record(&db, "mail", id, &mail)?;
        }
        db.commit()?;
        Ok(())
    }

    pub fn finish_provider_sync(
        &self,
        account: &Value,
        cached: &std::collections::HashMap<String, String>,
        received: impl Fn(&str) -> bool,
        labels: Option<&[Value]>,
    ) -> Result<()> {
        let account_id = crate::providers::string(&account["id"])?;
        let mut writer = self.open_writer()?;
        let db = writer.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let Some(mut current) = get(&self.cipher, &db, "account", &account_id)?
            .filter(|current| crate::providers::same_account(current, account))
        else {
            anyhow::bail!("Account changed");
        };
        for (remote, id) in cached {
            if received(remote) {
                continue;
            }
            let Some(mut mail) = get(&self.cipher, &db, "mail", id)?.filter(|mail| {
                mail["accountId"] == account["id"]
                    && mail["remoteId"] == wire_json::literal(remote)
                    && mail["archived"] != true
                    && mail["direction"] != "sent"
            }) else {
                continue;
            };
            mail["archived"] = true.into();
            if let Some(labels) = mail.get_mut("labelIds").and_then(Value::as_array_mut) {
                labels.retain(|label| label != "INBOX");
            }
            self.put_record(&db, "mail", id, &mail)?;
        }
        if let Some(labels) = labels {
            let ids: std::collections::HashSet<_> = labels
                .iter()
                .filter_map(|label| label["id"].as_str())
                .collect();
            for label in all(&self.cipher, &db, "label")? {
                if label["accountId"] == account["id"]
                    && let Some(id) = label["id"].as_str()
                    && !ids.contains(id)
                {
                    remove_record(&db, "label", &format!("{account_id}:{id}"))?;
                }
            }
            for label in labels {
                let id = crate::providers::string(&label["id"])?;
                self.put_record(&db, "label", &format!("{account_id}:{id}"), label)?;
            }
        }
        current["hasSynced"] = true.into();
        if let Some(fields) = current.as_object_mut() {
            fields.shift_remove("error");
            fields.shift_remove("syncFailure");
        }
        self.put_record(&db, "account", &account_id, &current)?;
        db.commit()?;
        Ok(())
    }

    pub fn record_sync_time(&self) -> Result<()> {
        let writer = self.open_writer()?;
        self.put_record(&writer, "meta", "sync", &json!({"lastSync":now_millis()?}))
    }

    pub fn drafts(&self, account: &str, id: Option<&str>) -> Result<drafts::Read> {
        let mut reader = self.reader()?;
        let db = reader.db.transaction()?;
        let result = if get(&self.cipher, &db, "account", account)?.is_none() {
            drafts::Read::AccountMissing
        } else if let Some(id) = id {
            if !drafts::draft_id(id) {
                drafts::Read::InvalidId
            } else {
                match get(&self.cipher, &db, "draft", id)? {
                    Some(draft) if draft["accountId"] == wire_json::literal(account) => {
                        drafts::Read::Found(drafts::normalize_to(draft))
                    }
                    _ => drafts::Read::Missing,
                }
            }
        } else {
            let account = wire_json::literal(account);
            let mut drafts = all(&self.cipher, &db, "draft")?;
            drafts.retain(|draft| draft["accountId"] == account);
            drafts.sort_by(drafts::compare);
            drafts::Read::Found(Value::Array(
                drafts
                    .into_iter()
                    .map(drafts::summary)
                    .collect::<Result<_>>()?,
            ))
        };
        db.commit()?;
        Ok(result)
    }

    pub fn inbox_autopilot(&self) -> Result<Value> {
        let reader = self.reader()?;
        Ok(inbox_autopilot(first(
            &self.cipher,
            &reader.db,
            "inboxAutopilot",
        )?))
    }

    pub fn delete_draft(
        &self,
        account: &str,
        id: &str,
        revision: u64,
        confirm_unknown: bool,
    ) -> Result<drafts::Delete> {
        use drafts::Delete;

        let mut writer = self.open_writer()?;
        let db = writer.transaction_with_behavior(TransactionBehavior::Immediate)?;
        if self.draft_is_locked(&db, id)? {
            return Ok(Delete::Locked);
        }
        if !drafts::account_id(account) {
            return Ok(Delete::InvalidId);
        }
        if get(&self.cipher, &db, "account", account)?.is_none() {
            return Ok(Delete::AccountMissing);
        }
        if !drafts::draft_id(id) {
            return Ok(Delete::InvalidId);
        }
        let Some(draft) = get(&self.cipher, &db, "draft", id)?
            .filter(|draft| draft["accountId"] == wire_json::literal(account))
        else {
            return Ok(Delete::Missing);
        };
        if drafts::revision(&draft["revision"]) != Some(revision) {
            return Ok(Delete::Stale);
        }
        if draft["sendUnknown"] == true && !confirm_unknown {
            return Ok(Delete::ConfirmUnknown);
        }
        db.execute("DELETE FROM records WHERE kind = 'draft' AND id = ?", [id])?;
        db.commit()?;
        Ok(Delete::Deleted)
    }

    pub fn write_draft(
        &self,
        account: &str,
        id: Option<&str>,
        revision: u64,
        mut content: serde_json::Map<String, Value>,
    ) -> Result<drafts::Write> {
        use drafts::Write;

        if id.is_none() && content.contains_key("invitation") {
            return Ok(Write::CalendarPrepare);
        }
        let mut writer = self.open_writer()?;
        let db = writer.transaction_with_behavior(TransactionBehavior::Immediate)?;
        if let Some(id) = id
            && self.draft_is_locked(&db, id)?
        {
            return Ok(Write::Locked);
        }
        if !drafts::account_id(account) {
            return Ok(Write::InvalidId);
        }
        if get(&self.cipher, &db, "account", account)?.is_none() {
            return Ok(Write::AccountMissing);
        }
        let account = wire_json::literal(account);
        let current = if let Some(id) = id {
            if !drafts::draft_id(id) {
                return Ok(Write::InvalidId);
            }
            let Some(draft) =
                get(&self.cipher, &db, "draft", id)?.filter(|draft| draft["accountId"] == account)
            else {
                return Ok(Write::Missing);
            };
            Some(drafts::normalize_to(draft))
        } else {
            None
        };
        if let Some(attachments) = content.get("attachments").and_then(Value::as_array) {
            for file in attachments {
                let Some(id) = file["id"].as_str() else {
                    continue;
                };
                let Some(saved) = get(&self.cipher, &db, "upload", id)? else {
                    return Ok(Write::AttachmentChanged);
                };
                if saved["complete"] != true
                    || saved["accountId"] != account
                    || saved["size"].as_f64() != file["size"].as_f64()
                    || saved["filename"] != file["filename"]
                    || saved["contentType"] != file["contentType"]
                {
                    return Ok(Write::AttachmentChanged);
                }
            }
        }
        let mut unknown = content.get("sendUnknown").and_then(Value::as_bool) == Some(true);
        let id = if let Some(current) = current.as_ref() {
            if drafts::revision(&current["revision"]) != Some(revision) {
                return Ok(Write::Stale);
            }
            if current.get("invitation") != content.get("invitation") {
                return Ok(Write::CalendarChanged);
            }
            if current.get("invitation").is_some()
                && ["to", "cc", "bcc"]
                    .into_iter()
                    .any(|field| current.get(field) != content.get(field))
            {
                return Ok(Write::CalendarRecipients);
            }
            if current["sendUnknown"] == true {
                if content.get("sendUnknown").and_then(Value::as_bool) == Some(false) {
                    return Ok(Write::UnknownCleared);
                }
                unknown = true;
            }
            if let Some(context) = current.get("calendarContext") {
                content.insert("calendarContext".into(), context.clone());
            }
            id.expect("existing draft ID").to_owned()
        } else {
            if all(&self.cipher, &db, "draft")?
                .iter()
                .filter(|draft| draft["accountId"] == account)
                .count()
                >= drafts::MAX_DRAFTS_PER_ACCOUNT
            {
                return Ok(Write::Limit);
            }
            Uuid::new_v4().to_string()
        };
        let updated = now_millis()?;
        content.insert("id".into(), id.clone().into());
        content.insert("accountId".into(), account.into());
        content.insert("revision".into(), (revision + 1).into());
        content.insert("updatedAt".into(), updated.into());
        content.insert("sendUnknown".into(), unknown.into());
        let draft = Value::Object(content);
        let ciphertext = encrypt(&self.cipher, &draft)?;
        db.execute(
            "INSERT OR REPLACE INTO records (kind, id, value) VALUES ('draft', ?, ?)",
            params![id, ciphertext],
        )?;
        db.commit()?;
        Ok(Write::Saved(draft))
    }

    fn draft_is_locked(&self, db: &Connection, id: &str) -> Result<bool> {
        let id = wire_json::literal(id);
        Ok(all(&self.cipher, db, "outbox")?
            .iter()
            .any(|entry| entry["sourceDraftId"] == id))
    }

    fn open_writer(&self) -> Result<Connection> {
        let writer = Connection::open_with_flags(&self.path, OpenFlags::SQLITE_OPEN_READ_WRITE)?;
        writer.busy_timeout(std::time::Duration::from_secs(5))?;
        writer.pragma_update(None, "synchronous", "FULL")?;
        writer.pragma_update(None, "temp_store", "MEMORY")?;
        writer.pragma_update(None, "secure_delete", "ON")?;
        Ok(writer)
    }

    pub fn prepare_remote_action(
        &self,
        id: &str,
        action: &str,
    ) -> Result<mail_actions::RemoteWork> {
        self.prepare_checked_remote_action(id, action, None)
    }

    pub fn prepare_checked_remote_action(
        &self,
        id: &str,
        action: &str,
        identity: Option<&mail_actions::batch::Identity>,
    ) -> Result<mail_actions::RemoteWork> {
        use mail_actions::{Outcome, RemoteWork};
        let mut reader = self.reader()?;
        let db = reader.db.transaction()?;
        let Some(mail) = get(&self.cipher, &db, "mail", id)? else {
            return Ok(RemoteWork::Already(Outcome::Missing));
        };
        if identity.is_some_and(|identity| !identity.matches(&mail)) {
            return Ok(RemoteWork::Already(Outcome::Missing));
        }
        if (action == "read" && mail["unread"] != true)
            || (action == "unread" && mail["unread"] == true)
            || (action == "inbox" && mail["archived"] != true)
        {
            return Ok(RemoteWork::Already(Outcome::Saved(None)));
        }
        let account = mail["accountId"].as_str().context("Invalid account ID")?;
        let account = String::from_utf16(&wire_json::units(account).collect::<Vec<_>>())?;
        let Some(account) = get(&self.cipher, &db, "account", &account)? else {
            return Ok(RemoteWork::Already(Outcome::Invalid("Account not found.")));
        };
        db.commit()?;
        Ok(RemoteWork::Update { account, mail })
    }

    pub fn save_remote_action(
        &self,
        id: &str,
        action: &str,
        account: &Value,
        original: &Value,
        identity: mail_actions::RemoteIdentity,
    ) -> Result<mail_actions::Outcome> {
        use mail_actions::Outcome;
        let mut writer = self.open_writer()?;
        let db = writer.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let Some(mut mail) = get(&self.cipher, &db, "mail", id)? else {
            return Ok(Outcome::Missing);
        };
        let account_id = crate::providers::string(&account["id"])?;
        if !get(&self.cipher, &db, "account", &account_id)?
            .is_some_and(|current| crate::providers::same_account(&current, account))
            || [
                "accountId",
                "remoteId",
                "messageId",
                "mailbox",
                "archived",
                "direction",
            ]
            .into_iter()
            .any(|field| original.get(field) != mail.get(field))
        {
            return Ok(Outcome::RemoteChanged);
        }
        if action == "trash" {
            remove_record(&db, "mail", id)?;
            remove_record(&db, "mailSummary", id)?;
        } else {
            let fields = mail.as_object_mut().context("Invalid mail record")?;
            let (incoming, label) = match action {
                "read" => {
                    fields.insert("unread".into(), false.into());
                    (false, "UNREAD")
                }
                "unread" => {
                    fields.insert("unread".into(), true.into());
                    (true, "UNREAD")
                }
                "archive" => {
                    fields.insert("archived".into(), true.into());
                    (false, "INBOX")
                }
                "inbox" => {
                    fields.insert("archived".into(), false.into());
                    fields.shift_remove("mailbox");
                    (true, "INBOX")
                }
                _ => return Ok(Outcome::Invalid("Invalid mail action.")),
            };
            if incoming {
                let ids = fields
                    .entry("labelIds")
                    .or_insert_with(|| json!([]))
                    .as_array_mut()
                    .context("Invalid labels")?;
                if !ids.iter().any(|id| id == label) {
                    ids.push(label.into());
                }
            } else if let Some(ids) = fields.get_mut("labelIds").and_then(Value::as_array_mut) {
                ids.retain(|id| id != label);
            }
            if let Some(mailbox) = identity.mailbox {
                fields.insert("mailbox".into(), mailbox);
            }
            if let Some(remote_id) = identity.remote_id {
                fields.insert("remoteId".into(), remote_id);
            }
            self.put_record(&db, "mail", id, &mail)?;
        }
        db.commit()?;
        Ok(Outcome::Saved(None))
    }

    pub fn apply_mail_action(
        &self,
        id: &str,
        action: mail_actions::Action,
    ) -> Result<mail_actions::Outcome> {
        self.apply_checked_mail_action(id, action, None)
    }

    pub fn apply_checked_mail_action(
        &self,
        id: &str,
        action: mail_actions::Action,
        identity: Option<&mail_actions::batch::Identity>,
    ) -> Result<mail_actions::Outcome> {
        use mail_actions::{Action, Outcome};

        let mut writer = self.open_writer()?;
        let db = writer.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let Some(mut mail) = get(&self.cipher, &db, "mail", id)? else {
            return Ok(Outcome::Missing);
        };
        if identity.is_some_and(|identity| !identity.matches(&mail)) {
            return Ok(Outcome::Missing);
        }
        let (field, value) = match action {
            Action::Pin(pinned) => ("pinned", pinned.then_some(true.into())),
            Action::Snooze(at) => {
                if let Some(at) = at {
                    let now = now_millis()?;
                    if at < now || at > now + 366 * 86_400_000 {
                        return Ok(Outcome::Invalid(
                            "Choose a snooze time within the next year.",
                        ));
                    }
                }
                (
                    "snoozedUntil",
                    Some(at.map(Value::from).unwrap_or(Value::Null)),
                )
            }
            Action::Handle(reason) => {
                if mail["direction"] == "sent" {
                    return Ok(Outcome::Invalid("Sent mail cannot be marked handled."));
                }
                if mail["archived"] == true {
                    return Ok(Outcome::Invalid(
                        "Archived mail cannot be marked handled. Move it to Inbox first.",
                    ));
                }
                let mut handled = json!({"by":"you"});
                if let Some(reason) = reason {
                    handled["reason"] = reason.into();
                }
                handled["at"] = now_millis()?.into();
                ("handled", Some(handled))
            }
            Action::Unhandle => ("handled", None),
            Action::Remote(_) => unreachable!(),
        };
        let fields = mail.as_object_mut().context("Invalid mail record")?;
        if field != "handled" || value.is_none() {
            if fields.get(field) == value.as_ref() {
                return Ok(Outcome::Saved(None));
            }
        }
        let mut receipt = json!({"field":field});
        if let Some(old) = fields.get(field) {
            receipt["old"] = old.clone();
        }
        if let Some(value) = value {
            fields.insert(field.to_owned(), value);
        } else {
            fields.shift_remove(field);
        }
        let ciphertext = encrypt(&self.cipher, &mail)?;
        receipt["version"] = digest(ciphertext.as_bytes()).into();
        receipt["id"] = wire_json::literal(id).into();
        receipt["accountId"] = mail["accountId"].clone();
        let token = encrypt(&self.undo_cipher, &receipt)?;
        put_ciphertext(&db, "mail", id, &ciphertext)?;
        db.commit()?;
        Ok(Outcome::Saved(Some(
            json!({"id":wire_json::literal(id),"accountId":mail["accountId"],"token":token}),
        )))
    }

    pub fn undo_mail_action(
        &self,
        id: &str,
        account: &str,
        token: &str,
    ) -> Result<mail_actions::Outcome> {
        use mail_actions::Outcome;
        let Ok(receipt) = decrypt(&self.undo_cipher, token) else {
            return Ok(Outcome::Conflict);
        };
        if receipt["id"] != wire_json::literal(id) || receipt["accountId"] != account {
            return Ok(Outcome::Conflict);
        }
        let mut writer = self.open_writer()?;
        let db = writer.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let raw = db
            .query_row(
                "SELECT value FROM records WHERE kind = 'mail' AND id = ?",
                [id],
                |row| row.get::<_, String>(0),
            )
            .optional()?;
        let Some(raw) = raw else {
            return Ok(Outcome::Conflict);
        };
        if receipt["version"] != digest(raw.as_bytes()) {
            return Ok(Outcome::Conflict);
        }
        let mut mail = decrypt(&self.cipher, &raw)?;
        if mail["accountId"] != account {
            return Ok(Outcome::Conflict);
        }
        let field = receipt["field"].as_str().context("Invalid undo field")?;
        let fields = mail.as_object_mut().context("Invalid mail record")?;
        if let Some(old) = receipt.get("old") {
            fields.insert(field.to_owned(), old.clone());
        } else {
            fields.shift_remove(field);
        }
        self.put_record(&db, "mail", id, &mail)?;
        db.commit()?;
        Ok(Outcome::Saved(None))
    }

    pub fn outbox_status(&self) -> Result<Value> {
        let reader = self.reader()?;
        let mut records = all(&self.cipher, &reader.db, "outbox")?;
        records.sort_by(|a, b| {
            a["createdAt"]
                .as_u64()
                .cmp(&b["createdAt"].as_u64())
                .then_with(|| {
                    mail_summary::COLLATION.compare(
                        a["id"].as_str().unwrap_or_default(),
                        b["id"].as_str().unwrap_or_default(),
                    )
                })
        });
        Ok(Value::Array(
            records.into_iter().map(outbox::status).collect(),
        ))
    }

    pub fn mutate_outbox(&self, mutation: outbox::Mutation) -> Result<outbox::Outcome> {
        use outbox::Mutation;

        let mut writer = self.open_writer()?;
        let db = writer.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let now = now_millis()?;
        let result = match mutation {
            Mutation::Enqueue {
                payload,
                source_id,
                revision,
                at,
            } => {
                let account = &payload["accountId"];
                let account_id = String::from_utf16(
                    &wire_json::units(account.as_str().context("Invalid account ID")?)
                        .collect::<Vec<_>>(),
                )?;
                if get(&self.cipher, &db, "account", &account_id)?.is_none() {
                    return Ok(Err("Account not found."));
                }
                let records = all(&self.cipher, &db, "outbox")?;
                if let Some(existing) = records.iter().find(|entry| {
                    entry["sourceDraftId"] == source_id
                        && drafts::revision(&entry["sourceRevision"]) == Some(revision)
                }) {
                    if existing["payload"] != payload
                        || drafts::revision(&existing["scheduledFor"]) != at
                    {
                        return Ok(Err(
                            "This draft revision already has a different send attempt.",
                        ));
                    }
                    return Ok(Ok(outbox::queued(existing.clone())));
                }
                if records
                    .iter()
                    .filter(|entry| entry["accountId"] == *account)
                    .count()
                    >= 100
                {
                    return Ok(Err(
                        "Outbox limit reached. Review and dismiss old entries before sending.",
                    ));
                }
                let Some(draft) = get(&self.cipher, &db, "draft", &source_id)?
                    .filter(|draft| draft["accountId"] == *account)
                else {
                    return Ok(Err("Draft not found."));
                };
                let draft = drafts::normalize_to(draft);
                if drafts::revision(&draft["revision"]) != Some(revision) {
                    return Ok(Err(
                        "Draft changed. Recover the saved draft before sending.",
                    ));
                }
                let mut expected = draft.clone();
                if expected.get("invitation").is_some() {
                    expected["calendarDraft"] = json!({"id":source_id,"revision":revision});
                }
                if outbox::send_payload(&expected).as_ref() != Some(&payload) {
                    return Ok(Err("Send must match the saved draft."));
                }
                if records
                    .iter()
                    .any(|entry| entry["sourceDraftId"] == source_id)
                {
                    return Ok(Err("Review this draft's existing outbox entry first."));
                }
                if at.is_some_and(|at| !outbox::future(at, now)) {
                    return Ok(Err("Choose a future time within one year."));
                }
                let delay = get(&self.cipher, &db, "compose", "preferences")?
                    .and_then(|preferences| preferences["undoSendSeconds"].as_u64())
                    .unwrap_or(10);
                let id = Uuid::new_v4().to_string();
                let mut record = json!({"id":id,"accountId":account,"sourceDraftId":source_id,"sourceRevision":revision,
                    "payload":payload,"draft":draft,"state":"pending","review":false,"createdAt":now,"updatedAt":now,
                    "dueAt":at.unwrap_or_else(|| now.saturating_add(delay.saturating_mul(1000)))});
                if let Some(at) = at {
                    record["scheduledFor"] = at.into();
                }
                self.put_record(&db, "outbox", &id, &record)?;
                outbox::queued(record)
            }
            Mutation::Reschedule(id, at) => {
                if !outbox::future(at, now) {
                    return Ok(Err("Choose a future time within one year."));
                }
                let Some(mut record) = get(&self.cipher, &db, "outbox", &id)? else {
                    return Ok(Err("Outbox entry not found. Refresh before continuing."));
                };
                if record["state"] != "pending" {
                    return Ok(Err(
                        "Only pending mail can be rescheduled. Check uncertain outcomes with your provider.",
                    ));
                }
                if record.get("scheduledFor").is_none() {
                    return Ok(Err("Only scheduled mail can be rescheduled."));
                }
                record["scheduledFor"] = at.into();
                record["dueAt"] = at.into();
                record["updatedAt"] = now.into();
                record["review"] = false.into();
                self.put_record(&db, "outbox", &id, &record)?;
                json!({"ok":true})
            }
            Mutation::Edit(id) => {
                let Some(record) = get(&self.cipher, &db, "outbox", &id)? else {
                    return Ok(Err("Outbox entry not found. Refresh before continuing."));
                };
                if matches!(record["state"].as_str(), Some("submitting" | "sent")) {
                    return Ok(Err("This send cannot be undone."));
                }
                let source_id = record["sourceDraftId"]
                    .as_str()
                    .context("Invalid source draft ID")?;
                let revision = drafts::revision(&record["sourceRevision"])
                    .context("Invalid source draft revision")?;
                if get(&self.cipher, &db, "draft", source_id)?
                    .and_then(|draft| drafts::revision(&draft["revision"]))
                    != Some(revision)
                {
                    return Ok(Err("Source draft changed. Recover it separately."));
                }
                let mut draft = record["draft"].clone();
                ensure!(draft.is_object(), "Invalid outbox draft");
                draft["revision"] = (revision + 1).into();
                draft["updatedAt"] = now.into();
                if record["state"] == "unknown" {
                    draft["sendUnknown"] = true.into();
                }
                self.put_record(&db, "draft", source_id, &draft)?;
                remove_record(&db, "outbox", &id)?;
                draft
            }
            Mutation::Discard(id, confirm) => {
                let Some(record) = get(&self.cipher, &db, "outbox", &id)? else {
                    return Ok(Err("Outbox entry not found. Refresh before continuing."));
                };
                if record["state"] == "submitting" {
                    return Ok(Err("Wait for the current send to finish."));
                }
                if record["state"] == "unknown" && !confirm {
                    return Ok(Err(
                        "Confirm discarding mail that may already have been sent.",
                    ));
                }
                if record["state"] != "sent" {
                    self.remove_source_draft(&db, &record)?;
                }
                remove_record(&db, "outbox", &id)?;
                json!({"ok":true})
            }
        };
        db.commit()?;
        Ok(Ok(result))
    }

    pub fn due_outbox(&self, now: u64) -> Result<Vec<String>> {
        let reader = self.reader()?;
        Ok(all(&self.cipher, &reader.db, "outbox")?
            .into_iter()
            .filter_map(|entry| {
                (entry["state"] == "pending"
                    && entry["review"] == false
                    && entry["dueAt"].as_u64().is_some_and(|at| at <= now))
                .then(|| entry["id"].as_str().map(str::to_owned))
                .flatten()
            })
            .collect())
    }

    pub fn hold_due_scheduled_outbox(&self, now: u64) -> Result<()> {
        let is_due = |entry: &Value| {
            entry["state"] == "pending"
                && entry["review"] == false
                && entry.get("scheduledFor").is_some()
                && entry["dueAt"].as_u64().is_some_and(|due| due <= now)
        };
        {
            let reader = self.reader()?;
            if !all(&self.cipher, &reader.db, "outbox")?.iter().any(is_due) {
                return Ok(());
            }
        }
        let mut writer = self.open_writer()?;
        let db = writer.transaction_with_behavior(TransactionBehavior::Immediate)?;
        for mut entry in all(&self.cipher, &db, "outbox")?.into_iter().filter(is_due) {
            entry["review"] = true.into();
            entry["updatedAt"] = now.into();
            self.put_record(
                &db,
                "outbox",
                entry["id"].as_str().context("Invalid outbox ID")?,
                &entry,
            )?;
        }
        db.commit()?;
        Ok(())
    }

    pub fn begin_submission(
        &self,
        id: &str,
        scheduled: Option<bool>,
        may_start: impl FnOnce() -> bool,
    ) -> Result<outbox::Outcome> {
        let mut writer = self.open_writer()?;
        let db = writer.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let Some(mut entry) = get(&self.cipher, &db, "outbox", id)? else {
            return Ok(Err("Outbox entry not found. Refresh before continuing."));
        };
        if entry["state"] != "pending" {
            return Ok(Err(
                "Only pending mail can be sent. Check your provider for unknown outcomes.",
            ));
        }
        let now = now_millis()?;
        if let Some(online) = scheduled {
            if entry["review"] != false || entry["dueAt"].as_u64().is_none_or(|at| at > now) {
                return Ok(Err("The outbox entry is not due for automatic submission."));
            }
            if !online && entry.get("scheduledFor").is_some() {
                entry["review"] = true.into();
                entry["updatedAt"] = now.into();
                self.put_record(&db, "outbox", id, &entry)?;
                db.commit()?;
                return Ok(Err("Scheduled mail is held for review while offline."));
            }
        }
        let payload = entry["payload"].clone();
        ensure!(
            outbox::send_payload(&payload).as_ref() == Some(&payload),
            "Invalid durable send payload"
        );
        let draft_id = entry["sourceDraftId"]
            .as_str()
            .context("Invalid source draft ID")?
            .to_owned();
        let revision =
            drafts::revision(&entry["sourceRevision"]).context("Invalid source draft revision")?;
        if !may_start() {
            return Ok(Err(outbox::PAUSED));
        }
        entry["state"] = "submitting".into();
        entry["updatedAt"] = now.into();
        self.put_record(&db, "outbox", id, &entry)?;
        if let Some(mut draft) = get(&self.cipher, &db, "draft", &draft_id)?.filter(|draft| {
            drafts::revision(&draft["revision"]) == Some(revision)
                && draft["accountId"] == entry["accountId"]
        }) {
            draft["sendUnknown"] = true.into();
            self.put_record(&db, "draft", &draft_id, &draft)?;
        }
        db.commit()?;
        Ok(Ok(payload))
    }

    pub fn finish_submission(&self, id: &str, delivery: outbox::Delivery) -> Result<()> {
        let mut writer = self.open_writer()?;
        let db = writer.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let mut entry =
            get(&self.cipher, &db, "outbox", id)?.context("Missing submitting entry")?;
        ensure!(
            entry["state"] == "submitting",
            "Outbox submission is not current"
        );
        let (state, warning) = match delivery {
            outbox::Delivery::Sent(warning) => ("sent", warning),
            outbox::Delivery::Rejected => ("failed", None),
            outbox::Delivery::Unknown => ("unknown", None),
        };
        entry["state"] = state.into();
        entry["updatedAt"] = now_millis()?.into();
        entry["review"] = true.into();
        if let Some(warning) = warning {
            entry["warning"] = wire_json::literal(&warning).into();
        } else {
            entry
                .as_object_mut()
                .context("Invalid submitting entry")?
                .shift_remove("warning");
        }
        if state == "sent" {
            self.remove_source_draft(&db, &entry)?;
        }
        self.put_record(&db, "outbox", id, &entry)?;
        db.commit()?;
        if state == "sent" {
            let _ = self.record_recent_recipients(&entry["payload"]);
        }
        Ok(())
    }

    pub fn hold_outbox(&self, recover: bool) -> Result<usize> {
        {
            let reader = self.reader()?;
            if !all(&self.cipher, &reader.db, "outbox")?
                .iter()
                .any(|entry| {
                    entry["state"] == "pending" || (recover && entry["state"] == "submitting")
                })
            {
                return Ok(0);
            }
        }
        let mut writer = self.open_writer()?;
        let db = writer.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let now = now_millis()?;
        let mut pending = 0;
        for mut entry in all(&self.cipher, &db, "outbox")? {
            match entry["state"].as_str() {
                Some("pending") => pending += 1,
                Some("submitting") if recover => entry["state"] = "unknown".into(),
                _ => continue,
            }
            entry["review"] = true.into();
            entry["updatedAt"] = now.into();
            self.put_record(
                &db,
                "outbox",
                entry["id"].as_str().context("Invalid outbox ID")?,
                &entry,
            )?;
        }
        db.commit()?;
        Ok(pending)
    }

    fn put_record(&self, db: &Connection, kind: &str, id: &str, value: &Value) -> Result<()> {
        if kind == "mail"
            && let Some(flags) = get(&self.cipher, db, "workspaceMailState", id)?
                .filter(|flags| flags["accountId"] == value["accountId"])
            && get(&self.cipher, db, "mail", id)?.is_none()
        {
            let mut mail = value.clone();
            for field in ["pinned", "handled", "snoozedUntil"] {
                if let Some(value) = flags.get(field) {
                    mail[field] = value.clone();
                }
            }
            let ciphertext = encrypt(&self.cipher, &mail)?;
            put_ciphertext(db, kind, id, &ciphertext)?;
            return remove_record(db, "workspaceMailState", id);
        }
        let ciphertext = encrypt(&self.cipher, value)?;
        put_ciphertext(db, kind, id, &ciphertext)
    }

    fn remove_source_draft(&self, db: &Connection, record: &Value) -> Result<()> {
        let source_id = record["sourceDraftId"]
            .as_str()
            .context("Invalid source draft ID")?;
        let revision =
            drafts::revision(&record["sourceRevision"]).context("Invalid source draft revision")?;
        if get(&self.cipher, db, "draft", source_id)?.is_some_and(|draft| {
            drafts::revision(&draft["revision"]) == Some(revision)
                && draft["accountId"] == record["accountId"]
        }) {
            remove_record(db, "draft", source_id)?;
        }
        Ok(())
    }

    pub fn save_inbox_autopilot(&self, value: &Value) -> Result<()> {
        let ciphertext = encrypt(&self.cipher, value)?;
        let mut reader = self.reader()?;
        let mut writer = self.open_writer()?;
        let db = writer.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let reader_before = data_version(&reader.db)?;
        let writer_before = data_version(&db)?;
        db.execute(
            "INSERT OR REPLACE INTO records (kind, id, value) VALUES ('inboxAutopilot', 'settings', ?)",
            [ciphertext],
        )?;
        db.commit()?;
        // Another connection's commit advances the writer's version, but its own does not.
        if reader.data_version == reader_before
            && let Ok(reader_after) = data_version(&reader.db)
            && data_version(&writer).is_ok_and(|version| version == writer_before)
        {
            reader.data_version = reader_after;
        }
        Ok(())
    }

    pub fn mail_body(&self, id: &str, account: &str, version: &str) -> Result<MailBody> {
        let reader = self.reader()?;
        let raw = reader
            .db
            .prepare_cached("SELECT value FROM records WHERE kind = 'mail' AND id = ?")?
            .query_row([id], |row| row.get::<_, String>(0))
            .optional()?;
        let Some(raw) = raw else {
            return Ok(MailBody::Missing);
        };
        let plaintext = authenticate(&self.cipher, &raw)?;
        let mail = wire_json::decode(&plaintext)?;
        if mail["accountId"] != wire_json::literal(account) {
            return Ok(MailBody::Missing);
        }
        let current = digest(&plaintext);
        if current != version {
            return Ok(MailBody::Changed);
        }
        Ok(MailBody::Found {
            mail,
            version: current,
        })
    }

    pub fn mail_state(&self, cursor: Option<&str>) -> Result<MailState> {
        let (state, missing) = {
            let mut mailbox = self
                .mailbox
                .lock()
                .map_err(|_| anyhow!("The mailbox reader is unavailable"))?;
            self.read(Some(&mut mailbox), cursor)?
        };
        if !missing.is_empty() {
            let _ = self.persist_mail_summaries(&missing);
        }
        Ok(state)
    }

    pub fn prewarm(&self) {
        if let Ok(state) = self.mail_state(None) {
            // If the cold read backfilled missing `mailSummary` cache records,
            // refresh the in-memory snapshot once so the first `/api/state`
            // request hits the warm cache at the current `data_version`.
            let _ = self.mail_state(Some(&state.cursor));
        }
    }

    pub fn search_mail(&self, query: &str) -> Result<Value> {
        for _ in 0..2 {
            let mut mailbox = self
                .mailbox
                .lock()
                .map_err(|_| anyhow!("The mailbox reader is unavailable"))?;
            let mut reader = self.reader()?;
            let db = mailbox.transaction()?;
            // Pin the mailbox snapshot between two reads of the reader's version.
            let before = data_version(&reader.db)?;
            let accounts = all(&self.cipher, &db, "account")?;
            let current = data_version(&reader.db)?;
            if before != current {
                continue;
            }
            if current != reader.data_version {
                reader.data_version = current;
                reader.generation = Uuid::new_v4();
                reader.draft_token = Uuid::new_v4();
                reader.messages = None;
            }
            let mut result = json!({
                "mailCursor": format!("{}:0", reader.generation),
                "draftToken": reader.draft_token.to_string(),
                "matches": [],
            });
            drop(reader);
            if let Some(search) = crate::search::Search::compile(query, &accounts) {
                let accounts: std::collections::HashMap<_, _> = accounts
                    .iter()
                    .filter_map(|account| Some((account["id"].as_str()?, account)))
                    .collect();
                let scan = |typos| -> Result<Vec<Value>> {
                    let mut matches = Vec::new();
                    let mut select = db.prepare_cached(
                        "SELECT id, value FROM records WHERE kind = ? ORDER BY id",
                    )?;
                    let mut rows = select.query(["mail"])?;
                    while let Some(row) = rows.next()? {
                        let plaintext = authenticate(&self.cipher, row.get_ref(1)?.as_str()?)?;
                        let mail = wire_json::decode(&plaintext)?;
                        if mail["accountId"]
                            .as_str()
                            .is_some_and(|id| accounts.contains_key(id))
                            && search.matches(&mail, false, typos)
                        {
                            matches.push(json!({
                                "kind": "mail", "id": wire_json::literal(row.get_ref(0)?.as_str()?),
                                "accountId": mail["accountId"], "contentVersion": digest(&plaintext),
                            }));
                        }
                    }
                    drop(rows);
                    let mut rows = select.query(["draft"])?;
                    while let Some(row) = rows.next()? {
                        let draft =
                            drafts::normalize_to(decrypt(&self.cipher, row.get_ref(1)?.as_str()?)?);
                        let Some(account) =
                            draft["accountId"].as_str().and_then(|id| accounts.get(id))
                        else {
                            continue;
                        };
                        let recipients = |key: &str| {
                            draft[key]
                                .as_array()
                                .into_iter()
                                .flatten()
                                .filter_map(Value::as_str)
                                .collect::<Vec<_>>()
                                .join(", ")
                        };
                        let searchable = json!({
                            "accountId": draft["accountId"], "sender": account["name"], "address": account["email"],
                            "to": recipients("to"), "cc": recipients("cc"), "subject": draft["subject"],
                            "body": draft["body"], "date": draft["updatedAt"],
                        });
                        if search.matches(&searchable, true, typos) {
                            let mut summary = drafts::summary(draft)?;
                            summary["kind"] = "draft".into();
                            matches.push(summary);
                        }
                    }
                    Ok(matches)
                };
                let mut matches = scan(false)?;
                if matches.is_empty() && search.typo_eligible() {
                    matches = scan(true)?;
                    if !matches.is_empty() {
                        result["typos"] = true.into();
                    }
                }
                result["matches"] = matches.into();
            } else {
                result["error"] = crate::search::INVALID.into();
            }
            db.commit()?;
            return Ok(result);
        }
        Err(anyhow!(
            "Cache changed during search. Refresh and try again."
        ))
    }

    pub fn native_privacy_names(&self, mail: &Value) -> Result<Vec<String>> {
        let reader = self.reader()?;
        let db = &reader.db;
        let accounts = all(&self.cipher, db, "account")?;
        let words = get(&self.cipher, db, "privacyWords", "words")?.unwrap_or(Value::Null);
        let mut names = crate::native_reader::PrivacyNames::new(&accounts);
        let mut statement =
            db.prepare_cached("SELECT value FROM records WHERE kind = 'mail' ORDER BY id")?;
        let mut rows = statement.query([])?;
        while let Some(row) = rows.next()? {
            names.learn(&decrypt(&self.cipher, row.get_ref(0)?.as_str()?)?);
        }
        Ok(names.scoped(mail, &words))
    }

    fn reader(&self) -> Result<std::sync::MutexGuard<'_, Reader>> {
        self.state
            .lock()
            .map_err(|_| anyhow!("The mail store reader is unavailable"))
    }

    fn read(
        &self,
        mut mailbox: Option<&mut Connection>,
        cursor: Option<&str>,
    ) -> Result<(MailState, Vec<(String, String, Value)>)> {
        for attempt in 0..5 {
            if attempt > 0 {
                std::thread::sleep(std::time::Duration::from_millis(15));
            }
            let mut reader = self.reader()?;
            let Reader {
                db,
                data_version: previous,
                draft_token,
                generation: previous_generation,
                messages,
            } = &mut *reader;
            let db = db.transaction()?;
            let draft_count = db.query_row(
                "SELECT count(*) FROM records WHERE kind = 'draft'",
                [],
                |row| row.get(0),
            )?;
            let current = data_version(&db)?;
            let changed = current != *previous;
            let (token, generation, cached) = if changed {
                (Uuid::new_v4(), Uuid::new_v4(), None)
            } else {
                (*draft_token, *previous_generation, messages.clone())
            };
            let delta = cursor
                .and_then(|cursor| cursor.split_once(':'))
                .is_some_and(|(id, revision)| {
                    id == generation.to_string()
                        && !revision.is_empty()
                        && revision.bytes().all(|byte| byte == b'0')
                });
            let (rules, rules_digest) = if mailbox.is_some() && !delta && cached.is_none() {
                let (rules, digest) = read_rules(&self.cipher, &db)?;
                (rules, Some(digest))
            } else {
                (all(&self.cipher, &db, "rule")?, None)
            };
            let status = self.read_status(&db, draft_count, token, rules)?;
            db.commit()?;
            *previous = current;
            *draft_token = token;
            *previous_generation = generation;
            if changed {
                *messages = None;
            }
            let cursor_value = format!("{generation}:0");
            if mailbox.is_none() {
                return Ok((
                    MailState {
                        status,
                        cursor: cursor_value,
                        messages: None,
                    },
                    Vec::new(),
                ));
            }
            drop(reader);
            let mut missing_summaries = Vec::new();
            let messages = if let Some(mailbox) = mailbox.as_deref_mut().filter(|_| !delta) {
                Some(match cached {
                    Some(messages) => messages,
                    None => {
                        let snapshot = mailbox.transaction()?;
                        let (messages, missing) = self.read_messages(
                            &snapshot,
                            &status.rules,
                            rules_digest.as_deref().expect("cold rules digest"),
                        )?;
                        snapshot.commit()?;
                        missing_summaries = missing;
                        messages
                    }
                })
            } else {
                None
            };
            let mut reader = self.reader()?;
            if data_version(&reader.db)? == current {
                if let Some(messages) = &messages {
                    reader.messages = Some(Arc::clone(messages));
                }
                drop(reader);
                return Ok((
                    MailState {
                        status,
                        cursor: cursor_value,
                        messages,
                    },
                    missing_summaries,
                ));
            }
        }
        Err(anyhow!(
            "Mail changed during read. Reload the app and try again."
        ))
    }

    fn read_status(
        &self,
        db: &Connection,
        draft_count: i64,
        draft_token: Uuid,
        rules: Vec<Value>,
    ) -> Result<Bootstrap> {
        let mut accounts = all(&self.cipher, db, "account")?;
        for account in &mut accounts {
            let account = account.as_object_mut().context("Invalid account record")?;
            account.shift_remove("credentials");
            account.shift_remove("syncStatus");
        }
        let last_sync = first(&self.cipher, db, "meta")?
            .and_then(|value| value.get("lastSync").cloned())
            .filter(|value| match value {
                Value::Null | Value::Bool(false) => false,
                Value::String(text) => !text.is_empty(),
                Value::Number(number) => number.as_f64() != Some(0.0),
                _ => true,
            })
            .unwrap_or(Value::Null);
        Ok(Bootstrap {
            accounts,
            labels: all(&self.cipher, db, "label")?,
            auto_labels: self.public_auto_labels(db)?,
            auto_label_runs: self.public_auto_label_runs(db)?,
            rules,
            compose: first(&self.cipher, db, "compose")?,
            privacy: get(&self.cipher, db, "privacyWords", "words")?,
            autopilot: first(&self.cipher, db, "inboxAutopilot")?,
            reply_reminder_preferences: get(
                &self.cipher,
                db,
                "replyReminderPreferences",
                "preferences",
            )?,
            config: get(&self.cipher, db, "config", "connection")?.unwrap_or_else(|| json!({})),
            draft_count,
            draft_token,
            last_sync,
        })
    }

    fn persist_mail_summaries(&self, entries: &[(String, String, Value)]) -> Result<()> {
        let mut db = self.open_writer()?;
        let tx = db.transaction()?;
        let mut check_mail = tx.prepare_cached(
            "SELECT substr(value, 1, 40), length(value) FROM records WHERE kind = 'mail' AND id = ?",
        )?;
        for (id, expected_header, summary) in entries {
            let current = check_mail
                .query_row([id], |row| {
                    Ok(format!(
                        "{}:{}",
                        row.get::<_, String>(0)?,
                        row.get::<_, i64>(1)?
                    ))
                })
                .optional()?;
            if current.as_deref() == Some(expected_header.as_str()) {
                self.put_record(&tx, "mailSummary", id, summary)?;
            }
        }
        drop(check_mail);
        tx.commit()?;
        Ok(())
    }

    fn read_messages(
        &self,
        db: &Connection,
        rules: &[Value],
        rules_digest: &str,
    ) -> Result<(Arc<str>, Vec<(String, String, Value)>)> {
        let mut statement = db.prepare_cached(
            "SELECT m.id, substr(m.value, 1, 40), length(m.value), s.value FROM records m LEFT JOIN records s
             ON s.kind = 'mailSummary' AND s.id = m.id WHERE m.kind = 'mail' ORDER BY m.id",
        )?;
        let mut full_mail = db.prepare_cached(
            "SELECT value FROM records WHERE kind = 'mail' AND id = ?",
        )?;
        let mut rows = statement.query([])?;
        let mut messages = String::from("[");
        let mut missing = Vec::new();
        while let Some(row) = rows.next()? {
            let id = row.get_ref(0)?.as_str()?;
            let header_prefix = row.get_ref(1)?.as_str()?;
            let source_len = row.get_ref(2)?.as_i64()?;
            let source_header = format!("{header_prefix}:{source_len}");
            let summary = row
                .get_ref(3)?
                .as_str_or_null()?
                .filter(|summary| !summary.is_empty())
                .map(|summary| decrypt(&self.cipher, summary))
                .transpose()?;
            let trusted = summary.as_ref().filter(|entry| {
                entry["version"].as_f64() == Some(4.0)
                    && entry["rulesDigest"] == rules_digest
                    && entry["summary"]["id"] == wire_json::literal(id)
                    && entry["sourceHeader"] == source_header
            });
            let fallback;
            let projected = if let Some(trusted) = trusted {
                &trusted["summary"]
            } else {
                let source: String = full_mail.query_row([id], |row| row.get(0))?;
                let source_digest = digest(source.as_bytes());
                let plaintext = authenticate(&self.cipher, &source)?;
                let mail = wire_json::decode(&plaintext)?;
                fallback = mail_summary::project(&mail, rules, digest(&plaintext));
                missing.push((
                    id.to_owned(),
                    source_header.clone(),
                    json!({
                        "version": 4,
                        "rulesDigest": rules_digest,
                        "sourceDigest": source_digest,
                        "sourceHeader": source_header,
                        "summary": fallback,
                    }),
                ));
                &fallback
            };
            if messages.len() > 1 {
                messages.push(',');
            }
            messages.push_str(&wire_json::encode(projected));
        }
        messages.push(']');
        Ok((messages.into(), missing))
    }
}

pub fn inbox_autopilot(saved: Option<Value>) -> Value {
    saved
        .filter(|value| !value.is_null())
        .unwrap_or_else(|| json!({"enabled": false, "tabs": ["newsletters", "promotions"]}))
}

fn digest(bytes: &[u8]) -> String {
    hex::encode(Sha256::digest(bytes))
}

fn read_rules(cipher: &Aes256Gcm, db: &Connection) -> Result<(Vec<Value>, String)> {
    let mut statement = db.prepare_cached("SELECT value FROM records WHERE kind = 'rule'")?;
    let rows = statement.query_map([], |row| row.get::<_, String>(0))?;
    let mut values = Vec::new();
    let mut raw = Vec::new();
    for row in rows {
        let plaintext = authenticate(cipher, &row?)?;
        values.push(wire_json::decode(&plaintext)?);
        raw.push(plaintext);
    }
    let mut indices: Vec<_> = (0..values.len()).collect();
    indices.sort_by(|&a, &b| {
        mail_summary::COLLATION.compare(
            values[a]["id"].as_str().unwrap_or_default(),
            values[b]["id"].as_str().unwrap_or_default(),
        )
    });
    let mut hash = Sha256::new();
    hash.update(b"[");
    for (position, index) in indices.into_iter().enumerate() {
        if position != 0 {
            hash.update(b",");
        }
        hash.update(&raw[index]);
    }
    hash.update(b"]");
    Ok((values, hex::encode(hash.finalize())))
}

fn data_version(db: &Connection) -> Result<i64> {
    Ok(db.query_row("PRAGMA data_version", [], |row| row.get(0))?)
}

pub fn now_millis() -> Result<u64> {
    Ok(u64::try_from(
        SystemTime::now().duration_since(UNIX_EPOCH)?.as_millis(),
    )?)
}

fn put_ciphertext(db: &Connection, kind: &str, id: &str, ciphertext: &str) -> Result<()> {
    db.execute(
        "INSERT OR REPLACE INTO records (kind, id, value) VALUES (?, ?, ?)",
        params![kind, id, ciphertext],
    )?;
    Ok(())
}

fn session_binding(session: &Value, parent: &Value) -> bool {
    session["accountId"] == parent["accountId"] && session["sourceMailId"] == parent["sourceMailId"]
}

fn remove_record(db: &Connection, kind: &str, id: &str) -> Result<()> {
    db.execute(
        "DELETE FROM records WHERE kind = ? AND id = ?",
        params![kind, id],
    )?;
    Ok(())
}

fn all(cipher: &Aes256Gcm, db: &Connection, kind: &str) -> Result<Vec<Value>> {
    let mut statement = db.prepare_cached("SELECT value FROM records WHERE kind = ?")?;
    let mut rows = statement.query([kind])?;
    let mut values = Vec::new();
    while let Some(row) = rows.next()? {
        values.push(decrypt(cipher, row.get_ref(0)?.as_str()?)?);
    }
    Ok(values)
}

fn first(cipher: &Aes256Gcm, db: &Connection, kind: &str) -> Result<Option<Value>> {
    let raw = db
        .query_row(
            "SELECT value FROM records WHERE kind = ? LIMIT 1",
            [kind],
            |row| row.get::<_, String>(0),
        )
        .optional()?;
    raw.map(|raw| decrypt(cipher, &raw)).transpose()
}

fn get(cipher: &Aes256Gcm, db: &Connection, kind: &str, id: &str) -> Result<Option<Value>> {
    let raw = db
        .prepare_cached("SELECT value FROM records WHERE kind = ? AND id = ?")?
        .query_row(params![kind, id], |row| row.get::<_, String>(0))
        .optional()?;
    raw.map(|raw| decrypt(cipher, &raw)).transpose()
}

fn decrypt(cipher: &Aes256Gcm, raw: &str) -> Result<Value> {
    Ok(wire_json::decode(&authenticate(cipher, raw)?)?)
}

fn encrypt(cipher: &Aes256Gcm, value: &Value) -> Result<String> {
    let mut iv = [0; 12];
    getrandom::fill(&mut iv).map_err(|_| anyhow!("Cannot generate a mail record nonce"))?;
    let mut payload = Zeroizing::new(wire_json::encode(value).into_bytes());
    let tag = cipher
        .encrypt_in_place_detached(Nonce::from_slice(&iv), b"", &mut payload)
        .map_err(|_| anyhow!("Cannot encrypt the mail record"))?;
    let mut wire = Vec::with_capacity(iv.len() + tag.len() + payload.len());
    wire.extend_from_slice(&iv);
    wire.extend_from_slice(&tag);
    wire.extend_from_slice(&payload);
    Ok(STANDARD.encode(wire))
}

fn authenticate(cipher: &Aes256Gcm, raw: &str) -> Result<Zeroizing<Vec<u8>>> {
    let bytes = STANDARD.decode(raw)?;
    ensure!(bytes.len() >= 28, "Invalid encrypted mail record");
    let mut plaintext = Zeroizing::new(bytes[28..].to_vec());
    cipher
        .decrypt_in_place_detached(
            Nonce::from_slice(&bytes[..12]),
            b"",
            &mut plaintext,
            Tag::from_slice(&bytes[12..28]),
        )
        .map_err(|_| anyhow!("Invalid encrypted mail record"))?;
    Ok(plaintext)
}

#[cfg(test)]
mod tests {
    use super::*;
    use laravel::{config::Env, testing::MakesHttpRequests};
    use rusqlite::ffi;
    use std::{
        ffi::{CStr, c_int, c_uint, c_void},
        ptr,
    };

    fn recipient_fixture() -> (tempfile::TempDir, [u8; 32], Arc<Store>) {
        let profile = tempfile::tempdir().unwrap();
        let key = [31u8; 32];
        let store = Arc::new(Store::open_test(profile.path(), &key).unwrap());
        let db = store.open_writer().unwrap();
        for (id, email) in [("one", "owner@example.test"), ("two", "other@example.test")] {
            store
                .put_record(
                    &db,
                    "account",
                    id,
                    &json!({"id":id,"provider":"synthetic","email":email}),
                )
                .unwrap();
            store
                .put_record(
                    &db,
                    "contact",
                    &format!("saved-{id}"),
                    &json!({
                        "kind":"saved","id":format!("saved-{id}"),"accountId":id,
                        "name":"Mixed Case","email":"Mixed@Example.test","updatedAt":1
                    }),
                )
                .unwrap();
        }
        drop(db);
        (profile, key, store)
    }

    fn contacts_app(store: Arc<Store>) -> laravel::Application {
        laravel::Application::configure()
            .replace_env(Env::default())
            .with_services(move |services| {
                services.instance_as::<Store>(store);
                services.instance(crate::outbox::Dispatch::default());
            })
            .with_routing(|routing, _| {
                routing.routes(crate::contacts::routes);
            })
            .create()
    }

    #[tokio::test]
    async fn recent_suggestions_require_to_or_cc() {
        let (_profile, _key, store) = recipient_fixture();
        let db = store.open_writer().unwrap();
        store
            .put_record(
                &db,
                "recentRecipient",
                "old",
                &json!({
                    "kind":"recent","id":"old","accountId":"one",
                    "email":"old@example.test","lastSentAt":1
                }),
            )
            .unwrap();
        drop(db);
        store
            .record_recent_recipients(&json!({
                "accountId":"one","to":["direct@example.test"],"cc":["copy@example.test"],
                "bcc":["blind@example.test","old@example.test"]
            }))
            .unwrap();
        let app = contacts_app(store.clone());
        let mut counts = Vec::new();
        for query in ["direct", "copy", "blind", "old", "mixed"] {
            let response = app
                .get(format!("/api/contacts/suggestions?accountId=two&query={query}"))
                .await;
            response.assert_ok();
            let body = response.json();
            let suggestions = body.as_array().unwrap();
            assert!(suggestions.iter().all(|row| row.get("toOrCc").is_none()));
            counts.push((query, suggestions.len()));
        }
        assert_eq!(
            counts,
            [
                ("direct", 1),
                ("copy", 1),
                ("blind", 0),
                ("old", 0),
                ("mixed", 1),
            ]
        );
        let list = app.get("/api/contacts").await;
        list.assert_ok();
        let list = list.json();
        let recent = list["recent"].as_array().unwrap();
        assert_eq!(recent.len(), 3);
        assert!(
            recent
                .iter()
                .all(|row| row.get("toOrCc").is_none() && row["email"] != "blind@example.test")
        );
        assert!(
            recent
                .iter()
                .any(|row| row["id"] == "old" && row["lastSentAt"] == 1)
        );
        store
            .record_recent_recipients(&json!({"accountId":"one","cc":["OLD@example.test"]}))
            .unwrap();
        let response = app
            .get("/api/contacts/suggestions?accountId=two&query=old")
            .await;
        response.assert_ok();
        assert_eq!(response.json()[0]["id"], "old");
    }

    #[tokio::test]
    async fn hidden_suggestions_are_global_opaque_and_restorable() {
        let (profile, _key, store) = recipient_fixture();
        store
            .record_recent_recipients(&json!({
                "accountId":"one","to":["mixed@example.test"],"cc":[],"bcc":[]
            }))
            .unwrap();
        let app = contacts_app(store.clone());
        let before = app
            .get("/api/contacts/suggestions?accountId=one&query=mixed")
            .await;
        before.assert_ok();
        assert_eq!(before.json().as_array().unwrap().len(), 1);

        let hidden = app
            .post("/api/contacts/hidden")
            .json(json!({"accountId":"one","email":" mixed@example.test "}))
            .await;
        hidden.assert_ok();
        let hidden = hidden.json();
        let id = hidden["id"].as_str().unwrap().to_owned();
        assert!(Uuid::parse_str(&id).is_ok());
        assert_eq!(hidden["accountId"], "one");
        assert_eq!(hidden["email"], "mixed@example.test");

        let duplicate = app
            .post("/api/contacts/hidden")
            .json(json!({"accountId":"two","email":"MIXED@EXAMPLE.TEST"}))
            .await;
        duplicate.assert_ok();
        assert_eq!(duplicate.json()["id"], id);
        assert_eq!(store.contacts().unwrap().hidden.len(), 1);
        store
            .record_recent_recipients(&json!({
                "accountId":"two","to":["MIXED@example.test"]
            }))
            .unwrap();

        let list = app.get("/api/contacts").await;
        list.assert_ok();
        let list = list.json();
        assert_eq!(list["hidden"].as_array().unwrap().len(), 1);
        assert!(
            list["saved"]
                .as_array()
                .unwrap()
                .iter()
                .any(|item| item["email"] == "Mixed@Example.test")
        );
        assert!(
            list["recent"]
                .as_array()
                .unwrap()
                .iter()
                .any(|item| item["email"] == "mixed@example.test")
        );

        let after = app
            .get("/api/contacts/suggestions?accountId=two&query=mixed")
            .await;
        after.assert_ok();
        assert_eq!(after.json().as_array().unwrap().len(), 0);

        let raw = Connection::open(profile.path().join("mail.sqlite")).unwrap();
        let (key, ciphertext): (String, String) = raw
            .query_row(
                "SELECT id,value FROM records WHERE kind='hiddenSuggestion'",
                [],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .unwrap();
        assert!(Uuid::parse_str(&key).is_ok());
        assert_eq!(key, id);
        assert!(
            !ciphertext
                .to_ascii_lowercase()
                .contains("mixed@example.test")
        );

        let restored = app.delete(format!("/api/contacts/hidden/{id}")).await;
        restored.assert_ok();
        assert_eq!(restored.json()["ok"], true);
        let again = app
            .get("/api/contacts/suggestions?accountId=two&query=mixed")
            .await;
        assert_eq!(again.json().as_array().unwrap().len(), 1);
        let stale = app.delete(format!("/api/contacts/hidden/{id}")).await;
        stale.assert_status(404);
        assert_eq!(stale.json()["error"], "Contact not found.");
    }

    #[test]
    fn hidden_suggestions_survive_source_changes_eviction_reopen_and_unrelated_disconnect() {
        let (profile, key, store) = recipient_fixture();
        store
            .record_recent_recipients(&json!({
                "accountId":"one","to":["mixed@example.test"],"cc":[],"bcc":[]
            }))
            .unwrap();
        let hidden = store
            .change_contact(crate::contacts::Change::Hide {
                account: "one".into(),
                email: "mixed@example.test".into(),
            })
            .unwrap()
            .unwrap()
            .1;
        let id = hidden["id"].as_str().unwrap().to_owned();

        store
            .change_contact(crate::contacts::Change::Delete {
                id: "saved-one".into(),
                recent: false,
            })
            .unwrap()
            .unwrap();
        store
            .change_contact(crate::contacts::Change::Update {
                id: "saved-two".into(),
                fields: json!({"name":"Changed","email":"changed@example.test"}),
            })
            .unwrap()
            .unwrap();
        assert_eq!(store.contacts().unwrap().hidden.len(), 1);

        let recipients: Vec<String> = (0..201)
            .map(|index| format!("evict{index}@example.test"))
            .collect();
        store
            .record_recent_recipients(&json!({
                "accountId":"one","to":recipients,"cc":[],"bcc":[]
            }))
            .unwrap();
        let contacts = store.contacts().unwrap();
        assert_eq!(contacts.hidden.len(), 1);
        assert!(
            !contacts
                .recent
                .iter()
                .any(|item| item["email"] == "mixed@example.test")
        );

        drop(store);
        let reopened = Store::open_test(profile.path(), &key).unwrap();
        assert_eq!(reopened.contacts().unwrap().hidden.len(), 1);
        reopened.remove_account("two").unwrap().unwrap();
        assert_eq!(reopened.contacts().unwrap().hidden.len(), 1);
        reopened.remove_account("one").unwrap().unwrap();
        assert_eq!(reopened.contacts().unwrap().hidden.len(), 0);
        assert!(
            get(
                &reopened.cipher,
                &reopened.open_writer().unwrap(),
                "hiddenSuggestion",
                &id
            )
            .unwrap()
            .is_none()
        );
    }

    #[tokio::test]
    async fn hidden_suggestion_requests_use_fixed_errors() {
        let (_profile, _key, store) = recipient_fixture();
        let app = contacts_app(store);
        for body in [
            json!({"accountId":"one"}),
            json!({"accountId":"one","email":"mixed@example.test","extra":true}),
            json!({"accountId":"one","email":"not-an-email"}),
            json!({"accountId":"one","email":"mixéd@example.test"}),
        ] {
            let response = app.post("/api/contacts/hidden").json(body).await;
            response.assert_status(400);
            assert_eq!(
                response.json()["error"],
                "Enter a valid address and a single-line name."
            );
        }
        for body in [
            json!({"accountId":"missing","email":"mixed@example.test"}),
            json!({"accountId":"one","email":"unknown@example.test"}),
        ] {
            let response = app.post("/api/contacts/hidden").json(body).await;
            response.assert_status(404);
            assert_eq!(response.json()["error"], "Contact not found.");
        }
    }

    #[test]
    fn removing_an_account_prunes_its_arrivals_without_reusing_sequences() {
        let profile = tempfile::tempdir().unwrap();
        let account = json!({"id":"synthetic","provider":"gmail"});
        let store = Store::synthetic_provider_store(profile.path(), &account);
        let db = store.open_writer().unwrap();
        store
            .put_record(
                &db,
                "account",
                "other",
                &json!({"id":"other","provider":"gmail"}),
            )
            .unwrap();
        let fresh = [
            json!({"id":"gone","accountId":"synthetic"}),
            json!({"id":"keep","accountId":"other"}),
        ];
        for mail in &fresh {
            store
                .put_record(&db, "mail", mail["id"].as_str().unwrap(), mail)
                .unwrap();
        }
        let events = crate::events::Events::default();
        events.mail(vec![
            crate::events::notification(&fresh[0]),
            crate::events::notification(&fresh[1]),
        ]);
        let mut status = json!({});
        events.state(&store, &mut status).unwrap();
        assert_eq!(status["mailArrivals"].as_array().unwrap().len(), 2);
        store.remove_account("synthetic").unwrap().unwrap();
        events.state(&store, &mut status).unwrap();
        assert_eq!(status["mailArrivals"].as_array().unwrap().len(), 1);
        assert_eq!(status["mailArrivals"][0]["mail"]["id"], "keep");
        assert_eq!(status["mailArrivals"][0]["sequence"], 2);
        assert_eq!(status["unreadArrivals"], 2);
    }

    #[test]
    fn provider_regression_sent_import_consumes_deferred_workspace_flags() {
        use crate::providers::Incoming;
        let profile = tempfile::tempdir().unwrap();
        let account = json!({"id":"synthetic","provider":"gmail"});
        let store = Store::synthetic_provider_store(profile.path(), &account);
        let db = store.open_writer().unwrap();
        let id = "synthetic:remote";
        let flags = json!({"id":id,"accountId":"synthetic","pinned":true,"snoozedUntil":1800000000000_u64,"handled":{"at":1700000000000_u64,"by":"you"}});
        store
            .put_record(&db, "workspaceMailState", id, &flags)
            .unwrap();
        store.save_sent_evidence(&account, 50, Some((vec![Incoming {
            mail: json!({"id":id,"accountId":"synthetic","remoteId":"remote","date":1700000000000_u64}),
            attachments: vec![],
        }], false))).unwrap();
        let sent = get(&store.cipher, &db, "mail", id).unwrap().unwrap();
        for field in ["pinned", "snoozedUntil", "handled"] {
            assert_eq!(sent[field], flags[field], "{field}");
        }
        assert!(
            get(&store.cipher, &db, "workspaceMailState", id)
                .unwrap()
                .is_none()
        );
        let cached = store.cached_provider_mail(&account).unwrap();
        store
            .save_provider_batch(&account, vec![("remote".into(), true, None)], &cached)
            .unwrap();
        let inbox = get(&store.cipher, &db, "mail", id).unwrap().unwrap();
        for field in ["pinned", "snoozedUntil", "handled"] {
            assert_eq!(inbox[field], flags[field], "{field}");
        }
    }

    #[test]
    fn provider_regression_teach_rule_excludes_classification_but_not_fresh_mail() {
        use crate::providers::Incoming;
        let profile = tempfile::tempdir().unwrap();
        let account = json!({"id":"synthetic","provider":"gmail"});
        let store = Store::synthetic_provider_store(profile.path(), &account);
        let db = store.open_writer().unwrap();
        store
            .put_record(
                &db,
                "rule",
                "teach",
                &json!({
                    "id":"teach","accountId":"synthetic","sender":"sender@example.test",
                    "category":"important","relevance":2,"instruction":"Teach rule"
                }),
            )
            .unwrap();
        let id = "synthetic:remote";
        let fresh = store.save_provider_batch(&account, vec![("remote".into(), true, Some(Incoming {
            mail: json!({"id":id,"accountId":"synthetic","remoteId":"remote","address":"sender@example.test","subject":"Synthetic"}),
            attachments: vec![],
        }))], &Default::default()).unwrap();
        assert_eq!(fresh, [id]);
        let saved = get(&store.cipher, &db, "mail", id).unwrap().unwrap();
        assert_eq!(saved["reason"], "Teach rule");
        assert_eq!(saved["unread"], true);
        assert!(store.decision_mail(&account, id).unwrap().is_none());
        assert_eq!(store.unread_arrival_ids(&account, &fresh).unwrap(), [id]);

        use crate::agent_provider::Step;
        for (kind, record) in [
            ("agent", json!({"accountIds":["synthetic"]})),
            ("agentProvider", json!({"revision":"synthetic"})),
            (
                "agentAutomation",
                json!({"enabled":true,"instruction":"","scope":"important"}),
            ),
        ] {
            store.put_record(&db, kind, "assistant", &record).unwrap();
        }
        assert!(matches!(
            store
                .automation_step("assistant", id, false, "2026-01-01")
                .unwrap(),
            Step::Prepare(..)
        ));
        let handled_id = "synthetic:handled";
        store
            .put_record(
                &db,
                "workspaceMailState",
                handled_id,
                &json!({"accountId":"synthetic","handled":{"by":"you","at":1700000000000_u64}}),
            )
            .unwrap();
        let fresh = store.save_provider_batch(&account, vec![("handled".into(), true, Some(Incoming {
            mail: json!({"id":handled_id,"accountId":"synthetic","remoteId":"handled","address":"sender@example.test","subject":"Synthetic"}),
            attachments: vec![],
        }))], &Default::default()).unwrap();
        assert_eq!(fresh, [handled_id]);
        let saved = get(&store.cipher, &db, "mail", handled_id)
            .unwrap()
            .unwrap();
        assert_eq!(saved["reason"], "Teach rule");
        assert_eq!(saved["handled"]["by"], "you");
        assert!(
            store
                .unread_arrival_ids(&account, &fresh)
                .unwrap()
                .is_empty()
        );
        assert!(
            store
                .arrival_notifications(&account, &fresh)
                .unwrap()
                .is_empty()
        );
    }

    #[test]
    fn unread_arrival_ids_do_not_carry_cached_content() {
        let profile = tempfile::tempdir().unwrap();
        let account = json!({"id":"synthetic","provider":"gmail"});
        let store = Store::synthetic_provider_store(profile.path(), &account);
        let db = store.open_writer().unwrap();
        let body = "x".repeat(1024 * 1024);
        let ids = ["first", "second"].map(str::to_owned);
        for id in &ids {
            store
                .put_record(
                    &db,
                    "mail",
                    id,
                    &json!({
                        "id":id,"accountId":"synthetic","unread":true,"body":body
                    }),
                )
                .unwrap();
        }
        let arrivals: Vec<String> = store.unread_arrival_ids(&account, &ids).unwrap();
        assert_eq!(arrivals, ids);
        assert_eq!(
            store.arrival_notifications(&account, &ids).unwrap(),
            ids.map(|id| json!({"id":id,"sender":"","subject":"","preview":""}))
        );
    }

    #[test]
    fn provider_refresh_does_not_recreate_deleted_cached_gmail() {
        let profile = tempfile::tempdir().unwrap();
        let account = json!({"id":"synthetic","provider":"gmail"});
        let store = Store::synthetic_provider_store(profile.path(), &account);
        let cached = [("remote".into(), "synthetic:remote".into())].into();
        store
            .save_provider_batch(
                &account,
                vec![(
                    "remote".into(),
                    false,
                    Some(crate::providers::Incoming {
                        mail: json!({"labelIds":["INBOX"]}),
                        attachments: vec![],
                    }),
                )],
                &cached,
            )
            .unwrap();
        let db = store.open_writer().unwrap();
        assert!(
            get(&store.cipher, &db, "mail", "synthetic:remote")
                .unwrap()
                .is_none()
        );
    }

    #[test]
    fn gmail_inbox_sync_restores_received_direction_for_cached_sent_mail() {
        let profile = tempfile::tempdir().unwrap();
        let account = json!({"id":"synthetic","provider":"gmail"});
        let store = Store::synthetic_provider_store(profile.path(), &account);
        let db = store.open_writer().unwrap();
        let id = "synthetic:remote";
        store.put_record(&db, "mail", id, &json!({
            "id":id,"accountId":"synthetic","remoteId":"remote","direction":"sent","labelIds":["SENT"]
        })).unwrap();
        let cached = store.cached_provider_mail(&account).unwrap();
        assert_eq!(cached["remote"], id);
        store.save_provider_batch(&account, vec![("remote".into(), false, Some(crate::providers::Incoming {
            mail: json!({"id":id,"accountId":"synthetic","remoteId":"remote","direction":"received","labelIds":["SENT","INBOX"]}),
            attachments: vec![],
        }))], &cached).unwrap();
        let mail = get(&store.cipher, &db, "mail", id).unwrap().unwrap();
        assert_eq!(mail["direction"], "received");
        assert_eq!(mail["labelIds"], json!(["SENT", "INBOX"]));
    }

    struct DraftWriter {
        db: Connection,
        inserted: Option<rusqlite::Result<usize>>,
    }

    unsafe extern "C" fn insert_draft_before_accounts(
        _: c_uint,
        context: *mut c_void,
        _: *mut c_void,
        sql: *mut c_void,
    ) -> c_int {
        let writer = unsafe { &mut *context.cast::<DraftWriter>() };
        if writer.inserted.is_none()
            && unsafe { CStr::from_ptr(sql.cast()) } == c"SELECT value FROM records WHERE kind = ?"
        {
            writer.inserted = Some(writer.db.execute(
                "INSERT INTO records VALUES ('draft', 'synthetic', 'unused by bootstrap')",
                [],
            ));
        }
        0
    }

    #[test]
    fn imap_sync_keeps_restored_identity_and_archives_only_missing_mail() {
        let profile = tempfile::tempdir().unwrap();
        let db = Connection::open(profile.path().join("mail.sqlite")).unwrap();
        db.execute_batch(
            "CREATE TABLE records (kind TEXT NOT NULL, id TEXT NOT NULL, value TEXT NOT NULL,
                                    PRIMARY KEY (kind, id));",
        )
        .unwrap();
        let store = Store::open(profile.path(), &[7; 32]).unwrap();
        let account = json!({"id":"synthetic","provider":"imap"});
        store
            .put_record(&db, "account", "synthetic", &account)
            .unwrap();
        for (id, account_id, remote, direction) in [
            ("synthetic:1:1", "synthetic", "2:7", "received"),
            ("synthetic:1:2", "synthetic", "1:2", "received"),
            ("synthetic:sent", "synthetic", "sent:1:1", "sent"),
            ("synthetic:other:1", "synthetic:other", "1:1", "received"),
        ] {
            store
                .put_record(
                    &db,
                    "mail",
                    id,
                    &json!({
                        "id": id, "accountId": account_id, "direction": direction,
                        "remoteId": remote, "pinned": true, "unread": true, "archived": id == "synthetic:1:1"
                    }),
                )
                .unwrap();
        }
        let mut restored = get(&store.cipher, &db, "mail", "synthetic:1:1")
            .unwrap()
            .unwrap();
        restored["mailbox"] = json!({"path":"Archive","uidValidity":"10","uid":12});
        store
            .put_record(&db, "mail", "synthetic:1:1", &restored)
            .unwrap();
        let cached = store.cached_provider_mail(&account).unwrap();
        store
            .save_provider_batch(&account, vec![("2:7".into(), false, None)], &cached)
            .unwrap();
        store
            .finish_provider_sync(&account, &cached, |id| id == "2:7", None)
            .unwrap();
        let mail = |id| get(&store.cipher, &db, "mail", id).unwrap().unwrap();
        assert_eq!(mail("synthetic:1:1")["unread"], false);
        assert_eq!(mail("synthetic:1:1")["pinned"], true);
        assert_eq!(mail("synthetic:1:1")["archived"], false);
        assert!(mail("synthetic:1:1").get("mailbox").is_none());
        assert_eq!(mail("synthetic:1:2")["archived"], true);
        assert_eq!(mail("synthetic:sent")["archived"], false);
        assert_eq!(mail("synthetic:other:1")["archived"], false);
        assert!(
            get(&store.cipher, &db, "mail", "synthetic:2:7")
                .unwrap()
                .is_none()
        );
        let original = mail("synthetic:1:1");
        let mut replacement = account.clone();
        replacement["credentials"] = json!({"username": "replacement"});
        store
            .put_record(&db, "account", "synthetic", &replacement)
            .unwrap();
        assert!(matches!(
            store
                .save_remote_action(
                    "synthetic:1:1",
                    "unread",
                    &account,
                    &original,
                    Default::default(),
                )
                .unwrap(),
            mail_actions::Outcome::RemoteChanged
        ));
        assert_eq!(mail("synthetic:1:1")["unread"], false);
    }

    #[tokio::test]
    async fn slow_delivery_does_not_hold_other_scheduled_mail() {
        let profile = tempfile::tempdir().unwrap();
        let store = Arc::new(Store::synthetic_provider_store(
            profile.path(),
            &json!({"id":"synthetic"}),
        ));
        let now = now_millis().unwrap();
        for (id, due) in [("first", now), ("second", now + 700)] {
            store.put_record(&store.open_writer().unwrap(), "outbox", id, &json!({
                "id":id, "state":"pending", "review":false, "dueAt":due, "scheduledFor":due,
                "sourceDraftId":id, "sourceRevision":1, "accountId":"synthetic",
                "payload":{"accountId":"synthetic","to":["synthetic@example.test"],"subject":"Test","body":"Text"}
            })).unwrap();
        }
        let mut dispatch = outbox::Dispatch::default();
        dispatch.deliver = Some(Arc::new(|_| {
            Box::pin(async {
                tokio::time::sleep(std::time::Duration::from_millis(2200)).await;
                outbox::Delivery::Sent(None)
            })
        }));
        dispatch.online = Some(Arc::new(|| true));
        let worker = tokio::spawn(outbox::Dispatch::run(store.clone(), Arc::new(dispatch)));
        let result = tokio::time::timeout(std::time::Duration::from_secs(7), async {
            let db = store.open_writer().unwrap();
            loop {
                let second = get(&store.cipher, &db, "outbox", "second")
                    .unwrap()
                    .unwrap();
                assert!(
                    second["state"] != "pending" || second["review"] == false,
                    "{second}"
                );
                if second["state"] == "sent" {
                    break;
                }
                tokio::time::sleep(std::time::Duration::from_millis(25)).await;
            }
        })
        .await;
        worker.abort();
        result.unwrap();
    }

    #[tokio::test]
    async fn due_mail_retries_admission_after_background_work() {
        let profile = tempfile::tempdir().unwrap();
        let store = Arc::new(Store::synthetic_provider_store(
            profile.path(),
            &json!({"id":"synthetic"}),
        ));
        let now = now_millis().unwrap();
        let db = store.open_writer().unwrap();
        store.put_record(&db, "outbox", "due", &json!({
            "id":"due", "state":"pending", "review":false, "dueAt":now, "scheduledFor":now,
            "sourceDraftId":"due", "sourceRevision":1, "accountId":"synthetic",
            "payload":{"accountId":"synthetic","to":["synthetic@example.test"],"subject":"Test","body":"Text"}
        })).unwrap();
        let mut dispatch = outbox::Dispatch::default();
        dispatch.deliver = Some(Arc::new(|_| {
            Box::pin(async { outbox::Delivery::Sent(None) })
        }));
        dispatch.online = Some(Arc::new(|| true));
        let dispatch = Arc::new(dispatch);
        let busy = dispatch.admit().unwrap();
        let worker = tokio::spawn(outbox::Dispatch::run(store.clone(), dispatch.clone()));
        tokio::time::sleep(std::time::Duration::from_millis(750)).await;
        let pending = get(&store.cipher, &db, "outbox", "due").unwrap().unwrap();
        assert_eq!(pending["state"], "pending");
        assert_eq!(pending["review"], false);
        drop(busy);
        tokio::time::timeout(std::time::Duration::from_secs(2), async {
            loop {
                if get(&store.cipher, &db, "outbox", "due").unwrap().unwrap()["state"] == "sent" {
                    break;
                }
                tokio::time::sleep(std::time::Duration::from_millis(25)).await;
            }
        })
        .await
        .unwrap();
        worker.abort();
    }

    #[tokio::test]
    async fn offline_busy_dispatch_holds_only_due_scheduled_mail() {
        use std::sync::atomic::{AtomicBool, Ordering};
        let profile = tempfile::tempdir().unwrap();
        let store = Arc::new(Store::synthetic_provider_store(
            profile.path(),
            &json!({"id":"synthetic"}),
        ));
        let now = now_millis().unwrap();
        let db = store.open_writer().unwrap();
        for (id, due, scheduled) in [
            ("countdown", now, false),
            ("scheduled", now, true),
            ("future", now + 60000, true),
        ] {
            let mut record = json!({
                "id":id, "state":"pending", "review":false, "dueAt":due,
                "sourceDraftId":id, "sourceRevision":1, "accountId":"synthetic",
                "payload":{"accountId":"synthetic","to":["synthetic@example.test"],"subject":"Test","body":"Text"}
            });
            if scheduled {
                record["scheduledFor"] = due.into();
            }
            store.put_record(&db, "outbox", id, &record).unwrap();
        }
        let online = Arc::new(AtomicBool::new(false));
        let mut dispatch = outbox::Dispatch::default();
        dispatch.deliver = Some(Arc::new(|_| {
            Box::pin(async { outbox::Delivery::Sent(None) })
        }));
        let state = online.clone();
        dispatch.online = Some(Arc::new(move || state.load(Ordering::Relaxed)));
        let dispatch = Arc::new(dispatch);
        let busy = dispatch.admit().unwrap();
        let worker = tokio::spawn(outbox::Dispatch::run(store.clone(), dispatch.clone()));
        tokio::time::sleep(std::time::Duration::from_millis(750)).await;
        let record = |id| get(&store.cipher, &db, "outbox", id).unwrap().unwrap();
        assert_eq!(record("scheduled")["review"], true);
        assert_eq!(record("countdown")["review"], false);
        assert_eq!(record("future")["review"], false);
        online.store(true, Ordering::Relaxed);
        drop(busy);
        tokio::time::timeout(std::time::Duration::from_secs(2), async {
            while record("countdown")["state"] != "sent" {
                tokio::time::sleep(std::time::Duration::from_millis(25)).await;
            }
        })
        .await
        .unwrap();
        assert_eq!(record("scheduled")["state"], "pending");
        assert_eq!(record("scheduled")["review"], true);
        worker.abort();
    }

    #[tokio::test]
    async fn desktop_shutdown_waits_for_an_active_dispatch_and_blocks_new_work() {
        let profile = tempfile::tempdir().unwrap();
        let store = Arc::new(Store::synthetic_provider_store(
            profile.path(),
            &json!({"id":"synthetic","email":"own@example.test"}),
        ));
        let dispatch = crate::outbox::Dispatch::default();
        let active = dispatch.admit().unwrap();
        let drain = dispatch.shutdown_drain(store);
        tokio::pin!(drain);
        assert!(
            tokio::time::timeout(std::time::Duration::from_millis(20), &mut drain)
                .await
                .is_err(),
            "shutdown finished while a send was active"
        );
        assert!(matches!(dispatch.admit(), Err(crate::outbox::PAUSED)));
        drop(active);
        tokio::time::timeout(std::time::Duration::from_secs(2), drain)
            .await
            .unwrap();
        assert!(matches!(dispatch.admit(), Err(crate::outbox::PAUSED)));
    }

    #[test]
    fn outbox_claim_and_receipt_survive_restart_without_retrying() {
        let profile = tempfile::tempdir().unwrap();
        let db = Connection::open(profile.path().join("mail.sqlite")).unwrap();
        db.execute_batch(
            "PRAGMA journal_mode = WAL;
             CREATE TABLE records (kind TEXT NOT NULL, id TEXT NOT NULL, value TEXT NOT NULL,
                                   PRIMARY KEY (kind, id));",
        )
        .unwrap();
        let key = [7; 32];
        let store = Store::open(profile.path(), &key).unwrap();
        store
            .put_record(
                &db,
                "account",
                "synthetic",
                &json!({"id":"synthetic","email":"own@example.test"}),
            )
            .unwrap();
        for (entry, draft) in [
            ("warned", "a"),
            ("interrupted", "b"),
            ("rejected", "c"),
            ("ambiguous", "d"),
        ] {
            let payload = json!({"accountId":"synthetic","to":[format!("{entry}@example.test"),"own@example.test"],"subject":"Test","body":"Synthetic fixture"});
            let record = json!({"id":entry,"sourceDraftId":draft,"sourceRevision":1,"accountId":"synthetic","state":"pending","payload":payload});
            store.put_record(&db, "outbox", entry, &record).unwrap();
            store
                .put_record(
                    &db,
                    "draft",
                    draft,
                    &json!({"id":draft,"accountId":"synthetic","revision":1,"sendUnknown":false}),
                )
                .unwrap();
            assert_eq!(
                {
                    assert_eq!(
                        store.begin_submission(entry, None, || false).unwrap(),
                        Err(outbox::PAUSED)
                    );
                    store
                        .begin_submission(entry, None, || true)
                        .unwrap()
                        .unwrap()
                },
                payload
            );
            assert!(
                store
                    .begin_submission(entry, None, || true)
                    .unwrap()
                    .is_err()
            );
            assert_eq!(
                get(&store.cipher, &db, "draft", draft).unwrap().unwrap()["sendUnknown"],
                true
            );
        }
        store
            .finish_submission(
                "warned",
                outbox::Delivery::Sent(Some("Sent copy failed; do not resend.".into())),
            )
            .unwrap();
        store
            .finish_submission("rejected", outbox::Delivery::Rejected)
            .unwrap();
        store
            .finish_submission("ambiguous", outbox::Delivery::Unknown)
            .unwrap();
        drop(store);
        let store = Store::open(profile.path(), &key).unwrap();
        store.hold_outbox(true).unwrap();
        let contacts = store.contacts().unwrap();
        assert_eq!(contacts.recent.len(), 1);
        assert_eq!(contacts.recent[0]["email"], "warned@example.test");
        for (entry, state) in [
            ("warned", "sent"),
            ("interrupted", "unknown"),
            ("rejected", "failed"),
            ("ambiguous", "unknown"),
        ] {
            let saved = get(&store.cipher, &db, "outbox", entry).unwrap().unwrap();
            assert_eq!(saved["state"], state);
            assert_eq!(saved["review"], true);
            assert!(
                store
                    .begin_submission(entry, None, || true)
                    .unwrap()
                    .is_err()
            );
        }
        assert!(get(&store.cipher, &db, "draft", "a").unwrap().is_none());
        assert!(get(&store.cipher, &db, "draft", "b").unwrap().is_some());
    }

    #[test]
    fn settings_writer_leaves_both_read_connections_read_only() {
        let profile = tempfile::tempdir().unwrap();
        let db = Connection::open(profile.path().join("mail.sqlite")).unwrap();
        db.execute_batch(
            "PRAGMA journal_mode = WAL;
             CREATE TABLE records (kind TEXT NOT NULL, id TEXT NOT NULL, value TEXT NOT NULL,
                                   PRIMARY KEY (kind, id));",
        )
        .unwrap();
        let store = Store::open(profile.path(), &[7; 32]).unwrap();
        let insert = "INSERT INTO records VALUES ('draft', 'synthetic', 'unused by bootstrap')";
        for reader in [&store.reader().unwrap().db, &*store.mailbox.lock().unwrap()] {
            let error = reader.execute(insert, []).unwrap_err();
            assert_eq!(
                error.sqlite_error_code(),
                Some(rusqlite::ErrorCode::ReadOnly)
            );
        }
        let before = store.bootstrap().unwrap();
        db.execute(insert, []).unwrap();
        let settings = json!({"enabled": true, "tabs": ["social"]});
        store.save_inbox_autopilot(&settings).unwrap();
        assert_eq!(store.inbox_autopilot().unwrap(), settings);
        let after = store.bootstrap().unwrap();
        assert_eq!(after.draft_count, 1);
        assert_ne!(after.draft_token, before.draft_token);
    }

    #[test]
    fn bootstrap_draft_token_and_count_share_a_snapshot() {
        let profile = tempfile::tempdir().unwrap();
        let db = Connection::open(profile.path().join("mail.sqlite")).unwrap();
        db.execute_batch(
            "PRAGMA journal_mode = WAL;
             CREATE TABLE records (kind TEXT NOT NULL, id TEXT NOT NULL, value TEXT NOT NULL,
                                   PRIMARY KEY (kind, id));",
        )
        .unwrap();
        let store = Store::open(profile.path(), &[7; 32]).unwrap();
        let before = store.bootstrap().unwrap();
        assert_eq!(before.draft_count, 0);
        let mut writer = DraftWriter { db, inserted: None };
        let reader_db = unsafe { store.state.lock().unwrap().db.handle() };
        // The reader stays alive and the callback is removed before its context goes out of scope.
        let result = unsafe {
            assert_eq!(
                ffi::sqlite3_trace_v2(
                    reader_db,
                    ffi::SQLITE_TRACE_STMT as c_uint,
                    Some(insert_draft_before_accounts),
                    ptr::from_mut(&mut writer).cast(),
                ),
                ffi::SQLITE_OK
            );
            let result = store.bootstrap();
            ffi::sqlite3_trace_v2(reader_db, 0, None, ptr::null_mut());
            result
        };
        assert_eq!(writer.inserted.unwrap().unwrap(), 1);
        let concurrent = result.unwrap();
        assert_eq!(concurrent.draft_count, 0, "the read snapshot moved");
        assert_eq!(concurrent.draft_token, before.draft_token);

        let after = store.bootstrap().unwrap();
        assert_eq!(after.draft_count, 1);
        assert_ne!(after.draft_token, before.draft_token);
        assert_eq!(store.bootstrap().unwrap().draft_token, after.draft_token);
    }

    #[test]
    fn mail_state_persists_mail_summary_cache_and_prewarms() {
        let profile = tempfile::tempdir().unwrap();
        let account = json!({"id":"synthetic","provider":"gmail","name":"Acme","email":"me@acme.example"});
        let store = Store::synthetic_provider_store(profile.path(), &account);
        let mut db = store.open_writer().unwrap();
        let tx = db.transaction().unwrap();
        store
            .put_record(
                &tx,
                "mail",
                "synthetic:msg-1",
                &json!({
                    "id": "synthetic:msg-1",
                    "accountId": "synthetic",
                    "remoteId": "r-1",
                    "sender": "Alice",
                    "address": "alice@partner.example",
                    "to": ["me@acme.example"],
                    "subject": "Initial subject",
                    "preview": "Initial preview",
                    "body": "<p>Initial body</p>",
                    "html": "<p>Initial body</p>",
                    "date": 1700000000000i64,
                    "unread": true,
                    "pinned": false,
                    "labelIds": ["INBOX"],
                    "category": "primary",
                    "relevance": 4,
                    "archived": false,
                    "direction": "received"
                }),
            )
            .unwrap();
        tx.commit().unwrap();
        drop(db);

        // Before cold read, no mailSummary record exists on disk.
        let count_summaries = |store: &Store| -> i64 {
            store
                .reader()
                .unwrap()
                .db
                .query_row(
                    "SELECT COUNT(*) FROM records WHERE kind = 'mailSummary'",
                    [],
                    |row| row.get(0),
                )
                .unwrap()
        };
        assert_eq!(count_summaries(&store), 0);

        // First cold read backfills mailSummary on disk.
        let first = store.mail_state(None).unwrap();
        assert!(first.messages.as_deref().unwrap().contains("Initial subject"));
        assert_eq!(count_summaries(&store), 1);

        // Reopening and prewarming leaves reader.messages populated at current data_version.
        let reopened = Store::open(profile.path(), &[7; 32]).unwrap();
        reopened.prewarm();
        assert!(reopened.reader().unwrap().messages.is_some());

        // Mutating the mail record invalidates its cached summary via sourceDigest.
        let mut db = reopened.open_writer().unwrap();
        let tx = db.transaction().unwrap();
        reopened
            .put_record(
                &tx,
                "mail",
                "synthetic:msg-1",
                &json!({
                    "id": "synthetic:msg-1",
                    "accountId": "synthetic",
                    "remoteId": "r-1",
                    "sender": "Alice",
                    "address": "alice@partner.example",
                    "to": ["me@acme.example"],
                    "subject": "Updated subject",
                    "preview": "Updated preview",
                    "body": "<p>Updated body</p>",
                    "html": "<p>Updated body</p>",
                    "date": 1700000000000i64,
                    "unread": false,
                    "pinned": false,
                    "labelIds": ["INBOX"],
                    "category": "primary",
                    "relevance": 4,
                    "archived": false,
                    "direction": "received"
                }),
            )
            .unwrap();
        tx.commit().unwrap();
        drop(db);

        let updated = reopened.mail_state(None).unwrap();
        assert!(
            updated
                .messages
                .as_deref()
                .unwrap()
                .contains("Updated subject")
        );
        assert_eq!(count_summaries(&reopened), 1);

        // Deleting the source mail record must prevent a stale backfill from recreating mailSummary.
        let mut db = reopened.open_writer().unwrap();
        let tx = db.transaction().unwrap();
        remove_record(&tx, "mail", "synthetic:msg-1").unwrap();
        remove_record(&tx, "mailSummary", "synthetic:msg-1").unwrap();
        tx.commit().unwrap();
        drop(db);

        reopened
            .persist_mail_summaries(&[(
                "synthetic:msg-1".to_owned(),
                "stale-header:42".to_owned(),
                json!({"version": 4, "summary": {"id": "synthetic:msg-1"}}),
            )])
            .unwrap();
        assert_eq!(count_summaries(&reopened), 0);
    }

}
