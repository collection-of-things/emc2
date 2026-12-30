use std::{collections::HashSet, sync::LazyLock, time::Duration};

use anyhow::{Context, Result, ensure};
use html5gum::{DefaultEmitter, Token, Tokenizer};
use laravel::{
    container::Inject,
    http::{IntoResponse, Request, Response, StatusCode},
    routing::Params,
};
use serde_json::{Value, json};
use tokio::sync::Semaphore;
use url::Url;

use crate::{
    app::Settings,
    compose_markup::js_whitespace,
    http::handlers::{error, json_body, unreadable_store},
    logos::public,
    outbox::{Dispatch, PAUSED},
    providers::{gmail, imap, is_imap, microsoft},
    store::Store,
    wire_json,
    workspace_edits::Rejected,
};

const IMAGE_LIMIT: usize = 5 * 1024 * 1024;
const HTML_LIMIT: usize = 256_000;

fn image_type(value: &str) -> bool {
    matches!(
        value,
        "image/png" | "image/jpeg" | "image/gif" | "image/webp" | "image/bmp" | "image/avif"
    )
}

fn image_url(value: &str) -> Option<Url> {
    if value.encode_utf16().take(2049).count() > 2048
        || value
            .chars()
            .any(|c| c.is_ascii_control() || js_whitespace(c) || c == '\\')
    {
        return None;
    }
    let url = Url::parse(value).ok()?;
    let url::Host::Domain(host) = url.host()? else {
        return None;
    };
    static HOST: LazyLock<regex::Regex> = LazyLock::new(|| {
        regex::Regex::new(r"^(?:[a-z0-9](?:[a-z0-9-]*[a-z0-9])?\.)+[a-z]{2,}$").unwrap()
    });
    if url.scheme() != "https"
        || !url.username().is_empty()
        || url.password().is_some()
        || url.port().is_some()
        || !HOST.is_match(host)
        || matches!(
            host.rsplit('.').next()?,
            "localhost" | "local" | "internal" | "home" | "lan" | "onion"
        )
    {
        return None;
    }
    Some(url)
}

fn image_tags(html: &str) -> impl Iterator<Item = html5gum::StartTag<()>> + '_ {
    let mut emitter = DefaultEmitter::default();
    emitter.naively_switch_states(true);
    Tokenizer::new_with_emitter(html, emitter).filter_map(|token| match token {
        Ok(Token::StartTag(tag)) if tag.name == b"img" => Some(tag),
        _ => None,
    })
}

pub fn extract_images(html: &str) -> Vec<Value> {
    let mut seen = HashSet::new();
    image_tags(html).filter_map(|tag| {
        let src = std::str::from_utf8(&tag.attributes.get(b"src".as_slice())?.value).ok()?;
        let url = image_url(src)?;
        if !seen.insert(url.to_string()) {
            return None;
        }
        let alt = tag.attributes.get(b"alt".as_slice())
            .and_then(|attribute| std::str::from_utf8(&attribute.value).ok())
            .unwrap_or_default();
        Some(json!({"src":wire_json::literal(url.as_str()),"alt":wire_json::from_units(alt.encode_utf16().take(500))}))
    }).take(50).collect()
}

pub fn needs_embedded_recovery(mail: &Value) -> bool {
    let html = mail["html"].as_str().unwrap_or_default();
    let embedded = !html.is_empty()
        && wire_json::units(html).take(HTML_LIMIT + 1).count() <= HTML_LIMIT
        && image_tags(html).any(|tag| {
            tag.attributes
                .get(b"src".as_slice())
                .is_some_and(|attribute| {
                    let src = attribute.value.as_slice();
                    src.get(..4)
                        .is_some_and(|prefix| prefix.eq_ignore_ascii_case(b"cid:"))
                        || src
                            .get(..11)
                            .is_some_and(|prefix| prefix.eq_ignore_ascii_case(b"data:image/"))
                })
        });
    (embedded && mail.get("attachments").is_none())
        || ((embedded || html.is_empty())
            && mail["attachments"].as_array().is_some_and(|files| {
                files.iter().any(|file| {
                    file.get("contentId").is_none()
                        && file["contentType"]
                            .as_str()
                            .is_some_and(|kind| image_type(&kind.to_ascii_lowercase()))
                })
            }))
}

