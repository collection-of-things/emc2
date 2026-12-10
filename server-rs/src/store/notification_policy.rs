use super::{get, Store};
use crate::notification_policy::default_policy;
use crate::workspace_edits::Rejected;
use anyhow::Result;
use laravel::http::StatusCode;
use rusqlite::TransactionBehavior;
use serde_json::{Map, Value};

impl Store {
    pub fn notification_policy(&self, account_id: &str) -> Result<Value> {
        let mut reader = self.reader()?;
        let db = reader.db.transaction()?;
        if get(&self.cipher, &db, "account", account_id)?.is_none() {
            return Err(Rejected(StatusCode::BAD_REQUEST, "Account not found.").into());
        }
        Ok(get(&self.cipher, &db, "notificationPolicy", account_id)?.unwrap_or_else(default_policy))
    }

    pub fn put_notification_policy(&self, account_id: &str, policy: &Value) -> Result<Value> {
        let mut writer = self.open_writer()?;
        let tx = writer.transaction_with_behavior(TransactionBehavior::Immediate)?;
        if get(&self.cipher, &tx, "account", account_id)?.is_none() {
            return Err(Rejected(StatusCode::BAD_REQUEST, "Account not found.").into());
        }
        self.put_record(&tx, "notificationPolicy", account_id, policy)?;
        tx.commit()?;
        Ok(policy.clone())
    }

