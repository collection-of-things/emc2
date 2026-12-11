use std::collections::{HashMap, HashSet};

use anyhow::{Context, Result};
use rusqlite::{Connection, TransactionBehavior};
use serde_json::{Value, json};
use uuid::Uuid;

use crate::search::Search;

use super::{Store, all, get, remove_record};

pub const AUTO_LABEL_LIMIT: usize = 12;
pub const AUTO_LABEL_PREVIEW_LIMIT: usize = 10;

pub fn now_ms() -> i64 {
    jiff::Timestamp::now().as_millisecond()
}

pub fn auto_label_order(a: &Value, b: &Value) -> std::cmp::Ordering {
    let ao = a["order"].as_i64().unwrap_or(i64::MAX);
    let bo = b["order"].as_i64().unwrap_or(i64::MAX);
    ao.cmp(&bo)
        .then_with(|| {
            a["createdAt"]
                .as_i64()
                .unwrap_or(0)
                .cmp(&b["createdAt"].as_i64().unwrap_or(0))
        })
        .then_with(|| {
            a["id"]
                .as_str()
                .unwrap_or("")
                .cmp(b["id"].as_str().unwrap_or(""))
        })
}

pub fn ordered_auto_labels(matches: Vec<Value>) -> Option<Value> {
    if matches.is_empty() {
        return None;
    }
    let mut dedup: HashMap<String, Value> = HashMap::new();
    for m in matches {
        if let Some(id) = m["id"].as_str() {
            dedup.insert(id.to_owned(), m);
        }
    }
    let mut list: Vec<Value> = dedup.into_values().collect();
    list.sort_by(auto_label_order);
    Some(Value::Array(list))
}

pub fn assignment(label: &Value, run_id: Option<&str>) -> Value {
    let mut obj = serde_json::Map::new();
    obj.insert("id".into(), label["id"].clone());
    obj.insert("tab".into(), label["tab"].clone());
    obj.insert("createdAt".into(), label["createdAt"].clone());
    if let Some(order) = label.get("order").filter(|v| v.is_i64()) {
        obj.insert("order".into(), order.clone());
    }
    if let Some(run_id) = run_id {
        obj.insert("runId".into(), run_id.into());
    }
    Value::Object(obj)
}

pub fn inbox_candidate(mail: &Value, now: i64) -> bool {
    mail["archived"] != true
        && mail["direction"].as_str() != Some("sent")
        && mail["handled"] != true
        && mail["snoozedUntil"].as_i64().unwrap_or(0) <= now
}

fn mail_record_version(db: &Connection, id: &str) -> Result<Option<String>> {
    let mut stmt =
        db.prepare_cached("SELECT value FROM records WHERE kind = 'mail' AND id = ?1")?;
    let mut rows = stmt.query([id])?;
    if let Some(row) = rows.next()? {
        let value: String = row.get(0)?;
        Ok(Some(value))
    } else {
        Ok(None)
    }
}

#[derive(Clone)]
pub struct PreviewEvidence {
    pub id: String,
    pub version: Option<String>,
    pub matches: bool,
}

#[derive(Clone)]
pub struct PreviewReceipt {
    pub definition: Value,
    pub edit: Option<(String, String)>,
    pub bulk: bool,
    pub label: Value,
    pub rules_snapshot: String,
    pub evidence: Vec<PreviewEvidence>,
    pub expires_at: i64,
}

