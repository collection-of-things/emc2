use chrono::{DateTime, SecondsFormat, Utc};
use laravel::http::StatusCode;

use super::*;
use crate::{
    providers::{Incoming, same_account, string},
    workspace_edits::Rejected,
};

impl Store {
    pub fn content_source(&self, id: &str) -> Result<Option<(Value, Option<Value>)>> {
        let mut reader = self.reader()?;
        let db = reader.db.transaction()?;
        let Some(mail) = get(&self.cipher, &db, "mail", id)? else {
            return Ok(None);
        };
        let account = get(&self.cipher, &db, "account", &string(&mail["accountId"])?)?;
        Ok(Some((mail, account)))
    }

    pub fn save_recovered_content(
        &self,
        account: &Value,
        source: &Value,
        incoming: Incoming,
        images_only: bool,
    ) -> Result<Value> {
        let mut writer = self.open_writer()?;
        let db = writer.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let id = string(&source["id"])?;
        let changed = || {
            Rejected(
                StatusCode::BAD_REQUEST,
                "Email identity changed. Content was not cached.",
            )
        };
        let mut mail = get(&self.cipher, &db, "mail", &id)?.ok_or_else(changed)?;
        if !["accountId", "remoteId", "messageId", "mailbox"]
            .iter()
            .all(|key| mail[*key] == source[*key])
            || !get(&self.cipher, &db, "account", &string(&account["id"])?)?
                .is_some_and(|current| same_account(&current, account))
        {
            return Err(changed().into());
        }
        if mail.get("images").is_none() {
            mail["images"] = incoming.mail["images"].clone();
        }
        if !images_only {
            let recover = crate::message_content::needs_embedded_recovery(&mail);
            if recover || mail.get("html").is_none() {
                mail["html"] = incoming.mail["html"].clone();
            }
            if recover || mail["attachments"].is_null() {
                mail["attachments"] = incoming.mail["attachments"].clone();
                for (attachment_id, attachment) in incoming.attachments {
                    let parsed = string(&incoming.mail["id"])?;
                    let suffix = attachment_id
                        .strip_prefix(&parsed)
                        .context("Invalid attachment identity")?;
                    self.put_record(&db, "attachment", &format!("{id}{suffix}"), &attachment)?;
                }
            }
            if mail["invitation"].is_null()
                && let Some(invitation) = incoming.mail.get("invitation")
            {
                mail["invitation"] = invitation.clone();
            }
        }
        self.put_record(&db, "mail", &id, &mail)?;
        db.commit()?;
        Ok(mail)
    }

    pub fn provider_search_source(
        &self,
        id: &str,
    ) -> Result<
        Option<(
            Value,
            std::collections::HashSet<String>,
            std::collections::HashSet<String>,
        )>,
    > {
        let mut reader = self.reader()?;
        let db = reader.db.transaction()?;
        let Some(account) = get(&self.cipher, &db, "account", id)? else {
            return Ok(None);
        };
        let mut statement =
            db.prepare_cached("SELECT id, value FROM records WHERE kind = 'mail'")?;
        let mut rows = statement.query([])?;
        let mut ids = std::collections::HashSet::new();
        let mut message_ids = std::collections::HashSet::new();
        while let Some(row) = rows.next()? {
            let mail = decrypt(&self.cipher, row.get_ref(1)?.as_str()?)?;
            if mail["accountId"] == account["id"] {
                ids.insert(row.get(0)?);
                if let Ok(remote_id) = string(&mail["remoteId"])
                    && !remote_id.is_empty()
                {
                    ids.insert(format!("{id}:{remote_id}"));
                }
                if let Ok(message_id) = string(&mail["messageId"])
                    && !message_id.is_empty()
                {
                    message_ids.insert(message_id);
                }
            }
        }
        Ok(Some((account, ids, message_ids)))
    }

