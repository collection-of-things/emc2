use std::sync::LazyLock;

use anyhow::Result;
use serde_json::{Map, Value, json};

use super::tool_result;
use crate::{compose_markup::js_whitespace, store::Store, wire_json};

pub static INVENTORY: LazyLock<Value> =
    LazyLock::new(|| serde_json::from_str(include_str!("tools.json")).unwrap());

#[derive(Debug)]
pub enum Refused {
    Permission(&'static str, bool),
    Rule(&'static str),
    Handled(&'static str),
    Query,
}

impl std::fmt::Display for Refused {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{self:?}")
    }
}

impl std::error::Error for Refused {}

pub fn call(store: &Store, bearer: &str, params: &Value) -> Value {
    let name = params["name"].as_str().unwrap_or_default();
    let Some(tool) = INVENTORY
        .as_array()
        .unwrap()
        .iter()
        .find(|tool| tool["name"] == name)
    else {
        return tool_result(
            json!({"error":format!("MCP error -32602: Tool {name} not found")}),
            true,
        );
    };
    let mut input = params
        .get("arguments")
        .cloned()
        .unwrap_or_else(|| json!({}));
    if let Some(fields) = input.as_object_mut() {
        trim(
            fields,
            match name {
                "search_emails" => &["query"],
                "mark_handled" => &["reason"],
                "remove_inbox_rule" => &["id"],
                "list_inbox_rules" | "list_projects" | "list_commitments" => &["accountId"],
                "set_inbox_rule" => &["accountId", "reason"],
                "create_project" => &["accountId", "name"],
                "track_commitment" => &["accountId", "sourceMailId", "text", "reason", "projectId"],
                _ => &[],
            },
        );
        if let Some(condition) = fields.get_mut("condition").and_then(Value::as_object_mut) {
            trim(condition, &["contains"]);
        }
    }
    if !validate(&tool["inputSchema"], &input) {
        return tool_result(
            json!({"error":format!("Invalid arguments for {name}.")}),
            true,
        );
    }
    let result = store.call_mcp(bearer, name, input);
    match result {
        Ok(value) => tool_result(value, false),
        Err(problem) => {
            let value = match problem.downcast_ref::<Refused>() {
                Some(Refused::Permission(_, false)) => {
                    json!({"code":"MCP_ASSISTANT_REQUIRED","error":"Connect an assistant in Settings, AI and agents. The general MCP token does not grant account access."})
                }
                Some(Refused::Permission(tool, true)) => {
                    json!({"code":"MCP_PERMISSION_REQUIRED","error":format!("This connection does not allow {tool}. In Settings, AI and agents, choose an assistant with the required account and permission and use its connection setup.")})
                }
                Some(Refused::Rule(message)) => json!({"code":"MCP_RULE_REFUSED","error":message}),
                Some(Refused::Handled(message)) => {
                    json!({"code":"MCP_HANDLED_REFUSED","error":message})
                }
                Some(Refused::Query) => {
                    json!({"code":"MCP_INVALID_QUERY","error":crate::search::INVALID})
                }
                None if matches!(name, "create_project" | "track_commitment") => {
                    json!({"error":"Creation not confirmed. Read scoped saved work before continuing. Retry only with the same requestId and identical input; never use a new requestId to retry an uncertain creation."})
                }
                None => {
                    json!({"error":"Operation failed. Check the account connection and wait for sync to finish, then try again. Do not retry a send without checking delivery."})
                }
            };
            tool_result(value, true)
        }
    }
}

fn trim(fields: &mut Map<String, Value>, names: &[&str]) {
    for name in names {
        if let Some(Value::String(value)) = fields.get_mut(*name) {
            *value = value.trim_matches(js_whitespace).into();
        }
    }
}

fn validate(schema: &Value, value: &Value) -> bool {
    if let Some(choices) = schema["anyOf"].as_array() {
        return choices.iter().any(|schema| validate(schema, value));
    }
    if let Some(choices) = schema["allOf"].as_array() {
        return choices.iter().all(|schema| validate(schema, value));
    }
    if schema["enum"]
        .as_array()
        .is_some_and(|choices| !choices.contains(value))
    {
        return false;
    }
    let bounds = |n: usize, min: &str, max: &str| {
        n as u64 >= schema[min].as_u64().unwrap_or(0)
            && n as u64 <= schema[max].as_u64().unwrap_or(u64::MAX)
    };
    match schema["type"].as_str() {
        Some("object") => value.as_object().is_some_and(|fields| {
            schema["required"]
                .as_array()
                .into_iter()
                .flatten()
                .all(|key| fields.contains_key(key.as_str().unwrap()))
                && fields.iter().all(|(key, value)| {
                    schema["properties"]
                        .get(key)
                        .map_or(schema["additionalProperties"] != false, |schema| {
                            validate(schema, value)
                        })
                })
        }),
        Some("array") => value.as_array().is_some_and(|items| {
            bounds(items.len(), "minItems", "maxItems")
                && items.iter().all(|item| validate(&schema["items"], item))
        }),
        Some("string") => value.as_str().is_some_and(|text| {
            bounds(wire_json::units(text).count(), "minLength", "maxLength")
                && match schema["format"].as_str() {
                    Some("email") => crate::contacts::valid_email(text),
                    Some("uuid") => text.len() == 36 && uuid::Uuid::parse_str(text).is_ok(),
                    _ => true,
                }
        }),
        Some("integer" | "number") => value.as_f64().is_some_and(|n| {
            (schema["type"] != "integer" || n.fract() == 0.0)
                && n >= schema["minimum"].as_f64().unwrap_or(f64::NEG_INFINITY)
                && n <= schema["maximum"].as_f64().unwrap_or(f64::INFINITY)
        }),
        Some("boolean") => value.is_boolean(),
        Some("null") => value.is_null(),
        None => true,
        _ => false,
    }
}

pub fn permitted(
    agent: Option<&Value>,
    accounts: &[Value],
    tool: &'static str,
    account: Option<&str>,
) -> Result<()> {
    if agent
        .and_then(|a| a["tools"].as_array())
        .is_some_and(|a| a.iter().any(|t| t == tool))
        && account
            .filter(|id| !id.is_empty())
            .is_none_or(|id| accounts.iter().any(|a| a["id"] == id))
    {
        return Ok(());
    }
    Err(Refused::Permission(tool, agent.is_some()).into())
}
