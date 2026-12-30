use std::{collections::HashSet, sync::LazyLock};

use laravel::{
    container::Inject,
    http::{Request, Response, StatusCode},
    routing::{Params, Router},
};
use regex::Regex;
use serde_json::{Value, json};

use crate::{
    drafts::json_input,
    http::handlers::{error, json_body, unreadable_store},
    mail_summary::COLLATION,
    outbox::{Dispatch, PAUSED},
    store::Store,
    wire_json,
};

const INVALID: &str = "Enter a valid address and a single-line name.";

pub fn routes(router: &mut Router) {
    router.get("/api/contacts", list);
    router.get("/api/contacts/suggestions", suggestions);
    router.post("/api/contacts/hidden", hide);
    router.delete("/api/contacts/hidden/{id}", restore);
    router.post("/api/contacts", create);
    router.put("/api/contacts/{id}", update);
    router.delete("/api/contacts/{id}", delete);
    router.delete("/api/contacts/recent/{id}", delete_recent);
    router.post("/api/contacts/import/preview", preview_import);
    router.post("/api/contacts/import", commit_import);
}

pub enum Change {
    Create { account: String, fields: Value },
    Update { id: String, fields: Value },
    Delete { id: String, recent: bool },
    Hide { account: String, email: String },
    Restore { id: String },
    Import(Import),
}

pub struct ContactList {
    pub saved: Vec<Value>,
    pub recent: Vec<Value>,
    pub hidden: Vec<Value>,
}

pub type Outcome = Result<(StatusCode, Value), (StatusCode, &'static str)>;

pub fn valid_email(email: &str) -> bool {
    static EMAIL: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"^(?:[A-Za-z0-9_'+-]+\.)*[A-Za-z0-9_'+-]*[A-Za-z0-9_+-]@(?:[A-Za-z0-9][A-Za-z0-9-]*\.)+[A-Za-z]{2,}$").unwrap()
    });
    email.len() <= 320 && EMAIL.is_match(email)
}

fn validated_fields(name: &str, email: &str) -> Option<Value> {
    static BAD_NAME: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"[\p{Cc}\p{Cf}\p{Zl}\p{Zp}]").unwrap());
    let trimmed = name.trim_matches(|ch: char| ch.is_whitespace() || ch == '\u{feff}');
    if BAD_NAME.is_match(name)
        || wire_json::units(trimmed).take(201).count() > 200
        || !valid_email(email)
    {
        return None;
    }
    Some(json!({"name":trimmed,"email":email}))
}

fn contact_input(request: &Request, creating: bool) -> Option<(Option<String>, Value)> {
    let input = json_input(request)?;
    if input.as_object()?.len() != if creating { 3 } else { 2 } {
        return None;
    }
    let fields = validated_fields(input["name"].as_str()?, input["email"].as_str()?)?;
    let account = if creating {
        let id = input["accountId"].as_str()?;
        if id.is_empty() || wire_json::units(id).take(201).count() > 200 {
            return None;
        }
        Some(id.to_owned())
    } else {
        None
    };
    Some((account, fields))
}

pub struct Import {
    pub account: String,
    pub update_names: bool,
    pub revision: Option<String>,
    pub contacts: Vec<Value>,
    pub skipped: usize,
}

async fn preview_import(
    store: Inject<Store>,
    dispatch: Inject<Dispatch>,
    request: Request,
) -> Response {
    import(store, dispatch, request, false).await
}

async fn commit_import(
    store: Inject<Store>,
    dispatch: Inject<Dispatch>,
    request: Request,
) -> Response {
    import(store, dispatch, request, true).await
}

async fn import(
    store: Inject<Store>,
    dispatch: Inject<Dispatch>,
    request: Request,
    commit: bool,
) -> Response {
    let input = json_input(&request);
    let parsed = input.as_ref().and_then(|value| {
        if !value.as_object()?.keys().all(|key| {
            matches!(
                key.as_str(),
                "accountId" | "format" | "content" | "updateNames"
            ) || commit && key == "revision"
        }) {
            return None;
        }
        let account = value["accountId"].as_str()?.to_owned();
        let format = value["format"].as_str()?;
        let content = value["content"].as_str()?;
        if account.is_empty()
            || wire_json::units(&account).take(201).count() > 200
            || content.len() > 512 * 1024
            || !matches!(format, "csv" | "vcf")
        {
            return None;
        }
        let update_names = value
            .get("updateNames")
            .map_or(Some(false), Value::as_bool)?;
        let revision = if commit {
            let revision = value["revision"].as_str()?;
            if revision.len() != 64
                || !revision
                    .bytes()
                    .all(|byte| byte.is_ascii_digit() || matches!(byte, b'a'..=b'f'))
            {
                return None;
            }
            Some(revision.to_owned())
        } else {
            None
        };
        Some((account, format, content, update_names, revision))
    });
    let Some((account, format, content, update_names, revision)) = parsed else {
        return error(StatusCode::BAD_REQUEST, INVALID);
    };
    let Some((contacts, skipped)) = parse_import(content, format) else {
        return error(
            StatusCode::BAD_REQUEST,
            "Could not read this contact file. Use a UTF-8 Google, Yahoo or Outlook CSV, or a vCard file, up to 512 KB and 5000 addresses.",
        );
    };
    change(
        store,
        dispatch,
        Change::Import(Import {
            account,
            update_names,
            revision,
            contacts,
            skipped,
        }),
    )
    .await
}