#[derive(Debug)]
pub enum AutoLabelError {
    NotFound(&'static str),
    Conflict(&'static str),
    Internal,
}

impl From<anyhow::Error> for AutoLabelError {
    fn from(_: anyhow::Error) -> Self {
        Self::Internal
    }
}

impl From<rusqlite::Error> for AutoLabelError {
    fn from(_: rusqlite::Error) -> Self {
        Self::Internal
    }
}

impl Store {
    pub fn public_auto_labels(&self, db: &Connection) -> Result<Vec<Value>> {
        let mut labels = all(&self.cipher, db, "autoLabel")?;
        labels.sort_by(auto_label_order);
        Ok(labels)
    }

    pub fn public_auto_label_runs(&self, db: &Connection) -> Result<Vec<Value>> {
        let mut runs = all(&self.cipher, db, "autoLabelRun")?;
        runs.sort_by(|a, b| {
            b["at"]
                .as_i64()
                .unwrap_or(0)
                .cmp(&a["at"].as_i64().unwrap_or(0))
                .then_with(|| {
                    a["id"]
                        .as_str()
                        .unwrap_or("")
                        .cmp(b["id"].as_str().unwrap_or(""))
                })
        });
        for run in &mut runs {
            if let Some(obj) = run.as_object_mut() {
                obj.shift_remove("mailIds");
            }
        }
        Ok(runs)
    }

    fn account_auto_labels(&self, db: &Connection, account_id: &str) -> Result<Vec<Value>> {
        let mut labels: Vec<Value> = all(&self.cipher, db, "autoLabel")?
            .into_iter()
            .filter(|l| l["accountId"].as_str() == Some(account_id))
            .collect();
        labels.sort_by(auto_label_order);
        Ok(labels)
    }

    fn validate_label_in_db(
        &self,
        db: &Connection,
        definition: &Value,
        edit: Option<&(String, String)>,
        bulk: bool,
    ) -> std::result::Result<(Option<Value>, Value, String), AutoLabelError> {
        let account_id = definition["accountId"]
            .as_str()
            .ok_or(AutoLabelError::Conflict("Account not found."))?;
        let owner = get(&self.cipher, db, "account", account_id)?
            .ok_or(AutoLabelError::Conflict("Account not found."))?;
        let accounts = vec![owner.clone()];
        if definition["match"]["kind"].as_str() == Some("filter") {
            let query = definition["match"]["query"].as_str().unwrap_or("");
            if Search::compile(query, &accounts).is_none() {
                return Err(AutoLabelError::Conflict(
                    "Check the filter syntax before previewing.",
                ));
            }
        }
        if let Some(except) = definition["except"].as_str()
            && Search::compile(except, &accounts).is_none()
        {
            return Err(AutoLabelError::Conflict(
                "Check the exception filter syntax before previewing.",
            ));
        }
        let labels = self.account_auto_labels(db, account_id)?;
        let snapshot = serde_json::to_string(&labels).unwrap_or_default();
        let current = edit.and_then(|(id, rev)| {
            labels
                .iter()
                .find(|l| l["id"].as_str() == Some(id) && l["revision"].as_str() == Some(rev))
                .cloned()
        });
        if edit.is_some() && current.is_none() {
            return Err(AutoLabelError::Conflict(
                "This label changed. Reopen it and preview again.",
            ));
        }
        if bulk
            && current
                .as_ref()
                .is_none_or(|c| c["paused"] == true)
        {
            return Err(AutoLabelError::Conflict(
                "Choose an active Auto Label to apply.",
            ));
        }
        if current.is_none() && labels.len() >= AUTO_LABEL_LIMIT {
            return Err(AutoLabelError::Conflict(
                "You can save up to 12 Auto Labels per account.",
            ));
        }
        let name = definition["name"].as_str().unwrap_or("");
        let current_id = current.as_ref().and_then(|c| c["id"].as_str());
        if labels.iter().any(|l| {
            l["id"].as_str() != current_id
                && l["name"]
                    .as_str()
                    .is_some_and(|n| n.eq_ignore_ascii_case(name))
        }) {
            return Err(AutoLabelError::Conflict(
                "This account already has an Auto Label with that name.",
            ));
        }
        Ok((current, owner, snapshot))
    }

    fn sample_inbox_mail(
        &self,
        db: &Connection,
        account_id: &str,
    ) -> Result<Vec<(Value, Option<String>)>> {
        let now = now_ms();
        let mut stmt = db.prepare_cached("SELECT value FROM records WHERE kind = 'mail'")?;
        let mut rows = stmt.query([])?;
        let mut mail: Vec<(Value, String)> = Vec::new();
        while let Some(row) = rows.next()? {
            let raw: String = row.get(0)?;
            let value = super::decrypt(&self.cipher, &raw)?;
            if value["accountId"].as_str() == Some(account_id) && inbox_candidate(&value, now) {
                mail.push((value, raw));
            }
        }
        mail.sort_by(|(a, _), (b, _)| {
            b["date"]
                .as_i64()
                .unwrap_or(0)
                .cmp(&a["date"].as_i64().unwrap_or(0))
                .then_with(|| {
                    a["id"]
                        .as_str()
                        .unwrap_or("")
                        .cmp(b["id"].as_str().unwrap_or(""))
                })
        });
        mail.truncate(AUTO_LABEL_PREVIEW_LIMIT);
        Ok(mail.into_iter().map(|(m, raw)| (m, Some(raw))).collect())
    }

    pub fn preview_auto_label(
        &self,
        definition: Value,
        edit: Option<(String, String)>,
        bulk: bool,
    ) -> std::result::Result<(PreviewReceipt, Value), AutoLabelError> {
        let db = self.mailbox.lock().unwrap();
        let (current, owner, rules_snapshot) =
            self.validate_label_in_db(&db, &definition, edit.as_ref(), bulk)?;
        let account_id = owner["id"].as_str().unwrap_or("").to_owned();
        let label = if bulk && let Some(curr) = current.clone() {
            curr
        } else {
            let mut obj = current
                .as_ref()
                .and_then(|c| c.as_object().cloned())
                .unwrap_or_default();
            if let Some(def_obj) = definition.as_object() {
                for (k, v) in def_obj {
                    obj.insert(k.clone(), v.clone());
                }
            }
            if definition.get("except").is_none() {
                obj.shift_remove("except");
            }
            let id = current
                .as_ref()
                .and_then(|c| c["id"].as_str())
                .map(str::to_owned)
                .unwrap_or_else(|| Uuid::new_v4().to_string());
            let created_at = current
                .as_ref()
                .and_then(|c| c["createdAt"].as_i64())
                .unwrap_or_else(now_ms);
            obj.insert("id".into(), id.into());
            obj.insert("createdAt".into(), created_at.into());
            obj.insert("revision".into(), Uuid::new_v4().to_string().into());
            Value::Object(obj)
        };

        let accounts = vec![owner];
        let except_matcher = label["except"]
            .as_str()
            .and_then(|q| Search::compile(q, &accounts));
        let filter_matcher = if label["match"]["kind"].as_str() == Some("filter") {
            label["match"]["query"]
                .as_str()
                .and_then(|q| Search::compile(q, &accounts))
        } else {
            None
        };

        let sample = self.sample_inbox_mail(&db, &account_id)?;
        let label_id = label["id"].as_str().unwrap_or("");
        let mut matches = Vec::new();
        let mut changes = Vec::new();
        let mut evidence = Vec::new();

        for (mail, version) in &sample {
            let id = mail["id"].as_str().unwrap_or("").to_owned();
            let excepted = mail["autoLabelExceptions"]
                .as_array()
                .is_some_and(|arr| arr.iter().any(|v| v.as_str() == Some(label_id)))
                || except_matcher
                    .as_ref()
                    .is_some_and(|m| m.matches(mail, false, false));
            let matched = !excepted
                && filter_matcher
                    .as_ref()
                    .is_some_and(|m| m.matches(mail, false, false));
            evidence.push(PreviewEvidence {
                id: id.clone(),
                version: version.clone(),
                matches: matched,
            });
            if matched {
                let subject = mail["subject"].as_str().unwrap_or("").to_owned();
                matches.push(json!({ "id": id, "subject": subject }));
                let already = mail["autoLabels"]
                    .as_array()
                    .is_some_and(|arr| arr.iter().any(|m| m["id"].as_str() == Some(label_id)));
                if !already {
                    changes.push(json!({
                        "id": id,
                        "subject": subject,
                        "date": mail["date"].as_i64().unwrap_or(0),
                    }));
                }
            }
        }

        let token = Uuid::new_v4().to_string();
        let receipt = PreviewReceipt {
            definition,
            edit,
            bulk,
            label,
            rules_snapshot,
            evidence,
            expires_at: now_ms() + 300_000,
        };
        let preview = json!({
            "token": token,
            "examined": sample.len(),
            "matches": matches,
            "changes": changes,
        });
        Ok((receipt, preview))
    }

    pub fn save_auto_label(
        &self,
        receipt: &PreviewReceipt,
        apply_preview: bool,
    ) -> std::result::Result<Value, AutoLabelError> {
        let mut writer = self.open_writer()?;
        let tx = writer.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let (previous, _owner, current_snapshot) =
            self.validate_label_in_db(&tx, &receipt.definition, receipt.edit.as_ref(), receipt.bulk)?;
        let account_id = receipt.label["accountId"].as_str().unwrap_or("");
        let sample_ids: Vec<String> = self
            .sample_inbox_mail(&tx, account_id)?
            .into_iter()
            .filter_map(|(m, _)| m["id"].as_str().map(str::to_owned))
            .collect();
        let evidence_ids: Vec<String> = receipt.evidence.iter().map(|e| e.id.clone()).collect();
        if current_snapshot != receipt.rules_snapshot || sample_ids != evidence_ids {
            return Err(AutoLabelError::Conflict(
                "The preview mail changed. Preview again before saving.",
            ));
        }
        for item in &receipt.evidence {
            if mail_record_version(&tx, &item.id)? != item.version {
                return Err(AutoLabelError::Conflict(
                    "The preview mail changed. Preview again before saving.",
                ));
            }
        }

        let label = &receipt.label;
        let label_id = label["id"].as_str().unwrap_or("");
        let keep_previous = previous.as_ref().is_some_and(|prev| {
            prev["match"] == label["match"] && prev.get("except") == label.get("except")
        });
        let matched_set: HashSet<String> = if apply_preview {
            receipt
                .evidence
                .iter()
                .filter(|e| e.matches)
                .map(|e| e.id.clone())
                .collect()
        } else {
            HashSet::new()
        };

        let mut affected_ids: HashSet<String> = matched_set.clone();
        if let Some(prev) = &previous
            && !receipt.bulk
        {
            let prev_rev = prev["revision"].as_str().unwrap_or("");
            for mail in all(&self.cipher, &tx, "mail")? {
                if mail["accountId"].as_str() != Some(account_id) {
                    continue;
                }
                let has_label = mail["autoLabels"]
                    .as_array()
                    .is_some_and(|arr| arr.iter().any(|m| m["id"].as_str() == Some(label_id)));
                let has_pending = mail["autoLabelsPending"]
                    .as_array()
                    .is_some_and(|arr| arr.iter().any(|r| r.as_str() == Some(prev_rev)));
                if (has_label || has_pending)
                    && let Some(id) = mail["id"].as_str()
                {
                    affected_ids.insert(id.to_owned());
                }
            }
        }

        let run_id = Uuid::new_v4().to_string();
        let mut applied_mail_ids: Vec<String> = Vec::new();
        if !receipt.bulk {
            self.put_record(&tx, "autoLabel", label_id, label)?;
        }

        for id in affected_ids {
            let Some(mut mail) = get(&self.cipher, &tx, "mail", &id)? else {
                continue;
            };
            if mail["accountId"].as_str() != Some(account_id) {
                continue;
            }
            let existing: Vec<Value> = mail["autoLabels"]
                .as_array()
                .cloned()
                .unwrap_or_default();
            let prior = existing
                .iter()
                .find(|m| m["id"].as_str() == Some(label_id))
                .cloned();
            if receipt.bulk && prior.is_some() {
                continue;
            }
            let mut next_labels: Vec<Value> = existing
                .into_iter()
                .filter(|m| m["id"].as_str() != Some(label_id))
                .collect();
            if matched_set.contains(&id) || (keep_previous && prior.is_some()) {
                if prior.is_none() {
                    applied_mail_ids.push(id.clone());
                }
                let use_run_id = if prior.is_none() {
                    Some(run_id.as_str())
                } else if keep_previous {
                    prior.as_ref().and_then(|p| p["runId"].as_str())
                } else {
                    None
                };
                next_labels.push(assignment(label, use_run_id));
            }
            let obj = mail
                .as_object_mut()
                .context("Invalid mail record")?;
            if let Some(ordered) = ordered_auto_labels(next_labels) {
                obj.insert("autoLabels".into(), ordered);
            } else {
                obj.shift_remove("autoLabels");
            }
            self.put_record(&tx, "mail", &id, &mail)?;
        }

        if !applied_mail_ids.is_empty() {
            let run = json!({
                "id": run_id,
                "accountId": account_id,
                "labelId": label_id,
                "at": now_ms(),
                "count": applied_mail_ids.len(),
                "mailIds": applied_mail_ids,
            });
            self.put_record(&tx, "autoLabelRun", &run_id, &run)?;
            let mut other_runs: Vec<Value> = all(&self.cipher, &tx, "autoLabelRun")?
                .into_iter()
                .filter(|r| {
                    r["accountId"].as_str() == Some(account_id)
                        && r["id"].as_str() != Some(run_id.as_str())
                })
                .collect();
            other_runs.sort_by(|a, b| {
                b["at"]
                    .as_i64()
                    .unwrap_or(0)
                    .cmp(&a["at"].as_i64().unwrap_or(0))
                    .then_with(|| {
                        a["id"]
                            .as_str()
                            .unwrap_or("")
                            .cmp(b["id"].as_str().unwrap_or(""))
                    })
            });
            for old in other_runs.into_iter().skip(11) {
                if let Some(old_id) = old["id"].as_str() {
                    remove_record(&tx, "autoLabelRun", old_id)?;
                }
            }
        }

        tx.commit()?;
        Ok(label.clone())
    }

    pub fn control_auto_label(
        &self,
        id: &str,
        revision: &str,
        action: &str,
        position: usize,
    ) -> std::result::Result<bool, AutoLabelError> {
        let mut writer = self.open_writer()?;
        let tx = writer.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let Some(mut label) = get(&self.cipher, &tx, "autoLabel", id)? else {
            return Ok(false);
        };
        if label["revision"].as_str() != Some(revision) {
            return Ok(false);
        }
        let account_id = label["accountId"].as_str().unwrap_or("").to_owned();
        if action == "pause" || action == "resume" {
            let paused = action == "pause";
            let obj = label.as_object_mut().context("Invalid autoLabel")?;
            obj.insert("paused".into(), paused.into());
            obj.insert("revision".into(), Uuid::new_v4().to_string().into());
            self.put_record(&tx, "autoLabel", id, &label)?;
            tx.commit()?;
            return Ok(true);
        }

        let mut labels = self.account_auto_labels(&tx, &account_id)?;
        let Some(index) = labels.iter().position(|l| l["id"].as_str() == Some(id)) else {
            return Ok(false);
        };
        let next = if action == "up" {
            index.checked_sub(1)
        } else {
            index.checked_add(1).filter(|&n| n < labels.len())
        };
        let Some(next) = next else {
            return Ok(false);
        };
        if index != position {
            return Ok(false);
        }
        labels.swap(index, next);
        let mut positions: HashMap<String, i64> = HashMap::new();
        for (order, item) in labels.iter_mut().enumerate() {
            let item_id = item["id"].as_str().unwrap_or("").to_owned();
            positions.insert(item_id.clone(), order as i64);
            if let Some(obj) = item.as_object_mut() {
                obj.insert("order".into(), (order as i64).into());
            }
            self.put_record(&tx, "autoLabel", &item_id, item)?;
        }
        for mut mail in all(&self.cipher, &tx, "mail")? {
            if mail["accountId"].as_str() != Some(account_id.as_str()) {
                continue;
            }
            let Some(arr) = mail["autoLabels"].as_array() else {
                continue;
            };
            let needs_update = arr.iter().any(|m| {
                m["id"]
                    .as_str()
                    .and_then(|lid| positions.get(lid))
                    .is_some_and(|&ord| m["order"].as_i64() != Some(ord))
            });
            if !needs_update {
                continue;
            }
            let updated: Vec<Value> = arr
                .iter()
                .cloned()
                .map(|mut m| {
                    if let Some(lid) = m["id"].as_str()
                        && let Some(&ord) = positions.get(lid)
                        && let Some(obj) = m.as_object_mut()
                    {
                        obj.insert("order".into(), ord.into());
                    }
                    m
                })
                .collect();
            let mail_id = mail["id"].as_str().unwrap_or("").to_owned();
            if let Some(obj) = mail.as_object_mut() {
                if let Some(ordered) = ordered_auto_labels(updated) {
                    obj.insert("autoLabels".into(), ordered);
                } else {
                    obj.shift_remove("autoLabels");
                }
            }
            self.put_record(&tx, "mail", &mail_id, &mail)?;
        }
        tx.commit()?;
        Ok(true)
    }

    pub fn delete_auto_label(
        &self,
        id: &str,
        revision: &str,
    ) -> std::result::Result<(), AutoLabelError> {
        let mut writer = self.open_writer()?;
        let tx = writer.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let Some(label) = get(&self.cipher, &tx, "autoLabel", id)? else {
            return Err(AutoLabelError::NotFound("Auto Label not found."));
        };
        if label["revision"].as_str() != Some(revision) {
            return Err(AutoLabelError::Conflict(
                "This label changed. Reload before removing it.",
            ));
        }
        let account_id = label["accountId"].as_str().unwrap_or("");
        remove_record(&tx, "autoLabel", id)?;
        for mut mail in all(&self.cipher, &tx, "mail")? {
            if mail["accountId"].as_str() != Some(account_id) {
                continue;
            }
            let has = mail["autoLabels"]
                .as_array()
                .is_some_and(|arr| arr.iter().any(|m| m["id"].as_str() == Some(id)));
            if !has {
                continue;
            }
            let mail_id = mail["id"].as_str().unwrap_or("").to_owned();
            let filtered: Vec<Value> = mail["autoLabels"]
                .as_array()
                .cloned()
                .unwrap_or_default()
                .into_iter()
                .filter(|m| m["id"].as_str() != Some(id))
                .collect();
            if let Some(obj) = mail.as_object_mut() {
                if let Some(ordered) = ordered_auto_labels(filtered) {
                    obj.insert("autoLabels".into(), ordered);
                } else {
                    obj.shift_remove("autoLabels");
                }
            }
            self.put_record(&tx, "mail", &mail_id, &mail)?;
        }
        tx.commit()?;
        Ok(())
    }

    pub fn undo_auto_label_run(
        &self,
        run_id: &str,
        account_id: &str,
    ) -> std::result::Result<bool, AutoLabelError> {
        let mut writer = self.open_writer()?;
        let tx = writer.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let Some(mut run) = get(&self.cipher, &tx, "autoLabelRun", run_id)? else {
            return Ok(false);
        };
        if run["accountId"].as_str() != Some(account_id) || run.get("undoneAt").is_some_and(|v| !v.is_null()) {
            return Ok(false);
        }
        let mail_ids: Vec<String> = run["mailIds"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|v| v.as_str().map(str::to_owned))
            .collect();
        for mid in mail_ids {
            let Some(mut mail) = get(&self.cipher, &tx, "mail", &mid)? else {
                continue;
            };
            if mail["accountId"].as_str() != Some(account_id) {
                continue;
            }
            let existing = mail["autoLabels"].as_array().cloned().unwrap_or_default();
            if !existing.iter().any(|m| m["runId"].as_str() == Some(run_id)) {
                continue;
            }
            let filtered: Vec<Value> = existing
                .into_iter()
                .filter(|m| m["runId"].as_str() != Some(run_id))
                .collect();
            if let Some(obj) = mail.as_object_mut() {
                if let Some(ordered) = ordered_auto_labels(filtered) {
                    obj.insert("autoLabels".into(), ordered);
                } else {
                    obj.shift_remove("autoLabels");
                }
            }
            self.put_record(&tx, "mail", &mid, &mail)?;
        }
        if let Some(obj) = run.as_object_mut() {
            obj.insert("undoneAt".into(), now_ms().into());
        }
        self.put_record(&tx, "autoLabelRun", run_id, &run)?;
        tx.commit()?;
        Ok(true)
    }

    pub fn add_auto_label_exception(
        &self,
        mail_id: &str,
        account_id: &str,
        label_id: &str,
    ) -> std::result::Result<bool, AutoLabelError> {
        let mut writer = self.open_writer()?;
        let tx = writer.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let Some(mut mail) = get(&self.cipher, &tx, "mail", mail_id)? else {
            return Ok(false);
        };
        let Some(label) = get(&self.cipher, &tx, "autoLabel", label_id)? else {
            return Ok(false);
        };
        if mail["accountId"].as_str() != Some(account_id)
            || label["accountId"].as_str() != Some(account_id)
            || !inbox_candidate(&mail, now_ms())
        {
            return Ok(false);
        }
        let existing = mail["autoLabels"].as_array().cloned().unwrap_or_default();
        if !existing.iter().any(|m| m["id"].as_str() == Some(label_id)) {
            return Ok(false);
        }
        let filtered: Vec<Value> = existing
            .into_iter()
            .filter(|m| m["id"].as_str() != Some(label_id))
            .collect();
        let mut exceptions: Vec<String> = mail["autoLabelExceptions"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|v| v.as_str().map(str::to_owned))
            .collect();
        if !exceptions.iter().any(|e| e == label_id) {
            exceptions.push(label_id.to_owned());
        }
        if let Some(obj) = mail.as_object_mut() {
            if let Some(ordered) = ordered_auto_labels(filtered) {
                obj.insert("autoLabels".into(), ordered);
            } else {
                obj.shift_remove("autoLabels");
            }
            obj.insert(
                "autoLabelExceptions".into(),
                Value::Array(exceptions.into_iter().map(Value::String).collect()),
            );
        }
        self.put_record(&tx, "mail", mail_id, &mail)?;
        tx.commit()?;
        Ok(true)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rusqlite::Connection;
    use tempfile::tempdir;

    fn test_store() -> (tempfile::TempDir, Store) {
        let dir = tempdir().unwrap();
        let path = dir.path().join("mail.sqlite");
        let db = Connection::open(&path).unwrap();
        db.execute_batch(
            "CREATE TABLE records (kind TEXT, id TEXT, value TEXT NOT NULL, PRIMARY KEY (kind, id));
             CREATE TABLE attachment_chunks (id TEXT, seq INTEGER, value TEXT NOT NULL, PRIMARY KEY (id, seq));",
        )
        .unwrap();
        drop(db);
        let key = [42_u8; 32];
        let store = Store::open(dir.path(), &key).unwrap();
        (dir, store)
    }

    #[test]
    fn auto_labels_preview_save_control_exception_undo_and_delete() {
        let (_dir, store) = test_store();
        {
            let mut w = store.open_writer().unwrap();
            let tx = w.transaction().unwrap();
            store
                .put_record(
                    &tx,
                    "account",
                    "acc-1",
                    &json!({ "id": "acc-1", "provider": "imap", "email": "user@example.test" }),
                )
                .unwrap();
            store
                .put_record(
                    &tx,
                    "mail",
                    "m-1",
                    &json!({
                        "id": "m-1",
                        "accountId": "acc-1",
                        "direction": "received",
                        "archived": false,
                        "handled": false,
                        "date": 1700000000000_i64,
                        "subject": "Invoice #1042 from Acme",
                        "from": { "name": "Billing", "address": "billing@acme.test" },
                        "snippet": "Your monthly invoice"
                    }),
                )
                .unwrap();
            tx.commit().unwrap();
        }

        let def = json!({
            "accountId": "acc-1",
            "name": "Invoices",
            "match": { "kind": "filter", "query": "invoice" },
            "tab": "updates"
        });
        let (receipt, preview) = store.preview_auto_label(def, None, false).unwrap();
        assert_eq!(preview["examined"], 1);
        assert_eq!(preview["matches"].as_array().unwrap().len(), 1);
        let saved = store.save_auto_label(&receipt, true).unwrap();
        let label_id = saved["id"].as_str().unwrap().to_owned();
        let revision = saved["revision"].as_str().unwrap().to_owned();

        // Pause
        assert!(
            store
                .control_auto_label(&label_id, &revision, "pause", 0)
                .unwrap()
        );
        // Exception
        assert!(
            store
                .add_auto_label_exception("m-1", "acc-1", &label_id)
                .unwrap()
        );
        // Undo run
        let runs = {
            let db = store.mailbox.lock().unwrap();
            store.public_auto_label_runs(&db).unwrap()
        };
        assert_eq!(runs.len(), 1);
        let run_id = runs[0]["id"].as_str().unwrap().to_owned();
        assert!(store.undo_auto_label_run(&run_id, "acc-1").unwrap());
        // Cannot undo twice
        assert!(!store.undo_auto_label_run(&run_id, "acc-1").unwrap());

        // Delete with latest revision
        let latest_rev = {
            let db = store.mailbox.lock().unwrap();
            store.public_auto_labels(&db).unwrap()[0]["revision"]
                .as_str()
                .unwrap()
                .to_owned()
        };
        store.delete_auto_label(&label_id, &latest_rev).unwrap();
    }
}