fn response(mail: &Value, images_only: bool) -> Value {
    let fields: &[_] = if images_only {
        &["images"]
    } else {
        &["html", "images", "attachments"]
    };
    Value::Object(
        fields
            .iter()
            .filter_map(|&field| Some((field.into(), mail.get(field)?.clone())))
            .collect(),
    )
}

pub async fn images(
    store: Inject<Store>,
    dispatch: Inject<Dispatch>,
    settings: Inject<Settings>,
    Params(id): Params<String>,
) -> Response {
    recover(store, dispatch, settings, id, true).await
}

pub async fn content(
    store: Inject<Store>,
    dispatch: Inject<Dispatch>,
    settings: Inject<Settings>,
    Params(id): Params<String>,
) -> Response {
    recover(store, dispatch, settings, id, false).await
}

async fn recover(
    store: Inject<Store>,
    dispatch: Inject<Dispatch>,
    settings: Inject<Settings>,
    id: String,
    images_only: bool,
) -> Response {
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
    let (mail, account) = match tokio::task::spawn_blocking({
        let store = store.clone();
        let id = id.clone();
        move || store.content_source(&id)
    })
    .await
    {
        Ok(Ok(Some(source))) => source,
        Ok(Ok(None)) => return error(StatusCode::BAD_REQUEST, "Message not found."),
        _ => return unreadable_store(),
    };
    if if images_only {
        mail.get("images").is_some()
    } else {
        mail.get("html").is_some()
            && mail.get("attachments").is_some()
            && !needs_embedded_recovery(&mail)
    } {
        return json_body(wire_json::encode(&response(&mail, images_only)));
    }
    let Some(account) = account else {
        return error(StatusCode::BAD_REQUEST, "Account not found.");
    };
    let result = if account["provider"] == "gmail" {
        gmail::recover_content(&store, &settings, &account, &mail).await
    } else if account["provider"] == "microsoft" {
        microsoft::recover_content(&store, &settings, &account, &mail).await
    } else if is_imap(&account) {
        imap::recover_content(&account, &mail).await
    } else {
        return error(StatusCode::BAD_REQUEST, "Unsupported mail provider.");
    };
    let incoming = match result {
        Ok(value) => value,
        Err(err) => {
            let message = match err.to_string().as_str() {
                msg @ ("Content recovery for this Sent email is unsupported. Sync Sent again."
                | "Content is unavailable for this older archived IMAP email."
                | "Email identifiers are unavailable. Sync and try again."
                | "Mailbox identifiers changed. Sync before loading content."
                | "Email identity changed. Content was not loaded.") => {
                    return error(StatusCode::BAD_REQUEST, msg);
                }
                _ => "Email source is unavailable.",
            };
            return error(StatusCode::BAD_REQUEST, message);
        }
    };
    match tokio::task::spawn_blocking(move || {
        store.save_recovered_content(&account, &mail, incoming, images_only)
    })
    .await
    {
        Ok(Ok(mail)) => json_body(wire_json::encode(&response(&mail, images_only))),
        Ok(Err(err)) if err.is::<Rejected>() => {
            let Rejected(status, message) = err.downcast().unwrap();
            error(status, message)
        }
        _ => unreadable_store(),
    }
}

async fn fetch_image(mut url: Url) -> Result<(String, Vec<u8>)> {
    url.set_fragment(None);
    let host = url.host_str().context("Missing host")?;
    let addresses = tokio::net::lookup_host((host, 443))
        .await?
        .take(33)
        .collect::<Vec<_>>();
    if addresses.is_empty()
        || addresses.len() > 32
        || addresses.iter().any(|address| !public(address.ip()))
    {
        return Err(Rejected(
            StatusCode::BAD_REQUEST,
            "This image is on a private, local or reserved network.",
        )
        .into());
    }
    for address in addresses {
        let client = reqwest::Client::builder()
            .https_only(true)
            .no_proxy()
            .http1_only()
            .redirect(reqwest::redirect::Policy::none())
            .retry(reqwest::retry::never())
            .timeout(Duration::from_secs(10))
            .resolve(host, address)
            .build()?;
        let result = async {
            let mut response = client
                .get(url.clone())
                .header(
                    "accept",
                    "image/avif,image/webp,image/png,image/jpeg,image/gif,image/*;q=0.8",
                )
                .header("user-agent", "Mozilla/5.0")
                .send()
                .await?;
            let kind = response
                .headers()
                .get("content-type")
                .and_then(|value| value.to_str().ok())
                .and_then(|value| value.split(';').next())
                .unwrap_or_default()
                .trim()
                .to_ascii_lowercase();
            ensure!(
                response.status() == StatusCode::OK
                    && image_type(&kind)
                    && !response.headers().contains_key("content-encoding")
                    && response
                        .content_length()
                        .is_none_or(|size| size <= IMAGE_LIMIT as u64),
                "Remote image refused"
            );
            let mut bytes = Vec::new();
            while let Some(chunk) = response.chunk().await? {
                ensure!(
                    chunk.len() <= IMAGE_LIMIT - bytes.len(),
                    "Remote image limit"
                );
                bytes.extend_from_slice(&chunk);
            }
            Ok::<_, anyhow::Error>((kind, bytes))
        }
        .await;
        if result.is_ok() {
            return result;
        }
    }
    anyhow::bail!("Image unavailable")
}

