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

pub struct Preparation {
    pub config: Value,
    pub mail: Value,
    payload: Value,
    grant: Value,
    account: Value,
    evidence: String,
}

impl Store {
    pub fn agent_preparation(&self, id: &str, source: &str, revision: &str) -> Result<Preparation> {
        let mut reader = self.reader()?;
        let db = reader.db.transaction()?;
        self.read_agent_preparation(&db, id, source, revision)
    }

    fn read_agent_preparation(
        &self,
        db: &Connection,
        id: &str,
        source: &str,
        revision: &str,
    ) -> Result<Preparation> {
        use crate::providers::string;
        let source_id = string(&json!(source))?;
        let mail = get(&self.cipher, db, "mail", &source_id)?
            .filter(|mail| mail["direction"] != "sent")
            .ok_or(Rejected(
                StatusCode::BAD_REQUEST,
                "Choose one available received email.",
            ))?;
        let grant = self.active_grant(db, id)?;
        let denied = || {
            Rejected(
                StatusCode::FORBIDDEN,
                "This account requires read_email and propose_draft permission.",
            )
        };
        if !has_reply_tools(&grant)
            || !grant["accountIds"]
                .as_array()
                .is_some_and(|ids| ids.contains(&mail["accountId"]))
        {
            return Err(denied().into());
        }
        let account =
            get(&self.cipher, db, "account", &string(&mail["accountId"])?)?.ok_or_else(denied)?;
        let config = get(&self.cipher, db, "agentProvider", id)?
            .filter(|value| value["revision"] == revision)
            .ok_or(Rejected(
                StatusCode::CONFLICT,
                "Save or reload the provider settings before preparing a draft.",
            ))?;
        let address = mail["replyTo"]
            .as_str()
            .filter(|text| !text.is_empty())
            .or_else(|| mail["address"].as_str())
            .unwrap_or_default();
        let invalid = || {
            Rejected(
                StatusCode::BAD_REQUEST,
                "The source needs one valid reply address.",
            )
        };
        if address.contains(['\r', '\n', '\0']) {
            return Err(invalid().into());
        }
        let message = format!("To: {address}\r\n\r\n");
        let parsed = mail_parser::MessageParser::default()
            .parse_headers(message.as_bytes())
            .ok_or_else(invalid)?;
        let addresses = parsed
            .to()
            .ok_or_else(invalid)?
            .mailboxes()
            .filter_map(|mailbox| mailbox.address())
            .collect::<Vec<_>>();
        let [recipient] = addresses.as_slice() else {
            return Err(invalid().into());
        };
        if !crate::contacts::valid_email(recipient) || recipient.len() > 320 {
            return Err(invalid().into());
        }
        let subject = mail["subject"].as_str().unwrap_or_default();
        let subject = if subject
            .get(..3)
            .is_some_and(|text| text.eq_ignore_ascii_case("re:"))
        {
            subject.into()
        } else {
            format!("Re: {subject}")
        };
        let mut content = json!({"to":[recipient],"subject":subject,"body":""});
        for (from, to) in [
            ("messageId", "inReplyTo"),
            ("threadId", "threadId"),
            ("references", "references"),
        ] {
            if let Some(value) = mail.get(from) {
                content[to] = value.clone();
            }
        }
        if let Some(message) = mail["messageId"].as_str().filter(|id| !id.is_empty()) {
            let mut references = mail["references"]
                .as_array()
                .into_iter()
                .flatten()
                .filter(|id| *id != message)
                .cloned()
                .collect::<Vec<_>>();
            references.drain(..references.len().saturating_sub(99));
            references.push(json!(message));
            content["references"] = references.into();
        }
        let (mut payload, _) = drafts::draft_content(content, false).ok_or(Rejected(
            StatusCode::BAD_REQUEST,
            "Source reply fields exceed draft limits.",
        ))?;
        payload.insert("accountId".into(), mail["accountId"].clone());
        let evidence = self
            .agent_evidence(db, source)?
            .context("Source unavailable")?;
        Ok(Preparation {
            config,
            mail,
            payload: Value::Object(payload),
            grant,
            account,
            evidence,
        })
    }

    pub fn check_agent_preparation(&self, id: &str, old: &Preparation) -> Result<()> {
        let mut reader = self.reader()?;
        let db = reader.db.transaction()?;
        self.same_preparation(&db, id, old)
    }

