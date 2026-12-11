use super::{all, decrypt, get, remove_record, Store};
use crate::mail_summary;
use crate::providers::imap::{BrowseResult, MovedIdentity, FOLDER_BROWSE_LIMIT};
use crate::providers::{same_account, string};
use crate::wire_json;
use crate::workspace_edits::Rejected;
use anyhow::Result;
use laravel::http::StatusCode;
use rusqlite::TransactionBehavior;
use serde_json::{json, Value};
use std::collections::HashSet;

fn check_imap_provider(account: Value) -> Result<Value> {
    match account["provider"].as_str() {
        Some("gmail") => Err(Rejected(
            StatusCode::BAD_REQUEST,
            "Gmail accounts use labels instead of folders.",
        )
        .into()),
        Some("microsoft") => Err(Rejected(
            StatusCode::BAD_REQUEST,
            "Outlook / Microsoft 365 folders are not supported yet.",
        )
        .into()),
        _ => Ok(account),
    }
}

fn binding_key(mail: &Value) -> Option<String> {
    let id = mail["id"].as_str()?;
    let path = mail["mailbox"]["path"].as_str()?;
    let validity = mail["mailbox"]["uidValidity"].as_str()?;
    let uid = mail["mailbox"]["uid"].as_u64()?;
    Some(format!("{id}\n{path}\n{validity}\n{uid}"))
}

fn is_unfiled(mail: &Value) -> bool {
    mail["archived"] == true
        && mail.get("mailbox").is_none_or(Value::is_null)
        && mail["direction"] != "sent"
        && mail["remoteId"].as_str().is_some_and(|r| {
            r.split_once(':').is_some_and(|(v, u)| {
                !v.is_empty()
                    && v.chars().all(|c| c.is_ascii_digit())
                    && u.parse::<u32>().is_ok_and(|n| n > 0)
            })
        })
}

impl Store {
    pub fn imap_account(&self, id: &str) -> Result<Value> {
        let reader = self.reader()?;
        let account = get(&self.cipher, &reader.db, "account", id)?
            .ok_or(Rejected(StatusCode::BAD_REQUEST, "Account not found."))?;
        check_imap_provider(account)
    }

    pub fn account_cached_mail(&self, account_id: &str) -> Result<Vec<Value>> {
        let reader = self.reader()?;
        let mut stmt = reader
            .db
            .prepare_cached("SELECT value FROM records WHERE kind = 'mail'")?;
        let mut rows = stmt.query([])?;
        let mut out = Vec::new();
        while let Some(row) = rows.next()? {
            let mail = decrypt(&self.cipher, row.get_ref(0)?.as_str()?)?;
            if mail["accountId"].as_str() == Some(account_id) {
                out.push(mail);
            }
        }
        Ok(out)
    }

    pub fn mail_and_imap_account(&self, id: &str) -> Result<(Value, Value)> {
        let mut reader = self.reader()?;
        let db = reader.db.transaction()?;
        let mail = get(&self.cipher, &db, "mail", id)?
            .ok_or(Rejected(StatusCode::NOT_FOUND, "Message not found."))?;
        let account_id = string(&mail["accountId"])?;
        let account = get(&self.cipher, &db, "account", &account_id)?
            .ok_or(Rejected(StatusCode::BAD_REQUEST, "Account not found."))?;
        let account = check_imap_provider(account)?;
        Ok((mail, account))
    }

