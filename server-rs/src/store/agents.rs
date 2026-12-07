use laravel::http::StatusCode;

use super::*;
use crate::{
    agents::{self, Change},
    workspace_edits::Rejected,
};

fn has_reply_tools(grant: &Value) -> bool {
    grant["tools"].as_array().is_some_and(|tools| {
        tools.iter().any(|tool| tool == "read_email")
            && tools.iter().any(|tool| tool == "propose_draft")
    })
}

fn public_provider(value: Value) -> Value {
    json!({"provider": value["provider"], "baseURL": value["baseURL"], "model": value["model"], "revision": value["revision"], "hasKey": true})
}

impl Store {
    fn active_grant(&self, db: &Connection, id: &str) -> Result<Value> {
        get(&self.cipher, db, "agent", id)?.ok_or_else(|| {
            Rejected(
                StatusCode::FORBIDDEN,
                "Agent permission was revoked. Refresh Agent Reviews.",
            )
            .into()
        })
    }

    pub fn agent_settings(&self, id: &str, kind: &str) -> Result<Value> {
        let mut reader = self.reader()?;
        let db = reader.db.transaction()?;
        self.active_grant(&db, id)?;
        let settings = get(&self.cipher, &db, kind, id)?;
        Ok(match settings {
            Some(value) if kind == "agentProvider" => public_provider(value),
            Some(value) => value,
            None => Value::Null,
        })
    }

    pub fn agent_grants(&self) -> Result<Value> {
        Ok(Value::Array(all(
            &self.cipher,
            &self.reader()?.db,
            "agent",
        )?))
    }

    fn ensure_agent_accounts(&self, db: &Connection, input: &Value) -> Result<()> {
        for account in input["accountIds"].as_array().into_iter().flatten() {
            let id = account.as_str().context("Missing account identity")?;
            if get(&self.cipher, db, "account", id)?.is_none() {
                return Err(Rejected(StatusCode::BAD_REQUEST, "Account not found.").into());
            }
        }
        Ok(())
    }