    pub fn import_provider_search(
        &self,
        account: &Value,
        messages: Vec<Incoming>,
    ) -> Result<usize> {
        let mut writer = self.open_writer()?;
        let db = writer.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let account_id = string(&account["id"])?;
        if !get(&self.cipher, &db, "account", &account_id)?
            .is_some_and(|current| same_account(&current, account))
        {
            return Err(Rejected(
                StatusCode::BAD_REQUEST,
                "Account changed during search. Nothing was imported.",
            )
            .into());
        }
        let rules = all(&self.cipher, &db, "rule")?;
        let mut imported = 0;
        for Incoming {
            mut mail,
            attachments,
        } in messages
        {
            let id = string(&mail["id"])?;
            ensure!(mail["accountId"] == account["id"], "Invalid mail account");
            if get(&self.cipher, &db, "mail", &id)?.is_some() {
                continue;
            }
            mail_summary::sort_incoming(&mut mail, &rules);
            mail["archived"] = (!mail["labelIds"]
                .as_array()
                .is_some_and(|labels| labels.iter().any(|label| label == "INBOX")))
            .into();
            mail["snoozedUntil"] = Value::Null;
            for (attachment_id, attachment) in attachments {
                self.put_record(&db, "attachment", &attachment_id, &attachment)?;
            }
            self.put_record(&db, "mail", &id, &mail)?;
            imported += 1;
        }
        db.commit()?;
        Ok(imported)
    }

    pub fn unsubscribe_source(&self, id: &str) -> Result<Option<Value>> {
        let mut reader = self.reader()?;
        let db = reader.db.transaction()?;
        let Some(mail) = get(&self.cipher, &db, "mail", id)? else {
            return Ok(None);
        };
        let Some(account) = mail["accountId"].as_str() else {
            return Ok(None);
        };
        Ok(get(&self.cipher, &db, "account", account)?.map(|_| mail))
    }

    pub fn unsubscribe_draft(&self, id: &str, source: &Value) -> Result<Option<Value>> {
        let mut writer = self.open_writer()?;
        let db = writer.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let account = source["accountId"].as_str().context("Missing account")?;
        if get(&self.cipher, &db, "account", account)?.is_none()
            || !get(&self.cipher, &db, "mail", id)?.is_some_and(|mail| {
                mail["accountId"] == source["accountId"]
                    && mail["unsubscribe"] == source["unsubscribe"]
            })
        {
            return Ok(None);
        }
        if all(&self.cipher, &db, "draft")?
            .iter()
            .filter(|draft| draft["accountId"] == account)
            .count()
            >= drafts::MAX_DRAFTS_PER_ACCOUNT
        {
            return Err(Rejected(StatusCode::BAD_REQUEST, "Unsubscribe could not be completed. Reopen the email and review before trying again.").into());
        }
        let action = &source["unsubscribe"];
        let id = Uuid::new_v4().to_string();
        let draft = json!({"id":id,"accountId":account,"revision":1,"updatedAt":now_millis()?,"sendUnknown":false,
            "to":[action["address"]],"subject":action["subject"],"body":action["body"]});
        self.put_record(&db, "draft", &id, &draft)?;
        db.commit()?;
        Ok(Some(draft))
    }

