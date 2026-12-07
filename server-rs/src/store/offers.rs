use laravel::http::StatusCode;
use mail_parser::MessageParser;

use super::*;
use crate::{contacts::valid_email, providers::string, workspace::Conversations};
use crate::{google_calendar::OfferBusy, offers};

type Problem = calendar::Problem;
type Prepared = Result<std::result::Result<std::result::Result<Value, Value>, Problem>>;
struct Source {
    mail: Value,
    account: Value,
    fingerprint: String,
    recipient: String,
}

impl Store {
    fn offer_source(
        &self,
        db: &Connection,
        id: &str,
        expected: Option<&Value>,
    ) -> Result<std::result::Result<Source, Problem>> {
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
        if expected.is_some_and(|expected| *expected != fingerprint) {
            return Ok(Err(calendar::conflict(
                "Source email changed. Reopen it before continuing.",
            )));
        }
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
        Ok(Ok(Source {
            mail,
            account,
            fingerprint,
            recipient: (*recipient).to_owned(),
        }))
    }

    pub fn calendar_offers(&self, id: &str) -> Result<calendar::Outcome> {
        let mut reader = self.reader()?;
        let db = reader.db.transaction()?;
        let Source {
            account,
            fingerprint,
            recipient,
            ..
        } = match self.offer_source(&db, id, None)? {
            Ok(source) => source,
            Err(problem) => return Ok(Err(problem)),
        };
        let accounts = all(&self.cipher, &db, "account")?;
        let mut offers: Vec<_> = all(&self.cipher, &db, "calendarOffer")?
            .into_iter()
            .filter(|offer| {
                offer["accountId"] == account["id"]
                    && offer["recipient"]
                        .as_str()
                        .is_some_and(|email| email.eq_ignore_ascii_case(&recipient))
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

    pub fn prepare_offer_check(&self, input: &Value) -> Prepared {
        let mut reader = self.reader()?;
        let db = reader.db.transaction()?;
        let source = match self.offer_source(
            &db,
            &string(&input["sourceMailId"])?,
            Some(&input["fingerprint"]),
        )? {
            Ok(source) => source,
            Err(problem) => return Ok(Err(problem)),
        };
        let Some(settings) = get(&self.cipher, &db, "availability", "working")? else {
            return Ok(Err(calendar::conflict(
                "Save your availability settings first.",
            )));
        };
        let (from, to) = match offers::range(input, &settings) {
            Ok(range) => range,
            Err(problem) => return Ok(Err(problem)),
        };
        let identity = hex::encode(Sha256::digest(wire_json::encode(&json!([input, settings]))));
        if let Some(saved) = get(&self.cipher, &db, "calendarOffer", &string(&input["id"])?)? {
            return Ok(if saved["input"] == identity {
                Ok(Ok(saved))
            } else {
                Err(calendar::conflict(
                    "This availability request was already used. Review its saved offer or start a new check.",
                ))
            });
        }
        if all(&self.cipher, &db, "calendarOffer")?.len() >= 500 {
            return Ok(Err(calendar::conflict(
                "Saved offer limit reached. No new offer was created.",
            )));
        }
        Ok(Ok(Err(
            json!({"id":input["id"],"accountId":source.account["id"],"sourceMailId":source.mail["id"],
            "sourceFingerprint":source.fingerprint,"recipient":source.recipient,"settings":settings,"from":from,"to":to,
            "google":input["google"],"input":identity}),
        )))
    }

    fn offer_slots(
        &self,
        db: &Connection,
        offer: &Value,
        busy: &OfferBusy,
    ) -> Result<std::result::Result<Vec<Value>, Problem>> {
        let zone = match offers::zone(&offer["settings"]) {
            Ok(zone) => zone,
            Err(problem) => return Ok(Err(problem)),
        };
        let mut periods = Vec::new();
        for event in all(&self.cipher, db, "calendarEvent")? {
            if event.get("workSession").is_some() {
                let session = match calendar::session_metadata(&event) {
                    Ok(session) => session,
                    Err(problem) => return Ok(Err(problem)),
                };
                if session["status"] != "planned" || session["busy"] != true {
                    continue;
                }
            } else if event["cancelled"] == true || event["myResponse"] == "declined" {
                continue;
            }
            let bound = |field| {
                if event["allDay"] == true {
                    calendar::day_start(&zone, &event[field])
                } else {
                    calendar::timestamp(&event[field], false).ok_or(offers::INVALID)
                }
            };
            match (bound("start"), bound("end")) {
                (Ok(start), Ok(end)) if end > start => periods.push((start, end)),
                (Err(problem), _) | (_, Err(problem)) => return Ok(Err(problem)),
                _ => return Ok(Err(offers::INVALID)),
            }
        }
        if periods.len() > 10_000 {
            return Ok(Err(calendar::conflict(
                "Too many local events to check availability safely.",
            )));
        }
        periods.extend_from_slice(&busy.periods);
        Ok(offers::slots(offer, periods))
    }

    pub fn save_offer_check(
        &self,
        input: &Value,
        preview: &Value,
        busy: &OfferBusy,
    ) -> Result<calendar::Outcome> {
        let mut writer = self.open_writer()?;
        let db = writer.transaction_with_behavior(TransactionBehavior::Immediate)?;
        if let Err(problem) = self.offer_source(
            &db,
            &string(&input["sourceMailId"])?,
            Some(&input["fingerprint"]),
        )? {
            return Ok(Err(problem));
        }
        if !self.offer_busy_identities_current(&db, busy)?
            || get(&self.cipher, &db, "availability", "working")?.as_ref()
                != Some(&preview["settings"])
        {
            return Ok(Err(calendar::conflict(
                "Availability changed during the check. Check again before preparing an offer.",
            )));
        }
        let id = string(&preview["id"])?;
        if let Some(saved) = get(&self.cipher, &db, "calendarOffer", &id)? {
            return Ok(if saved["input"] == preview["input"] {
                Ok((StatusCode::OK, saved))
            } else {
                Err(calendar::conflict("Availability request changed."))
            });
        }
        if all(&self.cipher, &db, "calendarOffer")?.len() >= 500 {
            return Ok(Err(calendar::conflict(
                "Saved offer limit reached. No new offer was created.",
            )));
        }
        let now = now_millis()?;
        let mut offer = preview.clone();
        let slots = match self.offer_slots(&db, &offer, busy)? {
            Ok(slots) => slots
                .into_iter()
                .filter(|slot| {
                    calendar::timestamp(&slot["start"], false).is_some_and(|ms| ms > now as i64)
                })
                .collect::<Vec<_>>(),
            Err(problem) => return Ok(Err(problem)),
        };
        offer["slots"] = slots.into();
        offer["createdAt"] = now.into();
        self.put_record(&db, "calendarOffer", &id, &offer)?;
        db.commit()?;
        Ok(Ok((StatusCode::OK, offer)))
    }

    fn checked_offer(
        &self,
        db: &Connection,
        id: &str,
        input: &Value,
    ) -> Result<std::result::Result<(Value, Source), Problem>> {
        let Some(offer) = get(&self.cipher, db, "calendarOffer", id)? else {
            return Ok(Err((StatusCode::NOT_FOUND, "Saved offer unavailable.")));
        };
        let original_id = string(&offer["sourceMailId"])?;
        let current_id = string(&input["sourceMailId"])?;
        let original =
            match self.offer_source(db, &original_id, Some(&offer["sourceFingerprint"]))? {
                Ok(source) => source,
                Err(problem) => return Ok(Err(problem)),
            };
        let current = match self.offer_source(db, &current_id, Some(&input["fingerprint"]))? {
            Ok(source) => source,
            Err(problem) => return Ok(Err(problem)),
        };
        let messages = self.workspace_envelopes(db)?;
        let index = Conversations::new(&messages);
        if current.account["id"] != offer["accountId"]
            || original.account["id"] != offer["accountId"]
            || !current
                .recipient
                .eq_ignore_ascii_case(offer["recipient"].as_str().unwrap_or_default())
            || !index
                .members(&current_id)
                .unwrap_or_default()
                .iter()
                .any(|mail| mail["id"] == original_id)
        {
            return Ok(Err(calendar::conflict(
                "This offer belongs to a different source, conversation or account.",
            )));
        }
        let Some(settings) = get(&self.cipher, db, "availability", "working")? else {
            return Ok(Err(calendar::conflict(
                "Save your availability settings first.",
            )));
        };
        if settings != offer["settings"] {
            return Ok(Err(calendar::conflict(
                "Availability settings changed. Check and prepare a new offer.",
            )));
        }
        Ok(Ok((offer, original)))
    }

    pub fn prepare_offer_draft(
        &self,
        id: &str,
        input: &Value,
        selected: &[usize],
    ) -> Result<calendar::Outcome> {
        let mut writer = self.open_writer()?;
        let db = writer.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let (mut offer, source) = match self.checked_offer(&db, id, input)? {
            Ok(checked) => checked,
            Err(problem) => return Ok(Err(problem)),
        };
        if let Some(draft_id) = offer["draftId"].as_str() {
            if offer["selected"] != json!(selected) {
                return Ok(Err(calendar::conflict(
                    "This offer already has a reviewed draft with different slots. Start a new check.",
                )));
            }
            return Ok(get(&self.cipher, &db, "draft", draft_id)?
                .map(|draft| (StatusCode::OK, draft))
                .ok_or_else(|| {
                    calendar::conflict(
                        "The prepared draft was sent or removed. No replacement was created.",
                    )
                }));
        }
        let now = now_millis()?;
        let zone = match offers::zone(&offer["settings"]) {
            Ok(zone) => zone,
            Err(problem) => return Ok(Err(problem)),
        };
        let name = offer["settings"]["timeZone"].as_str().unwrap();
        let mut labels = Vec::new();
        for &index in selected {
            let slot = &offer["slots"][index];
            if calendar::timestamp(&slot["start"], false).is_none_or(|ms| ms <= now as i64) {
                return Ok(Err(calendar::conflict(
                    "An offered time is unavailable or past. Check again.",
                )));
            }
            match offers::slot_label(slot, name, &zone) {
                Ok(label) => labels.push(label),
                Err(problem) => return Ok(Err(problem)),
            }
        }
        let subject = source.mail["subject"].as_str().unwrap_or_default();
        let subject = if subject
            .get(..3)
            .is_some_and(|prefix| prefix.eq_ignore_ascii_case("re:"))
        {
            subject.to_owned()
        } else {
            format!("Re: {subject}")
        };
        let mut references = source.mail["references"]
            .as_array()
            .cloned()
            .unwrap_or_default();
        let mut content = json!({"to":[offer["recipient"]],"cc":[],"subject":subject,
            "body":format!("Would one of these times work for you?\nTime zone: {name}\n\n{}\n\nPlease reply with your preferred time. These times are not reserved.", labels.join("\n"))});
        for (field, from) in [("inReplyTo", "messageId"), ("threadId", "threadId")] {
            if let Some(value) = source.mail.get(from) {
                content[field] = value.clone();
            }
        }
        if let Some(id) = source.mail["messageId"]
            .as_str()
            .filter(|text| !text.is_empty())
        {
            references.push(json!(id));
        }
        content["references"] = json!(&references[references.len().saturating_sub(100)..]);
        let Some((mut draft, _)) = drafts::draft_content(content, false) else {
            return Ok(Err(offers::INVALID));
        };
        if all(&self.cipher, &db, "draft")?
            .iter()
            .filter(|draft| draft["accountId"] == source.account["id"])
            .count()
            >= drafts::MAX_DRAFTS_PER_ACCOUNT
        {
            return Ok(Err(calendar::conflict(
                "Draft limit reached. Explicitly delete a draft before creating another.",
            )));
        }
        let draft_id = Uuid::new_v4().to_string();
        draft.extend([
            ("id".into(), json!(draft_id)),
            ("accountId".into(), source.account["id"].clone()),
            ("revision".into(), json!(1)),
            ("updatedAt".into(), json!(now)),
            ("sendUnknown".into(), json!(false)),
        ]);
        let draft = Value::Object(draft);
        offer["draftId"] = draft_id.clone().into();
        offer["selected"] = json!(selected);
        self.put_record(&db, "draft", &draft_id, &draft)?;
        self.put_record(&db, "calendarOffer", id, &offer)?;
        db.commit()?;
        Ok(Ok((StatusCode::OK, draft)))
    }

    fn booking_replay(
        &self,
        db: &Connection,
        offer: &Value,
        slot: usize,
    ) -> Result<std::result::Result<Option<Value>, Problem>> {
        if offer["draftId"].as_str().is_none()
            || !offer["selected"]
                .as_array()
                .is_some_and(|slots| slots.contains(&json!(slot)))
        {
            return Ok(Err(calendar::conflict(
                "Choose a slot from the saved reviewed offer.",
            )));
        }
        if let Some(booking) = offer.get("booking") {
            if booking["slot"] != slot {
                return Ok(Err(calendar::conflict(
                    "This offer was already booked for another slot.",
                )));
            }
            return Ok(get(
                &self.cipher,
                db,
                "calendarEvent",
                &string(&booking["eventId"])?,
            )?
            .map(Some)
            .ok_or_else(|| {
                calendar::conflict("The booked event was removed. No replacement was created.")
            }));
        }
        Ok(Ok(None))
    }

    pub fn prepare_offer_booking(&self, id: &str, input: &Value, slot: usize) -> Prepared {
        let mut reader = self.reader()?;
        let db = reader.db.transaction()?;
        let (offer, _) = match self.checked_offer(&db, id, input)? {
            Ok(checked) => checked,
            Err(problem) => return Ok(Err(problem)),
        };
        Ok(self
            .booking_replay(&db, &offer, slot)?
            .map(|result| result.ok_or(offer)))
    }

    pub fn save_offer_booking(
        &self,
        id: &str,
        input: &Value,
        slot: usize,
        busy: &OfferBusy,
    ) -> Result<calendar::Outcome> {
        let mut writer = self.open_writer()?;
        let db = writer.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let (mut offer, original) = match self.checked_offer(&db, id, input)? {
            Ok(checked) => checked,
            Err(problem) => return Ok(Err(problem)),
        };
        match self.booking_replay(&db, &offer, slot)? {
            Ok(Some(saved)) => return Ok(Ok((StatusCode::OK, saved))),
            Err(problem) => return Ok(Err(problem)),
            Ok(None) => (),
        }
        if !self.offer_busy_identities_current(&db, busy)? {
            return Ok(Err(calendar::conflict(
                "Included Google accounts changed. Check again.",
            )));
        }
        let free = match self.offer_slots(&db, &offer, busy)? {
            Ok(free) => free,
            Err(problem) => return Ok(Err(problem)),
        };
        let time = &offer["slots"][slot];
        let now = now_millis()?;
        if calendar::timestamp(&time["start"], false).is_none_or(|ms| ms <= now as i64)
            || !free.contains(time)
        {
            return Ok(Err(calendar::conflict(
                "This slot is no longer free. Nothing was booked. Check and prepare a new offer.",
            )));
        }
        static PREFIX: std::sync::LazyLock<regex::Regex> = std::sync::LazyLock::new(|| {
            regex::Regex::new(r"(?i)^(\s*(re|fw|fwd)\s*:\s*)+").unwrap()
        });
        let title = PREFIX.replace(original.mail["subject"].as_str().unwrap_or_default(), "");
        let title: String = title.trim().chars().take(300).collect();
        let event_id = Uuid::new_v4().to_string();
        let event = json!({"id":event_id,"source":"local","accountId":offer["accountId"],"sourceMailId":offer["sourceMailId"],
            "title":if title.is_empty() {"Meeting"} else {&title},"start":time["start"],"end":time["end"],"allDay":false,
            "attendees":[{"email":offer["recipient"]}],"revision":1,"updatedAt":now});
        offer["booking"] = json!({"slot":slot,"eventId":event_id});
        self.put_record(&db, "calendarEvent", &event_id, &event)?;
        self.put_record(&db, "calendarOffer", id, &offer)?;
        db.commit()?;
        Ok(Ok((StatusCode::OK, event)))
    }
}
