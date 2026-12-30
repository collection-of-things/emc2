use std::sync::LazyLock;

use anyhow::{Context, Result, ensure};
use base64::{Engine, engine::general_purpose::STANDARD};
use lettre::{
    Address, Message,
    message::{
        Attachment, MultiPart, SinglePart,
        header::{ContentTransferEncoding, ContentType},
    },
};
use mail_parser::{AddressList, MessageParser};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

use super::string;
use crate::{store::now_millis, wire_json};

pub const RAW_LIMIT: usize = 8 * 1024 * 1024;

pub struct Incoming {
    pub mail: Value,
    pub attachments: Vec<(String, Value)>,
}

pub(crate) fn is_bidi_or_format(ch: char) -> bool {
    matches!(
        ch,
        '\u{061C}'
            | '\u{200B}'..='\u{200F}'
            | '\u{202A}'..='\u{202E}'
            | '\u{2066}'..='\u{2069}'
            | '\u{FEFF}'
    )
}

pub(crate) fn sanitize_filename(name: &str) -> String {
    name.chars()
        .filter(|&ch| !is_bidi_or_format(ch))
        .map(|ch| {
            if ch.is_control() || matches!(ch, '/' | '\\') {
                '_'
            } else {
                ch
            }
        })
        .collect()
}

pub fn parse_headers(account: &Value, remote: &str, raw: &[u8], unread: bool) -> Result<Incoming> {
    let header_end = raw
        .windows(4)
        .position(|bytes| bytes == b"\r\n\r\n")
        .context("Invalid IMAP header")?;
    let mut source = Vec::new();
    let mut keep = false;
    let mut kept_headers = 0usize;
    for line in raw[..header_end].split(|&byte| byte == b'\n') {
        let line = line.strip_suffix(b"\r").unwrap_or(line);
        if !matches!(line.first(), Some(b' ' | b'\t')) {
            keep = kept_headers < 64
                && line
                    .iter()
                    .position(|&byte| byte == b':')
                    .is_some_and(|colon| {
                        [
                            "from",
                            "to",
                            "cc",
                            "reply-to",
                            "subject",
                            "date",
                            "message-id",
                            "in-reply-to",
                            "references",
                        ]
                        .iter()
                        .any(|name| line[..colon].eq_ignore_ascii_case(name.as_bytes()))
                    });
            if keep {
                kept_headers += 1;
            }
        }
        if keep {
            source.extend_from_slice(line);
            source.extend_from_slice(b"\r\n");
        }
    }
    source.extend_from_slice(b"Content-Type: text/plain; charset=utf-8\r\n\r\nMessage body was not parsed because the source exceeds the automatic import limit.");
    let mut incoming = parse(account, remote, &source, unread)?;
    incoming.mail["bodyUnavailable"] = true.into();
    incoming.mail["html"] = Value::Null;
    Ok(incoming)
}

fn addresses(list: AddressList<'_>) -> String {
    list.mailboxes()
        .filter_map(|mailbox| {
            let addr = mailbox.address()?;
            Some(match mailbox.name() {
                Some(name) if !name.is_empty() => {
                    format!(
                        "\"{}\" <{addr}>",
                        name.replace('\\', "\\\\").replace('"', "\\\"")
                    )
                }
                _ => addr.to_owned(),
            })
        })
        .collect::<Vec<_>>()
        .join(", ")
}

fn message_id(id: &str) -> String {
    if id.starts_with('<') {
        id.to_owned()
    } else {
        format!("<{id}>")
    }
}

