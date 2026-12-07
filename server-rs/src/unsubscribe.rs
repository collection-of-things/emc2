use std::{sync::LazyLock, time::Duration};

use laravel::{
    container::Inject,
    http::{Request, Response, StatusCode},
    routing::Params,
};
use regex::Regex;
use serde_json::{Value, json};
use url::{Host, Url};

use crate::{
    compose_markup::js_whitespace,
    drafts::json_input,
    http::handlers::{error, json_body, unreadable_store},
    logos::public,
    outbox::{Dispatch, PAUSED},
    store::Store,
    wire_json,
    workspace_edits::Rejected,
};

const CHANGED: &str = "The email changed during this action. Check the result before trying again.";
const UNCERTAIN: &str = "The unsubscribe result could not be confirmed. Check with the sender before trying again; the request may have arrived.";

fn destination(value: &str) -> Option<Url> {
    if value.encode_utf16().take(2049).count() > 2048
        || value
            .chars()
            .any(|c| js_whitespace(c) || c.is_ascii_control() || c == '\\')
    {
        return None;
    }
    let url = Url::parse(value).ok()?;
    if url.as_str().len() > 2048
        || url.scheme() != "https"
        || !url.username().is_empty()
        || url.password().is_some()
        || url.fragment().is_some()
        || url.port().is_some()
    {
        return None;
    }
    match url.host()? {
        Host::Domain(name)
            if name.contains('.')
                && !name.ends_with('.')
                && !matches!(
                    name.rsplit('.').next()?,
                    "localhost"
                        | "local"
                        | "internal"
                        | "home"
                        | "lan"
                        | "test"
                        | "invalid"
                        | "example"
                        | "onion"
                ) => {}
        Host::Ipv4(ip) if public(ip.into()) => {}
        Host::Ipv6(ip) if public(ip.into()) => {}
        _ => return None,
    }
    Some(url)
}

fn valid_action(value: &Value) -> bool {
    let Some(fields) = value.as_object() else {
        return false;
    };
    match value["kind"].as_str() {
        Some("link" | "post") => {
            fields.len() == 2
                && value["url"]
                    .as_str()
                    .and_then(|url| destination(url))
                    .is_some()
        }
        Some("blocked") => {
            fields.len() == 2 && matches!(value["reason"].as_str(), Some("headers" | "destination"))
        }
        Some("mailto") => {
            static SUBJECT_CONTROL: LazyLock<Regex> =
                LazyLock::new(|| Regex::new(r"[\p{Cc}\p{Cf}]").unwrap());
            fields.len() == 4
                && value["address"].as_str().is_some_and(|address| {
                    address.len() <= 254 && crate::contacts::valid_email(address)
                })
                && value["subject"].as_str().is_some_and(|subject| {
                    wire_json::units(subject).take(201).count() <= 200
                        && !SUBJECT_CONTROL.is_match(subject)
                })
                && value["body"].as_str().is_some_and(|body| {
                    wire_json::units(body).take(2001).count() <= 2000
                        && !body
                            .bytes()
                            .any(|byte| matches!(byte, 0..=8 | 11..=12 | 14..=31 | 127))
                })
        }
        _ => false,
    }
}

fn mailto(value: &str) -> Option<Value> {
    let url = Url::parse(value).ok()?;
    if url.scheme() != "mailto" || url.has_host() || url.fragment().is_some() {
        return None;
    }
    let mut address = Vec::new();
    let mut path = url.path().as_bytes().iter().copied();
    while let Some(byte) = path.next() {
        if byte == b'%' {
            let high = (path.next()? as char).to_digit(16)?;
            let low = (path.next()? as char).to_digit(16)?;
            address.push((high * 16 + low) as u8);
        } else {
            address.push(byte);
        }
    }
    let mut subject = None;
    let mut body = None;
    for (key, value) in url.query_pairs() {
        match key.as_ref() {
            "subject" if subject.is_none() => subject = Some(value),
            "body" if body.is_none() => body = Some(value),
            _ => return None,
        }
    }
    let action = json!({"kind":"mailto","address":String::from_utf8(address).ok()?,
        "subject":wire_json::literal(subject.as_deref().unwrap_or("Unsubscribe")),
        "body":wire_json::literal(body.as_deref().unwrap_or_default())});
    valid_action(&action).then_some(action)
}

