use std::collections::{HashMap, HashSet};

use laravel::http::StatusCode;
use serde_json::{Value, json};

use super::*;
use crate::workspace_edits::Rejected;

const META_ID: &str = "state";
const MAX_CANDIDATES: usize = 25;

pub struct TriageProvider {
    pub agent_id: String,
    pub agent_name: String,
    pub provider_label: String,
    pub config: Value,
    pub account_ids: Vec<String>,
}

pub struct TriageCandidate {
    pub id: String,
    pub sender: String,
    pub address: String,
    pub subject: String,
    pub excerpt: String,
    pub unread: bool,
    pub date: i64,
}

pub struct TriageDecision {
    pub mail_id: String,
    pub needs_attention: bool,
    pub reason: String,
    pub next_step: String,
}

fn has_triage_tools(grant: &Value) -> bool {
    grant["tools"].as_array().is_some_and(|tools| {
        tools
            .iter()
            .any(|tool| matches!(tool.as_str(), Some("read_email" | "list_emails")))
    })
}

fn provider_display_name(provider: &str) -> &str {
    match provider {
        "openai" => "OpenAI",
        "deepseek" => "DeepSeek",
        "anthropic" => "Anthropic",
        "openrouter" => "OpenRouter",
        "groq" => "Groq",
        "mistral" => "Mistral",
        "xai" => "xAI",
        "custom" => "Custom AI",
        other => other,
    }
}

fn format_provider_label(config: &Value) -> String {
    let provider = config["provider"].as_str().unwrap_or("AI");
    let model = config["model"].as_str().unwrap_or_default().trim();
    let name = provider_display_name(provider);
    if model.is_empty() {
        name.to_owned()
    } else {
        format!("{name} · {model}")
    }
}

fn is_active_received(mail: &Value, now: i64) -> bool {
    if mail["direction"].as_str() == Some("sent") || mail["archived"] == true {
        return false;
    }
    let handled = mail["handled"]
        .as_bool()
        .unwrap_or_else(|| !mail["handled"].is_null());
    if handled {
        return false;
    }
    mail["snoozedUntil"].as_i64().unwrap_or(0) <= now
}

fn thread_key(mail: &Value) -> String {
    let account = mail["accountId"].as_str().unwrap_or_default();
    let thread = mail["threadId"]
        .as_str()
        .filter(|value| !value.trim().is_empty())
        .or_else(|| mail["id"].as_str())
        .unwrap_or_default();
    format!("{account}:{thread}")
}

impl Store {
    fn resolve_triage_provider(&self, db: &Connection) -> Result<Option<TriageProvider>> {
        let mut grants = all(&self.cipher, db, "agent")?;
        grants.sort_by(|a, b| {
            let a_created = a["createdAt"].as_i64().unwrap_or(0);
            let b_created = b["createdAt"].as_i64().unwrap_or(0);
            a_created
                .cmp(&b_created)
                .then_with(|| a["id"].as_str().cmp(&b["id"].as_str()))
        });
        for grant in grants {
            let Some(id) = grant["id"].as_str() else {
                continue;
            };
            if !has_triage_tools(&grant) {
                continue;
            }
            let Some(config) = get(&self.cipher, db, "agentProvider", id)? else {
                continue;
            };
            let has_key = config["apiKey"]
                .as_str()
                .is_some_and(|key| !key.trim().is_empty());
            let has_model = config["model"]
                .as_str()
                .is_some_and(|model| !model.trim().is_empty());
            if !has_key || !has_model {
                continue;
            }
            let account_ids = grant["accountIds"]
                .as_array()
                .map(|items| {
                    items
                        .iter()
                        .filter_map(Value::as_str)
                        .map(str::to_owned)
                        .collect::<Vec<_>>()
                })
                .unwrap_or_default();
            return Ok(Some(TriageProvider {
                agent_id: id.to_owned(),
                agent_name: grant["name"].as_str().unwrap_or("Assistant").to_owned(),
                provider_label: format_provider_label(&config),
                config,
                account_ids,
            }));
        }
        Ok(None)
    }

