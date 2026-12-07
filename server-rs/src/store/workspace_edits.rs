use std::collections::BTreeSet;

use laravel::http::StatusCode;

use super::*;
use crate::workspace_edits::{Action, Rejected, deadlines};

impl Store {
    pub fn edit_workspace(&self, key: &str, action: Action, mut input: Value) -> Result<Value> {
        use Action::*;
        let mut writer = self.open_writer()?;
        let db = writer.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let now = now_millis()?;
        let (kind, id, next) = match action {
            CreateCommitment => {
                let id = Uuid::new_v4().to_string();
                let account = input["accountId"].as_str().unwrap();
                let source = input["sourceMailId"].as_str().unwrap();
                if get(&self.cipher, &db, "account", account)?.is_none() {
                    return Err(Rejected(StatusCode::BAD_REQUEST, "Account not found.").into());
                }
                self.workspace_source(&db, source, Some(account))?;
                for source in input["evidenceMailIds"].as_array().unwrap() {
                    self.workspace_source(&db, source.as_str().unwrap(), Some(account))?;
                }
                self.workspace_project(&db, input["projectId"].as_str(), account)?;
                deadlines(&mut input).context("Invalid deadline")?;
                input["id"] = id.clone().into();
                input["revision"] = 1.into();
                input["updatedAt"] = now.into();
                input["history"] = Value::Array(vec![commitment_history(&input)]);
                ("commitment", id, input)
            }
            EditCommitment => {
                let mut current = get(&self.cipher, &db, "commitment", key)?
                    .ok_or(Rejected(StatusCode::NOT_FOUND, "Commitment not found."))?;
                if drafts::revision(&current["revision"]) != drafts::revision(&input["revision"]) {
                    return Err(Rejected(
                        StatusCode::CONFLICT,
                        "Commitment changed. Read before saving.",
                    )
                    .into());
                }
                let account = current["accountId"]
                    .as_str()
                    .context("Invalid commitment account")?;
                if let Some(sources) = input["evidenceMailIds"].as_array() {
                    let old = current["evidenceMailIds"]
                        .as_array()
                        .context("Invalid commitment evidence")?;
                    for source in sources.iter().filter(|source| !old.contains(*source)) {
                        self.workspace_source(&db, source.as_str().unwrap(), Some(account))?;
                    }
                }
                self.workspace_project(&db, input["projectId"].as_str(), account)?;
                deadlines(&mut input).context("Invalid deadline")?;
                let stored = current.as_object_mut().context("Invalid commitment")?;
                for (field, value) in input.as_object_mut().unwrap() {
                    if value.is_null() {
                        stored.shift_remove(field);
                    } else {
                        stored.insert(field.clone(), value.take());
                    }
                }
                current["revision"] = (drafts::revision(&current["revision"]).unwrap() + 1).into();
                current["updatedAt"] = now.into();
                let history = commitment_history(&current);
                current["history"]
                    .as_array_mut()
                    .context("Invalid commitment history")?
                    .push(history);
                ("commitment", key.to_owned(), current)
            }
            CreateProject | EditProject => {
                let mut current = if matches!(action, EditProject) {
                    let current = get(&self.cipher, &db, "project", key)?
                        .ok_or(Rejected(StatusCode::NOT_FOUND, "Project not found."))?;
                    if drafts::revision(&current["revision"])
                        != drafts::revision(&input["revision"])
                    {
                        return Err(Rejected(
                            StatusCode::CONFLICT,
                            "Project changed. Read before saving.",
                        )
                        .into());
                    }
                    current
                } else {
                    json!({"id":Uuid::new_v4().to_string(), "revision":0})
                };
                let sources = input
                    .get("sourceMailIds")
                    .unwrap_or(&current["sourceMailIds"])
                    .as_array()
                    .context("Invalid project sources")?;
                let mut accounts = BTreeSet::new();
                for source in sources {
                    let source = source.as_str().context("Invalid project source")?;
                    let mail = self.workspace_source(&db, source, None)?;
                    accounts.insert(
                        mail["accountId"]
                            .as_str()
                            .context("Invalid message account")?
                            .to_owned(),
                    );
                }
                let mut account_ids = accounts.into_iter().collect::<Vec<_>>();
                account_ids.sort_by(|a, b| wire_json::units(a).cmp(wire_json::units(b)));
                if account_ids.is_empty() {
                    return Err(Rejected(
                        StatusCode::BAD_REQUEST,
                        "Select at least one source message.",
                    )
                    .into());
                }
                let combined = account_ids.len() > 1;
                let account_ids = json!(account_ids);
                if combined
                    && !(current["accountIds"] == account_ids
                        && current["crossAccountConfirmed"] == true)
                {
                    let mut confirmed = input["confirmAccountIds"]
                        .as_array()
                        .cloned()
                        .unwrap_or_default();
                    confirmed.sort_by(|a, b| {
                        wire_json::units(a.as_str().unwrap())
                            .cmp(wire_json::units(b.as_str().unwrap()))
                    });
                    if Value::Array(confirmed) != account_ids {
                        return Err(Rejected(
                            StatusCode::CONFLICT,
                            "Confirm the exact account set before combining these sources.",
                        )
                        .into());
                    }
                }
                if matches!(action, EditProject) {
                    for decision in all(&self.cipher, &db, "decision")?
                        .into_iter()
                        .filter(|v| v["projectId"] == key)
                    {
                        if decision["sourceMailIds"]
                            .as_array()
                            .context("Invalid decision sources")?
                            .iter()
                            .any(|source| !sources.contains(source))
                        {
                            return Err(Rejected(StatusCode::CONFLICT, "A recorded decision still cites these sources. Keep them in the project.").into());
                        }
                    }
                    for item in all(&self.cipher, &db, "commitment")?
                        .into_iter()
                        .filter(|v| v["projectId"] == key)
                    {
                        if !account_ids.as_array().unwrap().contains(&item["accountId"]) {
                            return Err(Rejected(StatusCode::CONFLICT, "This account still has project commitments. Reassign them before removing its sources.").into());
                        }
                    }
                }
                if let Some(name) = input.get_mut("name") {
                    current["name"] = name.take();
                }
                if let Some(sources) = input.get_mut("sourceMailIds") {
                    current["sourceMailIds"] = sources.take();
                }
                current["accountIds"] = account_ids;
                current["crossAccountConfirmed"] = combined.into();
                current["revision"] =
                    (drafts::revision(&current["revision"]).unwrap_or(0) + 1).into();
                current["updatedAt"] = now.into();
                (
                    "project",
                    current["id"]
                        .as_str()
                        .context("Invalid project ID")?
                        .to_owned(),
                    current,
                )
            }
            CreateDecision => {
                let project = get(&self.cipher, &db, "project", key)?
                    .ok_or(Rejected(StatusCode::NOT_FOUND, "Project not found."))?;
                let sources = project["sourceMailIds"]
                    .as_array()
                    .context("Invalid project sources")?;
                if input["sourceMailIds"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .any(|source| !sources.contains(source))
                {
                    return Err(Rejected(
                        StatusCode::BAD_REQUEST,
                        "Decision sources must be explicitly selected project sources.",
                    )
                    .into());
                }
                let id = Uuid::new_v4().to_string();
                input["id"] = id.clone().into();
                input["projectId"] = key.into();
                input["createdAt"] = now.into();
                ("decision", id, input)
            }
        };
        self.put_record(&db, kind, &id, &next)?;
        db.commit()?;
        Ok(next)
    }

    fn workspace_source(&self, db: &Connection, id: &str, account: Option<&str>) -> Result<Value> {
        get(&self.cipher, db, "mail", id)?
            .filter(|mail| account.is_none_or(|account| mail["accountId"] == account))
            .ok_or_else(|| {
                Rejected(
                    StatusCode::BAD_REQUEST,
                    "Choose available source messages from the permitted account.",
                )
                .into()
            })
    }

    fn workspace_project(&self, db: &Connection, id: Option<&str>, account: &str) -> Result<()> {
        if let Some(id) = id {
            if !get(&self.cipher, db, "project", id)?.is_some_and(|project| {
                project["accountIds"]
                    .as_array()
                    .is_some_and(|ids| ids.iter().any(|id| id == account))
            }) {
                return Err(Rejected(
                    StatusCode::BAD_REQUEST,
                    "Choose a project containing this account.",
                )
                .into());
            }
        }
        Ok(())
    }
}

pub(super) fn commitment_history(value: &Value) -> Value {
    let mut row = json!({"at":value["updatedAt"]});
    for field in [
        "status",
        "dueAt",
        "dueDate",
        "followUpAt",
        "text",
        "reason",
        "evidenceMailIds",
    ] {
        if let Some(value) = value.get(field) {
            row[field] = value.clone();
        }
    }
    row
}
