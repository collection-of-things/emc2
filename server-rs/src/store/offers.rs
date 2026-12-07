use laravel::http::StatusCode;
use mail_parser::MessageParser;

use super::*;
use crate::{contacts::valid_email, providers::string, workspace::Conversations};

impl Store {
    pub fn calendar_offers(&self, id: &str) -> Result<calendar::Outcome> {
        let mut reader = self.reader()?;
        let db = reader.db.transaction()?;
        let unavailable = (
            StatusCode::CONFLICT,
            "Source email or account is unavailable. Reopen the source before continuing.",
        );
        let no_recipient = (
            StatusCode::CONFLICT,
            "Offer times needs one exact external reply address. No aliases are inferred.",
        );
        let Some(mail) = get(&self.cipher, &db, "mail", &string(&Value::from(id))?)? else {
            return Ok(Err(unavailable));
        };
        let account_id = string(&mail["accountId"])?;
        let Some(account) = get(&self.cipher, &db, "account", &account_id)? else {
            return Ok(Err(unavailable));
        };
        let addresses = if mail["direction"] == "sent" {
            &mail["to"]
        } else {
            mail.get("replyTo")
                .filter(|value| value.as_str().is_some_and(|text| !text.is_empty()))
                .unwrap_or(&mail["address"])
        };
        let addresses = string(addresses)?;
        if addresses.contains(['\r', '\n', '\0']) {
            return Ok(Err(no_recipient));
        }
        let header = format!("To: {addresses}\r\n\r\n");
        let parsed = MessageParser::default().parse_headers(header.as_bytes());
        let recipients = parsed
            .as_ref()
            .and_then(|message| message.to())
            .map(|addresses| {
                addresses
                    .mailboxes()
                    .filter_map(|mailbox| mailbox.address())
                    .collect::<Vec<_>>()
            })
            .unwrap_or_default();
        let [recipient] = recipients.as_slice() else {
            return Ok(Err(no_recipient));
        };
        let accounts = all(&self.cipher, &db, "account")?;
        if !valid_email(recipient)
            || accounts.iter().any(|a| {
                a["email"]
                    .as_str()
                    .is_some_and(|email| email.eq_ignore_ascii_case(recipient))
            })
        {
            return Ok(Err(no_recipient));
        }
        let fingerprint = hex::encode(Sha256::digest(wire_json::encode(&json!([
            mail["id"],
            mail["accountId"],
            account["email"],
            mail["remoteId"],
            mail["messageId"],
            mail["threadId"],
            mail["inReplyTo"],
            mail["references"],
            mail["address"],
            mail["replyTo"],
            mail["to"],
            mail["cc"],
            mail["subject"],
            mail["body"]
        ]))));
        let mut offers: Vec<_> = all(&self.cipher, &db, "calendarOffer")?
            .into_iter()
            .filter(|offer| {
                offer["accountId"] == account["id"]
                    && offer["recipient"]
                        .as_str()
                        .is_some_and(|email| email.eq_ignore_ascii_case(recipient))
            })
            .collect();
        if !offers.is_empty() {
            let messages = self.workspace_envelopes(&db)?;
            let index = Conversations::new(&messages);
            let members = index.members(id).unwrap_or_default();
            let ids: std::collections::HashSet<_> = members
                .iter()
                .filter_map(|mail| mail["id"].as_str())
                .collect();
            offers.retain(|offer| {
                offer["sourceMailId"]
                    .as_str()
                    .is_some_and(|id| ids.contains(id))
            });
        }
        let mut listed = Vec::with_capacity(offers.len());
        for offer in offers {
            let booking = offer["booking"]["eventId"]
                .as_str()
                .map(|id| get(&self.cipher, &db, "calendarEvent", id))
                .transpose()?
                .flatten();
            let mut value = json!({"offer":offer});
            if let Some(event) = booking {
                value["event"] = event;
            }
            listed.push(value);
        }
        let mut google = Vec::new();
        for account in accounts.into_iter().filter(|a| a["provider"] == "gmail") {
            let connection = get(
                &self.cipher,
                &db,
                "googleCalendar",
                &string(&account["id"])?,
            )?
            .unwrap_or_default();
            let calendars: Vec<_> = connection["calendars"]
                .as_array()
                .into_iter()
                .flatten()
                .map(|calendar| json!({"id":calendar["id"],"name":calendar["name"]}))
                .collect();
            google.push(json!({"accountId":account["id"],"ready":connection["freeBusyAccess"] == true,"calendars":calendars}));
        }
        let mut result = json!({"fingerprint":fingerprint,"google":google,"offers":listed});
        if let Some(settings) = get(&self.cipher, &db, "availability", "working")? {
            result["settings"] = settings;
        }
        Ok(Ok((StatusCode::OK, result)))
    }
}
