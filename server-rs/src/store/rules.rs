use laravel::http::StatusCode;

use super::*;
use crate::{mail_summary::winning_rule, workspace_edits::Rejected};

impl Store {
    pub fn teach_rule(&self, rule: Value, save: Option<(String, bool)>) -> Result<Value> {
        if let Some((receipt, apply_existing)) = save {
            let mut writer = self.open_writer()?;
            let tx = writer.transaction_with_behavior(TransactionBehavior::Immediate)?;
            let preview = self.evaluate_rule(&tx, &rule)?;
            if preview.response["digest"] != receipt {
                return Err(Rejected(
                    StatusCode::CONFLICT,
                    "Rule inputs or matching evidence changed. Preview again.",
                )
                .into());
            }
            let mut rule = rule;
            let id = preview
                .existing_id
                .unwrap_or_else(|| Uuid::new_v4().to_string());
            rule["id"] = id.clone().into();
            rule["createdAt"] = preview.created_at.into();
            if !apply_existing {
                rule["excludedMailIds"] = Value::Array(preview.account_mail_ids);
            }
            self.put_record(&tx, "rule", &id, &rule)?;
            if apply_existing {
                let rules = all(&self.cipher, &tx, "rule")?;
                for mut mail in preview.matches.into_iter().filter(|mail| {
                    winning_rule(mail, &rules).is_some_and(|winner| winner["id"] == id)
                }) {
                    mail["category"] = rule["category"].clone();
                    mail["relevance"] = rule["relevance"].clone();
                    mail["reason"] = rule["instruction"].clone();
                    self.put_record(
                        &tx,
                        "mail",
                        mail["id"].as_str().context("Missing mail ID")?,
                        &mail,
                    )?;
                }
            }
            tx.commit()?;
            Ok(json!({"ok":true}))
        } else {
            let mut reader = self.reader()?;
            let tx = reader.db.transaction()?;
            let preview = self.evaluate_rule(&tx, &rule)?;
            tx.commit()?;
            Ok(preview.response)
        }
    }

    fn evaluate_rule(&self, db: &Connection, rule: &Value) -> Result<Preview> {
        let account = rule["accountId"].as_str().context("Missing account")?;
        if get(&self.cipher, db, "account", account)?.is_none() {
            return Err(Rejected(StatusCode::BAD_REQUEST, "Account not found.").into());
        }
        let existing = all(&self.cipher, db, "rule")?;
        let created_at = existing
            .iter()
            .filter_map(|r| r["createdAt"].as_u64())
            .map(|at| at.saturating_add(1))
            .fold(now_millis()?, u64::max);
        let same = |r: &Value| {
            r["accountId"] == rule["accountId"]
                && r["sender"].as_str().unwrap_or_default().to_lowercase()
                    == rule["sender"].as_str().unwrap().to_lowercase()
                && wire_json::encode(&r["condition"]) == wire_json::encode(&rule["condition"])
        };
        let existing_id = existing
            .iter()
            .find(|r| same(r))
            .and_then(|r| r["id"].as_str())
            .map(str::to_owned);
        let mut competing = existing
            .iter()
            .filter(|r| !same(r))
            .cloned()
            .collect::<Vec<_>>();
        let mut candidate = rule.clone();
        candidate["id"] = "preview".into();
        candidate["createdAt"] = created_at.into();
        competing.push(candidate);
        let mut matches = Vec::new();
        let mut account_mail_ids = Vec::new();
        let mut statement = db.prepare_cached("SELECT value FROM records WHERE kind = 'mail'")?;
        let mut rows = statement.query([])?;
        while let Some(row) = rows.next()? {
            let mail = decrypt(&self.cipher, row.get_ref(0)?.as_str()?)?;
            if mail["accountId"] == account {
                account_mail_ids.push(mail["id"].clone());
                if winning_rule(&mail, &competing).is_some_and(|winner| winner["id"] == "preview") {
                    matches.push(mail);
                }
            }
        }
        let mut hash = Sha256::new();
        hash.update(b"{\"rule\":");
        hash.update(wire_json::encode(rule));
        hash.update(b",\"existing\":");
        hash.update(wire_json::encode(&Value::Array(existing)));
        hash.update(b",\"examples\":[");
        for (i, mail) in matches.iter().enumerate() {
            if i != 0 {
                hash.update(b",");
            }
            hash.update(wire_json::encode(&json!([
                mail["id"],
                mail["subject"],
                mail["body"],
                mail["to"],
                mail["attachments"]
            ])));
        }
        hash.update(b"]}");
        let field = rule["condition"]["field"].as_str();
        let reason = match field {
            Some("directQuestion") => {
                "Contains a question mark (deterministic heuristic).".to_owned()
            }
            Some(field) => format!("Matches sender and {field}."),
            None => "Matches sender.".to_owned(),
        };
        let examples = matches
            .iter()
            .take(10)
            .map(|mail| {
                json!({
                    "id":mail["id"], "subject":mail["subject"], "reason":reason
                })
            })
            .collect::<Vec<_>>();
        let response = json!({"rule":rule,"digest":hex::encode(hash.finalize()),"count":matches.len(),"examples":examples});
        Ok(Preview {
            response,
            matches,
            account_mail_ids,
            created_at,
            existing_id,
        })
    }
}

struct Preview {
    response: Value,
    matches: Vec<Value>,
    account_mail_ids: Vec<Value>,
    created_at: u64,
    existing_id: Option<String>,
}