    pub fn apply_folder_browse(
        &self,
        account: &Value,
        path: &str,
        cached: &[Value],
        found: BrowseResult,
    ) -> Result<(usize, usize)> {
        let mut writer = self.open_writer()?;
        let tx = writer.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let account_id = string(&account["id"])?;
        if !get(&self.cipher, &tx, "account", &account_id)?
            .is_some_and(|current| same_account(&current, account))
        {
            return Err(Rejected(
                StatusCode::CONFLICT,
                "Account changed while the folder was read. Nothing was imported.",
            )
            .into());
        }

        let complete = (found.total as usize) <= FOLDER_BROWSE_LIMIT;
        let oldest = found.present.iter().copied().min().unwrap_or(u32::MAX);
        let present_set: HashSet<u32> = found.present.iter().copied().collect();
        let before: HashSet<String> = cached.iter().filter_map(binding_key).collect();

        let mut stale_ids: Vec<String> = Vec::new();
        {
            let mut stmt = tx.prepare_cached("SELECT value FROM records WHERE kind = 'mail'")?;
            let mut rows = stmt.query([])?;
            while let Some(row) = rows.next()? {
                let mail = decrypt(&self.cipher, row.get_ref(0)?.as_str()?)?;
                if mail["accountId"].as_str() != Some(account_id.as_str())
                    || mail["direction"] == "sent"
                    || mail["mailbox"]["path"].as_str() != Some(path)
                {
                    continue;
                }
                let Some(key) = binding_key(&mail) else {
                    continue;
                };
                if !before.contains(&key) {
                    continue;
                }
                let validity_diff = mail["mailbox"]["uidValidity"].as_str() != Some(&found.validity);
                let uid = mail["mailbox"]["uid"]
                    .as_u64()
                    .and_then(|u| u32::try_from(u).ok())
                    .unwrap_or(0);
                let missing_in_range = !present_set.contains(&uid) && (complete || uid >= oldest);
                if (validity_diff || missing_in_range)
                    && let Some(id) = mail["id"].as_str()
                {
                    stale_ids.push(id.to_owned());
                }
            }
        }
        for stale_id in &stale_ids {
            remove_record(&tx, "mailSummary", stale_id)?;
            remove_record(&tx, "mail", stale_id)?;
        }

        let rules = all(&self.cipher, &tx, "rule")?;
        let mut imported = 0_usize;
        for mut incoming in found.messages {
            let id = string(&incoming.mail["id"])?;
            if get(&self.cipher, &tx, "mail", &id)?.is_some() {
                continue;
            }
            mail_summary::sort_incoming(&mut incoming.mail, &rules);
            incoming.mail["archived"] = true.into();
            incoming.mail["snoozedUntil"] = Value::Null;
            for (att_id, att) in incoming.attachments {
                self.put_record(&tx, "attachment", &att_id, &att)?;
            }
            self.put_record(&tx, "mail", &id, &incoming.mail)?;
            imported += 1;
        }

        let mut filed = 0_usize;
        for entry in found.rebind {
            let Some(mut latest) = get(&self.cipher, &tx, "mail", &entry.id)? else {
                continue;
            };
            if latest["accountId"].as_str() != Some(account_id.as_str()) || !is_unfiled(&latest) {
                continue;
            }
            latest["unread"] = entry.unread.into();
            latest["mailbox"] = json!({
                "path": wire_json::literal(path),
                "uidValidity": found.validity,
                "uid": entry.uid,
            });
            self.put_record(&tx, "mail", &entry.id, &latest)?;
            filed += 1;
        }

        tx.commit()?;
        Ok((imported + filed, stale_ids.len()))
    }

