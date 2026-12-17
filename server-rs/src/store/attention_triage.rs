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
    pub can_read_body: bool,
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

fn has_read_email_tool(grant: &Value) -> bool {
    grant["tools"]
        .as_array()
        .is_some_and(|tools| tools.iter().any(|tool| tool.as_str() == Some("read_email")))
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

fn first_reference(mail: &Value) -> Option<&str> {
    if let Some(items) = mail["references"].as_array() {
        return items
            .iter()
            .filter_map(Value::as_str)
            .map(str::trim)
            .find(|value| !value.is_empty());
    }
    mail["references"]
        .as_str()
        .and_then(|value| value.split_whitespace().find(|token| !token.is_empty()))
}

fn thread_key(mail: &Value) -> String {
    let account = mail["accountId"].as_str().unwrap_or_default();
    let thread = mail["threadId"]
        .as_str()
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .or_else(|| first_reference(mail))
        .or_else(|| {
            mail["inReplyTo"]
                .as_str()
                .map(str::trim)
                .filter(|value| !value.is_empty())
        })
        .or_else(|| {
            mail["messageId"]
                .as_str()
                .map(str::trim)
                .filter(|value| !value.is_empty())
        })
        .or_else(|| mail["id"].as_str())
        .unwrap_or_default();
    format!("{account}:{thread}")
}

impl Store {
    fn resolve_triage_providers(&self, db: &Connection) -> Result<Vec<TriageProvider>> {
        let mut grants = all(&self.cipher, db, "agent")?;
        grants.sort_by(|a, b| {
            let a_created = a["createdAt"].as_i64().unwrap_or(0);
            let b_created = b["createdAt"].as_i64().unwrap_or(0);
            a_created
                .cmp(&b_created)
                .then_with(|| a["id"].as_str().cmp(&b["id"].as_str()))
        });
        let mut providers = Vec::new();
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
                        .map(str::trim)
                        .filter(|value| !value.is_empty())
                        .map(str::to_owned)
                        .collect::<Vec<_>>()
                })
                .unwrap_or_default();
            if account_ids.is_empty() {
                continue;
            }
            providers.push(TriageProvider {
                agent_id: id.to_owned(),
                agent_name: grant["name"].as_str().unwrap_or("Assistant").to_owned(),
                provider_label: format_provider_label(&config),
                config,
                account_ids,
                can_read_body: has_read_email_tool(&grant),
            });
        }
        Ok(providers)
    }

    fn resolve_triage_provider(
        &self,
        db: &Connection,
        account_id: Option<&str>,
    ) -> Result<Option<TriageProvider>> {
        let providers = self.resolve_triage_providers(db)?;
        if let Some(target) = account_id.map(str::trim).filter(|value| !value.is_empty()) {
            return Ok(providers
                .into_iter()
                .find(|provider| provider.account_ids.iter().any(|id| id == target)));
        }
        Ok(providers.into_iter().next())
    }

    /// Returns the public Needs attention AI triage snapshot included in `/api/state`.
    pub fn attention_triage_state(&self, scanning: bool) -> Result<Value> {
        let mut reader = self.reader()?;
        let db = reader.db.transaction()?;
        let now = now_millis()? as i64;
        let providers = self.resolve_triage_providers(&db)?;
        let Some(provider) = providers.first() else {
            return Ok(json!({
                "configured": false,
                "scanning": false,
                "items": [],
            }));
        };
        let meta = get(&self.cipher, &db, "attentionTriageMeta", META_ID)?.unwrap_or_default();
        let records = all(&self.cipher, &db, "attentionTriage")?;
        let mut items: Vec<(i64, Value)> = Vec::new();
        let allowed: HashSet<&str> = providers
            .iter()
            .flat_map(|item| item.account_ids.iter().map(String::as_str))
            .collect();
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
            if !allowed.contains(account_id) {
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
    pub fn prepare_attention_triage(
        &self,
        account_id: Option<&str>,
    ) -> Result<(TriageProvider, Vec<TriageCandidate>)> {
        let mut reader = self.reader()?;
        let db = reader.db.transaction()?;
        let now = now_millis()? as i64;
        let target_account = account_id.map(str::trim).filter(|value| !value.is_empty());
        let Some(provider) = self.resolve_triage_provider(&db, target_account)? else {
            let message = if target_account.is_some() {
                "No AI assistant is configured for the selected account in Settings > AI and agents."
            } else {
                "Configure an AI provider in Settings > AI and agents to triage Needs attention."
            };
            return Err(Rejected(StatusCode::BAD_REQUEST, message).into());
        };
        let allowed: HashSet<&str> = provider.account_ids.iter().map(String::as_str).collect();
        let mut mail = Vec::new();
        {
            let mut statement = db.prepare_cached(
                "SELECT m.id, m.value, s.value FROM records m LEFT JOIN records s \
                 ON s.kind = 'mailSummary' AND s.id = m.id WHERE m.kind = 'mail'",
            )?;
            let mut rows = statement.query([])?;
            while let Some(row) = rows.next()? {
                let id = row.get_ref(0)?.as_str()?;
                let source = row.get_ref(1)?.as_str()?;
                let source_digest = super::digest(source.as_bytes());
                let summary = row
                    .get_ref(2)?
                    .as_str_or_null()?
                    .filter(|value| !value.is_empty())
                    .map(|value| decrypt(&self.cipher, value))
                    .transpose()?
                    .filter(|entry| {
                        entry["summary"]["id"] == wire_json::literal(id)
                            && entry["sourceDigest"] == source_digest
                    })
                    .and_then(|entry| entry.get("summary").filter(|s| s.is_object()).cloned());
                let item = match summary {
                    Some(summary) => summary,
                    None => decrypt(&self.cipher, source)?,
                };
                if !is_active_received(&item, now) {
                    continue;
                }
                let item_account = item["accountId"].as_str().unwrap_or_default();
                let matches = if let Some(target) = target_account {
                    item_account == target && allowed.contains(item_account)
                } else {
                    allowed.contains(item_account)
                };
                if matches {
                    mail.push(item);
                }
            }
        }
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
            let full_mail = if provider.can_read_body && item["body"].as_str().is_none() {
                get(&self.cipher, &db, "mail", id)?
            } else {
                None
            };
            let source = full_mail.as_ref().unwrap_or(&item);
            let excerpt = if provider.can_read_body {
                source["body"]
                    .as_str()
                    .filter(|value| !value.trim().is_empty())
                    .or_else(|| source["preview"].as_str())
                    .unwrap_or_default()
            } else {
                source["preview"].as_str().unwrap_or_default()
            };
            candidates.push(TriageCandidate {
                id: id.to_owned(),
                sender: item["sender"].as_str().unwrap_or_default().to_owned(),
                address: item["address"].as_str().unwrap_or_default().to_owned(),
                subject: item["subject"].as_str().unwrap_or_default().to_owned(),
                excerpt: excerpt.to_owned(),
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
        let mut scanned_threads: HashMap<String, i64> = HashMap::new();
        let mut existing_mail_ids = HashSet::new();
        for mail_id in scanned_ids {
            if !by_id.contains_key(mail_id.as_str()) {
                continue;
            }
            if let Some(mail) = get(&self.cipher, &db, "mail", mail_id)? {
                existing_mail_ids.insert(mail_id.as_str());
                let key = thread_key(&mail);
                let date = mail["date"].as_i64().unwrap_or(0);
                scanned_threads
                    .entry(key)
                    .and_modify(|max_date| {
                        if date > *max_date {
                            *max_date = date;
                        }
                    })
                    .or_insert(date);
            }
        }
        if !scanned_threads.is_empty() {
            for existing in all(&self.cipher, &db, "attentionTriage")? {
                let Some(existing_id) = existing["mailId"].as_str() else {
                    continue;
                };
                if let Some(mail) = get(&self.cipher, &db, "mail", existing_id)? {
                    let key = thread_key(&mail);
                    if let Some(&max_scanned_date) = scanned_threads.get(&key) {
                        let existing_date = mail["date"].as_i64().unwrap_or(0);
                        if is_active_received(&mail, now as i64)
                            || existing_date <= max_scanned_date
                        {
                            remove_record(&db, "attentionTriage", existing_id)?;
                        }
                    }
                } else {
                    remove_record(&db, "attentionTriage", existing_id)?;
                }
            }
        }
        for mail_id in scanned_ids {
            let Some(decision) = by_id.get(mail_id.as_str()) else {
                continue;
            };
            if !existing_mail_ids.contains(mail_id.as_str()) {
                remove_record(&db, "attentionTriage", mail_id)?;
                continue;
            }
            if decision.needs_attention {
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
            } else {
                remove_record(&db, "attentionTriage", mail_id)?;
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

        let (provider, candidates) = store.prepare_attention_triage(None).unwrap();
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

    #[test]
    fn attention_triage_enforces_account_grants_list_scope_and_multi_assistant() {
        let profile = tempdir().unwrap();
        let seed = Connection::open(profile.path().join("mail.sqlite")).unwrap();
        seed.execute_batch(
            "CREATE TABLE records (kind TEXT NOT NULL, id TEXT NOT NULL, value TEXT NOT NULL,
                                    PRIMARY KEY (kind, id));",
        )
        .unwrap();
        drop(seed);
        let store = Store::open(profile.path(), &[9; 32]).unwrap();

        {
            let mut writer = store.open_writer().unwrap();
            let db = writer.transaction().unwrap();
            store
                .put_record(
                    &db,
                    "agent",
                    "agent-empty",
                    &json!({
                        "id": "agent-empty",
                        "name": "Removed Account Agent",
                        "accountIds": [],
                        "tools": ["read_email"],
                        "createdAt": 1,
                    }),
                )
                .unwrap();
            store
                .put_record(
                    &db,
                    "agentProvider",
                    "agent-empty",
                    &json!({
                        "provider": "openai",
                        "model": "gpt-4.1-mini",
                        "apiKey": "sk-synthetic-empty",
                    }),
                )
                .unwrap();
            store
                .put_record(
                    &db,
                    "mail",
                    "m-acc1",
                    &json!({
                        "id": "m-acc1",
                        "accountId": "acc-1",
                        "sender": "Maya Lin",
                        "address": "maya@acme.test",
                        "subject": "Budget review",
                        "preview": "Summary only preview",
                        "body": "Private full body text",
                        "date": 300,
                        "unread": true,
                        "archived": false,
                        "direction": "received",
                        "handled": Value::Null,
                        "snoozedUntil": Value::Null,
                    }),
                )
                .unwrap();
            store
                .put_record(
                    &db,
                    "mail",
                    "m-acc2",
                    &json!({
                        "id": "m-acc2",
                        "accountId": "acc-2",
                        "sender": "Devon Park",
                        "address": "devon@acme.test",
                        "subject": "Account 2 approval",
                        "preview": "Account 2 preview",
                        "body": "Account 2 full body",
                        "date": 310,
                        "unread": true,
                        "archived": false,
                        "direction": "received",
                        "handled": Value::Null,
                        "snoozedUntil": Value::Null,
                    }),
                )
                .unwrap();
            db.commit().unwrap();
        }

        assert_eq!(store.attention_triage_state(false).unwrap()["configured"], json!(false));
        assert!(store.prepare_attention_triage(None).is_err());

        {
            let mut writer = store.open_writer().unwrap();
            let db = writer.transaction().unwrap();
            store
                .put_record(
                    &db,
                    "agent",
                    "agent-list",
                    &json!({
                        "id": "agent-list",
                        "name": "List Only Agent",
                        "accountIds": ["acc-1"],
                        "tools": ["list_emails"],
                        "createdAt": 10,
                    }),
                )
                .unwrap();
            store
                .put_record(
                    &db,
                    "agentProvider",
                    "agent-list",
                    &json!({
                        "provider": "openai",
                        "model": "gpt-4.1-mini",
                        "apiKey": "sk-synthetic-list",
                    }),
                )
                .unwrap();
            store
                .put_record(
                    &db,
                    "agent",
                    "agent-acc2",
                    &json!({
                        "id": "agent-acc2",
                        "name": "Account 2 Agent",
                        "accountIds": ["acc-2"],
                        "tools": ["read_email"],
                        "createdAt": 20,
                    }),
                )
                .unwrap();
            store
                .put_record(
                    &db,
                    "agentProvider",
                    "agent-acc2",
                    &json!({
                        "provider": "openai",
                        "model": "gpt-4.1-mini",
                        "apiKey": "sk-synthetic-acc2",
                    }),
                )
                .unwrap();
            db.commit().unwrap();
        }

        let (p1, c1) = store.prepare_attention_triage(Some("acc-1")).unwrap();
        assert_eq!(p1.agent_id, "agent-list");
        assert!(!p1.can_read_body);
        assert_eq!(c1.len(), 1);
        assert_eq!(c1[0].id, "m-acc1");
        assert_eq!(c1[0].excerpt, "Summary only preview");

        let (p2, c2) = store.prepare_attention_triage(Some("acc-2")).unwrap();
        assert_eq!(p2.agent_id, "agent-acc2");
        assert!(p2.can_read_body);
        assert_eq!(c2.len(), 1);
        assert_eq!(c2[0].id, "m-acc2");
        assert_eq!(c2[0].excerpt, "Account 2 full body");

        store
            .save_attention_triage(
                &["m-acc1".into()],
                &[TriageDecision {
                    mail_id: "m-acc1".into(),
                    needs_attention: true,
                    reason: "Budget needs review".into(),
                    next_step: "reply".into(),
                }],
            )
            .unwrap();
        store
            .save_attention_triage(
                &["m-acc2".into()],
                &[TriageDecision {
                    mail_id: "m-acc2".into(),
                    needs_attention: true,
                    reason: "Approval needed".into(),
                    next_step: "reply".into(),
                }],
            )
            .unwrap();
        let state = store.attention_triage_state(false).unwrap();
        let flagged_ids: Vec<&str> = state["items"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|v| v["mailId"].as_str())
            .collect();
        assert_eq!(flagged_ids, vec!["m-acc2", "m-acc1"]);
    }

    #[test]
    fn attention_triage_dedupes_imap_references_and_clears_stale_thread_flags() {
        let profile = tempdir().unwrap();
        let seed = Connection::open(profile.path().join("mail.sqlite")).unwrap();
        seed.execute_batch(
            "CREATE TABLE records (kind TEXT NOT NULL, id TEXT NOT NULL, value TEXT NOT NULL,
                                    PRIMARY KEY (kind, id));",
        )
        .unwrap();
        drop(seed);
        let store = Store::open(profile.path(), &[11; 32]).unwrap();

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
                        "name": "IMAP Triage",
                        "accountIds": ["imap-1"],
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
                        "model": "gpt-4.1-mini",
                        "apiKey": "sk-synthetic-imap",
                    }),
                )
                .unwrap();
            store
                .put_record(
                    &db,
                    "mail",
                    "imap-root",
                    &json!({
                        "id": "imap-root",
                        "accountId": "imap-1",
                        "messageId": "<root@acme.test>",
                        "sender": "Maya Lin",
                        "address": "maya@acme.test",
                        "subject": "Contract draft",
                        "preview": "Can you sign?",
                        "date": 100,
                        "unread": true,
                        "archived": false,
                        "direction": "received",
                        "handled": Value::Null,
                        "snoozedUntil": Value::Null,
                    }),
                )
                .unwrap();
            store
                .put_record(
                    &db,
                    "mail",
                    "imap-reply",
                    &json!({
                        "id": "imap-reply",
                        "accountId": "imap-1",
                        "messageId": "<reply@acme.test>",
                        "inReplyTo": "<root@acme.test>",
                        "references": ["<root@acme.test>"],
                        "sender": "Maya Lin",
                        "address": "maya@acme.test",
                        "subject": "Re: Contract draft",
                        "preview": "Never mind, already handled!",
                        "date": 200,
                        "unread": true,
                        "archived": false,
                        "direction": "received",
                        "handled": Value::Null,
                        "snoozedUntil": Value::Null,
                    }),
                )
                .unwrap();
            db.commit().unwrap();
        }

        // First flag the older root message.
        store
            .save_attention_triage(
                &["imap-root".into()],
                &[TriageDecision {
                    mail_id: "imap-root".into(),
                    needs_attention: true,
                    reason: "Needs signature.".into(),
                    next_step: "reply".into(),
                }],
            )
            .unwrap();
        assert_eq!(
            store.attention_triage_state(false).unwrap()["items"]
                .as_array()
                .unwrap()
                .len(),
            1
        );

        // Next scan deduplicates both IMAP messages into one candidate (the newest reply).
        let (_, candidates) = store.prepare_attention_triage(None).unwrap();
        let ids: Vec<&str> = candidates.iter().map(|c| c.id.as_str()).collect();
        assert_eq!(ids, vec!["imap-reply"]);

        // Rescanning the newer reply as not needing attention clears the stale flag on imap-root.
        store
            .save_attention_triage(
                &["imap-reply".into()],
                &[TriageDecision {
                    mail_id: "imap-reply".into(),
                    needs_attention: false,
                    reason: String::new(),
                    next_step: "done".into(),
                }],
            )
            .unwrap();
        assert_eq!(
            store.attention_triage_state(false).unwrap()["items"]
                .as_array()
                .unwrap()
                .len(),
            0
        );
    }
}
