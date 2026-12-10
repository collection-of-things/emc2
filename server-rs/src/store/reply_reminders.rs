use std::collections::{HashMap, HashSet};

use laravel::http::StatusCode;
use serde_json::{Map, Value, json};

use super::*;
use crate::{reply_reminders::tab_label, workspace::Conversations, workspace_edits::Rejected};

const MAX_REMINDERS_PER_ACCOUNT: usize = 100;

fn anchor(mail: &Value) -> Value {
    let mut map = Map::new();
    for field in [
        "id",
        "accountId",
        "date",
        "messageId",
        "threadId",
        "inReplyTo",
        "references",
    ] {
        if let Some(value) = mail.get(field).filter(|v| !v.is_null()) {
            map.insert(field.into(), value.clone());
        }
    }
    Value::Object(map)
}

fn non_empty_str<'a>(value: &'a Value, field: &str) -> Option<&'a str> {
    value.get(field)?.as_str().filter(|s| !s.is_empty())
}

fn date_of(value: &Value) -> i64 {
    value
        .get("date")
        .and_then(|v| v.as_i64().or_else(|| v.as_u64().map(|n| n as i64)))
        .unwrap_or(0)
}

fn later_reply<'a>(
    source: &Value,
    candidates: &'a [Value],
    own_addresses: &HashSet<String>,
) -> Option<&'a Value> {
    let source_msg_id = non_empty_str(source, "messageId");
    let source_thread_id = non_empty_str(source, "threadId");
    if source_msg_id.is_none() && source_thread_id.is_none() {
        return None;
    }
    let source_id = non_empty_str(source, "id").unwrap_or_default();
    let source_date = date_of(source);

    let mut synthetic = anchor(source);
    if let Some(obj) = synthetic.as_object_mut() {
        obj.insert("address".into(), Value::String(String::new()));
        obj.insert("direction".into(), Value::String("sent".into()));
    }
    let mut pool = Vec::with_capacity(candidates.len() + 1);
    pool.push(synthetic);
    for mail in candidates {
        if non_empty_str(mail, "id") != Some(source_id) {
            pool.push(mail.clone());
        }
    }
    let index = Conversations::new(&pool);
    let members = index.members(source_id)?;

    let mut descendants: HashSet<&str> = HashSet::new();
    if let Some(mid) = source_msg_id {
        descendants.insert(mid);
    }
    let mut linked: HashSet<&str> = HashSet::new();
    let mut expanded = true;
    while expanded {
        expanded = false;
        for mail in &members {
            let id = non_empty_str(mail, "id").unwrap_or_default();
            if date_of(mail) <= source_date || linked.contains(id) {
                continue;
            }
            let thread_match = source_thread_id
                .is_some_and(|tid| non_empty_str(mail, "threadId") == Some(tid));
            let ref_match = non_empty_str(mail, "inReplyTo")
                .is_some_and(|r| descendants.contains(r))
                || mail["references"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(Value::as_str)
                    .any(|r| !r.is_empty() && descendants.contains(r));
            if thread_match || ref_match {
                linked.insert(id);
                if let Some(mid) = non_empty_str(mail, "messageId")
                    && descendants.insert(mid)
                {
                    expanded = true;
                }
            }
        }
    }

    let seen: HashSet<&str> = members
        .iter()
        .filter(|mail| {
            mail["direction"] == "sent"
                || date_of(mail) <= source_date
                || own_addresses.contains(
                    &mail["address"]
                        .as_str()
                        .unwrap_or_default()
                        .trim()
                        .to_lowercase(),
                )
        })
        .filter_map(|mail| non_empty_str(mail, "messageId"))
        .collect();

    let winner_id = members
        .iter()
        .filter(|mail| {
            let id = non_empty_str(mail, "id").unwrap_or_default();
            let address = mail["address"].as_str().unwrap_or_default().trim();
            id != source_id
                && linked.contains(id)
                && mail["direction"] != "sent"
                && !address.is_empty()
                && !own_addresses.contains(&address.to_lowercase())
                && non_empty_str(mail, "messageId").is_none_or(|mid| !seen.contains(mid))
        })
        .min_by(|a, b| {
            date_of(a)
                .cmp(&date_of(b))
                .then_with(|| {
                    non_empty_str(a, "id")
                        .unwrap_or_default()
                        .cmp(non_empty_str(b, "id").unwrap_or_default())
                })
        })
        .and_then(|mail| non_empty_str(mail, "id"))
        .map(str::to_owned)?;

    candidates
        .iter()
        .find(|mail| non_empty_str(mail, "id") == Some(winner_id.as_str()))
}