    pub fn change_agent(&self, change: Change) -> Result<Value> {
        let mut writer = self.open_writer()?;
        let db = writer.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let result = match change {
            Change::Create(mut grant) => {
                self.ensure_agent_accounts(&db, &grant)?;
                let id = Uuid::new_v4().to_string();
                let mut token = [0u8; 32];
                getrandom::fill(&mut token)
                    .map_err(|_| anyhow!("Cannot generate an assistant token"))?;
                grant["id"] = id.clone().into();
                grant["token"] = hex::encode(token).into();
                grant["createdAt"] = now_millis()?.into();
                self.put_record(&db, "agent", &id, &grant)?;
                grant
            }
            Change::Edit(id, patch) => {
                self.ensure_agent_accounts(&db, &patch)?;
                let Some(mut grant) = get(&self.cipher, &db, "agent", &id)? else {
                    return Err(Rejected(StatusCode::NOT_FOUND, "Assistant not found.").into());
                };
                for key in ["name", "accountIds", "tools"] {
                    if let Some(value) = patch.get(key) {
                        grant[key] = value.clone();
                    }
                }
                self.put_record(&db, "agent", &id, &grant)?;
                if !has_reply_tools(&grant)
                    && let Some(mut automation) = get(&self.cipher, &db, "agentAutomation", &id)?
                    && automation["enabled"] == true
                {
                    automation["enabled"] = false.into();
                    automation["revision"] = Uuid::new_v4().to_string().into();
                    self.put_record(&db, "agentAutomation", &id, &automation)?;
                }
                grant
            }
            Change::Delete(id) => {
                for kind in ["agentProvider", "agentAutomation", "agent"] {
                    remove_record(&db, kind, &id)?;
                }
                json!({"ok":true})
            }
            Change::Reject(id, digest) => {
                let Some(mut proposal) = get(&self.cipher, &db, "proposal", &id)? else {
                    return Err(Rejected(StatusCode::NOT_FOUND, "Proposal not found.").into());
                };
                if proposal["status"] != "pending" || proposal["digest"] != digest {
                    return Err(
                        Rejected(StatusCode::CONFLICT, "Proposal changed or consumed.").into(),
                    );
                }
                proposal["status"] = "rejected".into();
                proposal["receipt"] = json!({"at":now_millis()?,"message":"Rejected by the user."});
                self.put_record(&db, "proposal", &id, &proposal)?;
                proposal
            }
            Change::SaveProvider(id, input) => {
                self.active_grant(&db, &id)?;
                let (provider, base, model, key) =
                    agents::provider_input(&input).ok_or(Rejected(
                        StatusCode::BAD_REQUEST,
                        "Check the provider settings and API key fields.",
                    ))?;
                let current = get(&self.cipher, &db, "agentProvider", &id)?.unwrap_or_default();
                if input["revision"] != current["revision"] {
                    return Err(Rejected(
                        StatusCode::CONFLICT,
                        "Provider settings changed. Reload before saving.",
                    )
                    .into());
                }
                let supplied = if provider == "custom" {
                    base.unwrap_or_default()
                } else {
                    agents::preset(provider).unwrap()
                };
                let base_url = agents::provider_endpoint(supplied).ok_or_else(|| {
                    let message = if url::Url::parse(supplied).is_err() {
                        "Choose a valid public HTTPS provider URL."
                    } else {
                        "Choose a public HTTPS provider URL without credentials, query or fragment."
                    };
                    Rejected(StatusCode::BAD_REQUEST, message)
                })?;
                if provider != "custom" && base.is_some_and(|base| base != base_url) {
                    return Err(
                        Rejected(StatusCode::BAD_REQUEST, "Use the preset provider URL.").into(),
                    );
                }
                let key = if !key.is_empty() {
                    key
                } else if current["baseURL"] == base_url {
                    current["apiKey"].as_str().unwrap_or_default()
                } else {
                    return Err(Rejected(
                        StatusCode::BAD_REQUEST,
                        "Enter a new API key for this endpoint.",
                    )
                    .into());
                };
                if key.is_empty() || !key.bytes().all(|byte| (0x21..=0x7e).contains(&byte)) {
                    return Err(Rejected(
                        StatusCode::BAD_REQUEST,
                        "Enter a valid API key without whitespace or control characters.",
                    )
                    .into());
                }
                let next = json!({"provider":provider, "baseURL":base_url, "model":model, "apiKey":key, "revision":Uuid::new_v4().to_string()});
                self.put_record(&db, "agentProvider", &id, &next)?;
                public_provider(next)
            }
            Change::RemoveProvider(id, input) => {
                self.active_grant(&db, &id)?;
                if !input.as_object().is_some_and(|fields| fields.len() == 1)
                    || !agents::settings_revision(&input["revision"])
                {
                    return Err(Rejected(
                        StatusCode::BAD_REQUEST,
                        "Choose the saved provider revision.",
                    )
                    .into());
                }
                let current = get(&self.cipher, &db, "agentProvider", &id)?.unwrap_or_default();
                if current["revision"] != input["revision"] {
                    return Err(Rejected(
                        StatusCode::CONFLICT,
                        "Provider settings changed. Reload before removing.",
                    )
                    .into());
                }
                remove_record(&db, "agentProvider", &id)?;
                json!({"ok":true})
            }
            Change::SaveAutomation(id, input) => {
                let grant = self.active_grant(&db, &id)?;
                let validated = agents::automation_input(&input).ok_or(Rejected(
                    StatusCode::BAD_REQUEST,
                    "Check the automatic reply settings.",
                ))?;
                let mut current =
                    get(&self.cipher, &db, "agentAutomation", &id)?.unwrap_or_else(|| json!({}));
                if input["revision"] != current["revision"] {
                    return Err(Rejected(
                        StatusCode::CONFLICT,
                        "Automatic reply settings changed. Reload before saving.",
                    )
                    .into());
                }
                if validated["enabled"] == true {
                    if !has_reply_tools(&grant) {
                        return Err(Rejected(
                            StatusCode::FORBIDDEN,
                            "Automatic replies need read_email and propose_draft permission.",
                        )
                        .into());
                    }
                    if get(&self.cipher, &db, "agentProvider", &id)?.is_none() {
                        return Err(Rejected(
                            StatusCode::BAD_REQUEST,
                            "Save a provider key before turning on automatic replies.",
                        )
                        .into());
                    }
                }
                for (key, value) in validated.as_object().unwrap() {
                    current[key] = value.clone();
                }
                current["agentId"] = id.clone().into();
                current["revision"] = Uuid::new_v4().to_string().into();
                self.put_record(&db, "agentAutomation", &id, &current)?;
                current
            }
        };
        db.commit()?;
        Ok(result)
    }
}
