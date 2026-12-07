use super::*;
use crate::providers::same_account;

impl Store {
    pub fn upload_attachment(
        &self,
        account: &Value,
        metadata: &Value,
        bytes: &[u8],
    ) -> Result<Result<Value, &'static str>> {
        let account_id = account["id"].as_str().context("Missing account identity")?;
        let mut writer = self.open_writer()?;
        let db = writer.transaction_with_behavior(TransactionBehavior::Immediate)?;
        if !get(&self.cipher, &db, "account", account_id)?
            .is_some_and(|current| crate::providers::same_account(&current, account))
        {
            return Ok(Err("Attachment upload identity or length changed."));
        }
        let saved = self.write_attachment_upload(&db, account, metadata, bytes)?;
        if saved.is_ok() {
            db.commit()?;
        }
        Ok(saved)
    }

    pub fn cache_downloaded_attachment(
        &self,
        account: &Value,
        source: &Value,
        file: &Value,
        bytes: &[u8],
    ) -> Result<Result<(), &'static str>> {
        let mut writer = self.open_writer()?;
        let db = writer.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let id = crate::providers::string(&source["id"])?;
        let account_id = crate::providers::string(&account["id"])?;
        let changed = "Account or attachment identity changed. Download was not cached.";
        let Some(mut mail) = get(&self.cipher, &db, "mail", &id)? else {
            return Ok(Err(changed));
        };
        if !["accountId", "remoteId", "messageId", "mailbox"]
            .iter()
            .all(|key| mail[*key] == source[*key])
            || !get(&self.cipher, &db, "account", &account_id)?
                .is_some_and(|current| same_account(&current, account))
        {
            return Ok(Err(changed));
        }
        let Some(current) = mail["attachments"]
            .as_array_mut()
            .and_then(|files| files.iter_mut().find(|current| *current == file))
        else {
            return Ok(Err(changed));
        };
        let metadata = json!({"filename":file["filename"], "contentType":file["contentType"]});
        let saved = match self.write_attachment_upload(&db, account, &metadata, bytes)? {
            Ok(saved) => saved,
            Err(message) => return Ok(Err(message)),
        };
        current["unavailable"] = false.into();
        current["uploadId"] = saved["id"].clone();
        current["size"] = saved["size"].clone();
        current["sizeIsEstimate"] = false.into();
        self.put_record(&db, "mail", &id, &mail)?;
        db.commit()?;
        Ok(Ok(()))
    }

    fn write_attachment_upload(
        &self,
        db: &Connection,
        account: &Value,
        metadata: &Value,
        bytes: &[u8],
    ) -> Result<Result<Value, &'static str>> {
        let account_id = account["id"].as_str().context("Missing account identity")?;
        let inventory = all(&self.cipher, db, "upload")?;
        let occupied = |upload: &Value| {
            let size = upload["size"].as_u64().unwrap_or_default();
            if upload["complete"] == true {
                size
            } else {
                size.max(upload["reservedBytes"].as_u64().unwrap_or(35 * 1024 * 1024))
            }
        };
        let per_account = inventory
            .iter()
            .filter(|upload| upload["accountId"] == account_id)
            .map(occupied)
            .fold(25 * 1024 * 1024, u64::saturating_add);
        let total = inventory
            .iter()
            .map(occupied)
            .fold(25 * 1024 * 1024, u64::saturating_add);
        if inventory.len() >= 2000 || per_account > 256 * 1024 * 1024 || total > 1024 * 1024 * 1024
        {
            return Ok(Err(
                "Attachment storage limit reached. Discard unused drafts and compact storage.",
            ));
        }
        db.execute_batch("CREATE TABLE IF NOT EXISTS attachment_chunks (id TEXT, seq INTEGER, value TEXT NOT NULL, PRIMARY KEY(id,seq))")?;
        let id = Uuid::new_v4().to_string();
        for (seq, chunk) in bytes.chunks(65_536).enumerate() {
            let ciphertext = encrypt(&self.cipher, &Value::String(STANDARD.encode(chunk)))?;
            db.execute(
                "INSERT INTO attachment_chunks VALUES (?,?,?)",
                params![id, seq as i64, ciphertext],
            )?;
        }
        let mut record = metadata.clone();
        record["size"] = bytes.len().into();
        record["accountId"] = account["id"].clone();
        record["reservedBytes"] = (25 * 1024 * 1024).into();
        record["complete"] = true.into();
        record["createdAt"] = now_millis()?.into();
        self.put_record(db, "upload", &id, &record)?;
        Ok(Ok(
            json!({"id":id,"filename":record["filename"],"contentType":record["contentType"],"size":bytes.len()}),
        ))
    }
}