pub fn parse(account: &Value, remote: &str, raw: &[u8], unread: bool) -> Result<Incoming> {
    ensure!(raw.len() <= RAW_LIMIT, "Email source exceeds its limit");
    let parsed = MessageParser::default()
        .parse(raw)
        .context("Email source unavailable")?;
    let headers_exceeded = parsed.headers().len() > 512;
    let from = parsed.from().and_then(|from| from.first());
    let address = from
        .as_ref()
        .and_then(|from| from.address())
        .unwrap_or_default();
    let sender = from
        .as_ref()
        .and_then(|from| from.name())
        .filter(|name| !name.is_empty())
        .or((!address.is_empty()).then_some(address))
        .unwrap_or("Unknown sender");
    let body = if headers_exceeded {
        std::borrow::Cow::Borrowed(
            "Message body was not parsed because the source exceeds the automatic import limit.",
        )
    } else {
        parsed.body_text(0).unwrap_or_default()
    };
    let images = if headers_exceeded {
        Vec::new()
    } else {
        parsed
            .html_body()
            .find_map(|part| part.html_utf8())
            .as_deref()
            .map(crate::message_content::extract_images)
            .unwrap_or_default()
    };
    let html = if headers_exceeded {
        None
    } else {
        parsed.body_html(0).filter(|html| {
            !html.trim().is_empty() && html.encode_utf16().take(256001).count() <= 256000
        })
    };
    let date = parsed
        .date()
        .map(|date| date.to_timestamp() * 1000)
        .filter(|date| *date != 0)
        .unwrap_or(now_millis()? as i64);
    let account_id = string(&account["id"])?;
    let id = format!("{account_id}:{remote}");
    let mut attachments = Vec::new();
    let mut metadata = Vec::new();
    let mut bytes = 0;
    let attachment_limit = if headers_exceeded { 0 } else { 128 };
    for (index, part) in parsed.attachments().enumerate().take(attachment_limit) {
        let content = part.decoded();
        let mut digest = Sha256::new();
        digest.update(format!("{id}:{index}:"));
        digest.update(&*content);
        let attachment_id = hex::encode(digest.finalize());
        let filename = part.attachment_name().unwrap_or("attachment");
        let content_type = part
            .content_type()
            .and_then(|ct| Some(format!("{}/{}", ct.ctype(), ct.subtype()?)))
            .unwrap_or_else(|| "application/octet-stream".into());
        let display = sanitize_filename(filename);
        let eligible = attachments.len() < 10
            && content.len() <= 524288
            && bytes + content.len() <= 1048576
            && !display.is_empty()
            && display.encode_utf16().count() <= 255
            && !matches!(display.as_str(), "." | "..")
            && !display
                .chars()
                .any(|ch| ch.is_control() || matches!(ch, '/' | '\\' | ':'))
            && ContentType::parse(&content_type).is_ok();
        let mut file = json!({"id":attachment_id,"sourceIndex":index,"contentId":part.content_id().filter(|s| s.encode_utf16().count() <= 500).map(wire_json::literal),
            "filename":wire_json::from_units(display.encode_utf16().take(255)), "contentType":wire_json::literal(&content_type),"size":content.len()});
        if eligible {
            bytes += content.len();
            attachments.push((
                format!("{id}:{attachment_id}"),
                json!({"accountId":account["id"],"content":STANDARD.encode(&*content)}),
            ));
        } else {
            file["unavailable"] = true.into();
        }
        metadata.push(file);
    }
    static IMAGE_MARKER: LazyLock<regex::Regex> =
        LazyLock::new(|| regex::Regex::new(r"(?i)\[(https?:|cid:)[^\]\s]*(\]|$)").unwrap());
    let prefix = String::from_utf16_lossy(&body.encode_utf16().take(8192).collect::<Vec<_>>());
    let preview = IMAGE_MARKER
        .replace_all(&prefix, " ")
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    let mut mail = json!({
        "id":wire_json::literal(&id),"accountId":account["id"],"remoteId":wire_json::literal(remote),
        "sender":wire_json::literal(sender),"address":wire_json::literal(address),
        "to":parsed.to().map(addresses).filter(|to| !to.is_empty()).map(|to| wire_json::literal(&to)).map(Value::from).unwrap_or_else(|| account["email"].clone()),
        "subject":wire_json::literal(parsed.subject().filter(|subject| !subject.is_empty()).unwrap_or("(No subject)")),
        "preview":wire_json::from_units(preview.encode_utf16().take(220)),"body":wire_json::literal(&body),
        "images":images,"html":html.map(|html| wire_json::literal(&html)),"date":date,"unread":unread,"attachments":metadata,
    });
    if headers_exceeded {
        mail["bodyUnavailable"] = true.into();
    }
    let mut calendars = parsed.parts().filter(|part| {
        part.content_type().is_some_and(|kind| {
            kind.ctype().eq_ignore_ascii_case("text")
                && kind
                    .subtype()
                    .is_some_and(|subtype| subtype.eq_ignore_ascii_case("calendar"))
        })
    });
    if let Some(calendar) = calendars.next() {
        mail["invitation"] = if calendars.next().is_some() {
            json!({"status":"unsupported","reason":"multiple-calendars"})
        } else {
            crate::ical::parse(&calendar.decoded())
        };
    }
    if let Some(id) = parsed.message_id() {
        mail["messageId"] = wire_json::literal(&message_id(id)).into();
    }
    if let Some(action) = crate::unsubscribe::parse_headers(
        parsed
            .headers()
            .into_iter()
            .map(|header| (header.raw_name(), header.raw_value())),
    ) {
        mail["unsubscribe"] = action;
    }
    if let Some(id) = parsed.in_reply_to().and_then(|values| values.first()) {
        mail["inReplyTo"] = wire_json::literal(&message_id(id)).into();
    }
    if let Some(ids) = parsed.references() {
        mail["references"] = json!(
            ids.iter()
                .map(|id| wire_json::literal(&message_id(id)))
                .collect::<Vec<_>>()
        );
    }
    if let Some(cc) = parsed.cc() {
        mail["cc"] = wire_json::literal(&addresses(cc)).into();
    }
    if let Some(reply) = parsed
        .reply_to()
        .and_then(|values| values.first())
        .and_then(|from| from.address())
    {
        mail["replyTo"] = wire_json::literal(reply).into();
    }
    Ok(Incoming { mail, attachments })
}