    fn same_preparation(&self, db: &Connection, id: &str, old: &Preparation) -> Result<()> {
        use crate::providers::string;
        let fresh = self.read_agent_preparation(
            db,
            id,
            old.mail["id"].as_str().context("Source unavailable")?,
            &string(&old.config["revision"])?,
        );
        if !fresh.is_ok_and(|fresh| {
            fresh.grant == old.grant
                && fresh.account == old.account
                && fresh.evidence == old.evidence
                && fresh.mail["preview"] == old.mail["preview"]
                && fresh.config == old.config
        }) {
            return Err(Rejected(
                StatusCode::CONFLICT,
                "Source, permission or provider changed. Prepare a fresh proposal.",
            )
            .into());
        }
        Ok(())
    }

    pub fn save_agent_preparation(
        &self,
        id: &str,
        old: Preparation,
        body: &str,
        automatic: bool,
    ) -> Result<Option<Value>> {
        let mut writer = self.open_writer()?;
        let db = writer.transaction_with_behavior(TransactionBehavior::Immediate)?;
        self.same_preparation(&db, id, &old)?;
        if automatic && self.already_proposed(&db, id, &old.mail["id"])? {
            return Ok(None);
        }
        let proposal_id = Uuid::new_v4().to_string();
        let mut payload = old.payload;
        payload["body"] = body.into();
        let mut proposal = json!({"id":proposal_id,"agentId":id,"accountId":old.account["id"],"action":"draft",
            "payload":payload,"sourceMailId":old.mail["id"],"sourceFingerprint":old.evidence,"origin":"app","createdAt":now_millis()?});
        proposal["digest"] = hex::encode(Sha256::digest(wire_json::encode(&proposal))).into();
        proposal["status"] = "pending".into();
        self.put_record(&db, "proposal", &proposal_id, &proposal)?;
        db.commit()?;
        Ok(Some(proposal))
    }

    fn already_proposed(&self, db: &Connection, id: &str, mail: &Value) -> Result<bool> {
        Ok(all(&self.cipher, db, "proposal")?
            .iter()
            .any(|proposal| proposal["agentId"] == id && proposal["sourceMailId"] == *mail))
    }

    pub fn agent_scan(&self, id: &str) -> Result<Vec<String>> {
        let mut writer = self.open_writer()?;
        let db = writer.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let permission = self.active_grant(&db, id)?;
        if !has_reply_tools(&permission) {
            return Err(Rejected(
                StatusCode::FORBIDDEN,
                "Scanning needs read_email and propose_draft permission.",
            )
            .into());
        }
        if get(&self.cipher, &db, "agentProvider", id)?.is_none() {
            return Err(Rejected(
                StatusCode::BAD_REQUEST,
                "Save a provider key before scanning.",
            )
            .into());
        }
        if get(&self.cipher, &db, "agentAutomation", id)?.is_none() {
            self.put_record(&db,"agentAutomation",id,&json!({"agentId":id,"enabled":false,"scope":"important","instruction":"","dailyLimit":20,"revision":Uuid::new_v4()}))?;
        }
        let mut mail = all(&self.cipher, &db, "mail")?;
        mail.retain(|mail| {
            mail["direction"] != "sent"
                && mail["unread"] == true
                && mail["archived"] != true
                && !mail["handled"]
                    .as_bool()
                    .unwrap_or_else(|| !mail["handled"].is_null())
                && permission["accountIds"]
                    .as_array()
                    .is_some_and(|ids| ids.contains(&mail["accountId"]))
        });
        mail.sort_by_key(|mail| std::cmp::Reverse(mail["date"].as_i64().unwrap_or(0)));
        let ids = mail
            .iter()
            .filter_map(|mail| mail["id"].as_str().map(str::to_owned))
            .collect();
        db.commit()?;
        Ok(ids)
    }

    pub fn automation_agents(&self) -> Result<Vec<String>> {
        all(&self.cipher, &self.reader()?.db, "agentAutomation")?
            .iter()
            .filter(|value| value["enabled"] == true)
            .map(|value| crate::providers::string(&value["agentId"]))
            .collect()
    }

