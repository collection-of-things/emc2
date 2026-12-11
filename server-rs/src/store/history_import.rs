use std::collections::HashSet;

use anyhow::{Context, Result};
use rusqlite::TransactionBehavior;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

use crate::mail_summary;
use crate::providers::{Incoming, string};
use crate::store::{Store, all, get, remove_record};
use crate::wire_json;

fn now_ms() -> i64 {
    jiff::Timestamp::now().as_millisecond()
}

pub const HISTORY_FOLDERS: [&str; 2] = ["sent", "archive"];

pub struct HistoryPage {
    pub messages: Vec<Incoming>,
    pub examined: u64,
    pub skipped_oversized: u64,
    pub next: Option<Value>,
}

pub fn history_import_unsupported(provider: &str) -> Option<&'static str> {
    if provider == "microsoft" {
        Some("History import isn\u{2019}t available for Outlook and Microsoft 365 accounts.")
    } else {
        None
    }
}

pub fn history_folder_label(folder: &str, provider: &str) -> &'static str {
    if folder == "sent" {
        "Sent"
    } else if provider == "gmail-imap" {
        "All Mail"
    } else {
        "Archive"
    }
}

pub fn history_key(account_id: &str, folder: &str) -> String {
    format!("{account_id}:{folder}")
}

pub fn connection_hash(account: &Value) -> String {
    let provider = account["provider"].as_str().unwrap_or("");
    let email = account["email"].as_str().unwrap_or("");
    let mut entries: Vec<(&str, &Value)> = account["credentials"]
        .as_object()
        .map(|obj| obj.iter().map(|(k, v)| (k.as_str(), v)).collect())
        .unwrap_or_default();
    entries.sort_by(|(a, _), (b, _)| a.cmp(b));
    let payload = json!([
        provider,
        email,
        entries
            .into_iter()
            .map(|(k, v)| json!([k, v]))
            .collect::<Vec<_>>()
    ]);
    let mut hasher = Sha256::new();
    hasher.update(payload.to_string().as_bytes());
    hex::encode(hasher.finalize())
}

fn initial_progress(account: &Value, folder: &str) -> Value {
    let provider = account["provider"].as_str().unwrap_or("");
    let account_id = account["id"].as_str().unwrap_or("");
    let explanation = history_import_unsupported(provider);
    let mut obj = serde_json::Map::new();
    obj.insert("accountId".into(), wire_json::literal(account_id).into());
    obj.insert("folder".into(), folder.into());
    obj.insert("label".into(), history_folder_label(folder, provider).into());
    obj.insert(
        "status".into(),
        if explanation.is_some() {
            "unavailable"
        } else {
            "idle"
        }
        .into(),
    );
    obj.insert("examined".into(), 0.into());
    obj.insert("imported".into(), 0.into());
    if let Some(reason) = explanation {
        obj.insert("explanation".into(), reason.into());
    }
    Value::Object(obj)
}

pub fn public_progress(checkpoint: &Value) -> Value {
    let Some(obj) = checkpoint.as_object() else {
        return checkpoint.clone();
    };
    let mut out = serde_json::Map::new();
    for (k, v) in obj {
        if k == "connection" || k == "cursor" {
            continue;
        }
        out.insert(k.clone(), v.clone());
    }
    Value::Object(out)
}

impl Store {
    pub fn history_import_status(&self, account_id: &str) -> Result<Option<Vec<Value>>> {
        let db = self.mailbox.lock().unwrap();
        let Some(account) = get(&self.cipher, &db, "account", account_id)? else {
            return Ok(None);
        };
        let provider = account["provider"].as_str().unwrap_or("");
        let conn = connection_hash(&account);
        let mut folders = Vec::with_capacity(HISTORY_FOLDERS.len());
        for folder in HISTORY_FOLDERS {
            if history_import_unsupported(provider).is_some() {
                folders.push(initial_progress(&account, folder));
                continue;
            }
            let key = history_key(account_id, folder);
            let stored = get(&self.cipher, &db, "historyImport", &key)?;
            if let Some(cp) = stored
                && cp["connection"].as_str() == Some(conn.as_str())
            {
                folders.push(public_progress(&cp));
            } else {
                folders.push(initial_progress(&account, folder));
            }
        }
        Ok(Some(folders))
    }