    pub fn save_sent_evidence(
        &self,
        account: &Value,
        bound: usize,
        result: Option<(Vec<Incoming>, bool)>,
    ) -> Result<Value> {
        let mut writer = self.open_writer()?;
        let db = writer.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let id = string(&account["id"])?;
        if !get(&self.cipher, &db, "account", &id)?
            .is_some_and(|current| same_account(&current, account))
        {
            return Err(Rejected(StatusCode::CONFLICT, "Account changed during import.").into());
        }
        let mut coverage = json!({"accountId": account["id"], "count": 0, "bound": bound, "observedAt": now_millis()?, "truncated":true});
        if let Some((messages, truncated)) = result {
            coverage["count"] = messages.len().into();
            coverage["truncated"] = truncated.into();
            let mut earliest = None;
            for Incoming {
                mut mail,
                attachments,
            } in messages
            {
                let mail_id = string(&mail["id"])?;
                ensure!(mail["accountId"] == account["id"], "Invalid mail account");
                let date = mail["date"].as_i64().context("Invalid Sent date")?;
                earliest = Some(earliest.map_or(date, |value: i64| value.min(date)));
                let old = get(&self.cipher, &db, "mail", &mail_id)?;
                ensure!(
                    old.as_ref()
                        .is_none_or(|mail| mail["accountId"] == account["id"]),
                    "Invalid mail account"
                );
                let has_inbox = mail["labelIds"]
                    .as_array()
                    .is_some_and(|labels| labels.iter().any(|label| label == "INBOX"));
                let has_unread = mail["labelIds"]
                    .as_array()
                    .is_some_and(|labels| labels.iter().any(|label| label == "UNREAD"));
                let unread = mail["unread"] == true || has_unread;
                let direction = if old.is_some() || has_inbox {
                    "received"
                } else {
                    "sent"
                };
                let old = old.unwrap_or_default();
                for (field, default) in [
                    ("category", json!("other")),
                    ("relevance", json!(1)),
                    ("reason", json!("Sent evidence")),
                    ("unread", json!(unread)),
                    ("archived", json!(!has_inbox)),
                    ("snoozedUntil", Value::Null),
                    ("direction", json!(direction)),
                ] {
                    mail[field] = old
                        .get(field)
                        .filter(|value| !value.is_null())
                        .cloned()
                        .unwrap_or(default);
                }
                for field in ["pinned", "handled", "labelIds", "inboxTabOverride"] {
                    if let Some(value) = old.get(field) {
                        mail[field] = value.clone();
                    }
                }
                for (attachment_id, attachment) in attachments {
                    self.put_record(&db, "attachment", &attachment_id, &attachment)?;
                }
                self.put_record(&db, "mail", &mail_id, &mail)?;
            }
            if let Some(earliest) = earliest {
                coverage["earliest"] = earliest.into();
            }
        } else {
            coverage["error"] =
                "Sent import failed. Existing evidence is retained; coverage is unknown.".into();
        }
        self.put_record(&db, "coverage", &id, &coverage)?;
        db.commit()?;
        Ok(coverage)
    }

    pub fn conversation_source(&self, id: &str) -> Result<(Value, Value)> {
        let mut reader = self.reader()?;
        let db = reader.db.transaction()?;
        let mail = get(&self.cipher, &db, "mail", id)?
            .ok_or(Rejected(StatusCode::BAD_REQUEST, "Message not found."))?;
        let account = get(&self.cipher, &db, "account", &string(&mail["accountId"])?)?
            .ok_or(Rejected(StatusCode::BAD_REQUEST, "Account not found."))?;
        Ok((account, mail))
    }

    pub fn save_conversation(&self, account: &Value, messages: Vec<Incoming>) -> Result<()> {
        let mut writer = self.open_writer()?;
        let db = writer.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let account_id = string(&account["id"])?;
        if !get(&self.cipher, &db, "account", &account_id)?
            .is_some_and(|current| same_account(&current, account))
        {
            return Err(Rejected(StatusCode::CONFLICT, "Account changed during expansion.").into());
        }
        for Incoming {
            mut mail,
            attachments,
        } in messages
        {
            let id = string(&mail["id"])?;
            ensure!(mail["accountId"] == account["id"], "Invalid mail account");
            let old = get(&self.cipher, &db, "mail", &id)?.unwrap_or_default();
            ensure!(
                old.is_null() || old["accountId"] == account["id"],
                "Invalid mail account"
            );
            for (field, default) in [
                ("category", json!("important")),
                ("relevance", json!(2)),
                ("reason", json!("Conversation evidence")),
                (
                    "archived",
                    json!(
                        !mail["labelIds"]
                            .as_array()
                            .is_some_and(|labels| labels.iter().any(|label| label == "INBOX"))
                    ),
                ),
                ("snoozedUntil", Value::Null),
            ] {
                mail[field] = old
                    .get(field)
                    .filter(|value| !value.is_null())
                    .cloned()
                    .unwrap_or(default);
            }
            for field in ["pinned", "handled", "inboxTabOverride"] {
                if let Some(value) = old.get(field) {
                    mail[field] = value.clone();
                }
            }
            for (id, attachment) in attachments {
                self.put_record(&db, "attachment", &id, &attachment)?;
            }
            self.put_record(&db, "mail", &id, &mail)?;
        }
        db.commit()?;
        Ok(())
    }

