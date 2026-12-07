use aes_gcm::aead::{AeadInPlace, KeyInit};
use aes_gcm::{Aes256Gcm, Nonce, Tag};
use anyhow::{Context, Result, anyhow, ensure};
use base64::Engine;
use base64::engine::general_purpose::{STANDARD, STANDARD_NO_PAD, URL_SAFE, URL_SAFE_NO_PAD};
use rusqlite::{Connection, OpenFlags, OptionalExtension, params};
use serde_json::{Value, json};
use std::{env, fs, path::Path, sync::Mutex};
use uuid::Uuid;
use zeroize::Zeroizing;

use crate::wire_json;

pub struct Store {
    cipher: Aes256Gcm,
    state: Mutex<Reader>,
}

struct Reader {
    db: Connection,
    data_version: i64,
    draft_token: Uuid,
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
        let db = Connection::open_with_flags(
            directory.join("mail.sqlite"),
            OpenFlags::SQLITE_OPEN_READ_ONLY,
        )
        .map_err(|_| anyhow!("The existing mail store could not be opened read-only"))?;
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
            state: Mutex::new(Reader {
                db,
                data_version,
                draft_token: Uuid::new_v4(),
            }),
        })
    }

    pub fn bootstrap(&self) -> Result<Bootstrap> {
        let mut reader = self
            .state
            .lock()
            .map_err(|_| anyhow!("The mail store reader is unavailable"))?;
        let Reader {
            db,
            data_version: previous,
            draft_token,
        } = &mut *reader;
        let db = db.transaction()?;
        let draft_count = db.query_row(
            "SELECT count(*) FROM records WHERE kind = 'draft'",
            [],
            |row| row.get(0),
        )?;
        let current = data_version(&db)?;
        let token = if current == *previous {
            *draft_token
        } else {
            Uuid::new_v4()
        };
        let mut accounts = all(&self.cipher, &db, "account")?;
        for account in &mut accounts {
            let account = account.as_object_mut().context("Invalid account record")?;
            account.shift_remove("credentials");
            account.shift_remove("syncStatus");
        }
        let last_sync = first(&self.cipher, &db, "meta")?
            .and_then(|value| value.get("lastSync").cloned())
            .filter(|value| match value {
                Value::Null | Value::Bool(false) => false,
                Value::String(text) => !text.is_empty(),
                Value::Number(number) => number.as_f64() != Some(0.0),
                _ => true,
            })
            .unwrap_or(Value::Null);
        let result = Bootstrap {
            accounts,
            labels: all(&self.cipher, &db, "label")?,
            rules: all(&self.cipher, &db, "rule")?,
            compose: first(&self.cipher, &db, "compose")?,
            privacy: get(&self.cipher, &db, "privacyWords", "words")?,
            autopilot: first(&self.cipher, &db, "inboxAutopilot")?,
            config: get(&self.cipher, &db, "config", "connection")?.unwrap_or_else(|| json!({})),
            draft_count,
            draft_token: token,
            last_sync,
        };
        db.commit()?;
        *previous = current;
        *draft_token = token;
        Ok(result)
    }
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