    pub fn history_import_act(
        &self,
        account_id: &str,
        folder: &str,
        action: &str,
    ) -> Result<Option<(Value, bool)>> {
        let mut writer = self.open_writer()?;
        let tx = writer.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let Some(account) = get(&self.cipher, &tx, "account", account_id)? else {
            return Ok(None);
        };
        let provider = account["provider"].as_str().unwrap_or("");
        if history_import_unsupported(provider).is_some() {
            return Ok(Some((initial_progress(&account, folder), false)));
        }
        let key = history_key(account_id, folder);
        let conn = connection_hash(&account);
        let current = get(&self.cipher, &tx, "historyImport", &key)?
            .filter(|cp| cp["connection"].as_str() == Some(conn.as_str()));

        if action == "stop" {
            let Some(mut cp) = current else {
                return Ok(Some((initial_progress(&account, folder), false)));
            };
            if cp["status"].as_str() != Some("running") {
                return Ok(Some((public_progress(&cp), false)));
            }
            let prev = cp["updatedAt"].as_i64().unwrap_or(0);
            cp["status"] = "stopped".into();
            cp["updatedAt"] = now_ms().max(prev + 1).into();
            self.put_record(&tx, "historyImport", &key, &cp)?;
            tx.commit()?;
            return Ok(Some((public_progress(&cp), false)));
        }

        if let Some(ref cp) = current
            && cp["status"].as_str() == Some("running")
        {
            return Ok(Some((public_progress(cp), true)));
        }

        if action == "resume" {
            let Some(ref cp) = current else {
                return Ok(Some((initial_progress(&account, folder), false)));
            };
            if matches!(cp["status"].as_str(), Some("complete" | "unavailable")) {
                return Ok(Some((public_progress(cp), false)));
            }
        }

        let mut running = if action == "resume" {
            current.unwrap_or_else(|| initial_progress(&account, folder))
        } else {
            initial_progress(&account, folder)
        };
        let obj = running.as_object_mut().context("Invalid history checkpoint")?;
        let prev = obj
            .get("updatedAt")
            .and_then(Value::as_i64)
            .unwrap_or(0);
        obj.insert("connection".into(), conn.into());
        obj.insert("status".into(), "running".into());
        obj.insert("updatedAt".into(), now_ms().max(prev + 1).into());
        obj.shift_remove("explanation");
        self.put_record(&tx, "historyImport", &key, &running)?;
        tx.commit()?;
        Ok(Some((public_progress(&running), true)))
    }

    pub fn history_import_checkpoint(&self, key: &str) -> Result<Option<(Value, Value)>> {
        let db = self.mailbox.lock().unwrap();
        let Some(cp) = get(&self.cipher, &db, "historyImport", key)? else {
            return Ok(None);
        };
        if cp["status"].as_str() != Some("running") {
            return Ok(None);
        }
        let account_id = cp["accountId"].as_str().unwrap_or("");
        let Some(account) = get(&self.cipher, &db, "account", account_id)? else {
            return Ok(None);
        };
        if cp["connection"].as_str() != Some(connection_hash(&account).as_str()) {
            return Ok(None);
        }
        Ok(Some((cp, account)))
    }

    pub fn history_import_known_identities(
        &self,
        account_id: &str,
        folder: &str,
    ) -> Result<(HashSet<String>, HashSet<String>)> {
        let db = self.mailbox.lock().unwrap();
        let sent_only = folder == "sent";
        let mut ids = HashSet::new();
        let mut message_ids = HashSet::new();
        for mail in all(&self.cipher, &db, "mail")? {
            if mail["accountId"].as_str() != Some(account_id) {
                continue;
            }
            if sent_only && mail["direction"].as_str() != Some("sent") {
                continue;
            }
            if let Some(id) = mail["id"].as_str() {
                ids.insert(id.to_owned());
            }
            if let Some(mid) = mail["messageId"].as_str().filter(|s| !s.is_empty()) {
                message_ids.insert(mid.to_owned());
            }
        }
        Ok((ids, message_ids))
    }