pub fn parse_headers<'a>(headers: impl Iterator<Item = (&'a str, &'a [u8])>) -> Option<Value> {
    static FOLD: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\r?\n[ \t]+").unwrap());
    static LIST: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"^<[^<>\r\n]+>(?:\s*,\s*<[^<>\r\n]+>)*$").unwrap());
    static TARGET: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"<([^<>]+)>").unwrap());
    let mut list = Vec::new();
    let mut post = Vec::new();
    for (name, raw) in headers {
        if name.eq_ignore_ascii_case("list-unsubscribe") {
            list.push(raw);
        } else if name.eq_ignore_ascii_case("list-unsubscribe-post") {
            post.push(raw);
        }
    }
    let blocked = || Some(json!({"kind":"blocked","reason":"headers"}));
    if list.is_empty() {
        return None;
    }
    if list.len() != 1
        || post.len() > 1
        || list[0].len() + "list-unsubscribe:".len() > 8192
        || post
            .first()
            .is_some_and(|raw| raw.len() + "list-unsubscribe-post:".len() > 8192)
    {
        return blocked();
    }
    let value = |raw: &[u8]| {
        let raw = String::from_utf8_lossy(raw);
        FOLD.replace_all(&raw, " ")
            .trim_matches(js_whitespace)
            .to_owned()
    };
    let raw = value(list[0]);
    if !LIST.is_match(&raw) {
        return blocked();
    }
    let targets: Vec<_> = TARGET
        .captures_iter(&raw)
        .map(|target| target.get(1).unwrap().as_str().trim_matches(js_whitespace))
        .take(11)
        .collect();
    if targets.len() > 10 {
        return blocked();
    }
    if post
        .first()
        .is_some_and(|raw| value(raw) == "List-Unsubscribe=One-Click")
    {
        let mut http = targets.iter().filter(|target| {
            target.split_once(':').is_some_and(|(scheme, _)| {
                scheme.eq_ignore_ascii_case("http") || scheme.eq_ignore_ascii_case("https")
            })
        });
        if let Some(target) = http.next()
            && http.next().is_none()
            && let Some(url) = destination(target)
        {
            return Some(json!({"kind":"post","url":url.as_str()}));
        }
    }
    for target in targets {
        if let Some(url) = destination(target) {
            return Some(json!({"kind":"link","url":url.as_str()}));
        }
        if let Some(action) = mailto(target) {
            return Some(action);
        }
    }
    Some(json!({"kind":"blocked","reason":"destination"}))
}

async fn perform(action: &Value) -> Result<Value, Rejected> {
    let url = action["url"].as_str().and_then(destination).ok_or(Rejected(
        StatusCode::BAD_REQUEST,
        "Unsubscribe requires a public HTTPS destination on port 443 without credentials or a fragment.",
    ))?;
    let host = url.host_str().unwrap().trim_matches(['[', ']']);
    let uncertain = || Rejected(StatusCode::BAD_GATEWAY, UNCERTAIN);
    let addresses = tokio::net::lookup_host((host, 443))
        .await
        .map_err(|_| uncertain())?
        .take(33)
        .collect::<Vec<_>>();
    if addresses.is_empty()
        || addresses.len() > 32
        || addresses.iter().any(|address| !public(address.ip()))
    {
        return Err(Rejected(
            StatusCode::BAD_REQUEST,
            "Unsubscribe refused: this destination resolves to a private, local or reserved network.",
        ));
    }
    if action["kind"] == "link" {
        return Ok(json!({"kind":"link","url":action["url"]}));
    }
    let client = reqwest::Client::builder()
        .https_only(true)
        .no_proxy()
        .http1_only()
        .redirect(reqwest::redirect::Policy::none())
        .retry(reqwest::retry::never())
        .resolve(host, addresses[0])
        .build()
        .map_err(|_| uncertain())?;
    let response = client
        .post(url)
        .header("content-type", "application/x-www-form-urlencoded")
        .body("List-Unsubscribe=One-Click")
        .send()
        .await
        .map_err(|_| uncertain())?;
    if !response.status().is_success() {
        return Err(Rejected(
            StatusCode::BAD_GATEWAY,
            "The unsubscribe service did not confirm success. Redirects are refused. Check with the sender before trying again.",
        ));
    }
    Ok(json!({"kind":"sent"}))
}

