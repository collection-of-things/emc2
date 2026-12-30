use super::*;
use crate::{
    mcp::{
        self, mail,
        tools::{Refused, permitted},
    },
    workspace_edits::{self, Action},
};

impl Store {
    pub fn call_mcp(&self, bearer: &str, tool: &str, input: Value) -> Result<Value> {
        if matches!(
            tool,
            "get_connection_status"
                | "list_accounts"
                | "list_emails"
                | "search_emails"
                | "get_thread"
                | "list_inbox_rules"
                | "list_projects"
                | "list_commitments"
        ) || tool == "read_email" && input["markRead"] != true
        {
            let mut reader = self.reader()?;
            let tx = reader.db.transaction()?;
            return self.run_mcp(&tx, bearer, tool, input);
        }
        let mut writer = self.open_writer()?;
        let tx = writer.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let result = self.run_mcp(&tx, bearer, tool, input)?;
        tx.commit()?;
        Ok(result)
    }

    fn run_mcp(&self, db: &Connection, bearer: &str, tool: &str, input: Value) -> Result<Value> {
        let settings = first(&self.cipher, db, "mcp")?.unwrap_or_else(mcp::defaults);
        ensure!(settings["enabled"] == true, "MCP disabled");
        let agent = all(&self.cipher, db, "agent")?
            .into_iter()
            .find(|agent| mcp::token_matches(bearer, &agent["token"]));
        ensure!(
            agent.is_some() || mcp::token_matches(bearer, &settings["token"]),
            "MCP token changed"
        );
        let agent_id = agent.as_ref().map_or("", |agent| mail::text(agent, "id"));
        let accounts: Vec<_> = match agent
            .as_ref()
            .and_then(|agent| agent["accountIds"].as_array())
        {
            Some(ids) => all(&self.cipher, db, "account")?
                .into_iter()
                .filter(|account| ids.contains(&account["id"]))
                .collect(),
            None => Vec::new(),
        };
        let grant =
            |tool, account: Option<&str>| permitted(agent.as_ref(), &accounts, tool, account);
        let account = input["accountId"].as_str();
        let id = || crate::providers::string(&input["id"]);
        let source = |tool| -> Result<Value> {
            let mail = get(&self.cipher, db, "mail", &id()?)?.context("Message not found")?;
            grant(
                tool,
                Some(mail["accountId"].as_str().context("Missing account")?),
            )?;
            Ok(mail)
        };
        let now = now_millis()?;
        match tool {
            "get_connection_status" => Ok(json!({
                "version":1,"capabilities":{"mailViews":["inbox","sent","all"],
                    "searchSyntax":["substring","app"],"mailFilters":["pinnedOnly"],"redaction":["accounts","mail"],
                    "reply":{"mode":"proposal","approval":"draft","sendsMail":false}},
                "permissions":{"tools":agent.as_ref().map(|a| a["tools"].clone()).unwrap_or(json!([])), "accountCount":accounts.len()}
            })),
            "list_accounts" => {
                grant("list_accounts", None)?;
                Ok(json!(accounts.iter().map(|a| json!({"id":a["id"],"provider":a["provider"],
                    "email":if input["redact"] == true { mail::redact_address(mail::text(a,"email")) } else { a["email"].clone() }
                })).collect::<Vec<_>>()))
            }
            "list_emails" | "search_emails" => {
                grant(
                    if tool == "list_emails" {
                        "list_emails"
                    } else {
                        "search_emails"
                    },
                    account,
                )?;
                let permitted = all(&self.cipher, db, "mail")?
                    .into_iter()
                    .filter(|m| accounts.iter().any(|a| a["id"] == m["accountId"]))
                    .collect::<Vec<_>>();
                mail::page(&input, &permitted, &accounts, now).ok_or_else(|| Refused::Query.into())
            }
            "read_email" | "get_thread" => {
                let selected = source(if tool == "read_email" {
                    "read_email"
                } else {
                    "get_thread"
                })?;
                if input["markRead"] == true && tool == "read_email" {
                    grant("mark_read", selected["accountId"].as_str())?;
                    return self.mcp_propose(
                        db,
                        agent_id,
                        &selected["accountId"],
                        "read",
                        json!({"mailId":selected["id"]}),
                        Some(&selected["id"]),
                    );
                }
                let redact = input["redact"] == true;
                if !redact && tool == "read_email" {
                    return Ok(mail::full(&selected, now));
                }
                let mut thread = self
                    .conversation_in(db, &id()?)?
                    .context("Message not found")?;
                let messages = thread["messages"]
                    .as_array()
                    .context("Invalid conversation")?;
                let names = if redact {
                    mail::private_names(&accounts, messages)
                } else {
                    Vec::new()
                };
                if tool == "read_email" {
                    return Ok(mail::redacted(&selected, now, &names, true));
                }
                thread["emails"] = json!(
                    messages
                        .iter()
                        .map(|m| if redact {
                            mail::redacted(m, now, &names, true)
                        } else {
                            mail::full(m, now)
                        })
                        .collect::<Vec<_>>()
                );
                let result = thread.as_object_mut().unwrap();
                result.shift_remove("accountId");
                result.shift_remove("messages");
                if redact {
                    for gap in result
                        .get_mut("gaps")
                        .and_then(Value::as_array_mut)
                        .into_iter()
                        .flatten()
                    {
                        let value = gap.as_str().unwrap_or_default();
                        *gap = if let Some(reference) =
                            value.strip_prefix("Referenced message unavailable: ")
                        {
                            let masked = mcp::privacy::message_id(&reference.into());
                            format!(
                                "Referenced message unavailable: {}",
                                masked.as_str().unwrap()
                            )
                            .into()
                        } else {
                            mail::redact_text(value, &names).into()
                        };
                    }
                    if let Some(error) = result.get_mut("coverage").and_then(|c| c.get_mut("error"))
                    {
                        *error =
                            mail::redact_text(error.as_str().unwrap_or_default(), &names).into();
                    }
                }
                Ok(thread)
            }
            "archive_email" | "mark_read" => {
                let (permission, action) = if tool == "archive_email" {
                    ("archive_email", "archive")
                } else {
                    ("mark_read", "read")
                };
                let selected = source(permission)?;
                self.mcp_propose(
                    db,
                    agent_id,
                    &selected["accountId"],
                    action,
                    json!({"mailId":selected["id"]}),
                    Some(&selected["id"]),
                )
            }
            "reply_to_email" => {
                let selected = source("reply_to_email")?;
                let account = accounts
                    .iter()
                    .find(|a| a["id"] == selected["accountId"])
                    .context("Missing account")?;
                let payload = mail::reply(&selected, account, &input).context("Invalid reply")?;
                self.mcp_propose(
                    db,
                    agent_id,
                    &selected["accountId"],
                    "send",
                    payload,
                    Some(&selected["id"]),
                )
            }
            "propose_draft" => {
                grant("propose_draft", account)?;
                let mut content = input["content"].clone();
                if content["to"].is_string() {
                    content["to"] = json!([content["to"]]);
                }
                drafts::draft_content(content.clone(), false).context("Invalid draft")?;
                content["accountId"] = input["accountId"].clone();
                self.mcp_propose(
                    db,
                    agent_id,
                    &input["accountId"],
                    "draft",
                    content,
                    input
                        .get("sourceMailId")
                        .filter(|s| s.as_str().is_some_and(|s| !s.is_empty())),
                )
            }
            "mark_handled" | "unmark_handled" => {
                let mut selected = source("mark_handled")?;
                let mark = tool == "mark_handled";
                if mark && selected["archived"] == true {
                    return Err(Refused::Handled(
                        "Archived mail cannot be marked handled. It is already out of the Inbox.",
                    )
                    .into());
                }
                let old = &selected["handled"];
                if old.is_object() && !(old["by"] == "agent" && old["agentId"] == agent_id) {
                    return Err(Refused::Handled(match old["by"].as_str() {
                        Some("agent") => "Another assistant marked this email handled. Only it or the user can change that.",
                        Some("autopilot") => "Inbox autopilot marked this email handled. Only the user can change that.",
                        _ => "The user marked this email handled. Only the user can change that.",
                    }).into());
                }
                if mark {
                    ensure!(selected["direction"] != "sent", "Cannot handle Sent mail");
                    if mail_summary::is_protected_mail(&selected) {
                        return Err(Refused::Handled(
                            "Security-alert and verification emails cannot be marked handled by an assistant.",
                        )
                        .into());
                    }
                    selected["handled"] = json!({"at":now,"by":"agent","reason":input["reason"],
                        "agentId":agent_id,"agentName":agent.as_ref().context("Missing grant")?["name"]});
                } else {
                    selected
                        .as_object_mut()
                        .context("Invalid mail")?
                        .shift_remove("handled");
                }
                self.put_record(db, "mail", &id()?, &selected)?;
                Ok(json!({"email":{"id":selected["id"],"handled":mail::handled(&selected)}}))
            }
            "list_inbox_rules" | "set_inbox_rule" | "remove_inbox_rule" => {
                self.mcp_rules(db, tool, input, agent.as_ref(), &accounts)
            }
            "list_projects" | "list_commitments" | "create_project" | "track_commitment" => {
                self.mcp_work(db, tool, input, agent.as_ref(), &accounts)
            }
            _ => anyhow::bail!("Unknown MCP tool"),
        }
    }