    pub fn apply_mail_move(&self, id: &str, identity: Option<MovedIdentity>) -> Result<Value> {
        let mut writer = self.open_writer()?;
        let tx = writer.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let Some(latest) = get(&self.cipher, &tx, "mail", id)? else {
            return Ok(json!({ "moved": true }));
        };
        if let Some(mut ident) = identity {
            if let Some(inbox) = ident.inbox.take() {
                let inbox_id = string(&inbox.mail["id"])?;
                let mut saved = get(&self.cipher, &tx, "mail", &inbox_id)?.unwrap_or(inbox.mail);
                for field in ["category", "relevance", "reason"] {
                    if let Some(v) = latest.get(field) {
                        saved[field] = v.clone();
                    }
                }
                saved["archived"] = false.into();
                saved["snoozedUntil"] = latest
                    .get("snoozedUntil")
                    .cloned()
                    .unwrap_or(Value::Null);
                for field in ["pinned", "handled", "inboxTabOverride"] {
                    if let Some(v) = latest.get(field)
                        && !v.is_null()
                    {
                        saved[field] = v.clone();
                    }
                }
                for (att_id, att) in inbox.attachments {
                    self.put_record(&tx, "attachment", &att_id, &att)?;
                }
                if inbox_id != id {
                    remove_record(&tx, "mailSummary", id)?;
                    remove_record(&tx, "mail", id)?;
                }
                self.put_record(&tx, "mail", &inbox_id, &saved)?;
                tx.commit()?;
                return Ok(json!({ "moved": true, "mail": saved }));
            }
            if ident.path.eq_ignore_ascii_case("INBOX") {
                remove_record(&tx, "mailSummary", id)?;
                remove_record(&tx, "mail", id)?;
                tx.commit()?;
                return Ok(json!({ "moved": true }));
            }
            let mut updated = latest;
            updated["mailbox"] = json!({
                "path": wire_json::literal(&ident.path),
                "uidValidity": ident.uid_validity,
                "uid": ident.uid,
            });
            updated["archived"] = true.into();
            if let Some(labels) = updated["labelIds"].as_array_mut() {
                labels.retain(|l| l.as_str() != Some("INBOX"));
            }
            self.put_record(&tx, "mail", id, &updated)?;
            tx.commit()?;
            return Ok(json!({ "moved": true, "mail": updated }));
        }
        remove_record(&tx, "mailSummary", id)?;
        remove_record(&tx, "mail", id)?;
        tx.commit()?;
        Ok(json!({ "moved": true }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::providers::imap::{classify_folders, RebindEntry};
    use crate::providers::Incoming;
    use imap_proto::NameAttribute;
    use rusqlite::Connection;
    use tempfile::TempDir;

    fn test_store() -> (TempDir, Store) {
        let dir = TempDir::new().unwrap();
        let db_path = dir.path().join("mail.sqlite");
        let db = Connection::open(&db_path).unwrap();
        db.execute_batch(
            "PRAGMA journal_mode=WAL;
             CREATE TABLE records (kind TEXT, id TEXT, value TEXT NOT NULL, PRIMARY KEY(kind,id));
             CREATE TABLE attachment_chunks (id TEXT, seq INTEGER, value TEXT NOT NULL, PRIMARY KEY(id,seq));",
        )
        .unwrap();
        drop(db);
        let key = [43u8; 32];
        let store = Store::open(dir.path(), &key).unwrap();
        (dir, store)
    }

    fn seed(store: &Store, kind: &str, id: &str, value: Value) {
        let mut writer = store.open_writer().unwrap();
        let tx = writer
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .unwrap();
        store.put_record(&tx, kind, id, &value).unwrap();
        tx.commit().unwrap();
    }

    #[test]
    fn classify_folders_handles_roles_ambiguity_and_nonexistent_containers() {
        let listed = vec![
            ("INBOX".into(), Some("/".into()), vec![]),
            (
                "Projects".into(),
                Some("/".into()),
                vec![NameAttribute::Extension("\\NonExistent".into())],
            ),
            ("Projects/2026".into(), Some("/".into()), vec![]),
            (
                "Sent".into(),
                Some("/".into()),
                vec![NameAttribute::Sent],
            ),
            (
                "Archive1".into(),
                Some("/".into()),
                vec![NameAttribute::Archive],
            ),
            (
                "Archive2".into(),
                Some("/".into()),
                vec![NameAttribute::Archive],
            ),
        ];
        let folders = classify_folders(&listed);
        assert_eq!(folders.len(), 6);

        let inbox = folders.iter().find(|f| f["path"] == "INBOX").unwrap();
        assert_eq!(inbox["role"], "inbox");
        assert_eq!(inbox["browsable"], false);
        assert_eq!(inbox["destination"], true);

        let container = folders.iter().find(|f| f["path"] == "Projects").unwrap();
        assert_eq!(container["selectable"], false);
        assert_eq!(container["browsable"], false);
        assert_eq!(container["destination"], false);

        let child = folders
            .iter()
            .find(|f| f["path"] == "Projects/2026")
            .unwrap();
        assert_eq!(child["name"], "2026");
        assert_eq!(child["parent"], "Projects");
        assert_eq!(child["browsable"], true);
        assert_eq!(child["destination"], true);

        let sent = folders.iter().find(|f| f["path"] == "Sent").unwrap();
        assert_eq!(sent["role"], "sent");
        assert_eq!(sent["browsable"], false);
        assert_eq!(sent["destination"], false);

        // Duplicate \Archive flags mark both ambiguous (not browsable, not destination).
        for path in ["Archive1", "Archive2"] {
            let f = folders.iter().find(|f| f["path"] == path).unwrap();
            assert!(f.get("role").is_none());
            assert_eq!(f["browsable"], false);
            assert_eq!(f["destination"], false);
        }
    }

    #[test]
    fn folder_browse_and_mail_move_preserve_local_state_and_clean_stale_bindings() {
        let (_dir, store) = test_store();
        let account = json!({ "id": "imap-1", "provider": "imap", "email": "me@example.test" });
        seed(&store, "account", "imap-1", account.clone());
        seed(
            &store,
            "account",
            "gmail-1",
            json!({ "id": "gmail-1", "provider": "gmail", "email": "g@example.test" }),
        );
        assert!(store.imap_account("gmail-1").is_err());

        // Seed one stale folder message and one unfiled archived message.
        seed(
            &store,
            "mail",
            "imap-1:stale",
            json!({
                "id": "imap-1:stale",
                "accountId": "imap-1",
                "remoteId": "mailbox:V29yaw:10:1",
                "archived": true,
                "mailbox": { "path": "Work", "uidValidity": "10", "uid": 1 },
            }),
        );
        seed(
            &store,
            "mail",
            "imap-1:unfiled",
            json!({
                "id": "imap-1:unfiled",
                "accountId": "imap-1",
                "remoteId": "9:42",
                "messageId": "<unfiled@example.test>",
                "archived": true,
                "unread": true,
            }),
        );

        let cached = store.account_cached_mail("imap-1").unwrap();
        let found = BrowseResult {
            total: 2,
            validity: "10".into(),
            present: vec![2, 3],
            messages: vec![Incoming {
                mail: json!({
                    "id": "imap-1:new",
                    "accountId": "imap-1",
                    "remoteId": "mailbox:V29yaw:10:3",
                    "subject": "Quarterly plan",
                    "preview": "Review attached",
                    "address": "boss@example.test",
                    "mailbox": { "path": "Work", "uidValidity": "10", "uid": 3 },
                }),
                attachments: vec![],
            }],
            rebind: vec![RebindEntry {
                id: "imap-1:unfiled".into(),
                uid: 2,
                unread: false,
            }],
            elsewhere: 0,
        };
        let (imported, removed) = store
            .apply_folder_browse(&account, "Work", &cached, found)
            .unwrap();
        assert_eq!(imported, 2);
        assert_eq!(removed, 1);

        // Move imap-1:new to Projects/2026 and verify mailbox + archived + labelIds update.
        let moved = store
            .apply_mail_move(
                "imap-1:new",
                Some(MovedIdentity {
                    path: "Projects/2026".into(),
                    uid_validity: "20".into(),
                    uid: 7,
                    inbox: None,
                }),
            )
            .unwrap();
        assert_eq!(moved["moved"], true);
        assert_eq!(moved["mail"]["mailbox"]["path"], "Projects/2026");
        assert_eq!(moved["mail"]["mailbox"]["uid"], 7);
        assert_eq!(moved["mail"]["archived"], true);

        // Move back to INBOX with re-read Inbox message preserves local state.
        let mut pinned_mail = moved["mail"].clone();
        pinned_mail["pinned"] = true.into();
        pinned_mail["inboxTabOverride"] = "newsletters".into();
        seed(&store, "mail", "imap-1:new", pinned_mail);

        let back = store
            .apply_mail_move(
                "imap-1:new",
                Some(MovedIdentity {
                    path: "INBOX".into(),
                    uid_validity: "99".into(),
                    uid: 55,
                    inbox: Some(Incoming {
                        mail: json!({
                            "id": "imap-1:99:55",
                            "accountId": "imap-1",
                            "remoteId": "99:55",
                            "subject": "Quarterly plan",
                            "address": "boss@example.test",
                        }),
                        attachments: vec![],
                    }),
                }),
            )
            .unwrap();
        assert_eq!(back["moved"], true);
        assert_eq!(back["mail"]["id"], "imap-1:99:55");
        assert_eq!(back["mail"]["archived"], false);
        assert_eq!(back["mail"]["pinned"], true);
        assert_eq!(back["mail"]["inboxTabOverride"], "newsletters");
    }
}