impl Store {
    pub fn set_inbox_tab(
        &self,
        id: &str,
        account_id: &str,
        tab: Option<&'static str>,
        future: bool,
    ) -> Result<Value> {
        let mut writer = self.open_writer()?;
        let tx = writer.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let Some(mut mail) = get(&self.cipher, &tx, "mail", id)? else {
            return Err(Rejected(StatusCode::NOT_FOUND, "Message not found.").into());
        };
        let in_inbox = mail["accountId"] == account_id
            && mail["archived"] != true
            && mail["handled"].is_null()
            && mail["direction"] != "sent";
        if !in_inbox {
            return Err(
                Rejected(StatusCode::BAD_REQUEST, "This email is no longer in the Inbox.").into(),
            );
        }
        if future && let Some(tab_id) = tab {
            let sender = mail["address"]
                .as_str()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .ok_or(Rejected(
                    StatusCode::BAD_REQUEST,
                    "Sender address is unavailable for a future rule.",
                ))?
                .to_owned();
            let label = tab_label(tab_id).unwrap_or(tab_id);
            let existing = all(&self.cipher, &tx, "rule")?;
            let created_at = existing
                .iter()
                .filter_map(|r| r["createdAt"].as_u64())
                .map(|at| at.saturating_add(1))
                .fold(now_millis()?, u64::max);
            let existing_id = existing
                .iter()
                .find(|r| {
                    r["accountId"] == account_id
                        && r["sender"].as_str().unwrap_or_default().to_lowercase()
                            == sender.to_lowercase()
                        && r.get("condition").is_none_or(Value::is_null)
                })
                .and_then(|r| r["id"].as_str())
                .map(str::to_owned);
            let rule_id = existing_id.unwrap_or_else(|| Uuid::new_v4().to_string());
            let mut account_mail_ids = Vec::new();
            {
                let mut stmt = tx.prepare_cached("SELECT value FROM records WHERE kind = 'mail'")?;
                let mut rows = stmt.query([])?;
                while let Some(row) = rows.next()? {
                    let record = decrypt(&self.cipher, row.get_ref(0)?.as_str()?)?;
                    if record["accountId"] == account_id {
                        account_mail_ids.push(record["id"].clone());
                    }
                }
            }
            let rule = json!({
                "id": rule_id,
                "accountId": account_id,
                "sender": sender,
                "tab": tab_id,
                "instruction": format!("Move future mail to {label}."),
                "category": if tab_id == "primary" { "important" } else { "other" },
                "relevance": if tab_id == "primary" { 3 } else { 1 },
                "createdAt": created_at,
                "excludedMailIds": account_mail_ids,
            });
            self.put_record(&tx, "rule", &rule_id, &rule)?;
        }
        mail["inboxTabOverride"] = match tab {
            Some(tab_id) => Value::String(tab_id.into()),
            None => Value::Null,
        };
        self.put_record(&tx, "mail", id, &mail)?;
        tx.commit()?;
        Ok(json!({ "ok": true }))
    }

    pub fn put_reply_reminder_preferences(&self, preferences: Value) -> Result<Value> {
        let mut writer = self.open_writer()?;
        let tx = writer.transaction_with_behavior(TransactionBehavior::Immediate)?;
        self.put_record(&tx, "replyReminderPreferences", "preferences", &preferences)?;
        tx.commit()?;
        Ok(preferences)
    }