    fn mcp_propose(
        &self,
        db: &Connection,
        agent_id: &str,
        account: &Value,
        action: &str,
        payload: Value,
        source: Option<&Value>,
    ) -> Result<Value> {
        let account_id = crate::providers::string(account)?;
        ensure!(
            get(&self.cipher, db, "account", &account_id)?.is_some(),
            "Unknown proposal account"
        );
        let pending_count = all(&self.cipher, db, "proposal")?
            .iter()
            .filter(|p| p["agentId"] == agent_id && p["status"] == "pending")
            .count();
        ensure!(
            pending_count < 100,
            "Pending proposal limit reached for this assistant"
        );
        let id = Uuid::new_v4().to_string();
        let mut proposal = json!({"id":id,"agentId":agent_id,"accountId":account,"action":action,"payload":payload});
        if let Some(source) = source {
            let source_id = crate::providers::string(source)?;
            ensure!(
                get(&self.cipher, db, "mail", &source_id)?
                    .is_some_and(|m| m["accountId"] == *account),
                "Wrong source account"
            );
            proposal["sourceMailId"] = source.clone();
            proposal["sourceFingerprint"] = self
                .agent_evidence(db, source.as_str().unwrap())?
                .context("Missing source evidence")?
                .into();
        }
        proposal["createdAt"] = now_millis()?.into();
        proposal["digest"] = digest(wire_json::encode(&proposal).as_bytes()).into();
        proposal["status"] = "pending".into();
        self.put_record(db, "proposal", &id, &proposal)?;
        Ok(proposal)
    }

