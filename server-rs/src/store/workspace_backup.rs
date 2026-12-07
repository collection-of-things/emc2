use std::collections::{HashMap, HashSet};

use super::*;
use crate::workspace_backup as backup;

impl Store {
    pub fn capture_workspace_backup(&self) -> Result<Value> {
        let mut reader = self.reader()?;
        let db = reader.db.transaction()?;
        let accounts = all(&self.cipher, &db, "account")?
            .into_iter()
            .map(|row| json!({"id":row["id"], "email":row["email"], "provider":row["provider"]}))
            .collect::<Vec<_>>();
        let mut records = Vec::new();
        let mut counts = backup::counts();
        let mut retained_bytes = 0;
        let mut retain =
            |retained_bytes: &mut usize, kind: &str, id: Value, value: Value| -> Result<()> {
                *retained_bytes += wire_json::encode(&value).len();
                ensure!(
                    *retained_bytes <= backup::MAX_BYTES * 7 / 10,
                    "Backup exceeds the 128 MiB file limit."
                );
                ensure!(
                    records.len() < 100_000,
                    "Invalid backup records. Nothing was imported."
                );
                counts[kind] = (counts[kind].as_u64().unwrap() + 1).into();
                records.push(json!({"kind":kind, "id":id, "value":value}));
                Ok(())
            };
        for kind in &backup::KINDS[..6] {
            let mut statement = db.prepare_cached("SELECT value FROM records WHERE kind = ?")?;
            let mut rows = statement.query([kind])?;
            while let Some(row) = rows.next()? {
                let mut value = decrypt(&self.cipher, row.get_ref(0)?.as_str()?)?;
                let account = value["accountId"].as_str().unwrap_or_default().to_owned();
                let content = if value
                    .get("payload")
                    .is_some_and(|payload| payload.get("body").is_some())
                {
                    &mut value["payload"]
                } else {
                    &mut value
                };
                if let Some(files) = content.get_mut("attachments").and_then(Value::as_array_mut) {
                    let mut included = retained_bytes;
                    for file in files {
                        let Some(id) = file["id"].as_str() else {
                            continue;
                        };
                        let meta =
                            get(&self.cipher, &db, "upload", id)?.context("Attachment changed")?;
                        ensure!(
                            meta["complete"] == true
                                && meta["accountId"] == account
                                && ["filename", "contentType", "size"]
                                    .into_iter()
                                    .all(|field| meta[field] == file[field]),
                            "Attachment changed"
                        );
                        let size = meta["size"].as_u64().context("Attachment changed")?;
                        ensure!(
                            size <= backup::ATTACHMENT_BYTES as u64,
                            "Attachment changed"
                        );
                        included += size.div_ceil(3) as usize * 4;
                        ensure!(
                            included <= backup::MAX_BYTES * 7 / 10,
                            "Backup exceeds the 128 MiB file limit."
                        );
                        let bytes = self
                            .upload_bytes(&db, id, &meta)
                            .context("Attachment bytes are incomplete. Backup was not created.")?;
                        *file = json!({"filename":file["filename"], "contentType":file["contentType"], "content":STANDARD.encode(bytes)});
                    }
                }
                retain(&mut retained_bytes, kind, value["id"].clone(), value)?;
            }
        }
        if let Some(mut compose) = get(&self.cipher, &db, "compose", "preferences")? {
            if let Some(files) = compose["templates"].take().as_array_mut() {
                for value in files {
                    retain(
                        &mut retained_bytes,
                        "template",
                        value["id"].clone(),
                        value.take(),
                    )?;
                }
            }
            if let Some(signatures) = compose["signatures"].take().as_object_mut() {
                for (id, value) in signatures {
                    retain(
                        &mut retained_bytes,
                        "signature",
                        id.clone().into(),
                        json!({"accountId":id, "body":value.take()}),
                    )?;
                }
            }
        }
        let mut flags = serde_json::Map::new();
        for state in all(&self.cipher, &db, "workspaceMailState")? {
            flags.insert(
                state["id"]
                    .as_str()
                    .context("Invalid workspace mail ID")?
                    .to_owned(),
                state,
            );
        }
        {
            let mut statement =
                db.prepare_cached("SELECT value FROM records WHERE kind = 'mail'")?;
            let mut rows = statement.query([])?;
            while let Some(row) = rows.next()? {
                let mail = decrypt(&self.cipher, row.get_ref(0)?.as_str()?)?;
                if mail["pinned"] == true
                    || !mail["snoozedUntil"].is_null()
                    || !mail["handled"].is_null()
                {
                    let mut value = json!({"id":mail["id"], "accountId":mail["accountId"], "snoozedUntil":mail["snoozedUntil"]});
                    for field in ["pinned", "handled"] {
                        if let Some(entry) = mail.get(field).filter(|entry| !entry.is_null()) {
                            value[field] = entry.clone();
                        }
                    }
                    flags.insert(
                        mail["id"]
                            .as_str()
                            .context("Invalid workspace mail ID")?
                            .to_owned(),
                        value,
                    );
                }
            }
        }
        for (id, value) in flags {
            retain(&mut retained_bytes, "workspaceMailState", id.into(), value)?;
        }
        db.commit()?;
        let app: Value = serde_json::from_str(include_str!("../../../package.json"))?;
        let created = chrono::DateTime::from_timestamp_millis(now_millis()? as i64)
            .context("Invalid backup timestamp")?
            .to_rfc3339_opts(chrono::SecondsFormat::Millis, true);
        let payload = backup::validate(json!({
            "manifest":{"formatVersion":1, "appVersion":app["version"], "createdAt":created, "counts":counts},
            "accounts":accounts, "records":records,
        }))?;
        let mut prepared = payload.clone();
        ensure!(
            backup::prepare(&mut prepared, &accounts)? == 0,
            "Backup contains retained work for a removed account. Reassign or remove that work before exporting."
        );
        Ok(payload)
    }