fn parse_import(content: &str, format: &str) -> Option<(Vec<Value>, usize)> {
    if content.contains('\0') {
        return None;
    }
    let text = content.strip_prefix('\u{feff}').unwrap_or(content);
    let entries = if format == "csv" {
        csv(text)?
    } else {
        cards(text)?
    };
    let mut seen = HashSet::new();
    let mut skipped = 0;
    let mut result = Vec::new();
    for (name, email) in entries {
        if let Some(fields) =
            validated_fields(&name, &email).filter(|_| seen.insert(email.to_ascii_lowercase()))
        {
            result.push(fields);
        } else {
            skipped += 1;
        }
    }
    Some((result, skipped))
}

fn csv(text: &str) -> Option<Vec<(String, String)>> {
    let mut rows = Vec::new();
    let mut row = Vec::new();
    let mut field = String::new();
    let mut chars = text.chars().peekable();
    let (mut quoted, mut ended) = (false, false);
    while let Some(ch) = chars.next() {
        if quoted {
            if ch == '"' {
                if chars.next_if_eq(&'"').is_some() {
                    field.push('"');
                } else {
                    quoted = false;
                    ended = true;
                }
            } else {
                field.push(ch);
            }
        } else if ch == '"' && field.is_empty() && !ended {
            quoted = true;
        } else if matches!(ch, ',' | '\r' | '\n') {
            row.push(std::mem::take(&mut field));
            ended = false;
            if row.len() > 128 {
                return None;
            }
            if ch != ',' {
                if ch == '\r' {
                    chars.next_if_eq(&'\n');
                }
                if row.iter().any(|cell| !cell.trim().is_empty()) {
                    rows.push(std::mem::take(&mut row));
                }
                row.clear();
                if rows.len() > 5001 {
                    return None;
                }
            }
        } else if ended || ch == '"' {
            return None;
        } else {
            field.push(ch);
        }
    }
    if quoted {
        return None;
    }
    row.push(field);
    if row.len() > 128 {
        return None;
    }
    if row.iter().any(|cell| !cell.trim().is_empty()) {
        rows.push(row);
    }
    let mut rows = rows.into_iter();
    let keys: Vec<String> = rows
        .next()?
        .iter()
        .map(|key| {
            key.to_ascii_lowercase()
                .chars()
                .filter(char::is_ascii_alphanumeric)
                .collect()
        })
        .collect();
    static EMAIL_COLUMN: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"^(email[0-9]*(address|value)?|emailaddress[0-9]*|secondaryemail|otheremail|alternateemail[0-9]*)$").unwrap()
    });
    let email_columns: Vec<_> = keys
        .iter()
        .enumerate()
        .filter_map(|(i, key)| EMAIL_COLUMN.is_match(key).then_some(i))
        .collect();
    if email_columns.is_empty() {
        return None;
    }
    let mut entries = Vec::new();
    for row in rows {
        let value = |names: &[&str]| {
            keys.iter()
                .position(|key| names.contains(&key.as_str()))
                .and_then(|index| row.get(index))
                .map_or("", |cell| cell.trim())
        };
        let full = value(&["name", "fullname", "displayname"]);
        let name = if full.is_empty() {
            [
                value(&["firstname", "givenname", "first"]),
                value(&["middlename", "additionalname", "middle"]),
                value(&["lastname", "familyname", "last"]),
            ]
            .into_iter()
            .filter(|part| !part.is_empty())
            .collect::<Vec<_>>()
            .join(" ")
        } else {
            full.to_owned()
        };
        let before = entries.len();
        for email in email_columns
            .iter()
            .filter_map(|&i| row.get(i))
            .map(|cell| cell.trim())
            .filter(|cell| !cell.is_empty())
        {
            entries.push((bounded_import_name(&name).to_owned(), email.to_owned()));
            if entries.len() > 5000 {
                return None;
            }
        }
        if entries.len() == before {
            entries.push((String::new(), String::new()));
        }
        if entries.len() > 5000 {
            return None;
        }
    }
    Some(entries)
}