    fn mcp_rules(
        &self,
        db: &Connection,
        tool: &str,
        input: Value,
        agent: Option<&Value>,
        accounts: &[Value],
    ) -> Result<Value> {
        let agent_id = agent.map_or("", |a| mail::text(a, "id"));
        let mut rules = all(&self.cipher, db, "rule")?;
        let view = |rule: &Value| {
            let mut result = json!({"id":rule["id"],"accountId":rule["accountId"],"sender":rule["sender"],"reason":rule["instruction"],
                "createdBy":if rule["agentId"].is_string() {"assistant"} else {"you"}, "createdAt":rule["createdAt"]});
            if let Some(tab) = rule.get("tab") {
                result["tab"] = tab.clone();
            } else if rule["category"] == "important" {
                result["tab"] = "primary".into();
            }
            if let Some(condition) = rule.get("condition") {
                result["condition"] = condition.clone();
            }
            result
        };
        if tool == "remove_inbox_rule" {
            let id = crate::providers::string(&input["id"])?;
            let pos = rules
                .iter()
                .position(|r| r["id"] == input["id"] && r["accountId"].is_string())
                .ok_or(Refused::Rule("Rule not found."))?;
            let old = rules.remove(pos);
            permitted(
                agent,
                accounts,
                "manage_inbox_rules",
                old["accountId"].as_str(),
            )?;
            authorize_rule(agent_id, &old, true)?;
            remove_record(db, "rule", &id)?;
            for mut item in all(&self.cipher, db, "mail")? {
                if mail_summary::matches_rule(&item, &old) {
                    mail_summary::sort_incoming(&mut item, &rules);
                    self.put_record(db, "mail", &crate::providers::string(&item["id"])?, &item)?;
                }
            }
            return Ok(json!({"ok":true}));
        }
        let account = mail::text(&input, "accountId");
        permitted(agent, accounts, "manage_inbox_rules", Some(account))?;
        if tool == "list_inbox_rules" {
            rules.sort_by_key(|r| std::cmp::Reverse(r["createdAt"].as_u64()));
            return Ok(
                json!({"rules":rules.iter().filter(|r| r["accountId"] == account).map(view).collect::<Vec<_>>()}),
            );
        }
        let sender = mail::text(&input, "sender");
        let primary = input["tab"] == "primary";
        let mut rule = json!({"accountId":account,"sender":sender,"tab":input["tab"],"instruction":input["reason"],
            "category":if primary {"important"} else {"other"},"relevance":if primary {2} else {1}});
        if let Some(condition) = input.get("condition") {
            rule["condition"] = condition.clone();
        }
        crate::rules::validate_fields(&mut rule).context("Invalid rule")?;
        let created_at = rules
            .iter()
            .filter_map(|r| r["createdAt"].as_u64())
            .map(|at| at.saturating_add(1))
            .fold(now_millis()?, u64::max);
        let existing = rules.iter().position(|r| {
            r["accountId"] == account
                && mail::text(r, "sender").eq_ignore_ascii_case(sender)
                && r["condition"] == rule["condition"]
        });
        let id = if let Some(pos) = existing {
            authorize_rule(agent_id, &rules[pos], false)?;
            crate::providers::string(&rules.remove(pos)["id"])?
        } else {
            let agent_rules = rules.iter().filter(|r| r["agentId"] == agent_id).count();
            ensure!(
                agent_rules < 100,
                "Inbox rule limit reached for this assistant"
            );
            Uuid::new_v4().to_string()
        };
        let messages = all(&self.cipher, db, "mail")?;
        if !primary
            && messages.iter().any(|m| {
                m["accountId"] == account
                    && m["direction"] == "sent"
                    && mail::addresses(&format!("{}, {}", mail::text(m, "to"), mail::text(m, "cc")))
                        .iter()
                        .any(|a| a.eq_ignore_ascii_case(sender))
            })
        {
            return Err(Refused::Rule("This sender is someone the user has written to. Their mail stays in Primary; only the user can move it.").into());
        }
        rule["id"] = id.clone().into();
        rule["createdAt"] = created_at.into();
        rule["agentId"] = agent_id.into();
        self.put_record(db, "rule", &id, &rule)?;
        rules.push(rule.clone());
        for mut item in messages {
            if mail_summary::winning_rule(&item, &rules).is_some_and(|winner| winner["id"] == id) {
                mail_summary::sort_incoming(&mut item, &rules);
                self.put_record(db, "mail", &crate::providers::string(&item["id"])?, &item)?;
            }
        }
        Ok(json!({"rule":view(&rule)}))
    }