    pub fn merge_workspace_backup(&self, mut payload: Value, commit: bool) -> Result<Value> {
        if commit {
            let mut writer = self.open_writer()?;
            let db = writer.transaction_with_behavior(TransactionBehavior::Immediate)?;
            let preview = self.merge_backup_records(&db, &mut payload, true)?;
            db.commit()?;
            Ok(preview)
        } else {
            let mut reader = self.reader()?;
            let db = reader.db.transaction()?;
            let preview = self.merge_backup_records(&db, &mut payload, false)?;
            db.commit()?;
            Ok(preview)
        }
    }

    fn merge_backup_records(
        &self,
        db: &Connection,
        payload: &mut Value,
        commit: bool,
    ) -> Result<Value> {
        let accounts = all(&self.cipher, db, "account")?;
        let missing = backup::prepare(payload, &accounts)?;
        ensure!(
            !commit || missing == 0,
            "Connect each backup account first, with one matching email address and provider. Nothing was imported."
        );
        let mut compose = get(&self.cipher, db, "compose", "preferences")?
            .unwrap_or_else(crate::http::settings::empty_compose);
        let template_ids = compose["templates"]
            .as_array()
            .context("Invalid compose preferences")?
            .iter()
            .filter_map(|item| item["id"].as_str())
            .map(str::to_owned)
            .collect::<HashSet<_>>();
        let mut drafts = all(&self.cipher, db, "draft")?
            .into_iter()
            .map(|draft| {
                (
                    draft["id"].as_str().unwrap_or_default().to_owned(),
                    draft["accountId"].as_str().unwrap_or_default().to_owned(),
                )
            })
            .collect::<HashMap<_, _>>();
        let mut templates = template_ids.clone();
        let records = payload["records"]
            .as_array_mut()
            .context("Invalid backup records")?;
        for row in records.iter() {
            let id = row["id"].as_str().unwrap();
            match row["kind"].as_str() {
                Some("draft") => {
                    drafts
                        .entry(id.to_owned())
                        .or_insert_with(|| row["value"]["accountId"].as_str().unwrap().to_owned());
                }
                Some("template") => {
                    templates.insert(id.to_owned());
                }
                _ => {}
            }
        }
        let mut totals = HashMap::new();
        for account in drafts.values() {
            let count = totals.entry(account).or_insert(0);
            *count += 1;
            ensure!(
                *count <= drafts::MAX_DRAFTS_PER_ACCOUNT,
                "Backup would exceed the 100-draft account limit. Remove drafts before importing. Nothing was imported."
            );
        }
        ensure!(
            templates.len() <= 50,
            "Backup would exceed the 50-template limit. Remove templates before importing. Nothing was imported."
        );
        let mut added = backup::counts();
        let mut skipped = backup::counts();
        let mut templates = template_ids;
        for row in records {
            let fields = row.as_object_mut().unwrap();
            let kind = fields.shift_remove("kind").unwrap();
            let kind = kind.as_str().unwrap();
            let id = fields.shift_remove("id").unwrap();
            let id = id.as_str().unwrap();
            let value = fields.get_mut("value").unwrap();
            let mail = if kind == "workspaceMailState" {
                get(&self.cipher, db, "mail", id)?
            } else {
                None
            };
            let exists = match kind {
                "template" => !templates.insert(id.to_owned()),
                "signature" => compose["signatures"].get(id).is_some(),
                "workspaceMailState" => {
                    get(&self.cipher, db, kind, id)?.is_some()
                        || mail.as_ref().is_some_and(|mail| {
                            mail["pinned"] == true
                                || mail.get("snoozedUntil").is_none_or(|v| !v.is_null())
                                || !mail["handled"].is_null()
                        })
                }
                _ => db
                    .query_row(
                        "SELECT 1 FROM records WHERE kind=? AND id=?",
                        params![kind, id],
                        |_| Ok(()),
                    )
                    .optional()?
                    .is_some(),
            };
            let counts = if exists { &mut skipped } else { &mut added };
            counts[kind] = (counts[kind].as_u64().unwrap() + 1).into();
            if exists {
                continue;
            }
            match kind {
                "template" => compose["templates"]
                    .as_array_mut()
                    .unwrap()
                    .push(value.take()),
                "signature" => {
                    compose["signatures"]
                        .as_object_mut()
                        .context("Invalid compose preferences")?
                        .insert(id.to_owned(), value["body"].take());
                }
                _ if !commit => {}
                "workspaceMailState" => {
                    if let Some(mut mail) =
                        mail.filter(|mail| mail["accountId"] == value["accountId"])
                    {
                        let fields = mail.as_object_mut().context("Invalid mail record")?;
                        for field in ["pinned", "snoozedUntil", "handled"] {
                            if let Some(value) = value.get_mut(field) {
                                fields.insert(field.into(), value.take());
                            } else if field == "pinned" {
                                fields.shift_remove(field);
                            }
                        }
                        self.put_record(db, "mail", id, &mail)?;
                    } else {
                        self.put_record(db, kind, id, value)?;
                    }
                }
                _ => {
                    if matches!(kind, "draft" | "proposal") {
                        let account = value["accountId"].as_str().unwrap().to_owned();
                        let content = if kind == "draft" {
                            &mut *value
                        } else {
                            &mut value["payload"]
                        };
                        if let Some(files) =
                            content.get_mut("attachments").and_then(Value::as_array_mut)
                        {
                            for file in files {
                                *file = self.restore_backup_upload(db, &account, file)?;
                            }
                        }
                    }
                    self.put_record(db, kind, id, value)?;
                }
            }
        }
        if commit {
            self.put_record(db, "compose", "preferences", &compose)?;
        }
        Ok(
            json!({"manifest": payload["manifest"], "added": added, "skipped": skipped, "missingAccounts": missing}),
        )
    }

