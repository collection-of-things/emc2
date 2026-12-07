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
};
use uuid::Uuid;
use zeroize::Zeroizing;

use crate::{drafts, mail_summary, wire_json};

pub struct Store {
    cipher: Aes256Gcm,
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
        Ok(Self {
            cipher,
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

    pub fn save_inbox_autopilot(&self, value: &Value) -> Result<()> {
        let ciphertext = encrypt(&self.cipher, value)?;
        let mut reader = self.reader()?;
        let mut writer =
            Connection::open_with_flags(&self.path, OpenFlags::SQLITE_OPEN_READ_WRITE)?;
        writer.pragma_update(None, "synchronous", "FULL")?;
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