    fn mcp_work(
        &self,
        db: &Connection,
        tool: &str,
        mut input: Value,
        agent: Option<&Value>,
        accounts: &[Value],
    ) -> Result<Value> {
        let account = crate::providers::string(&input["accountId"])?;
        let permission = match tool {
            "list_projects" => "list_projects",
            "list_commitments" => "list_commitments",
            "create_project" => "create_project",
            _ => "track_commitment",
        };
        permitted(agent, accounts, permission, Some(&account))?;
        let in_account = |id: &Value| -> Result<bool> {
            Ok(
                get(&self.cipher, db, "mail", &crate::providers::string(id)?)?
                    .is_some_and(|m| m["accountId"] == account),
            )
        };
        let sources_in_account = |sources: &Value| -> Result<bool> {
            for source in sources.as_array().context("Invalid project sources")? {
                if !in_account(source)? {
                    return Ok(false);
                }
            }
            Ok(true)
        };
        let project_visible = |project: &Value| -> Result<bool> {
            Ok(project["accountIds"] == json!([account])
                && project["sourceMailIds"]
                    .as_array()
                    .is_some_and(|ids| !ids.is_empty())
                && sources_in_account(&project["sourceMailIds"])?)
        };
        let project_allowed = |id: &Value| -> Result<bool> {
            if id.is_null() {
                return Ok(true);
            }
            match get(&self.cipher, db, "project", &crate::providers::string(id)?)? {
                Some(project) => project_visible(&project),
                None => Ok(false),
            }
        };
        let commitment_visible = |item: &Value| -> Result<bool> {
            if item["accountId"] != account
                || !in_account(&item["sourceMailId"])?
                || !sources_in_account(&item["evidenceMailIds"])?
                || !project_allowed(&item["projectId"])?
            {
                return Ok(false);
            }
            for entry in item["history"]
                .as_array()
                .context("Invalid commitment history")?
            {
                if !sources_in_account(&entry["evidenceMailIds"])? {
                    return Ok(false);
                }
            }
            Ok(true)
        };
        if tool == "list_projects" || tool == "list_commitments" {
            let projects = tool == "list_projects";
            let (kind, key) = if projects {
                ("project", "projects")
            } else {
                ("commitment", "commitments")
            };
            let mut visible = Vec::new();
            for item in all(&self.cipher, db, kind)? {
                if if projects {
                    project_visible(&item)?
                } else {
                    commitment_visible(&item)?
                } {
                    visible.push(item);
                }
            }
            return Ok(json!({(key):visible}));
        }
        let fields = input.as_object_mut().unwrap();
        let request_id = fields
            .shift_remove("requestId")
            .context("Missing request ID")?;
        let key = json!({"agentId":agent.context("Missing grant")?["id"],"tool":tool,"requestId":request_id});
        let id = format!("agent-{}", digest(wire_json::encode(&key).as_bytes()));
        let project = tool == "create_project";
        let kind = if project { "project" } else { "commitment" };
        if project {
            fields.shift_remove("accountId");
        }
        input = workspace_edits::validate(
            input,
            if project {
                Action::CreateProject
            } else {
                Action::CreateCommitment
            },
        )
        .context("Invalid work input")?;
        if project {
            ensure!(
                sources_in_account(&input["sourceMailIds"])?,
                "Wrong source account"
            );
            input["accountIds"] = json!([account]);
            input["crossAccountConfirmed"] = false.into();
        } else {
            ensure!(
                in_account(&input["sourceMailId"])?
                    && sources_in_account(&input["evidenceMailIds"])?
                    && project_allowed(&input["projectId"])?,
                "Wrong source account"
            );
            workspace_edits::deadlines(&mut input).context("Invalid deadline")?;
        }
        if let Some(existing) = get(&self.cipher, db, kind, &id)? {
            let mut fields = existing.clone();
            let data = fields.as_object_mut().context("Invalid saved work")?;
            for name in ["id", "revision", "updatedAt", "history"] {
                data.shift_remove(name);
            }
            ensure!(
                existing["revision"] == 1
                    && fields == input
                    && if project {
                        project_visible(&existing)?
                    } else {
                        commitment_visible(&existing)?
                    },
                "Creation conflict"
            );
            return Ok(existing);
        }
        let existing_work = all(&self.cipher, db, kind)?;
        let agent_work_count = existing_work
            .iter()
            .filter(|item| {
                item["id"]
                    .as_str()
                    .is_some_and(|item_id| item_id.starts_with("agent-"))
            })
            .count();
        ensure!(
            agent_work_count < 200,
            "Assistant work record limit reached"
        );
        input["id"] = id.clone().into();
        input["revision"] = 1.into();
        input["updatedAt"] = now_millis()?.into();
        if !project {
            input["history"] = json!([super::workspace_edits::commitment_history(&input)]);
        }
        self.put_record(db, kind, &id, &input)?;
        Ok(input)
    }
}

fn authorize_rule(agent: &str, old: &Value, removing: bool) -> Result<()> {
    if old["agentId"].is_null() {
        return Err(Refused::Rule(if removing {
            "You set this rule in Teach. Assistants cannot remove your rules."
        } else {
            "You set this rule in Teach. Assistants cannot change your rules."
        })
        .into());
    }
    if old["agentId"] != agent {
        return Err(Refused::Rule(if removing {
            "Another assistant set this rule. Assistants can remove only their own rules."
        } else {
            "Another assistant set this rule. Assistants can change only their own rules."
        })
        .into());
    }
    Ok(())
}