pub async fn confirm(
    store: Inject<Store>,
    dispatch: Inject<Dispatch>,
    Params(id): Params<String>,
    request: Request,
) -> Response {
    let Some(expected) = json_input(&request)
        .filter(|input| {
            input.as_object().is_some_and(|fields| fields.len() == 2)
                && input["confirmed"] == true
                && valid_action(&input["expected"])
        })
        .map(|mut input| input["expected"].take())
    else {
        return error(
            StatusCode::BAD_REQUEST,
            "Review and confirm the unsubscribe destination first.",
        );
    };
    let result = tokio::spawn(async move {
        let _work = dispatch.admit().map_err(|reason| if reason == PAUSED {
            Rejected(StatusCode::SERVICE_UNAVAILABLE, PAUSED)
        } else {
            Rejected(StatusCode::CONFLICT, reason)
        })?;
        let source = tokio::task::spawn_blocking({
            let store = store.clone();
            let id = id.clone();
            move || store.unsubscribe_source(&id)
        }).await??.ok_or(Rejected(StatusCode::NOT_FOUND, "Email or account no longer available."))?;
        let action = &source["unsubscribe"];
        if action != &expected || action["kind"] == "blocked" {
            return Err(Rejected(StatusCode::CONFLICT,
                "The unsubscribe details changed or are unavailable. Reopen the email to review them.").into());
        }
        if action["kind"] == "mailto" {
            let draft = tokio::task::spawn_blocking(move || store.unsubscribe_draft(&id, &source))
                .await??.ok_or(Rejected(StatusCode::CONFLICT, CHANGED))?;
            return Ok(json!({"kind":"draft","draft":draft}));
        }
        let result = tokio::time::timeout(Duration::from_secs(5), perform(action))
            .await.map_err(|_| Rejected(StatusCode::BAD_GATEWAY, UNCERTAIN))??;
        let current = tokio::task::spawn_blocking(move || store.unsubscribe_source(&id)).await??;
        if current.is_none_or(|current| current["accountId"] != source["accountId"] || current["unsubscribe"] != source["unsubscribe"]) {
            return Err(Rejected(StatusCode::CONFLICT, CHANGED).into());
        }
        Ok::<Value, anyhow::Error>(result)
    }).await;
    match result {
        Ok(Ok(value)) => json_body(wire_json::encode(&value)),
        Ok(Err(result)) if result.is::<Rejected>() => {
            let rejected = result.downcast::<Rejected>().unwrap();
            error(rejected.0, rejected.1)
        }
        _ => unreadable_store(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unsubscribe_headers_require_an_unambiguous_public_target() {
        let parse = |raw: &[u8]| {
            let source = format!(
                "From: List <list@example.test>\r\nSubject: Synthetic\r\n{}\r\n\r\nBody",
                String::from_utf8_lossy(raw)
            );
            let parsed = mail_parser::MessageParser::default()
                .parse(source.as_bytes())
                .unwrap();
            parse_headers(
                parsed
                    .headers()
                    .into_iter()
                    .map(|header| (header.raw_name(), header.raw_value())),
            )
            .unwrap()
        };
        assert_eq!(parse(b"List-Unsubscribe: <mailto:list@example.test>,\r\n <https://example.com/leave>\r\nList-Unsubscribe-Post: List-Unsubscribe=One-Click"),
            json!({"kind":"post","url":"https://example.com/leave"}));
        assert_eq!(parse(b"List-Unsubscribe: <https://127.0.0.1/leave>, <mailto:list@example.test?subject=Leave+list>"),
            json!({"kind":"mailto","address":"list@example.test","subject":"Leave list","body":""}));
        assert_eq!(parse(b"List-Unsubscribe: <https://example.com/>\r\nList-Unsubscribe: <https://example.org/>"),
            json!({"kind":"blocked","reason":"headers"}));
    }
}
