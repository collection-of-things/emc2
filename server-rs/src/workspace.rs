use std::collections::{HashMap, HashSet};

use laravel::{
    container::Inject,
    http::{Response, StatusCode},
    routing::{Params, Router},
};
use serde_json::{Map, Value};
use sha2::{Digest, Sha256};

use crate::{
    http::handlers::{error, json_body, unreadable_store},
    mail_summary::COLLATION,
    store::Store,
    wire_json,
};

pub fn routes(router: &mut Router) {
    router.get("/api/workspace", workspace);
    router.get("/api/agent/proposals", proposals);
}

async fn workspace(store: Inject<Store>) -> Response {
    match tokio::task::spawn_blocking(move || store.workspace(false)).await {
        Ok(Ok(value)) => json_body(wire_json::encode(&value)),
        _ => unreadable_store(),
    }
}

async fn proposals(store: Inject<Store>) -> Response {
    match tokio::task::spawn_blocking(move || store.workspace(true)).await {
        Ok(Ok(value)) => json_body(wire_json::encode(&value)),
        _ => unreadable_store(),
    }
}

type Key<'a> = (&'a str, bool, &'a str);

pub struct Conversations<'a> {
    mail: HashMap<&'a str, &'a Value>,
    edges: HashMap<Key<'a>, Vec<&'a str>>,
}

fn string<'a>(value: &'a Value, field: &str) -> &'a str {
    value[field].as_str().unwrap_or_default()
}

fn edges(value: &Value) -> impl Iterator<Item = Key<'_>> {
    let account = string(value, "accountId");
    [
        ("threadId", true),
        ("messageId", false),
        ("inReplyTo", false),
    ]
    .into_iter()
    .map(move |(field, thread)| (account, thread, string(value, field)))
    .chain(
        value["references"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .map(move |reference| (account, false, reference)),
    )
    .filter(|(_, _, key)| !key.is_empty())
}

impl<'a> Conversations<'a> {
    pub fn new(messages: &'a [Value]) -> Self {
        let mut index = Self {
            mail: HashMap::new(),
            edges: HashMap::new(),
        };
        for message in messages {
            let id = string(message, "id");
            index.mail.insert(id, message);
            for edge in edges(message) {
                index.edges.entry(edge).or_default().push(id);
            }
        }
        index
    }

    pub fn members(&self, id: &str) -> Option<Vec<&'a Value>> {
        let mut members = vec![*self.mail.get(id)?];
        let mut found = HashSet::from([string(members[0], "id")]);
        let mut visited = HashSet::new();
        let mut next = 0;
        while let Some(&message) = members.get(next) {
            next += 1;
            for edge in edges(message).filter(|edge| visited.insert(*edge)) {
                for id in self.edges.get(&edge).into_iter().flatten() {
                    if found.insert(*id) {
                        members.push(self.mail[id]);
                    }
                }
            }
        }
        members.sort_by(|a, b| {
            a["date"]
                .as_f64()
                .unwrap_or_default()
                .total_cmp(&b["date"].as_f64().unwrap_or_default())
                .then_with(|| COLLATION.compare(string(a, "id"), string(b, "id")))
        });
        Some(members)
    }
}

pub fn fingerprint(messages: &[Value]) -> String {
    let values = messages
        .iter()
        .map(|mail| {
            let fields = [
                "id",
                "accountId",
                "remoteId",
                "messageId",
                "inReplyTo",
                "references",
                "threadId",
                "to",
                "cc",
                "replyTo",
                "address",
                "subject",
                "body",
                "attachments",
                "direction",
            ];
            Value::Object(
                fields
                    .into_iter()
                    .filter_map(|name| Some((name.into(), mail.get(name)?.clone())))
                    .collect::<Map<_, _>>(),
            )
        })
        .collect();
    hex::encode(Sha256::digest(wire_json::encode(&Value::Array(values))))
}

pub async fn conversation(store: Inject<Store>, Params(id): Params<String>) -> Response {
    match tokio::task::spawn_blocking(move || store.conversation(&id)).await {
        Ok(Ok(Some(value))) => json_body(wire_json::encode(&value)),
        Ok(Ok(None)) => error(StatusCode::BAD_REQUEST, "Message not found."),
        _ => unreadable_store(),
    }
}