    pub fn upsert_sent_reply_reminder(&self, mail_id: &str, due_at: u64) -> Result<Value> {
        let mut writer = self.open_writer()?;
        let tx = writer.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let Some(mail) = get(&self.cipher, &tx, "mail", mail_id)? else {
            return Err(Rejected(StatusCode::NOT_FOUND, "Sent message not found.").into());
        };
        if mail["direction"] != "sent" {
            return Err(Rejected(StatusCode::NOT_FOUND, "Sent message not found.").into());
        }
        let account_id = non_empty_str(&mail, "accountId").context("Missing account ID")?;
        let source_msg_id = non_empty_str(&mail, "messageId");
        let related: Vec<Value> = all(&self.cipher, &tx, "replyReminder")?
            .into_iter()
            .filter(|item| non_empty_str(&item["source"], "accountId") == Some(account_id))
            .collect();
        let existing = related.iter().find(|item| {
            non_empty_str(&item["source"], "id") == Some(mail_id)
                || source_msg_id
                    .is_some_and(|mid| non_empty_str(&item["source"], "messageId") == Some(mid))
        });
        if existing.is_none() && related.len() >= MAX_REMINDERS_PER_ACCOUNT {
            return Err(Rejected(
                StatusCode::BAD_REQUEST,
                "Cancel an older no-reply reminder before adding another.",
            )
            .into());
        }
        let reminder_id = existing
            .and_then(|item| non_empty_str(item, "id"))
            .map(str::to_owned)
            .unwrap_or_else(|| Uuid::new_v4().to_string());
        let reminder = json!({
            "id": reminder_id,
            "source": anchor(&mail),
            "subject": mail["subject"].as_str().unwrap_or_default(),
            "dueAt": due_at,
        });
        self.put_record(&tx, "replyReminder", &reminder_id, &reminder)?;
        tx.commit()?;
        Ok(reminder)
    }

    pub fn reschedule_reply_reminder(&self, id: &str, due_at: u64) -> Result<Value> {
        let mut writer = self.open_writer()?;
        let tx = writer.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let Some(mut reminder) = get(&self.cipher, &tx, "replyReminder", id)? else {
            return Err(
                Rejected(StatusCode::NOT_FOUND, "Outstanding reminder not found.").into(),
            );
        };
        if reminder.get("reply").is_some_and(|v| !v.is_null()) {
            return Err(
                Rejected(StatusCode::NOT_FOUND, "Outstanding reminder not found.").into(),
            );
        }
        reminder["dueAt"] = due_at.into();
        self.put_record(&tx, "replyReminder", id, &reminder)?;
        tx.commit()?;
        Ok(json!({ "ok": true }))
    }

    pub fn delete_reply_reminder(&self, id: &str) -> Result<Value> {
        let mut writer = self.open_writer()?;
        let tx = writer.transaction_with_behavior(TransactionBehavior::Immediate)?;
        remove_record(&tx, "replyReminder", id)?;
        tx.commit()?;
        Ok(json!({ "ok": true }))
    }