    pub fn patch_notification_policy(
        &self,
        account_id: &str,
        patch: &Map<String, Value>,
    ) -> Result<Value> {
        let mut writer = self.open_writer()?;
        let tx = writer.transaction_with_behavior(TransactionBehavior::Immediate)?;
        if get(&self.cipher, &tx, "account", account_id)?.is_none() {
            return Err(Rejected(StatusCode::BAD_REQUEST, "Account not found.").into());
        }
        let mut policy =
            get(&self.cipher, &tx, "notificationPolicy", account_id)?.unwrap_or_else(default_policy);
        if let Some(obj) = policy.as_object_mut() {
            for (k, v) in patch {
                obj.insert(k.clone(), v.clone());
            }
        }
        self.put_record(&tx, "notificationPolicy", account_id, &policy)?;
        tx.commit()?;
        Ok(policy)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::notification_policy::{is_eligible, parse_full_policy, parse_patch_policy};
    use rusqlite::Connection;
    use serde_json::json;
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
        let key = [41u8; 32];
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
    fn notification_policy_persists_patches_validates_and_cleans_up_on_account_removal() {
        let (_dir, store) = test_store();
        seed(
            &store,
            "account",
            "acc-a",
            json!({ "id": "acc-a", "provider": "imap", "email": "me@example.test" }),
        );
        seed(
            &store,
            "account",
            "acc-b",
            json!({ "id": "acc-b", "provider": "imap", "email": "other@example.test" }),
        );

        // Unknown account rejected.
        assert!(store.notification_policy("missing").is_err());

        // Default policy returned before any write.
        assert_eq!(store.notification_policy("acc-a").unwrap(), default_policy());

        // PUT normalizes senders and persists.
        let parsed = parse_full_policy(&json!({
            "mode": "attention",
            "quietHours": { "start": "22:00", "end": "07:00", "timeZone": "America/New_York" },
            "senders": ["Priority@EXAMPLE.test"],
            "threads": [{ "kind": "message", "id": "<priority@example.test>" }],
        }))
        .unwrap();
        let saved = store.put_notification_policy("acc-a", &parsed).unwrap();
        assert_eq!(saved["senders"], json!(["priority@example.test"]));
        assert_eq!(store.notification_policy("acc-a").unwrap(), saved);

        // PATCH updates only specified fields.
        let patch = parse_patch_policy(&json!({ "quietHours": Value::Null })).unwrap();
        let patched = store.patch_notification_policy("acc-a", &patch).unwrap();
        assert_eq!(patched["mode"], "attention");
        assert!(patched["quietHours"].is_null());
        assert_eq!(patched["senders"], json!(["priority@example.test"]));

        // Validation rejects bad timezone, equal start/end, unknown fields.
        assert!(parse_full_policy(&json!({
            "mode": "all",
            "quietHours": { "start": "22:00", "end": "07:00", "timeZone": "Not/AZone" },
            "senders": [],
            "threads": [],
        }))
        .is_err());
        assert!(parse_full_policy(&json!({
            "mode": "all",
            "quietHours": { "start": "09:00", "end": "09:00", "timeZone": "UTC" },
            "senders": [],
            "threads": [],
        }))
        .is_err());
        assert!(parse_patch_policy(&json!({ "extra": true })).is_err());

        // Account removal deletes that account's policy without touching others.
        let other = parse_full_policy(&json!({
            "mode": "off",
            "quietHours": Value::Null,
            "senders": [],
            "threads": [],
        }))
        .unwrap();
        store.put_notification_policy("acc-b", &other).unwrap();
        assert!(store.remove_account("acc-a").unwrap().is_ok());
        {
            let reader = store.reader().unwrap();
            assert!(get(&store.cipher, &reader.db, "notificationPolicy", "acc-a")
                .unwrap()
                .is_none());
        }
        assert_eq!(store.notification_policy("acc-b").unwrap(), other);
    }

    #[test]
    fn notification_eligibility_gates_quiet_hours_attention_and_exceptions() {
        let policy = parse_full_policy(&json!({
            "mode": "attention",
            "quietHours": { "start": "22:00", "end": "07:00", "timeZone": "America/New_York" },
            "senders": ["Priority@EXAMPLE.test"],
            "threads": [{ "kind": "message", "id": "<priority@example.test>" }],
        }))
        .unwrap();

        // 2026-01-04T03:00:00Z = 22:00 EST (quiet hours)
        let quiet_ms = 1_767_495_600_000_i64;
        // 2026-01-04T12:00:00Z = 07:00 EST (quiet hours ended)
        let awake_ms = 1_767_528_000_000_i64;

        let normal = json!({ "address": "someone@example.test" });
        let sender_exc = json!({ "address": "Priority@example.test" });
        let thread_exc = json!({
            "address": "promo@example.test",
            "references": ["<priority@example.test>"],
        });

        // During quiet hours: normal primary is suppressed, exceptions pass.
        assert!(!is_eligible(&policy, &normal, quiet_ms, || true));
        assert!(is_eligible(&policy, &sender_exc, quiet_ms, || false));
        assert!(is_eligible(&policy, &thread_exc, quiet_ms, || false));

        // Outside quiet hours: attention mode allows primary, suppresses non-primary.
        assert!(is_eligible(&policy, &normal, awake_ms, || true));
        assert!(!is_eligible(&policy, &normal, awake_ms, || false));

        // Mode off suppresses even sender/thread exceptions.
        let off = parse_full_policy(&json!({
            "mode": "off",
            "quietHours": Value::Null,
            "senders": ["priority@example.test"],
            "threads": [{ "kind": "message", "id": "<priority@example.test>" }],
        }))
        .unwrap();
        assert!(!is_eligible(&off, &sender_exc, awake_ms, || true));
        assert!(!is_eligible(&off, &thread_exc, awake_ms, || true));
    }

    #[test]
    fn arrival_notifications_respect_policy_while_unread_ids_stay_available_for_automation() {
        let (_dir, store) = test_store();
        let account = json!({ "id": "acc-1", "provider": "imap", "email": "me@example.test" });
        seed(&store, "account", "acc-1", account.clone());
        let off = parse_full_policy(&json!({
            "mode": "off",
            "quietHours": Value::Null,
            "senders": [],
            "threads": [],
        }))
        .unwrap();
        store.put_notification_policy("acc-1", &off).unwrap();
        seed(
            &store,
            "mail",
            "acc-1:1",
            json!({
                "id": "acc-1:1",
                "accountId": "acc-1",
                "from": "Sender",
                "address": "sender@example.test",
                "subject": "Hello",
                "preview": "Body",
                "date": "2026-01-04T12:00:00.000Z",
                "unread": true,
                "handled": Value::Null,
            }),
        );

        // Policy off suppresses notifications, but unread_arrival_ids still delivers for automation.
        assert!(store
            .arrival_notifications(&account, &["acc-1:1".to_owned()])
            .unwrap()
            .is_empty());
        assert_eq!(
            store
                .unread_arrival_ids(&account, &["acc-1:1".to_owned()])
                .unwrap(),
            vec!["acc-1:1".to_owned()]
        );

        // In attention mode, known correspondents (previously written to) still trigger alerts
        // even when classified outside Primary, unless a user Teach rule moves them.
        let attention = parse_full_policy(&json!({
            "mode": "attention",
            "quietHours": Value::Null,
            "senders": [],
            "threads": [],
        }))
        .unwrap();
        store.put_notification_policy("acc-1", &attention).unwrap();
        seed(
            &store,
            "mail",
            "acc-1:sent",
            json!({
                "id": "acc-1:sent",
                "accountId": "acc-1",
                "direction": "sent",
                "to": "Known Person <known@example.test>",
                "cc": "",
                "subject": "Hi",
                "preview": "Hello",
                "date": "2026-01-04T11:00:00.000Z",
                "unread": false,
                "handled": Value::Null,
            }),
        );
        seed(
            &store,
            "mail",
            "acc-1:promo-known",
            json!({
                "id": "acc-1:promo-known",
                "accountId": "acc-1",
                "from": "Known Person",
                "address": "known@example.test",
                "subject": "Winter sale 50% off",
                "preview": "Exclusive deal",
                "labelIds": ["CATEGORY_PROMOTIONS"],
                "date": "2026-01-04T12:00:00.000Z",
                "unread": true,
                "handled": Value::Null,
            }),
        );
        seed(
            &store,
            "mail",
            "acc-1:promo-unknown",
            json!({
                "id": "acc-1:promo-unknown",
                "accountId": "acc-1",
                "from": "Shop",
                "address": "promo@example.test",
                "subject": "Winter sale 50% off",
                "preview": "Exclusive deal",
                "labelIds": ["CATEGORY_PROMOTIONS"],
                "date": "2026-01-04T12:00:00.000Z",
                "unread": true,
                "handled": Value::Null,
            }),
        );
        let attention_arrivals = store
            .arrival_notifications(
                &account,
                &[
                    "acc-1:promo-known".to_owned(),
                    "acc-1:promo-unknown".to_owned(),
                ],
            )
            .unwrap();
        assert_eq!(attention_arrivals.len(), 1);
        assert_eq!(attention_arrivals[0]["id"], "acc-1:promo-known");
    }
}