    /// Returns the public Needs attention AI triage snapshot included in `/api/state`.
    pub fn attention_triage_state(&self, scanning: bool) -> Result<Value> {
        let mut reader = self.reader()?;
        let db = reader.db.transaction()?;
        let now = now_millis()? as i64;
        let Some(provider) = self.resolve_triage_provider(&db)? else {
            return Ok(json!({
                "configured": false,
                "scanning": false,
                "items": [],
            }));
        };
        let meta = get(&self.cipher, &db, "attentionTriageMeta", META_ID)?.unwrap_or_default();
        let records = all(&self.cipher, &db, "attentionTriage")?;
        let mut items: Vec<(i64, Value)> = Vec::new();
        let allowed: HashSet<&str> = provider.account_ids.iter().map(String::as_str).collect();
        for record in records {
            let Some(mail_id) = record["mailId"].as_str() else {
                continue;
            };
            let Some(mail) = get(&self.cipher, &db, "mail", mail_id)? else {
                continue;
            };
            if !is_active_received(&mail, now) {
                continue;
            }
            let account_id = mail["accountId"].as_str().unwrap_or_default();
            if !allowed.is_empty() && !allowed.contains(account_id) {
                continue;
            }
            let date = mail["date"].as_i64().unwrap_or(0);
            items.push((
                date,
                json!({
                    "mailId": mail_id,
                    "accountId": account_id,
                    "reason": record["reason"].as_str().unwrap_or_default(),
                    "nextStep": record["nextStep"].as_str().unwrap_or("reply"),
                    "triagedAt": record["triagedAt"].as_u64().unwrap_or(0),
                }),
            ));
        }
        items.sort_by(|(a_date, a_val), (b_date, b_val)| {
            b_date
                .cmp(a_date)
                .then_with(|| a_val["mailId"].as_str().cmp(&b_val["mailId"].as_str()))
        });
        let items: Vec<Value> = items.into_iter().map(|(_, value)| value).collect();
        Ok(json!({
            "configured": true,
            "agentId": provider.agent_id,
            "agentName": provider.agent_name,
            "providerLabel": provider.provider_label,
            "scanning": scanning,
            "lastScanAt": meta.get("lastScanAt").and_then(Value::as_u64),
            "lastError": meta.get("lastError").and_then(Value::as_str),
            "scannedCount": meta.get("scannedCount").and_then(Value::as_u64).unwrap_or(0),
            "items": items,
        }))
    }

    /// Loads the configured AI triage provider and deduplicated recent active threads to triage.
    pub fn prepare_attention_triage(&self) -> Result<(TriageProvider, Vec<TriageCandidate>)> {
        let mut reader = self.reader()?;
        let db = reader.db.transaction()?;
        let now = now_millis()? as i64;
        let Some(provider) = self.resolve_triage_provider(&db)? else {
            return Err(Rejected(
                StatusCode::BAD_REQUEST,
                "Configure an AI provider in Settings > AI and agents to triage Needs attention.",
            )
            .into());
        };
        let allowed: HashSet<&str> = provider.account_ids.iter().map(String::as_str).collect();
        let mut mail = all(&self.cipher, &db, "mail")?;
        mail.retain(|item| {
            if !is_active_received(item, now) {
                return false;
            }
            let account_id = item["accountId"].as_str().unwrap_or_default();
            allowed.is_empty() || allowed.contains(account_id)
        });
        mail.sort_by(|a, b| {
            b["date"]
                .as_i64()
                .unwrap_or(0)
                .cmp(&a["date"].as_i64().unwrap_or(0))
                .then_with(|| a["id"].as_str().cmp(&b["id"].as_str()))
        });
        let mut seen_threads = HashSet::new();
        let mut candidates = Vec::new();
        for item in mail {
            if candidates.len() >= MAX_CANDIDATES {
                break;
            }
            let Some(id) = item["id"].as_str().filter(|s| !s.is_empty()) else {
                continue;
            };
            if !seen_threads.insert(thread_key(&item)) {
                continue;
            }
            let body = item["body"]
                .as_str()
                .filter(|value| !value.trim().is_empty())
                .or_else(|| item["preview"].as_str())
                .unwrap_or_default();
            candidates.push(TriageCandidate {
                id: id.to_owned(),
                sender: item["sender"].as_str().unwrap_or_default().to_owned(),
                address: item["address"].as_str().unwrap_or_default().to_owned(),
                subject: item["subject"].as_str().unwrap_or_default().to_owned(),
                excerpt: body.to_owned(),
                unread: item["unread"].as_bool().unwrap_or(false),
                date: item["date"].as_i64().unwrap_or(0),
            });
        }
        Ok((provider, candidates))
    }

    /// Saves the latest AI triage results, replacing prior entries for scanned messages.
    pub fn save_attention_triage(
        &self,
        scanned_ids: &[String],
        decisions: &[TriageDecision],
    ) -> Result<()> {
        let mut writer = self.open_writer()?;
        let db = writer.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let now = now_millis()?;
        let mut by_id: HashMap<&str, &TriageDecision> = HashMap::new();
        for decision in decisions {
            by_id.insert(decision.mail_id.as_str(), decision);
        }
        for mail_id in scanned_ids {
            match by_id.get(mail_id.as_str()) {
                Some(decision) if decision.needs_attention => {
                    self.put_record(
                        &db,
                        "attentionTriage",
                        mail_id,
                        &json!({
                            "mailId": mail_id,
                            "reason": decision.reason,
                            "nextStep": decision.next_step,
                            "triagedAt": now,
                        }),
                    )?;
                }
                _ => {
                    remove_record(&db, "attentionTriage", mail_id)?;
                }
            }
        }
        self.put_record(
            &db,
            "attentionTriageMeta",
            META_ID,
            &json!({
                "lastScanAt": now,
                "lastError": Value::Null,
                "scannedCount": scanned_ids.len(),
            }),
        )?;
        db.commit()?;
        Ok(())
    }

