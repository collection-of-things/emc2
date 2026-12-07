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

use crate::{drafts, mail_actions, mail_summary, outbox, wire_json};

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
    pub rules: Vec<Value>,
    pub compose: Option<Value>,
    pub privacy: Option<Value>,
    pub autopilot: Option<Value>,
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
        Self::open(directory, &key)
    }

    fn open(directory: &Path, key: &[u8]) -> Result<Self> {
        let cipher = Aes256Gcm::new_from_slice(key)
            .map_err(|_| anyhow!("The existing mail store key is invalid"))?;
        let path = directory.join("mail.sqlite");
        let open = || {
            Connection::open_with_flags(&path, OpenFlags::SQLITE_OPEN_READ_ONLY)
                .map_err(|_| anyhow!("The existing mail store could not be opened read-only"))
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
        Ok(self.read(None, None)?.status)
    }

    pub fn provider_accounts(&self) -> Result<Vec<Value>> {
        all(&self.cipher, &self.reader()?.db, "account")
    }

    pub fn provider_config(&self) -> Result<Value> {
        Ok(get(&self.cipher, &self.reader()?.db, "config", "connection")?.unwrap_or_default())
    }

    pub fn provider_account(&self, id: &str) -> Result<Option<Value>> {
        get(&self.cipher, &self.reader()?.db, "account", id)
    }

    pub fn connect_gmail(
        &self,
        target: Option<&str>,
        email: &str,
        refresh: Option<&str>,
        scope: &str,
        calendar: bool,
    ) -> Result<Result<(), &'static str>> {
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
        Ok(Ok(()))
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
                let size = file["size"].as_u64().context("Invalid attachment size")? as usize;
                ensure!(size <= 25 * 1024 * 1024, "Attachment exceeds its limit");
                let mut bytes = Vec::with_capacity(size);
                let mut statement = db.prepare_cached(
                    "SELECT seq, value FROM attachment_chunks WHERE id = ? ORDER BY seq",
                )?;
                let mut rows = statement.query([id])?;
                let mut seq = 0;
                while let Some(row) = rows.next()? {
                    ensure!(
                        row.get::<_, i64>(0)? == seq && seq < 401,
                        "Attachment chunks changed"
                    );
                    let encoded = decrypt(&self.cipher, row.get_ref(1)?.as_str()?)?;
                    let chunk = STANDARD
                        .decode(encoded.as_str().context("Attachment bytes unavailable")?)?;
                    ensure!(
                        chunk.len() <= 65536 && bytes.len() + chunk.len() <= size,
                        "Invalid attachment chunk"
                    );
                    bytes.extend(chunk);
                    seq += 1;
                }
                ensure!(bytes.len() == size, "Incomplete attachment");
                file["content"] = STANDARD.encode(bytes).into();
            }
        }
        db.commit()?;
        Ok((account, result))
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
                && (mail["direction"] != "sent" || account["provider"] == "gmail")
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
    ) -> Result<()> {
        let account_id = crate::providers::string(&account["id"])?;
        let mut writer = self.open_writer()?;
        let db = writer.transaction_with_behavior(TransactionBehavior::Immediate)?;
        ensure!(
            get(&self.cipher, &db, "account", &account_id)?
                .is_some_and(|current| crate::providers::same_account(&current, account)),
            "Account changed"
        );
        let rules = all(&self.cipher, &db, "rule")?;
        for (remote, unread, incoming) in batch {
            let id = cached
                .get(&remote)
                .cloned()
                .unwrap_or_else(|| format!("{account_id}:{remote}"));
            let previous = get(&self.cipher, &db, "mail", &id)?;
            if previous.is_none() && cached.contains_key(&remote) {
                continue;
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
                    if let Some(metadata) = metadata {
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
                    mail_summary::sort_incoming(&mut mail, &rules);
                    mail["snoozedUntil"] = Value::Null;
                    if let Some(flags) = get(&self.cipher, &db, "workspaceMailState", &id)?
                        .filter(|flags| flags["accountId"] == account["id"])
                    {
                        for field in ["pinned", "handled", "snoozedUntil"] {
                            if let Some(value) = flags.get(field) {
                                mail[field] = value.clone();
                            }
                        }
                        remove_record(&db, "workspaceMailState", &id)?;
                    }
                    mail
                }
                (None, None) => anyhow::bail!("Cached mail changed"),
            };
            mail["unread"] = unread.into();
            mail["archived"] = false.into();
            if account["provider"] == "gmail" && mail["direction"] == "sent" {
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
        writer.pragma_update(None, "synchronous", "FULL")?;
        Ok(writer)
    }

    pub fn prepare_remote_action(
        &self,
        id: &str,
        action: &str,
    ) -> Result<mail_actions::RemoteWork> {
        use mail_actions::{Outcome, RemoteWork};
        let mut reader = self.reader()?;
        let db = reader.db.transaction()?;
        let Some(mail) = get(&self.cipher, &db, "mail", id)? else {
            return Ok(RemoteWork::Already(Outcome::Missing));
        };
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
        use mail_actions::{Action, Outcome};

        let mut writer = self.open_writer()?;
        let db = writer.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let Some(mut mail) = get(&self.cipher, &db, "mail", id)? else {
            return Ok(Outcome::Missing);
        };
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

    pub fn begin_submission(&self, id: &str, scheduled: Option<bool>) -> Result<outbox::Outcome> {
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
        Ok(())
    }

    pub fn hold_outbox(&self, recover: bool) -> Result<()> {
        {
            let reader = self.reader()?;
            if !all(&self.cipher, &reader.db, "outbox")?
                .iter()
                .any(|entry| {
                    entry["state"] == "pending" || (recover && entry["state"] == "submitting")
                })
            {
                return Ok(());
            }
        }
        let mut writer = self.open_writer()?;
        let db = writer.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let now = now_millis()?;
        for mut entry in all(&self.cipher, &db, "outbox")? {
            match entry["state"].as_str() {
                Some("pending") => {}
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
        Ok(())
    }

    fn put_record(&self, db: &Connection, kind: &str, id: &str, value: &Value) -> Result<()> {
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
        let mut mailbox = self
            .mailbox
            .lock()
            .map_err(|_| anyhow!("The mailbox reader is unavailable"))?;
        self.read(Some(&mut mailbox), cursor)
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
    ) -> Result<MailState> {
        for _ in 0..2 {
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
                return Ok(MailState {
                    status,
                    cursor: cursor_value,
                    messages: None,
                });
            }
            drop(reader);
            let messages = if let Some(mailbox) = mailbox.as_deref_mut().filter(|_| !delta) {
                Some(match cached {
                    Some(messages) => messages,
                    None => {
                        let snapshot = mailbox.transaction()?;
                        let messages = self.read_messages(
                            &snapshot,
                            &status.rules,
                            rules_digest.as_deref().expect("cold rules digest"),
                        )?;
                        snapshot.commit()?;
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
                return Ok(MailState {
                    status,
                    cursor: cursor_value,
                    messages,
                });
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
            rules,
            compose: first(&self.cipher, db, "compose")?,
            privacy: get(&self.cipher, db, "privacyWords", "words")?,
            autopilot: first(&self.cipher, db, "inboxAutopilot")?,
            config: get(&self.cipher, db, "config", "connection")?.unwrap_or_else(|| json!({})),
            draft_count,
            draft_token,
            last_sync,
        })
    }

    fn read_messages(
        &self,
        db: &Connection,
        rules: &[Value],
        rules_digest: &str,
    ) -> Result<Arc<str>> {
        let mut statement = db.prepare_cached(
            "SELECT m.id, m.value, s.value FROM records m LEFT JOIN records s
             ON s.kind = 'mailSummary' AND s.id = m.id WHERE m.kind = 'mail' ORDER BY m.id",
        )?;
        let mut rows = statement.query([])?;
        let mut messages = String::from("[");
        while let Some(row) = rows.next()? {
            let id = row.get_ref(0)?.as_str()?;
            let source = row.get_ref(1)?.as_str()?;
            let summary = row
                .get_ref(2)?
                .as_str_or_null()?
                .filter(|summary| !summary.is_empty())
                .map(|summary| decrypt(&self.cipher, summary))
                .transpose()?;
            let trusted = summary.as_ref().filter(|entry| {
                entry["version"].as_f64() == Some(1.0)
                    && entry["rulesDigest"] == rules_digest
                    && entry["summary"]["id"] == wire_json::literal(id)
                    && entry["sourceDigest"] == digest(source.as_bytes())
            });
            let fallback;
            let projected = if let Some(trusted) = trusted {
                &trusted["summary"]
            } else {
                let plaintext = authenticate(&self.cipher, source)?;
                let mail = wire_json::decode(&plaintext)?;
                fallback = mail_summary::project(&mail, rules, digest(&plaintext));
                &fallback
            };
            if messages.len() > 1 {
                messages.push(',');
            }
            messages.push_str(&wire_json::encode(projected));
        }
        messages.push(']');
        Ok(messages.into())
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
    use rusqlite::ffi;
    use std::{
        ffi::{CStr, c_int, c_uint, c_void},
        ptr,
    };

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
        for (entry, draft) in [
            ("warned", "a"),
            ("interrupted", "b"),
            ("rejected", "c"),
            ("ambiguous", "d"),
        ] {
            let payload = json!({"accountId":"synthetic","to":["synthetic@example.test"],"subject":"Test","body":"Synthetic fixture"});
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
                store.begin_submission(entry, None).unwrap().unwrap(),
                payload
            );
            assert!(store.begin_submission(entry, None).unwrap().is_err());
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
        for (entry, state) in [
            ("warned", "sent"),
            ("interrupted", "unknown"),
            ("rejected", "failed"),
            ("ambiguous", "unknown"),
        ] {
            let saved = get(&store.cipher, &db, "outbox", entry).unwrap().unwrap();
            assert_eq!(saved["state"], state);
            assert_eq!(saved["review"], true);
            assert!(store.begin_submission(entry, None).unwrap().is_err());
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
}
