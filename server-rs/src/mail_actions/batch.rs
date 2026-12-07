use std::collections::HashSet;

use super::*;

pub struct Identity {
    pub expected_account: String,
    pub operation: String,
}

impl Identity {
    pub fn matches(&self, mail: &Value) -> bool {
        mail["accountId"] == self.expected_account
            && !(self.operation == "snooze" && mail["archived"] == true)
            && (mail["direction"] != "sent"
                || matches!(self.operation.as_str(), "pin" | "unpin" | "trash"))
    }
}

fn parse(input: Value) -> Option<(Vec<(String, Identity)>, Value)> {
    let fields = input.as_object()?;
    if fields.len() != 2 {
        return None;
    }
    let operation = fields.get("operation")?;
    let name = operation["action"].as_str()?;
    if !matches!(
        name,
        "read" | "unread" | "archive" | "inbox" | "snooze" | "pin" | "unpin" | "trash"
    ) || action(operation.clone()).is_none()
    {
        return None;
    }
    let items = fields.get("items")?.as_array()?;
    if !(1..=200).contains(&items.len()) {
        return None;
    }
    let mut seen = HashSet::new();
    let mut batch = Vec::new();
    for item in items {
        let id = item["id"].as_str()?;
        let expected_account = item["accountId"].as_str()?;
        if item.as_object()?.len() != 2
            || !seen.insert(id)
            || !(1..=500).contains(&wire_json::units(id).count())
            || !(1..=500).contains(&wire_json::units(expected_account).count())
        {
            return None;
        }
        batch.push((
            crate::providers::string(&item["id"]).ok()?,
            Identity {
                expected_account: expected_account.into(),
                operation: name.into(),
            },
        ));
    }
    Some((batch, operation.clone()))
}

pub async fn apply_batch(
    store: Inject<Store>,
    dispatch: Inject<Dispatch>,
    request: Request,
) -> Response {
    let Some((items, operation)) = drafts::json_input(&request).and_then(parse) else {
        return error(StatusCode::BAD_REQUEST, "Invalid mail batch.");
    };
    match tokio::spawn(async move {
        let _work = match dispatch.admit() {
            Ok(work) => work,
            Err(message) => return error(StatusCode::SERVICE_UNAVAILABLE, message),
        };
        let mut results = Vec::with_capacity(items.len());
        for (id, identity) in items {
            let store = store.clone();
            let lookup = id.clone();
            let account = identity.expected_account.clone();
            let status = match action(operation.clone()).expect("validated batch action") {
                Action::Remote(action) => {
                    remote_status(store, &dispatch, lookup, identity, action).await
                }
                action => match tokio::task::spawn_blocking(move || {
                    store.apply_checked_mail_action(&lookup, action, Some(&identity))
                })
                .await
                {
                    Ok(Ok(Outcome::Saved(_))) => "done",
                    _ => "failed",
                },
            };
            results.push(json!({"id":wire_json::literal(&id),"accountId":account,"status":status}));
        }
        json_body(wire_json::encode(&json!({"results":results})))
    })
    .await
    {
        Ok(response) => response,
        Err(_) => error(
            StatusCode::INTERNAL_SERVER_ERROR,
            "The mail action was interrupted.",
        ),
    }
}

async fn remote_status(
    store: Inject<Store>,
    dispatch: &Dispatch,
    id: String,
    identity: Identity,
    action: &'static str,
) -> &'static str {
    let lookup = store.clone();
    let original_id = id.clone();
    let (account, mail) = match tokio::task::spawn_blocking(move || {
        lookup.prepare_checked_remote_action(&original_id, action, Some(&identity))
    })
    .await
    {
        Ok(Ok(RemoteWork::Already(Outcome::Saved(_)))) => return "done",
        Ok(Ok(RemoteWork::Update { account, mail })) => (account, mail),
        _ => return "failed",
    };
    let Some(provider) = &dispatch.remote_provider else {
        return "failed";
    };
    let Ok(remote) = provider(account.clone(), mail.clone(), action).await else {
        return "unknown";
    };
    match tokio::task::spawn_blocking(move || {
        store.save_remote_action(&id, action, &account, &mail, remote)
    })
    .await
    {
        Ok(Ok(Outcome::Saved(_))) => "done",
        _ => "unknown",
    }
}