    fn restore_backup_upload(&self, db: &Connection, account: &str, file: &Value) -> Result<Value> {
        let content = STANDARD.decode(
            file["content"]
                .as_str()
                .context("Invalid backup attachment")?,
        )?;
        let size = content.len() as u64;
        let inventory = all(&self.cipher, db, "upload")?;
        let occupied = |item: &Value| {
            let size = item["size"].as_u64().unwrap_or_default();
            if item["complete"] == true {
                size
            } else {
                size.max(item["reservedBytes"].as_u64().unwrap_or(35 * 1024 * 1024))
            }
        };
        let per_account = inventory
            .iter()
            .filter(|item| item["accountId"] == account)
            .map(occupied)
            .sum::<u64>();
        let total = inventory.iter().map(occupied).sum::<u64>();
        ensure!(
            inventory.len() < 2000
                && per_account.saturating_add(size) <= 256 * 1024 * 1024
                && total.saturating_add(size) <= 1024 * 1024 * 1024,
            "Attachment storage limit reached. Discard unused drafts and compact storage."
        );
        let id = Uuid::new_v4().to_string();
        for (seq, chunk) in content.chunks(65_536).enumerate() {
            let encrypted = encrypt(&self.cipher, &Value::String(STANDARD.encode(chunk)))?;
            db.execute(
                "INSERT INTO attachment_chunks VALUES (?,?,?)",
                params![id, seq as i64, encrypted],
            )?;
        }
        self.put_record(
            db,
            "upload",
            &id,
            &json!({
                "accountId":account, "filename":file["filename"], "contentType":file["contentType"],
                "size":size, "reservedBytes":size, "complete":true, "createdAt":now_millis()?,
            }),
        )?;
        Ok(
            json!({"id":id, "filename":file["filename"], "contentType":file["contentType"], "size":size}),
        )
    }
}