fn bounded_import_name(value: &str) -> &str {
    if wire_json::units(value.trim()).take(201).count() > 200 {
        "\0"
    } else {
        value
    }
}

fn cards(text: &str) -> Option<Vec<(String, String)>> {
    static FOLD: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\n[ \t]").unwrap());
    static ESCAPE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\\([nN,;\\])").unwrap());
    let unescape = |value: &str| {
        ESCAPE
            .replace_all(value, |caps: &regex::Captures<'_>| {
                if matches!(&caps[1], "n" | "N") {
                    "\n".to_owned()
                } else {
                    caps[1].to_owned()
                }
            })
            .into_owned()
    };
    let text = text.replace("\r\n", "\n");
    let text = FOLD.replace_all(&text, "");
    let mut entries = Vec::new();
    let mut card = None::<(String, String, Vec<String>)>;
    for line in text
        .split(['\r', '\n'])
        .filter(|line| !line.trim().is_empty())
    {
        if line.eq_ignore_ascii_case("BEGIN:VCARD") {
            if card.is_some() {
                return None;
            }
            card = Some(Default::default());
        } else if line.eq_ignore_ascii_case("END:VCARD") {
            let (name, fallback, mut emails) = card.take()?;
            let name = if name.is_empty() { fallback } else { name };
            if emails.is_empty() {
                emails.push(String::new());
            }
            for email in emails {
                entries.push((bounded_import_name(&name).to_owned(), email));
                if entries.len() > 5000 {
                    return None;
                }
            }
        } else {
            let (name, fallback, emails) = card.as_mut()?;
            let (key, value) = line.split_once(':')?;
            let mut key = key.split(';');
            let property = key.next()?.rsplit('.').next()?.to_ascii_uppercase();
            if !matches!(property.as_str(), "FN" | "N" | "EMAIL") {
                continue;
            }
            if key.any(|param| {
                let upper = param.to_ascii_uppercase();
                (upper.starts_with("ENCODING=") || upper.starts_with("CHARSET="))
                    && upper != "CHARSET=UTF-8"
            }) {
                return None;
            }
            match property.as_str() {
                "FN" => *name = unescape(value),
                "N" => {
                    let mut previous = '\0';
                    let parts: Vec<_> = value
                        .split(|ch| {
                            let separator = ch == ';' && previous != '\\';
                            previous = ch;
                            separator
                        })
                        .take(3)
                        .collect();
                    *fallback = [1, 2, 0]
                        .into_iter()
                        .filter_map(|i| parts.get(i))
                        .filter(|part| !part.is_empty())
                        .map(|part| unescape(part))
                        .collect::<Vec<_>>()
                        .join(" ");
                }
                _ => {
                    let decoded = unescape(value);
                    let email = decoded
                        .get(..7)
                        .filter(|prefix| prefix.eq_ignore_ascii_case("mailto:"))
                        .map_or(decoded.as_str(), |_| &decoded[7..]);
                    emails.push(email.trim().to_owned());
                    if emails.len() + entries.len() > 5000 {
                        return None;
                    }
                }
            }
        }
    }
    (card.is_none() && !entries.is_empty()).then_some(entries)
}

fn get<'a>(item: &'a Value, field: &str) -> &'a str {
    item[field].as_str().unwrap_or_default()
}

pub fn sort_saved(saved: &mut [Value]) {
    let name = |item: &Value| {
        if get(item, "name").is_empty() {
            "email"
        } else {
            "name"
        }
    };
    saved.sort_by(|a, b| {
        COLLATION
            .compare(get(a, name(a)), get(b, name(b)))
            .then_with(|| COLLATION.compare(get(a, "id"), get(b, "id")))
    });
}

pub fn sort_recent(recent: &mut [Value]) {
    recent.sort_by(|a, b| {
        b["lastSentAt"]
            .as_u64()
            .cmp(&a["lastSentAt"].as_u64())
            .then_with(|| COLLATION.compare(get(a, "id"), get(b, "id")))
    });
}

async fn list(store: Inject<Store>) -> Response {
    match tokio::task::spawn_blocking(move || store.contacts()).await {
        Ok(Ok(contacts)) => json_body(wire_json::encode(
            &json!({"saved":contacts.saved,"recent":contacts.recent,"hidden":contacts.hidden}),
        )),
        _ => unreadable_store(),
    }
}