    pub fn reply_reminders(&self) -> Result<Vec<Value>> {
        let (accounts, initial) = {
            let mut reader = self.reader()?;
            let db = reader.db.transaction()?;
            let accounts = all(&self.cipher, &db, "account")?;
            let account_ids: HashSet<&str> = accounts
                .iter()
                .filter_map(|account| non_empty_str(account, "id"))
                .collect();
            let reminders: Vec<Value> = all(&self.cipher, &db, "replyReminder")?
                .into_iter()
                .filter(|item| {
                    non_empty_str(&item["source"], "accountId")
                        .is_some_and(|acc| account_ids.contains(acc))
                })
                .collect();
            (accounts, reminders)
        };
        if !initial
            .iter()
            .any(|item| item.get("reply").is_none_or(Value::is_null))
        {
            return Ok(initial);
        }

        let by_account = {
            let mut reader = self.reader()?;
            let db = reader.db.transaction()?;
            let mut by_account: HashMap<String, Vec<Value>> = HashMap::new();
            for reminder in &initial {
                if reminder.get("reply").is_none_or(Value::is_null)
                    && let Some(acc) = non_empty_str(&reminder["source"], "accountId")
                {
                    by_account.entry(acc.to_owned()).or_default();
                }
            }
            let mut stmt = db.prepare_cached("SELECT value FROM records WHERE kind = 'mail'")?;
            let mut rows = stmt.query([])?;
            while let Some(row) = rows.next()? {
                let mail = decrypt(&self.cipher, row.get_ref(0)?.as_str()?)?;
                let Some(acc) = non_empty_str(&mail, "accountId") else {
                    continue;
                };
                if let Some(bucket) = by_account.get_mut(acc) {
                    let mut env = anchor(&mail);
                    if let Some(obj) = env.as_object_mut() {
                        if let Some(addr) = mail.get("address") {
                            obj.insert("address".into(), addr.clone());
                        }
                        if let Some(dir) = mail.get("direction") {
                            obj.insert("direction".into(), dir.clone());
                        }
                    }
                    bucket.push(env);
                }
            }
            by_account
        };

        let own_addresses: HashSet<String> = accounts
            .iter()
            .filter_map(|account| account["email"].as_str())
            .map(|email| email.trim().to_lowercase())
            .filter(|email| !email.is_empty())
            .collect();

        let mut cleared_updates: Vec<(String, Value, Value)> = Vec::new();
        let mut result: Vec<Value> = initial
            .into_iter()
            .map(|mut item| {
                if item.get("reply").is_some_and(|v| !v.is_null()) {
                    return item;
                }
                let Some(acc) = non_empty_str(&item["source"], "accountId") else {
                    return item;
                };
                let candidates = by_account
                    .get(acc)
                    .map(Vec::as_slice)
                    .unwrap_or_default();
                let source_id = non_empty_str(&item["source"], "id");
                let source_msg_id = non_empty_str(&item["source"], "messageId");
                let sent = candidates.iter().find(|mail| {
                    mail["direction"] == "sent"
                        && (source_id.is_some_and(|sid| non_empty_str(mail, "id") == Some(sid))
                            || source_msg_id.is_some_and(|mid| {
                                non_empty_str(mail, "messageId") == Some(mid)
                            }))
                });
                let source = sent.map(anchor).unwrap_or_else(|| item["source"].clone());
                let Some(reply) = later_reply(&source, candidates, &own_addresses) else {
                    return item;
                };
                let reply_value = json!({
                    "id": reply["id"],
                    "date": reply["date"],
                    "address": reply["address"],
                });
                if let Some(id) = non_empty_str(&item, "id") {
                    cleared_updates.push((
                        id.to_owned(),
                        item["source"].clone(),
                        reply_value.clone(),
                    ));
                }
                item["reply"] = reply_value;
                item
            })
            .collect();

        if !cleared_updates.is_empty() {
            let mut writer = self.open_writer()?;
            let tx = writer.transaction_with_behavior(TransactionBehavior::Immediate)?;
            let mut deleted_ids: HashSet<String> = HashSet::new();
            let mut refreshed: HashMap<String, Value> = HashMap::new();
            for (id, expected_source, reply_value) in cleared_updates {
                let Some(mut current) = get(&self.cipher, &tx, "replyReminder", &id)? else {
                    deleted_ids.insert(id);
                    continue;
                };
                if current.get("reply").is_none_or(Value::is_null)
                    && current["source"] == expected_source
                {
                    current["reply"] = reply_value;
                    self.put_record(&tx, "replyReminder", &id, &current)?;
                }
                refreshed.insert(id, current);
            }
            tx.commit()?;
            result.retain(|item| {
                non_empty_str(item, "id").is_none_or(|id| !deleted_ids.contains(id))
            });
            for item in &mut result {
                if let Some(id) = non_empty_str(item, "id")
                    && let Some(current) = refreshed.get(id)
                {
                    *item = current.clone();
                }
            }
        }

        Ok(result)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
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
        let key = [39u8; 32];
        let store = Store::open(dir.path(), &key).unwrap();
        (dir, store)
    }

    fn seed(store: &Store, kind: &str, id: &str, value: Value) {
        let mut writer = store.open_writer().unwrap();
        let tx = writer.transaction().unwrap();
        store.put_record(&tx, kind, id, &value).unwrap();
        tx.commit().unwrap();
    }

    fn remove_seed(store: &Store, kind: &str, id: &str) {
        let mut writer = store.open_writer().unwrap();
        let tx = writer.transaction().unwrap();
        remove_record(&tx, kind, id).unwrap();
        tx.commit().unwrap();
    }