pub async fn remote_image(
    store: Inject<Store>,
    Params(id): Params<String>,
    request: Request,
) -> Response {
    let missing = || error(StatusCode::NOT_FOUND, "Image unavailable.");
    let absent = || {
        error(
            StatusCode::NOT_FOUND,
            "This email does not contain that image.",
        )
    };
    let mut values =
        url::form_urlencoded::parse(request.uri().query().unwrap_or_default().as_bytes())
            .filter(|(key, _)| key == "src");
    let Some((_, source)) = values
        .next()
        .filter(|(_, value)| !value.is_empty() && value.encode_utf16().take(2049).count() <= 2048)
    else {
        return missing();
    };
    if values.next().is_some() {
        return missing();
    }
    let mail = match tokio::task::spawn_blocking(move || store.content_source(&id)).await {
        Ok(Ok(Some((mail, Some(_))))) => mail,
        Ok(Ok(_)) => return missing(),
        _ => return unreadable_store(),
    };
    let Some(source) = image_url(&source) else {
        return absent();
    };
    let referenced = {
        let source = source.clone();
        match tokio::task::spawn_blocking(move || references(&mail, &source)).await {
            Ok(referenced) => referenced,
            _ => return unreadable_store(),
        }
    };
    if !referenced {
        return absent();
    }
    static ACTIVE: Semaphore = Semaphore::const_new(6);
    static ADMITTED: Semaphore = Semaphore::const_new(70);
    let Ok(_queued) = ADMITTED.try_acquire() else {
        return error(
            StatusCode::TOO_MANY_REQUESTS,
            "Too many images are loading. Try again shortly.",
        );
    };
    let Ok(_active) = ACTIVE.acquire().await else {
        return unreadable_store();
    };
    match tokio::time::timeout(Duration::from_secs(15), fetch_image(source)).await {
        Ok(Ok((kind, bytes))) => bytes
            .into_response()
            .with_header("content-type", kind)
            .with_header("x-content-type-options", "nosniff")
            .with_header("content-security-policy", "default-src 'none'; sandbox")
            .with_header("cross-origin-resource-policy", "same-origin"),
        Ok(Err(err)) if err.is::<Rejected>() => {
            let Rejected(status, message) = err.downcast().unwrap();
            error(status, message)
        }
        _ => error(StatusCode::BAD_GATEWAY, "The image could not be loaded."),
    }
}

fn references(mail: &Value, source: &Url) -> bool {
    mail["images"].as_array().is_some_and(|images| {
        images
            .iter()
            .any(|image| image["src"].as_str().and_then(image_url).as_ref() == Some(source))
    }) || mail["html"]
        .as_str()
        .is_some_and(|html| html_references(html, source))
        || crate::native_reader::draws_background(mail, source)
}