async fn suggestions(store: Inject<Store>, request: Request) -> Response {
    let mut input =
        url::form_urlencoded::parse(request.uri().query().unwrap_or_default().as_bytes());
    let (mut query, mut account) = (None, None);
    if !input.all(|(key, value)| match key.as_ref() {
        "query" if query.is_none() && value.encode_utf16().take(321).count() <= 320 => {
            query = Some(value.into_owned());
            true
        }
        "accountId" if account.is_none() && value.encode_utf16().take(201).count() <= 200 => {
            account = Some(wire_json::literal(&value));
            true
        }
        _ => false,
    }) {
        return error(StatusCode::BAD_REQUEST, INVALID);
    }
    let (Some(query), Some(account)) = (query, account) else {
        return error(StatusCode::BAD_REQUEST, INVALID);
    };
    let needle = wire_json::literal(&query.trim().to_lowercase());
    if needle.is_empty() {
        return json_body("[]".into());
    }
    let Ok(Ok(contacts)) =
        tokio::task::spawn_blocking(move || store.suggestion_contacts()).await
    else {
        return unreadable_store();
    };
    let hidden: HashSet<_> = contacts
        .hidden
        .iter()
        .map(|item| get(item, "email").to_ascii_lowercase())
        .collect();
    let mut found: Vec<_> = contacts
        .saved
        .into_iter()
        .chain(contacts.recent)
        .filter_map(|item| {
            let email = get(&item, "email").to_lowercase();
            let name = get(&item, "name").to_lowercase();
            if hidden.contains(&email) {
                return None;
            }
            if !email.contains(&needle) && !name.contains(&needle) {
                return None;
            }
            let prefix = email.starts_with(&needle)
                || name
                    .split_whitespace()
                    .any(|word| word.starts_with(&needle));
            let rank = (
                item["accountId"] != account,
                item["kind"] != "saved",
                !prefix,
            );
            Some((rank, email, item))
        })
        .collect();
    found.sort_by_key(|entry| entry.0);
    let mut seen = HashSet::new();
    let entries: Vec<_> = found
        .into_iter()
        .filter_map(|(_, email, item)| seen.insert(email).then_some(item))
        .take(8)
        .collect();
    json_body(wire_json::encode(&json!(entries)))
}

fn hide_input(request: &Request) -> Option<(String, String)> {
    let input = json_input(request)?;
    if input.as_object()?.len() != 2 {
        return None;
    }
    let account = input["accountId"].as_str()?;
    if account.is_empty() || wire_json::units(account).take(201).count() > 200 {
        return None;
    }
    let email = input["email"].as_str()?.trim();
    if !email.is_ascii() || !valid_email(email) {
        return None;
    }
    Some((account.to_owned(), email.to_owned()))
}

async fn hide(store: Inject<Store>, dispatch: Inject<Dispatch>, request: Request) -> Response {
    let Some((account, email)) = hide_input(&request) else {
        return error(StatusCode::BAD_REQUEST, INVALID);
    };
    change(store, dispatch, Change::Hide { account, email }).await
}

async fn restore(
    store: Inject<Store>,
    dispatch: Inject<Dispatch>,
    Params(id): Params<String>,
) -> Response {
    change(store, dispatch, Change::Restore { id }).await
}

async fn create(store: Inject<Store>, dispatch: Inject<Dispatch>, request: Request) -> Response {
    let Some((Some(account), fields)) = contact_input(&request, true) else {
        return error(StatusCode::BAD_REQUEST, INVALID);
    };
    change(store, dispatch, Change::Create { account, fields }).await
}

async fn update(
    store: Inject<Store>,
    dispatch: Inject<Dispatch>,
    Params(id): Params<String>,
    request: Request,
) -> Response {
    let Some((_, fields)) = contact_input(&request, false) else {
        return error(StatusCode::BAD_REQUEST, INVALID);
    };
    change(store, dispatch, Change::Update { id, fields }).await
}

async fn delete(
    store: Inject<Store>,
    dispatch: Inject<Dispatch>,
    Params(id): Params<String>,
) -> Response {
    change(store, dispatch, Change::Delete { id, recent: false }).await
}

async fn delete_recent(
    store: Inject<Store>,
    dispatch: Inject<Dispatch>,
    Params(id): Params<String>,
) -> Response {
    change(store, dispatch, Change::Delete { id, recent: true }).await
}

async fn change(store: Inject<Store>, dispatch: Inject<Dispatch>, change: Change) -> Response {
    match tokio::task::spawn_blocking(move || {
        dispatch.while_running(|| store.change_contact(change))
    })
    .await
    {
        Ok(Some(Ok(Ok((status, body))))) => json_body(wire_json::encode(&body)).with_status(status),
        Ok(Some(Ok(Err((status, message))))) => error(status, message),
        Ok(None) => error(StatusCode::SERVICE_UNAVAILABLE, PAUSED),
        _ => error(
            StatusCode::INTERNAL_SERVER_ERROR,
            "The mail store could not be written.",
        ),
    }
}