    pub fn forward(&self, id: &str) -> Result<drafts::Write> {
        let mut reader = self.reader()?;
        let db = reader.db.transaction()?;
        let Some(mail) = get(&self.cipher, &db, "mail", id)? else {
            return Err(Rejected(StatusCode::BAD_REQUEST, "Message not found.").into());
        };
        let account = string(&mail["accountId"])?;
        let mut files = Vec::new();
        let mut omitted = Vec::new();
        for file in mail["attachments"].as_array().into_iter().flatten() {
            let mut accepted = false;
            let filename = file["filename"].clone();
            let content_type = file["contentType"].clone();
            if file["unavailable"] != true && files.len() < 20 {
                if let Some(upload_id) = file["uploadId"].as_str()
                    && get(&self.cipher, &db, "upload", upload_id)?.is_some_and(|saved| {
                        saved["complete"] == true && saved["accountId"] == mail["accountId"]
                    })
                {
                    let reference = json!({"id":upload_id,"filename":filename,"contentType":content_type,"size":file["size"]});
                    files.push(reference);
                    accepted = drafts::attachments(&Value::Array(files.clone())).is_some();
                    if !accepted {
                        files.pop();
                    }
                }
                if !accepted
                    && let Some(file_id) = file["id"].as_str()
                    && let Some(saved) =
                        get(&self.cipher, &db, "attachment", &format!("{id}:{file_id}"))?
                            .filter(|saved| saved["accountId"] == mail["accountId"])
                {
                    let legacy = json!({"filename":filename,"contentType":content_type,"content":saved["content"]});
                    files.push(legacy);
                    accepted = drafts::attachments(&Value::Array(files.clone())).is_some();
                    if !accepted {
                        files.pop();
                    }
                }
            }
            if !accepted {
                omitted.push(format!("- {}", filename.as_str().unwrap_or_default()));
            }
        }
        let date = mail["date"]
            .as_f64()
            .and_then(|value| DateTime::<Utc>::from_timestamp_millis(value as i64))
            .map(|date| date.to_rfc3339_opts(SecondsFormat::Millis, true))
            .unwrap_or_else(|| "Unknown".into());
        let text = |key: &str| mail[key].as_str().unwrap_or("undefined");
        let mut body = format!(
            "\n\n---------- Forwarded message ----------\nFrom: {} <{}>\nDate: {}\nSubject: {}\nTo: {}\n",
            text("sender"),
            text("address"),
            date,
            text("subject"),
            text("to"),
        );
        if let Some(cc) = mail["cc"].as_str().filter(|cc| !cc.is_empty()) {
            body.push_str(&format!("Cc: {cc}\n"));
        }
        body.push('\n');
        if let Some(plain) = mail["body"].as_str().filter(|text| !text.is_empty()) {
            body.push_str(plain);
        } else {
            let formatted =
                crate::native_reader::formatted_text(mail["html"].as_str().unwrap_or_default());
            body.push_str(if formatted.is_empty() {
                text("preview")
            } else {
                &formatted
            });
        }
        if !omitted.is_empty() {
            body.push_str("\n\nAttachments not included:\n");
            body.push_str(&omitted.join("\n"));
        }
        if wire_json::units(&body).take(1_000_001).count() > 1_000_000 {
            return Err(Rejected(
                StatusCode::BAD_REQUEST,
                "Forward exceeds the compose text limit.",
            )
            .into());
        }
        let mut subject = text("subject").to_owned();
        if !subject
            .as_bytes()
            .get(..4)
            .is_some_and(|prefix| prefix.eq_ignore_ascii_case(b"fwd:"))
        {
            subject.insert_str(0, "Fwd: ");
        }
        let subject = wire_json::from_units(
            wire_json::units(&subject)
                .map(|unit| if unit < 32 || unit == 127 { 32 } else { unit })
                .take(998),
        );
        let content = json!({"to":[],"subject":subject,"body":body,"attachments":files});
        db.commit()?;
        drop(reader);
        self.write_draft(&account, None, 0, content.as_object().unwrap().clone())
    }
}