    #[test]
    fn inbox_tab_override_and_future_rule_follow_inbox_semantics() {
        let (_dir, store) = test_store();
        seed(
            &store,
            "account",
            "imap",
            json!({ "id": "imap", "email": "me@example.test", "provider": "imap" }),
        );
        let mail = json!({
            "id": "imap:1",
            "accountId": "imap",
            "remoteId": "1",
            "direction": "received",
            "sender": "Sender",
            "address": "news@example.test",
            "to": "me@example.test",
            "subject": "Weekly digest",
            "date": 1_700_000_000_000u64,
            "preview": "Digest",
            "body": "Body",
            "unread": true,
            "category": "other",
            "relevance": 1,
            "reason": "",
            "archived": false,
            "snoozedUntil": null
        });
        seed(&store, "mail", "imap:1", mail.clone());
        let sent = json!({
            "id": "imap:sent",
            "accountId": "imap",
            "remoteId": "sent",
            "direction": "sent",
            "sender": "Me",
            "address": "me@example.test",
            "to": "team@example.test",
            "subject": "Sent",
            "date": 1_700_000_000_000u64,
            "preview": "",
            "body": "Body",
            "unread": false,
            "archived": false,
            "snoozedUntil": null
        });
        seed(&store, "mail", "imap:sent", sent);

        // Reject sent mail and wrong account.
        assert!(store.set_inbox_tab("imap:sent", "imap", Some("primary"), false).is_err());
        assert!(store.set_inbox_tab("imap:1", "other", Some("primary"), false).is_err());

        // Override tab + create future rule with excludedMailIds.
        store
            .set_inbox_tab("imap:1", "imap", Some("newsletters"), true)
            .unwrap();
        let boot = store.bootstrap().unwrap();
        assert_eq!(boot.rules.len(), 1);
        assert_eq!(boot.rules[0]["tab"], "newsletters");
        assert_eq!(boot.rules[0]["sender"], "news@example.test");
        assert_eq!(boot.rules[0]["instruction"], "Move future mail to Newsletters.");
        assert_eq!(boot.rules[0]["category"], "other");
        assert_eq!(boot.rules[0]["relevance"], 1);
        assert!(
            boot.rules[0]["excludedMailIds"]
                .as_array()
                .unwrap()
                .iter()
                .any(|v| v == "imap:1")
        );

        // Clear override with None.
        store.set_inbox_tab("imap:1", "imap", None, false).unwrap();
        let reader = store.reader().unwrap();
        let stored = get(&store.cipher, &reader.db, "mail", "imap:1")
            .unwrap()
            .unwrap();
        assert!(stored["inboxTabOverride"].is_null());
    }