fn html_references(html: &str, source: &Url) -> bool {
    if wire_json::units(html).take(HTML_LIMIT + 1).count() > HTML_LIMIT {
        return false;
    }
    const DROPPED: &[&[u8]] = &[
        b"head",
        b"script",
        b"style",
        b"title",
        b"iframe",
        b"frameset",
        b"object",
        b"svg",
        b"math",
        b"form",
        b"button",
        b"select",
        b"option",
        b"textarea",
        b"template",
        b"noscript",
        b"audio",
        b"video",
    ];
    const VOID: &[&[u8]] = &[
        b"area", b"base", b"br", b"col", b"embed", b"hr", b"img", b"input", b"link", b"meta",
        b"param", b"source", b"track", b"wbr", b"frame",
    ];
    let mut emitter = DefaultEmitter::default();
    emitter.naively_switch_states(true);
    let mut stack = Vec::new();
    let mut found = false;
    for (index, token) in Tokenizer::new_with_emitter(html, emitter).enumerate() {
        if index >= 4000 || stack.len() >= 96 {
            return false;
        }
        match token {
            Ok(Token::StartTag(tag)) => {
                let dropped = stack.last().is_some_and(|(_, dropped)| *dropped)
                    || DROPPED.contains(&tag.name.as_slice());
                if !dropped
                    && tag.name == b"img"
                    && tag
                        .attributes
                        .get(b"src".as_slice())
                        .and_then(|attr| std::str::from_utf8(&attr.value).ok())
                        .and_then(image_url)
                        .as_ref()
                        == Some(source)
                {
                    found = true;
                }
                if !VOID.contains(&tag.name.as_slice()) {
                    stack.push((tag.name, dropped));
                }
            }
            Ok(Token::EndTag(tag)) => {
                if let Some(index) = stack.iter().rposition(|(name, _)| *name == tag.name) {
                    stack.truncate(index);
                }
            }
            _ => {}
        }
    }
    found
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn remote_image_sources_require_stored_bitmap_references() {
        let url = image_url("https://images.example.com/a?a=1&b=2").unwrap();
        assert!(html_references(
            "<img src='https://images.example.com/a?a=1&amp;b=2'>",
            &url
        ));
        for html in [
            "<!-- <img src='https://images.example.com/a?a=1&amp;b=2'> -->",
            "<script><img src='https://images.example.com/a?a=1&amp;b=2'></script>",
            "<svg><img src='https://images.example.com/a?a=1&amp;b=2'></svg>",
        ] {
            assert!(!html_references(html, &url));
        }
        assert!(image_url("https://127.0.0.1/image").is_none());
        assert_eq!(
            extract_images("<img src='https://images.example.com/a?a=1&amp;b=2' alt='A &amp; B'>"),
            vec![json!({"src":url.as_str(),"alt":"A & B"})]
        );
    }

    #[test]
    fn references_include_drawn_backgrounds_only() {
        let source = image_url("https://images.example.com/bg.png").unwrap();
        let referenced = |html: &str| {
            references(
                &json!({"html":html,"images":[],"body":"","sender":"Example Sender","address":"sender@example.com","subject":""}),
                &source,
            )
        };
        assert!(referenced(
            r#"<div style="height:20px;background-image:url(https://images.example.com/bg.png)">x</div>"#
        ));
        assert!(referenced(
            r#"<div background="https://images.example.com/bg.png" height="20">x</div>"#
        ));
        assert!(referenced(
            r#"<style>.bg{background-image:url(https://images.example.com/bg.png)}</style><div class="bg" style="height:20px">x</div>"#
        ));

        for html in [
            r#"<div style="display:none;height:20px;background-image:url(https://images.example.com/bg.png)">x</div>"#,
            r#"<style>@media (max-width:600px){.bg{background-image:url(https://images.example.com/bg.png)}}</style><div class="bg" style="height:20px">x</div>"#,
            r#"<style>@font-face{background-image:url(https://images.example.com/bg.png)}</style><div style="height:20px">x</div>"#,
            r#"<div style="height:20px;list-style-image:url(https://images.example.com/bg.png)">x</div>"#,
            r#"<div style="height:20px;cursor:url(https://images.example.com/bg.png)">x</div>"#,
            r#"<div style="width:1px;height:20px;background-image:url(https://images.example.com/bg.png)">x</div>"#,
            r#"<div style="height:20px;background-image:url(http://images.example.com/bg.png)">x</div>"#,
            r#"<div style="height:20px;background-image:url(data:image/png;base64,aaaa)">x</div>"#,
            r#"<div style="height:20px;background-image:url(https://localhost/bg.png)">x</div>"#,
            r#"<div style="height:20px;background-image:url(https://10.0.0.1/bg.png)">x</div>"#,
            r#"<div style="height:20px;background-image:url(https://images.example.com/other.png)">x</div>"#,
        ] {
            assert!(!referenced(html), "{html}");
        }
        assert!(!referenced(
            r#"<div style="height:20px">no image here</div>"#
        ));
    }
}