    pub fn apply_history_import_page(
        &self,
        key: &str,
        expected_connection: &str,
        expected_updated_at: Option<i64>,
        page: HistoryPage,
    ) -> Result<Option<bool>> {
        let mut writer = self.open_writer()?;
        let tx = writer.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let Some(mut cp) = get(&self.cipher, &tx, "historyImport", key)? else {
            return Ok(None);
        };
        if cp["status"].as_str() != Some("running")
            || cp["connection"].as_str() != Some(expected_connection)
            || expected_updated_at.is_some_and(|ts| cp["updatedAt"].as_i64() != Some(ts))
        {
            return Ok(None);
        }
        let account_id = string(&cp["accountId"])?;
        let Some(account) = get(&self.cipher, &tx, "account", &account_id)? else {
            remove_record(&tx, "historyImport", key)?;
            tx.commit()?;
            return Ok(None);
        };
        if connection_hash(&account) != expected_connection {
            remove_record(&tx, "historyImport", key)?;
            tx.commit()?;
            return Ok(None);
        }

        let is_gmail = account["provider"].as_str() == Some("gmail");
        let sent_only = cp["folder"].as_str() == Some("sent");
        let mut known_message_ids = HashSet::new();
        if !is_gmail {
            for existing in all(&self.cipher, &tx, "mail")? {
                if existing["accountId"].as_str() != Some(account_id.as_str()) {
                    continue;
                }
                if sent_only && existing["direction"].as_str() != Some("sent") {
                    continue;
                }
                if let Some(mid) = existing["messageId"].as_str().filter(|s| !s.is_empty()) {
                    known_message_ids.insert(mid.to_owned());
                }
            }
        }

        let rules = all(&self.cipher, &tx, "rule")?;
        let mut imported = 0_u64;
        for mut incoming in page.messages {
            let id = string(&incoming.mail["id"])?;
            if get(&self.cipher, &tx, "mail", &id)?.is_some() {
                continue;
            }
            if !is_gmail
                && let Some(mid) = incoming.mail["messageId"].as_str().filter(|s| !s.is_empty())
                && !known_message_ids.insert(mid.to_owned())
            {
                continue;
            }
            mail_summary::sort_incoming(&mut incoming.mail, &rules);
            let in_inbox = incoming.mail["labelIds"]
                .as_array()
                .is_some_and(|labels| labels.iter().any(|l| l == "INBOX"));
            incoming.mail["archived"] = (!in_inbox).into();
            incoming.mail["snoozedUntil"] = Value::Null;
            for (att_id, att) in incoming.attachments {
                self.put_record(&tx, "attachment", &att_id, &att)?;
            }
            self.put_record(&tx, "mail", &id, &incoming.mail)?;
            imported += 1;
        }

        let has_next = page.next.is_some();
        let skipped = cp["skippedOversized"].as_u64().unwrap_or(0) + page.skipped_oversized;
        let examined = cp["examined"].as_u64().unwrap_or(0) + page.examined;
        let total_imported = cp["imported"].as_u64().unwrap_or(0) + imported;
        let prev = cp["updatedAt"].as_i64().unwrap_or(0);
        let obj = cp.as_object_mut().context("Invalid history checkpoint")?;
        obj.insert("examined".into(), examined.into());
        obj.insert("imported".into(), total_imported.into());
        obj.insert("updatedAt".into(), now_ms().max(prev + 1).into());
        obj.insert(
            "status".into(),
            if has_next { "running" } else { "complete" }.into(),
        );
        if let Some(next_cursor) = page.next {
            obj.insert("cursor".into(), next_cursor);
        } else {
            obj.shift_remove("cursor");
        }
        if skipped > 0 {
            obj.insert("skippedOversized".into(), skipped.into());
        }
        self.put_record(&tx, "historyImport", key, &cp)?;
        tx.commit()?;
        Ok(Some(has_next))
    }