    #[test]
    fn reply_reminders_persist_reschedule_and_clear_only_on_later_external_reply() {
        let (_dir, store) = test_store();
        let now = now_millis().unwrap();
        let due = now + 60_000;
        for provider in ["imap", "gmail"] {
            seed(
                &store,
                "account",
                provider,
                json!({ "id": provider, "email": format!("{provider}@example.test"), "provider": provider }),
            );
        }
        let sent_imap = json!({
            "id": "imap:sent",
            "accountId": "imap",
            "direction": "sent",
            "address": "imap@example.test",
            "subject": "Review request",
            "date": now - 10_000,
            "messageId": "<sent@example.test>"
        });
        let sent_gmail = json!({
            "id": "gmail:sent",
            "accountId": "gmail",
            "direction": "sent",
            "address": "gmail@example.test",
            "subject": "Review request",
            "date": now - 10_000,
            "threadId": "thread-1"
        });
        let sent_missing = json!({
            "id": "imap:missing",
            "accountId": "imap",
            "direction": "sent",
            "address": "imap@example.test",
            "subject": "No anchor",
            "date": now - 10_000
        });
        seed(&store, "mail", "imap:sent", sent_imap);
        seed(&store, "mail", "gmail:sent", sent_gmail);
        seed(&store, "mail", "imap:missing", sent_missing);

        store
            .put_reply_reminder_preferences(json!({ "time": "14:30", "weekdaysOnly": true }))
            .unwrap();
        let boot = store.bootstrap().unwrap();
        assert_eq!(
            boot.reply_reminder_preferences.unwrap(),
            json!({ "time": "14:30", "weekdaysOnly": true })
        );

        let r_imap = store.upsert_sent_reply_reminder("imap:sent", due).unwrap();
        let r_gmail = store.upsert_sent_reply_reminder("gmail:sent", due).unwrap();
        let r_missing = store.upsert_sent_reply_reminder("imap:missing", due).unwrap();
        // Upserting same sent message reuses its reminder ID.
        let r_imap_again = store.upsert_sent_reply_reminder("imap:sent", due).unwrap();
        assert_eq!(r_imap["id"], r_imap_again["id"]);

        let imap_id = r_imap["id"].as_str().unwrap().to_owned();
        let gmail_id = r_gmail["id"].as_str().unwrap().to_owned();
        let missing_id = r_missing["id"].as_str().unwrap().to_owned();

        store
            .reschedule_reply_reminder(&imap_id, due + 1_000)
            .unwrap();

        // Noise messages that must NOT clear the reminder: own address, outgoing, older, dupe, wrong account.
        for item in [
            json!({ "id": "imap:self", "accountId": "imap", "direction": "received", "address": "GMAIL@example.test", "date": now - 9_000, "inReplyTo": "<sent@example.test>", "messageId": "<self@example.test>" }),
            json!({ "id": "imap:outgoing", "accountId": "imap", "direction": "sent", "address": "team@example.test", "date": now - 9_000, "inReplyTo": "<sent@example.test>", "messageId": "<out@example.test>" }),
            json!({ "id": "imap:old", "accountId": "imap", "direction": "received", "address": "team@example.test", "date": now - 11_000, "inReplyTo": "<sent@example.test>", "messageId": "<dupe@example.test>" }),
            json!({ "id": "imap:dupe", "accountId": "imap", "direction": "received", "address": "team@example.test", "date": now - 9_000, "inReplyTo": "<sent@example.test>", "messageId": "<dupe@example.test>" }),
            json!({ "id": "gmail:other", "accountId": "gmail", "direction": "received", "address": "team@example.test", "date": now - 9_000, "inReplyTo": "<sent@example.test>", "messageId": "<other@example.test>" }),
        ] {
            let id = item["id"].as_str().unwrap().to_owned();
            seed(&store, "mail", &id, item);
        }

        let before = store.reply_reminders().unwrap();
        assert_eq!(
            before.iter().find(|r| r["id"] == imap_id).unwrap()["dueAt"],
            due + 1_000
        );
        assert!(before.iter().all(|r| r.get("reply").is_none_or(Value::is_null)));

        // Real replies clear IMAP (by inReplyTo) and Gmail (by threadId), leaving missing-anchor pending.
        seed(
            &store,
            "mail",
            "imap:reply",
            json!({ "id": "imap:reply", "accountId": "imap", "direction": "received", "address": "team@example.test", "date": now - 8_000, "inReplyTo": "<sent@example.test>", "messageId": "<reply@example.test>" }),
        );
        seed(
            &store,
            "mail",
            "imap:reply-copy",
            json!({ "id": "imap:reply-copy", "accountId": "imap", "direction": "received", "address": "team@example.test", "date": now - 7_999, "inReplyTo": "<sent@example.test>", "messageId": "<reply@example.test>" }),
        );
        seed(
            &store,
            "mail",
            "gmail:reply",
            json!({ "id": "gmail:reply", "accountId": "gmail", "direction": "received", "address": "team@example.test", "date": now - 8_000, "threadId": "thread-1", "messageId": "<greply@example.test>" }),
        );

        let after = store.reply_reminders().unwrap();
        assert_eq!(
            after.iter().find(|r| r["id"] == imap_id).unwrap()["reply"]["id"],
            "imap:reply"
        );
        assert_eq!(
            after.iter().find(|r| r["id"] == gmail_id).unwrap()["reply"]["id"],
            "gmail:reply"
        );
        assert!(
            after
                .iter()
                .find(|r| r["id"] == missing_id)
                .unwrap()
                .get("reply")
                .is_none_or(Value::is_null)
        );

        // Cleared reply persists even if the reply message is later removed.
        remove_seed(&store, "mail", "imap:reply");
        let persisted = store.reply_reminders().unwrap();
        assert_eq!(
            persisted.iter().find(|r| r["id"] == imap_id).unwrap()["reply"]["id"],
            "imap:reply"
        );
        // Rescheduling an already-cleared reminder returns NOT_FOUND.
        assert!(store.reschedule_reply_reminder(&imap_id, due + 2_000).is_err());

        // Deleting removes it cleanly.
        store.delete_reply_reminder(&missing_id).unwrap();
        let remaining = store.reply_reminders().unwrap();
        assert!(!remaining.iter().any(|r| r["id"] == missing_id));

        // Removing an account removes its reminders while preserving other accounts' reminders.
        assert!(store.remove_account("gmail").unwrap().is_ok());
        let after_remove = store.reply_reminders().unwrap();
        assert!(!after_remove.iter().any(|r| r["id"] == gmail_id));
        assert!(after_remove.iter().any(|r| r["id"] == imap_id));
    }
}