    pub fn automation_step(
        &self,
        id: &str,
        source: &str,
        manual: bool,
        day: &str,
    ) -> Result<crate::agent_provider::Step> {
        use crate::agent_provider::Step;
        let mut reader = self.reader()?;
        let db = reader.db.transaction()?;
        let Some(settings) = get(&self.cipher, &db, "agentAutomation", id)?
            .filter(|settings| manual || settings["enabled"] == true)
        else {
            return Ok(Step::Stop(None));
        };
        let Some(grant) = get(&self.cipher, &db, "agent", id)? else {
            return Ok(Step::Stop(None));
        };
        let Some(config) = get(&self.cipher, &db, "agentProvider", id)? else {
            return Ok(Step::Stop(Some(
                "Save a provider key to run automatically.".into(),
            )));
        };
        let Some(mail) = get(
            &self.cipher,
            &db,
            "mail",
            &crate::providers::string(&json!(source))?,
        )?
        else {
            return Ok(Step::Skip);
        };
        if mail["direction"] == "sent"
            || mail["unread"] != true
            || mail["archived"] == true
            || !grant["accountIds"]
                .as_array()
                .is_some_and(|ids| ids.contains(&mail["accountId"]))
            || settings["scope"] == "important" && mail["category"] != "important"
            || crate::agent_provider::automated_sender(&mail)
            || self.already_proposed(&db, id, &mail["id"])?
        {
            return Ok(Step::Skip);
        }
        let count = if settings["day"] == day {
            settings["count"].as_u64().unwrap_or(0)
        } else {
            0
        };
        let limit = settings["dailyLimit"].as_u64().unwrap_or(20);
        if count >= limit {
            return Ok(Step::Stop(Some(crate::agent_provider::limit_message(
                limit,
            ))));
        }
        Ok(Step::Prepare(
            crate::providers::string(&config["revision"])?,
            crate::providers::string(&settings["instruction"])?,
        ))
    }

    pub fn count_agent_attempt(&self, id: &str, day: &str, manual: bool) -> Result<()> {
        let mut writer = self.open_writer()?;
        let db = writer.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let Some(mut settings) = get(&self.cipher, &db, "agentAutomation", id)?
            .filter(|settings| manual || settings["enabled"] == true)
        else {
            return Err(
                Rejected(StatusCode::CONFLICT, "Automatic replies were switched off.").into(),
            );
        };
        let count = if settings["day"] == day {
            settings["count"].as_u64().unwrap_or(0)
        } else {
            0
        };
        if count >= settings["dailyLimit"].as_u64().unwrap_or(20) {
            return Err(Rejected(StatusCode::CONFLICT, "Daily reply limit reached.").into());
        }
        settings["day"] = day.into();
        settings["count"] = (count + 1).into();
        self.put_record(&db, "agentAutomation", id, &settings)?;
        db.commit()?;
        Ok(())
    }

    pub fn save_automation_result(&self, id: &str, result: &str) -> Result<()> {
        let mut writer = self.open_writer()?;
        let db = writer.transaction_with_behavior(TransactionBehavior::Immediate)?;
        if let Some(mut settings) = get(&self.cipher, &db, "agentAutomation", id)? {
            settings["lastRunAt"] = now_millis()?.into();
            settings["lastResult"] = result.into();
            self.put_record(&db, "agentAutomation", id, &settings)?;
        }
        db.commit()?;
        Ok(())
    }

    pub(super) fn agent_evidence(&self, db: &Connection, id: &str) -> Result<Option<String>> {
        let mail = self.workspace_envelopes(db)?;
        let conversations = crate::workspace::Conversations::new(&mail);
        let Some(members) = conversations.members(id) else {
            return Ok(None);
        };
        Ok(Some(crate::workspace::fingerprint(
            &self.conversation_messages(db, &members)?,
        )))
    }

