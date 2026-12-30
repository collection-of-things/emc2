use std::collections::{HashMap, HashSet};

use super::*;

const KINDS: &[&str] = &[
    "upload",
    "attachmentHold",
    "workspaceMailState",
    "savedView",
    "outbox",
    "availability",
    "calendarOffer",
    "calendarOperation",
    "commitment",
    "googleCalendar",
    "googleCalendarWindow",
    "calendarEvent",
    "project",
    "decision",
    "coverage",
    "proposal",
    "agent",
    "agentProvider",
    "agentAutomation",
    "attentionTriage",
    "attentionTriageMeta",
    "attachment",
    "config",
    "maintenance",
    "compose",
    "privacyWords",
    "replyReminder",
    "replyReminderPreferences",
    "notificationPolicy",
    "historyImport",
    "autoLabel",
    "autoLabelRun",
    "account",
    "mail",
    "mailSummary",
    "label",
    "rule",
    "meta",
    "mcp",
    "draft",
    "contact",
    "recentRecipient",
    "hiddenSuggestion",
];

pub const BUSY: &str = "Storage is busy with another reader. Try maintenance after it closes.";

impl Store {
    pub fn compact(&self) -> Result<Value> {
        let mut writer = self.open_writer()?;
        let checkpoint = |db: &Connection| -> Result<()> {
            let busy: i64 =
                db.query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |row| row.get(0))?;
            ensure!(busy == 0, BUSY);
            Ok(())
        };
        let size = |db: &Connection| -> Result<u64> {
            let pages: i64 = db.query_row("PRAGMA page_count", [], |row| row.get(0))?;
            let page_size: i64 = db.query_row("PRAGMA page_size", [], |row| row.get(0))?;
            Ok(u64::try_from(
                pages
                    .checked_mul(page_size)
                    .context("Invalid database size")?,
            )?)
        };
        checkpoint(&writer)?;
        let before = size(&writer)?;
        let tx = writer.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let (removed, skipped) = self.compact_attachments(&tx)?;
        tx.commit()?;
        let tx = writer.transaction_with_behavior(TransactionBehavior::Immediate)?;
        self.compact_uploads(&tx)?;
        tx.commit()?;
        let free: i64 = writer.query_row("PRAGMA freelist_count", [], |row| row.get(0))?;
        if free != 0 {
            writer.execute_batch("VACUUM")?;
        }
        checkpoint(&writer)?;
        let mut report = json!({
            "beforeBytes":before, "afterBytes":size(&writer)?,
            "removedAttachments":removed, "vacuumed":free != 0
        });
        if let Some(skipped) = skipped {
            report["cleanupSkipped"] = skipped.into();
        }
        Ok(report)
    }

    fn compact_attachments(&self, db: &Connection) -> Result<(usize, Option<&'static str>)> {
        let mut kinds = db.prepare("SELECT DISTINCT kind FROM records")?;
        for row in kinds.query_map([], |row| row.get::<_, String>(0))? {
            if !KINDS.contains(&row?.as_str()) {
                return Ok((0, Some("unknown-record-kind")));
            }
        }
        let mut references = HashSet::new();
        let mut records = db.prepare("SELECT id,value FROM records WHERE kind='mail'")?;
        let mut rows = records.query([])?;
        while let Some(row) = rows.next()? {
            let id: String = row.get(0)?;
            let mail = decrypt(&self.cipher, &row.get::<_, String>(1)?)?;
            if mail["id"] != id || !mail["accountId"].is_string() {
                return Ok((0, Some("incomplete-mail-metadata")));
            }
            let Some(files) = mail["attachments"].as_array() else {
                return Ok((0, Some("incomplete-mail-metadata")));
            };
            for file in files {
                let Some(key) = file["id"].as_str().filter(|id| !id.is_empty()) else {
                    return Ok((0, Some("incomplete-mail-metadata")));
                };
                references.insert(format!("{id}:{key}"));
            }
        }
        let mut records = db.prepare("SELECT id,value FROM records WHERE kind='attachment'")?;
        let mut rows = records.query([])?;
        let mut orphans = Vec::new();
        while let Some(row) = rows.next()? {
            let id: String = row.get(0)?;
            let file = decrypt(&self.cipher, &row.get::<_, String>(1)?)?;
            if !file["accountId"].is_string() || !file["content"].is_string() {
                return Ok((0, Some("incomplete-attachment-metadata")));
            }
            if !references.contains(&id) {
                orphans.push(id);
            }
        }
        for id in &orphans {
            remove_record(db, "attachment", id)?;
        }
        Ok((orphans.len(), None))
    }

    fn compact_uploads(&self, db: &Connection) -> Result<()> {
        fn retain_references(value: &Value, uploads: &mut HashMap<String, Value>) {
            match value {
                Value::String(id) => {
                    uploads.remove(id);
                }
                Value::Array(values) => values.iter().for_each(|v| retain_references(v, uploads)),
                Value::Object(values) => {
                    values.values().for_each(|v| retain_references(v, uploads))
                }
                _ => {}
            }
        }
        let mut uploads = HashMap::new();
        let mut records = db.prepare("SELECT id,value FROM records WHERE kind='upload'")?;
        let mut rows = records.query([])?;
        while let Some(row) = rows.next()? {
            uploads.insert(
                row.get::<_, String>(0)?,
                decrypt(&self.cipher, &row.get::<_, String>(1)?)?,
            );
        }
        if uploads.is_empty() {
            return Ok(());
        }
        let mut records = db.prepare("SELECT value FROM records WHERE kind!='upload'")?;
        let mut rows = records.query([])?;
        while let Some(row) = rows.next()? {
            retain_references(
                &decrypt(&self.cipher, &row.get::<_, String>(0)?)?,
                &mut uploads,
            );
        }
        let cutoff = now_millis()?.saturating_sub(3_600_000);
        for (id, upload) in uploads {
            if upload["createdAt"].as_u64().is_some_and(|at| at <= cutoff) {
                db.execute("DELETE FROM attachment_chunks WHERE id=?1", [&id])?;
                remove_record(db, "upload", &id)?;
            }
        }
        Ok(())
    }
}