pub fn compose(account: &Value, payload: &Value) -> Result<(Vec<u8>, Address, Vec<Address>)> {
    let calendar = payload
        .get("calendarInvitation")
        .map(|value| {
            let method = string(&value["method"])?;
            let content_type =
                ContentType::parse(&format!("text/calendar; charset=utf-8; method={method}"))?;
            let content = crate::ical::generate(value)?;
            Ok::<_, anyhow::Error>(
                Attachment::new("invitation.ics".into()).body(content.into_bytes(), content_type),
            )
        })
        .transpose()?;
    ensure!(
        payload.get("calendarDraft").is_none() || calendar.is_some(),
        "Missing reviewed calendar invitation"
    );
    let from: Address = string(&account["email"])?.parse()?;
    let mut builder = Message::builder()
        .from(lettre::message::Mailbox::new(None, from.clone()))
        .subject(string(&payload["subject"])?)
        .message_id(Some(format!(
            "<{}@{}>",
            uuid::Uuid::new_v4(),
            from.domain()
        )));
    let mut recipients = Vec::new();
    if matches!(account["provider"].as_str(), Some("gmail" | "microsoft")) {
        builder = builder.keep_bcc();
    }
    for field in ["to", "cc", "bcc"] {
        for address in payload[field].as_array().into_iter().flatten() {
            let address: Address = string(address)?.parse()?;
            let mailbox = lettre::message::Mailbox::new(None, address.clone());
            builder = match field {
                "to" => builder.to(mailbox),
                "cc" => builder.cc(mailbox),
                _ => builder.bcc(mailbox),
            };
            recipients.push(address);
        }
    }
    if let Some(value) = payload.get("inReplyTo") {
        builder = builder.in_reply_to(string(value)?);
    }
    if let Some(values) = payload["references"].as_array() {
        builder = builder.references(
            values
                .iter()
                .map(string)
                .collect::<Result<Vec<_>>>()?
                .join(" "),
        );
    } else if let Some(value) = payload.get("inReplyTo") {
        builder = builder.references(string(value)?);
    }
    let part = |body, content_type| {
        SinglePart::builder()
            .header(content_type)
            .header(ContentTransferEncoding::QuotedPrintable)
            .body(body)
    };
    let plain = part(string(&payload["body"])?, ContentType::TEXT_PLAIN);
    let html = payload.get("html").map(string).transpose()?;
    let files = payload["attachments"]
        .as_array()
        .map(Vec::as_slice)
        .unwrap_or_default();
    let message = match (html, files.is_empty() && calendar.is_none()) {
        (Some(html), true) => builder.multipart(
            MultiPart::alternative()
                .singlepart(plain)
                .singlepart(part(html, ContentType::TEXT_HTML)),
        )?,
        (None, true) => builder.singlepart(plain)?,
        (html, false) => {
            let mut body = match html {
                Some(html) => MultiPart::mixed().multipart(
                    MultiPart::alternative()
                        .singlepart(plain)
                        .singlepart(part(html, ContentType::TEXT_HTML)),
                ),
                None => MultiPart::mixed().singlepart(plain),
            };
            for file in files {
                let data = STANDARD.decode(
                    file["content"]
                        .as_str()
                        .context("Attachment bytes unavailable")?,
                )?;
                body = body.singlepart(
                    Attachment::new(string(&file["filename"])?)
                        .body(data, ContentType::parse(&string(&file["contentType"])?)?),
                );
            }
            if let Some(calendar) = calendar {
                body = body.singlepart(calendar);
            }
            builder.multipart(body)?
        }
    };
    let raw = message.formatted();
    ensure!(
        raw.len() <= 35 * 1024 * 1024,
        "MIME message exceeds its limit"
    );
    Ok((raw, from, recipients))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn calendar_mime_round_trips_as_a_single_part_and_as_an_attachment() {
        let account = json!({"id":"synthetic","email":"sender@example.test","provider":"gmail"});
        let invite = json!({"uid":"synthetic","method":"REQUEST","sequence":0,"organizer":"sender@example.test",
            "title":"Planning","start":"2025-07-04","end":"2025-07-05","allDay":true,
            "attendees":[{"email":"reader@example.test","response":"NEEDS-ACTION"}]});
        let calendar = crate::ical::generate(&invite).unwrap();
        let raw = format!(
            "From: sender@example.test\r\nTo: reader@example.test\r\nContent-Type: text/calendar; charset=utf-8; method=REQUEST\r\n\r\n{calendar}"
        );
        assert_eq!(
            parse(&account, "one", raw.as_bytes(), false).unwrap().mail["invitation"]["invitation"],
            invite
        );
        let mut payload = json!({"to":["reader@example.test"],"subject":"Meeting","body":"Planning",
            "calendarDraft":{"id":"00000000-0000-4000-8000-000000000000","revision":1}});
        assert!(compose(&account, &payload).is_err());
        payload["calendarInvitation"] = invite.clone();
        let (raw, _, _) = compose(&account, &payload).unwrap();
        let parsed = parse(&account, "two", &raw, false).unwrap().mail;
        assert_eq!(parsed["invitation"]["invitation"], invite);
        assert_eq!(parsed["attachments"][0]["filename"], "invitation.ics");
    }

    #[test]
    fn oversized_header_count_falls_back_to_body_unavailable_instead_of_aborting_sync() {
        let account = json!({"id":"synthetic","email":"reader@example.test","provider":"imap"});
        let mut raw = String::from("From: sender@example.test\r\nTo: reader@example.test\r\nSubject: Many headers\r\n");
        for i in 0..600 {
            raw.push_str(&format!("X-Pad-{i}: value\r\n"));
        }
        raw.push_str("\r\nBody text");
        let parsed = parse(&account, "many-hdr", raw.as_bytes(), true).unwrap();
        assert_eq!(parsed.mail["subject"], "Many headers");
        assert_eq!(parsed.mail["bodyUnavailable"], true);
    }

    #[test]
    fn sanitize_filename_strips_bidi_overrides_and_path_separators() {
        assert_eq!(sanitize_filename("invoice\u{202E}fdp.exe"), "invoicefdp.exe");
        assert_eq!(sanitize_filename("../a\\b\n.txt"), ".._a_b_.txt");
    }
}