    fn validate_proposal(&self, db: &Connection, proposal: &Value) -> Result<()> {
        let tool = match proposal["action"].as_str() {
            Some("draft") => "propose_draft",
            Some("send") => "reply_to_email",
            Some("archive") => "archive_email",
            Some("read") => "mark_read",
            _ => return Err(Rejected(StatusCode::BAD_REQUEST, "Unknown proposal action.").into()),
        };
        let agent = crate::providers::string(&proposal["agentId"])?;
        let account = crate::providers::string(&proposal["accountId"])?;
        if !get(&self.cipher, db, "agent", &agent)?.is_some_and(|grant| {
            grant["tools"]
                .as_array()
                .is_some_and(|items| items.iter().any(|item| item == tool))
                && grant["accountIds"]
                    .as_array()
                    .is_some_and(|items| items.contains(&proposal["accountId"]))
        }) || get(&self.cipher, db, "account", &account)?.is_none()
        {
            return Err(Rejected(
                StatusCode::FORBIDDEN,
                "This agent has no grant for that account and tool.",
            )
            .into());
        }
        let app = proposal["origin"] == "app"
            || (proposal.get("origin").is_none()
                && proposal["action"] == "draft"
                && proposal["createdAt"]
                    .as_f64()
                    .is_some_and(|time| time < 1794070125000.0)
                && get(&self.cipher, db, "agentProvider", &agent)?.is_some());
        if !app
            && !first(&self.cipher, db, "mcp")?.is_some_and(|settings| settings["enabled"] == true)
        {
            return Err(Rejected(
                StatusCode::FORBIDDEN,
                "MCP is disabled. Agent approvals are revoked.",
            )
            .into());
        }
        if let Some(id) = proposal["sourceMailId"]
            .as_str()
            .filter(|id| !id.is_empty())
        {
            let source = get(
                &self.cipher,
                db,
                "mail",
                &crate::providers::string(&proposal["sourceMailId"])?,
            )?;
            if !source.is_some_and(|source| source["accountId"] == proposal["accountId"])
                || !self
                    .agent_evidence(db, id)?
                    .is_some_and(|hash| hash == proposal["sourceFingerprint"])
            {
                return Err(Rejected(
                    StatusCode::CONFLICT,
                    "Conversation evidence changed. Request a fresh proposal.",
                )
                .into());
            }
        }
        Ok(())
    }

    pub fn consume_agent_proposal(&self, id: &str, digest: &str) -> Result<Value> {
        let mut writer = self.open_writer()?;
        let db = writer.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let mut proposal = get(&self.cipher, &db, "proposal", id)?
            .ok_or(Rejected(StatusCode::NOT_FOUND, "Proposal not found."))?;
        if proposal["status"] != "pending" || proposal["digest"] != digest {
            return Err(Rejected(
                StatusCode::CONFLICT,
                "Proposal changed or has already been consumed.",
            )
            .into());
        }
        self.validate_proposal(&db, &proposal)?;
        proposal["status"] = "executing".into();
        proposal["receipt"] = json!({"at":now_millis()?,"message":"Approval consumed. Execution started; interruption must not be retried."});
        self.put_record(&db, "proposal", id, &proposal)?;
        db.commit()?;
        Ok(proposal)
    }

    pub fn verify_agent_proposal(&self, proposal: &Value) -> Result<()> {
        let mut reader = self.reader()?;
        let db = reader.db.transaction()?;
        let id = crate::providers::string(&proposal["id"])?;
        ensure!(
            get(&self.cipher, &db, "proposal", &id)?.as_ref() == Some(proposal),
            "Approval no longer current"
        );
        self.validate_proposal(&db, proposal)
    }

    pub fn finish_agent_proposal(
        &self,
        mut proposal: Value,
        result: Result<Option<Value>>,
    ) -> Result<Value> {
        let id = crate::providers::string(&proposal["id"])?;
        let ok = result.is_ok();
        let message = match (&result, proposal["action"].as_str()) {
            (Err(_), _) => "Execution failed. Check the source and account before proposing again.",
            (Ok(_), Some("send")) => {
                "Saved to Drafts. Not sent. Edit and send it from the composer."
            }
            _ => "Action completed.",
        };
        proposal["status"] = if ok { "succeeded" } else { "failed" }.into();
        proposal["receipt"] = json!({"at":now_millis()?,"message":message});
        if let Ok(Some(draft)) = result {
            proposal["receipt"]["draftId"] = draft;
        }
        let mut writer = self.open_writer()?;
        let db = writer.transaction_with_behavior(TransactionBehavior::Immediate)?;
        if get(&self.cipher, &db, "proposal", &id)?.is_some_and(|value| {
            value["status"] == "executing" && value["digest"] == proposal["digest"]
        }) {
            self.put_record(&db, "proposal", &id, &proposal)?;
        }
        db.commit()?;
        Ok(proposal)
    }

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
