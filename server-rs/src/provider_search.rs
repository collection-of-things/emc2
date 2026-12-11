use chrono::{Duration, NaiveDate};
use laravel::{
    container::Inject,
    http::{Request, Response, StatusCode},
    routing::Params,
};
use serde_json::json;

use crate::{
    app::Settings,
    drafts::json_input,
    http::handlers::{error, json_body, unreadable_store},
    outbox::{Dispatch, PAUSED},
    providers::{Incoming, gmail, imap, is_imap, microsoft},
    search::{INVALID, Search, tokenize},
    store::Store,
    wire_json,
    workspace_edits::Rejected,
};

pub const LIMIT: usize = 100;

pub struct Plan {
    pub gmail: String,
    pub microsoft: String,
    pub imap: Vec<String>,
    pub device_only: Vec<&'static str>,
    pub gmail_body: bool,
}

pub struct Found {
    pub messages: Vec<Incoming>,
    pub examined: usize,
    pub complete: bool,
    pub mailboxes: Option<Vec<&'static str>>,
}

fn plan(query: &str) -> Result<Plan, &'static str> {
    Search::compile(query, &[]).ok_or(INVALID)?;
    let mut gmail = Vec::new();
    let mut microsoft = Vec::new();
    let mut imap = Vec::<Vec<(&str, String)>>::new();
    let mut add_imap = |key, value| {
        if let Some(group) = imap
            .iter_mut()
            .find(|group| !group.iter().any(|(existing, _)| *existing == key))
        {
            group.push((key, value));
        } else {
            imap.push(vec![(key, value)]);
        }
    };
    let mut device_only = Vec::new();
    let mut gmail_body = false;
    for (raw, _) in tokenize(query).ok_or(INVALID)? {
        let exclude = raw.starts_with('-');
        let token = raw.strip_prefix('-').unwrap_or(&raw);
        let (prefix, value) = token.split_once(':').unwrap_or(("", token));
        let prefix = prefix.to_ascii_lowercase();
        match prefix.as_str() {
            "account" | "is" if prefix == "account" || value.eq_ignore_ascii_case("pinned") => {
                let name = if prefix == "account" {
                    "account:"
                } else {
                    "is:pinned"
                };
                if !device_only.contains(&name) {
                    device_only.push(name);
                }
            }
            "is" => {
                let read = value.eq_ignore_ascii_case("read") != exclude;
                gmail.push(if read { "is:read" } else { "is:unread" }.into());
                microsoft.push(if read { "isRead:true" } else { "isRead:false" }.into());
                add_imap("seen", if read { "SEEN" } else { "UNSEEN" }.into());
            }
            "before" | "after" => {
                let after = (prefix == "after") != exclude;
                let date = NaiveDate::parse_from_str(value, "%Y-%m-%d").map_err(|_| INVALID)?;
                let seconds = date
                    .and_hms_opt(0, 0, 0)
                    .ok_or(INVALID)?
                    .and_utc()
                    .timestamp();
                gmail.push(if after {
                    format!("after:{}", seconds - 1)
                } else {
                    format!("before:{seconds}")
                });
                let ms_date = date + Duration::days(if after { -1 } else { 1 });
                microsoft.push(if after {
                    format!("received>={}", ms_date.format("%Y-%m-%d"))
                } else {
                    format!("received<={}", ms_date.format("%Y-%m-%d"))
                });
                let imap_date = date + Duration::days(if after { -1 } else { 1 });
                add_imap(
                    if after { "since" } else { "before" },
                    format!(
                        "{} {}",
                        if after { "SINCE" } else { "BEFORE" },
                        imap_date.format("%d-%b-%Y")
                    ),
                );
            }
            field => {
                let (field, value) = match field {
                    "from" => ("from", value),
                    "to" => ("to", value),
                    "subject" => ("subject", value),
                    "body" => ("body", value),
                    _ => ("", token),
                };
                if value.chars().any(|ch| ch.is_ascii_control()) {
                    return Err(INVALID);
                }
                let quoted = format!("\"{}\"", value.replace('\\', "\\\\").replace('"', "\\\""));
                let negative = if exclude { "-" } else { "" };
                match field {
                    "body" => {
                        gmail_body = true;
                        if !exclude {
                            gmail.push(quoted.clone());
                        }
                    }
                    "to" if exclude => gmail.push(format!("-to:{quoted} -cc:{quoted}")),
                    "to" => gmail.push(format!("{{to:{quoted} cc:{quoted}}}")),
                    "" => gmail.push(format!("{negative}{quoted}")),
                    _ => gmail.push(format!("{negative}{field}:{quoted}")),
                }
                let ms_quoted = format!("\"{}\"", value.replace(['\\', '"'], " "));
                match field {
                    "to" if exclude => microsoft.push(format!("NOT (to:{ms_quoted} OR cc:{ms_quoted})")),
                    "to" => microsoft.push(format!("(to:{ms_quoted} OR cc:{ms_quoted})")),
                    "" if exclude => microsoft.push(format!("NOT {ms_quoted}")),
                    "" => microsoft.push(ms_quoted),
                    _ if exclude => microsoft.push(format!("NOT {field}:{ms_quoted}")),
                    _ => microsoft.push(format!("{field}:{ms_quoted}")),
                }
                let key = match field {
                    "to" => format!("OR TO {quoted} CC {quoted}"),
                    "" => format!("TEXT {quoted}"),
                    _ => format!("{} {quoted}", field.to_ascii_uppercase()),
                };
                add_imap(
                    if exclude { "not" } else { field },
                    if exclude { format!("NOT {key}") } else { key },
                );
            }
        }
    }
    if imap.is_empty() {
        return Err("Add a search term the provider can match.");
    }
    let microsoft_search = if microsoft.is_empty() {
        String::new()
    } else {
        format!("\"{}\"", microsoft.join(" ").replace('"', "\\\""))
    };
    Ok(Plan {
        gmail: gmail.join(" "),
        microsoft: microsoft_search,
        imap: imap
            .into_iter()
            .map(|group| {
                group
                    .into_iter()
                    .map(|(_, value)| value)
                    .collect::<Vec<_>>()
                    .join(" ")
            })
            .collect(),
        device_only,
        gmail_body,
    })
}

