use laravel::http::StatusCode;

use super::*;
use crate::{agents::Change, workspace_edits::Rejected};

impl Store {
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
                let has_tools = grant["tools"].as_array().is_some_and(|tools| {
                    tools.iter().any(|tool| tool == "read_email")
                        && tools.iter().any(|tool| tool == "propose_draft")
                });
                if !has_tools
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
        };
        db.commit()?;
        Ok(result)
    }
}