    pub fn running_history_import_keys(&self) -> Result<Vec<String>> {
        let db = self.mailbox.lock().unwrap();
        let accounts = all(&self.cipher, &db, "account")?;
        let by_id: std::collections::HashMap<String, Value> = accounts
            .into_iter()
            .filter_map(|a| Some((a["id"].as_str()?.to_owned(), a)))
            .collect();
        let mut keys = Vec::new();
        for cp in all(&self.cipher, &db, "historyImport")? {
            if cp["status"].as_str() != Some("running") {
                continue;
            }
            let Some(account_id) = cp["accountId"].as_str() else {
                continue;
            };
            let Some(folder) = cp["folder"].as_str() else {
                continue;
            };
            let Some(account) = by_id.get(account_id) else {
                continue;
            };
            let provider = account["provider"].as_str().unwrap_or("");
            if history_import_unsupported(provider).is_some() {
                continue;
            }
            if cp["connection"].as_str() == Some(connection_hash(account).as_str()) {
                keys.push(history_key(account_id, folder));
            }
        }
        Ok(keys)
    }

    pub fn fail_history_import(
        &self,
        key: &str,
        expected_connection: &str,
        expected_updated_at: Option<i64>,
        unavailable: bool,
        explanation: &str,
    ) -> Result<bool> {
        let mut writer = self.open_writer()?;
        let tx = writer.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let Some(mut cp) = get(&self.cipher, &tx, "historyImport", key)? else {
            return Ok(false);
        };
        if cp["status"].as_str() != Some("running")
            || cp["connection"].as_str() != Some(expected_connection)
            || expected_updated_at.is_some_and(|ts| cp["updatedAt"].as_i64() != Some(ts))
        {
            return Ok(false);
        }
        let account_id = string(&cp["accountId"])?;
        let Some(account) = get(&self.cipher, &tx, "account", &account_id)? else {
            return Ok(false);
        };
        if connection_hash(&account) != expected_connection {
            return Ok(false);
        }
        cp["status"] = if unavailable { "unavailable" } else { "failed" }.into();
        cp["updatedAt"] = now_ms().into();
        cp["explanation"] = explanation.into();
        self.put_record(&tx, "historyImport", key, &cp)?;
        tx.commit()?;
        Ok(true)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rusqlite::Connection;
    use tempfile::TempDir;

    fn test_store() -> (TempDir, Store) {
        let dir = TempDir::new().unwrap();
        let db = Connection::open(dir.path().join("mail.sqlite")).unwrap();
        db.execute_batch(
            "CREATE TABLE records (kind TEXT, id TEXT, value TEXT NOT NULL, PRIMARY KEY(kind,id));
             CREATE TABLE attachment_chunks (id TEXT, seq INTEGER, value TEXT NOT NULL, PRIMARY KEY(id,seq));",
        )
        .unwrap();
        drop(db);
        let store = Store::open(dir.path(), &[11_u8; 32]).unwrap();
        (dir, store)
    }

    fn seed_account(store: &Store, id: &str, provider: &str, password: &str) {
        let db = Connection::open(&store.path).unwrap();
        store
            .put_record(
                &db,
                "account",
                id,
                &json!({
                    "id": id,
                    "provider": provider,
                    "email": format!("{id}@example.test"),
                    "credentials": { "password": password }
                }),
            )
            .unwrap();
    }

    #[test]
    fn history_import_lifecycle_dedupes_resumes_and_invalidates_on_credential_change() {
        let (_dir, store) = test_store();
        seed_account(&store, "acc-imap", "imap", "secret-1");
        seed_account(&store, "acc-ms", "microsoft", "token-1");

        // Microsoft reports unavailable
        let ms = store.history_import_status("acc-ms").unwrap().unwrap();
        assert_eq!(ms.len(), 2);
        assert_eq!(ms[0]["status"], "unavailable");
        assert!(ms[0]["explanation"].as_str().unwrap().contains("Outlook"));

        // IMAP starts idle with Sent + Archive labels
        let initial = store.history_import_status("acc-imap").unwrap().unwrap();
        assert_eq!(initial[0]["folder"], "sent");
        assert_eq!(initial[0]["label"], "Sent");
        assert_eq!(initial[0]["status"], "idle");
        assert_eq!(initial[1]["folder"], "archive");
        assert_eq!(initial[1]["label"], "Archive");

        // Start archive import
        let (started, sched) = store
            .history_import_act("acc-imap", "archive", "start")
            .unwrap()
            .unwrap();
        assert!(sched);
        assert_eq!(started["status"], "running");
        assert!(started.get("connection").is_none());
        assert!(started.get("cursor").is_none());

        let key = history_key("acc-imap", "archive");
        let (cp, _acc) = store.history_import_checkpoint(&key).unwrap().unwrap();
        let conn = cp["connection"].as_str().unwrap().to_owned();

        // Apply page 1 with 2 messages (second duplicates messageId) + 1 oversized skip
        let page1 = HistoryPage {
            messages: vec![
                Incoming {
                    mail: json!({
                        "id": "acc-imap:mailbox:QXJjaGl2ZQ:10:5",
                        "accountId": "acc-imap",
                        "remoteId": "mailbox:QXJjaGl2ZQ:10:5",
                        "messageId": "<dup@example.test>",
                        "from": "sender@example.test",
                        "address": "sender@example.test",
                        "subject": "First",
                        "snippet": "Hello",
                        "body": "Hello",
                        "date": 1700000000000_i64,
                        "unread": false,
                        "direction": "received",
                    }),
                    attachments: vec![],
                },
                Incoming {
                    mail: json!({
                        "id": "acc-imap:mailbox:QXJjaGl2ZQ:10:4",
                        "accountId": "acc-imap",
                        "remoteId": "mailbox:QXJjaGl2ZQ:10:4",
                        "messageId": "<dup@example.test>",
                        "from": "sender@example.test",
                        "address": "sender@example.test",
                        "subject": "Duplicate",
                        "snippet": "Hello",
                        "body": "Hello",
                        "date": 1700000000000_i64,
                        "unread": false,
                        "direction": "received",
                    }),
                    attachments: vec![],
                },
            ],
            examined: 2,
            skipped_oversized: 1,
            next: Some(json!({
                "kind": "imap",
                "path": "Archive",
                "uidValidity": "10",
                "throughUid": 3
            })),
        };
        assert_eq!(
            store
                .apply_history_import_page(&key, &conn, None, page1)
                .unwrap(),
            Some(true)
        );

        // Stop then resume preserves progress
        let (stopped, sched_stop) = store
            .history_import_act("acc-imap", "archive", "stop")
            .unwrap()
            .unwrap();
        assert!(!sched_stop);
        assert_eq!(stopped["status"], "stopped");
        assert_eq!(stopped["examined"], 2);
        assert_eq!(stopped["imported"], 1);
        assert_eq!(stopped["skippedOversized"], 1);

        let (resumed, sched_resume) = store
            .history_import_act("acc-imap", "archive", "resume")
            .unwrap()
            .unwrap();
        assert!(sched_resume);
        assert_eq!(resumed["status"], "running");
        assert_eq!(resumed["examined"], 2);

        // Final page completes import
        let page2 = HistoryPage {
            messages: vec![],
            examined: 1,
            skipped_oversized: 0,
            next: None,
        };
        assert_eq!(
            store
                .apply_history_import_page(&key, &conn, None, page2)
                .unwrap(),
            Some(false)
        );
        let after = store.history_import_status("acc-imap").unwrap().unwrap();
        assert_eq!(after[1]["status"], "complete");
        assert_eq!(after[1]["examined"], 3);

        // Changing account credentials invalidates old checkpoint
        seed_account(&store, "acc-imap", "imap", "secret-2");
        let invalidated = store.history_import_status("acc-imap").unwrap().unwrap();
        assert_eq!(invalidated[1]["status"], "idle");
        assert_eq!(invalidated[1]["examined"], 0);
    }
}