pub async fn search(
    store: Inject<Store>,
    dispatch: Inject<Dispatch>,
    settings: Inject<Settings>,
    Params(id): Params<String>,
    request: Request,
) -> Response {
    let query = json_input(&request).and_then(|input| {
        (input.as_object()?.len() == 1).then_some(())?;
        let query = input["query"].as_str()?;
        (wire_json::units(query).take(8193).count() <= 8192)
            .then(|| String::from_utf16_lossy(&wire_json::units(query).collect::<Vec<_>>()))
    });
    let Some(query) = query else {
        return error(StatusCode::BAD_REQUEST, "Invalid search request.");
    };
    let mut plan = match plan(&query) {
        Ok(plan) => plan,
        Err(message) => return error(StatusCode::BAD_REQUEST, message),
    };
    let _work = match dispatch.admit() {
        Ok(work) => work,
        Err(PAUSED) => return error(StatusCode::SERVICE_UNAVAILABLE, PAUSED),
        Err(_) => {
            return error(
                StatusCode::CONFLICT,
                "Wait for the current sync to finish, then try again.",
            );
        }
    };
    let (account, ids, message_ids) = match tokio::task::spawn_blocking({
        let store = store.clone();
        move || store.provider_search_source(&id)
    })
    .await
    {
        Ok(Ok(Some(source))) => source,
        Ok(Ok(None)) => return error(StatusCode::BAD_REQUEST, "Account not found."),
        _ => return unreadable_store(),
    };
    let gmail = account["provider"] == "gmail";
    let found = if gmail {
        if plan.gmail_body {
            plan.device_only.push("body:");
        }
        match tokio::time::timeout(
            std::time::Duration::from_secs(120),
            gmail::search(&store, &settings, &account, &plan.gmail, &ids),
        )
        .await
        {
            Ok(result) => result,
            Err(error) => Err(error.into()),
        }
    } else if account["provider"] == "microsoft" {
        match tokio::time::timeout(
            std::time::Duration::from_secs(120),
            microsoft::search(&store, &settings, &account, &plan.microsoft, &ids),
        )
        .await
        {
            Ok(result) => result,
            Err(error) => Err(error.into()),
        }
    } else if is_imap(&account) {
        imap::search(&account, &plan.imap, &ids, &message_ids).await
    } else {
        return error(StatusCode::BAD_REQUEST, "Unsupported mail provider.");
    };
    let Found {
        messages,
        examined,
        complete,
        mailboxes,
    } = match found {
        Ok(found) => found,
        Err(err) => {
            if let Some(rejected) = err.downcast_ref::<Rejected>() {
                return error(rejected.0, rejected.1);
            }
            return error(
                StatusCode::BAD_REQUEST,
                "Provider search could not be completed.",
            );
        }
    };
    let id = account["id"].clone();
    let imported =
        match tokio::task::spawn_blocking(move || store.import_provider_search(&account, messages))
            .await
        {
            Ok(Ok(count)) => count,
            Ok(Err(err)) if err.is::<Rejected>() => {
                let rejected = err.downcast::<Rejected>().unwrap();
                return error(rejected.0, rejected.1);
            }
            _ => return unreadable_store(),
        };
    let mut result = json!({"accountId":id,"source":if gmail {"gmail"} else {"imap"},
        "limit":LIMIT,"examined":examined,"imported":imported,"complete":complete,"narrowed":plan.device_only});
    if let Some(mailboxes) = mailboxes {
        result["mailboxes"] = json!(mailboxes);
    }
    json_body(wire_json::encode(&result))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn provider_search_plan_preserves_terms_and_names_device_only_filters() {
        let plan =
            plan(r#"account:Work is:pinned -is:read to:"A User" -body:private after:2025-01-01"#)
                .unwrap();
        assert_eq!(plan.device_only, ["account:", "is:pinned"]);
        assert!(plan.gmail_body);
        assert_eq!(
            plan.gmail,
            r#"is:unread {to:"A User" cc:"A User"} after:1735689599"#
        );
        assert_eq!(
            plan.imap,
            [r#"UNSEEN OR TO "A User" CC "A User" NOT BODY "private" SINCE 31-Dec-2024"#]
        );
        assert_eq!(
            super::plan("subject:one subject:two is:read -is:read")
                .unwrap()
                .imap,
            [r#"SUBJECT "one" SEEN"#, r#"SUBJECT "two" UNSEEN"#]
        );
    }
}