    /// Records an error message from the most recent failed triage scan.
    pub fn save_attention_triage_error(&self, message: &str) -> Result<()> {
        let mut writer = self.open_writer()?;
        let db = writer.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let mut meta = get(&self.cipher, &db, "attentionTriageMeta", META_ID)?.unwrap_or_default();
        if !meta.is_object() {
            meta = json!({});
        }
        meta["lastError"] = Value::String(message.to_owned());
        self.put_record(&db, "attentionTriageMeta", META_ID, &meta)?;
        db.commit()?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;

    #[test]
    fn attention_triage_unconfigured_and_configured_store_flow() {
        let profile = tempdir().unwrap();
        let seed = Connection::open(profile.path().join("mail.sqlite")).unwrap();
        seed.execute_batch(
            "CREATE TABLE records (kind TEXT NOT NULL, id TEXT NOT NULL, value TEXT NOT NULL,
                                    PRIMARY KEY (kind, id));",
        )
        .unwrap();
        drop(seed);
        let store = Store::open(profile.path(), &[7; 32]).unwrap();

        let unconfigured = store.attention_triage_state(false).unwrap();
        assert_eq!(unconfigured["configured"], json!(false));
        assert_eq!(unconfigured["items"], json!([]));

        {
            let mut writer = store.open_writer().unwrap();
            let db = writer.transaction().unwrap();
            store
                .put_record(
                    &db,
                    "agent",
                    "agent-1",
                    &json!({
                        "id": "agent-1",
                        "name": "Triage Agent",
                        "accountIds": ["acc-1"],
                        "tools": ["read_email"],
                    }),
                )
                .unwrap();
            store
                .put_record(
                    &db,
                    "agentProvider",
                    "agent-1",
                    &json!({
                        "provider": "openai",
                        "baseURL": "https://api.openai.com/v1",
                        "model": "gpt-4.1-mini",
                        "apiKey": "sk-synthetic-test-key",
                    }),
                )
                .unwrap();
            for (id, thread, archived, direction, date) in [
                ("m1", "t1", false, "received", 300),
                ("m1-old", "t1", false, "received", 100),
                ("m2", "t2", false, "received", 250),
                ("m3", "t3", true, "received", 400),
                ("m4", "t4", false, "sent", 500),
            ] {
                store
                    .put_record(
                        &db,
                        "mail",
                        id,
                        &json!({
                            "id": id,
                            "accountId": "acc-1",
                            "threadId": thread,
                            "sender": "Maya Lin",
                            "address": "maya@acme.test",
                            "subject": format!("Subject {id}"),
                            "preview": "Synthetic preview",
                            "date": date,
                            "unread": true,
                            "archived": archived,
                            "direction": direction,
                            "handled": Value::Null,
                            "snoozedUntil": Value::Null,
                        }),
                    )
                    .unwrap();
            }
            db.commit().unwrap();
        }

        let (provider, candidates) = store.prepare_attention_triage().unwrap();
        assert_eq!(provider.agent_name, "Triage Agent");
        let ids: Vec<&str> = candidates.iter().map(|c| c.id.as_str()).collect();
        assert_eq!(ids, vec!["m1", "m2"]);

        store
            .save_attention_triage(
                &["m1".into(), "m2".into()],
                &[
                    TriageDecision {
                        mail_id: "m1".into(),
                        needs_attention: true,
                        reason: "Needs sign-off on Q2 budget.".into(),
                        next_step: "reply".into(),
                    },
                    TriageDecision {
                        mail_id: "m2".into(),
                        needs_attention: false,
                        reason: String::new(),
                        next_step: "done".into(),
                    },
                ],
            )
            .unwrap();

        let state = store.attention_triage_state(false).unwrap();
        assert_eq!(state["configured"], json!(true));
        assert_eq!(state["agentName"], json!("Triage Agent"));
        assert_eq!(state["scannedCount"], json!(2));
        let items = state["items"].as_array().unwrap();
        assert_eq!(items.len(), 1);
        assert_eq!(items[0]["mailId"], json!("m1"));
        assert_eq!(items[0]["nextStep"], json!("reply"));
    }
}
