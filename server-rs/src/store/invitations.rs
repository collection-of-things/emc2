use laravel::http::StatusCode;

use super::*;
use crate::{providers::string, workspace_edits::Rejected};

fn conflict(message: &'static str) -> Rejected {
    Rejected(StatusCode::CONFLICT, message)
}

fn digest(value: Value) -> String {
    hex::encode(Sha256::digest(wire_json::encode(&value)))
}

fn equal_address(a: &Value, b: &Value) -> bool {
    matches!((a.as_str(), b.as_str()), (Some(a), Some(b)) if a.to_lowercase() == b.to_lowercase())
}

fn local_response(value: &Value) -> Result<&'static str> {
    match value.as_str() {
        Some("ACCEPTED") => Ok("accepted"),
        Some("TENTATIVE") => Ok("tentative"),
        Some("DECLINED") => Ok("declined"),
        Some("NEEDS-ACTION") => Ok("needsAction"),
        _ => {
            Err(conflict("This calendar message is unsupported. No response was prepared.").into())
        }
    }
}

struct Source {
    mail: Value,
    account: Value,
    fingerprint: String,
}

impl Source {
    fn invitation(&self) -> Result<&Value, Rejected> {
        let record = &self.mail["invitation"];
        let value = &record["invitation"];
        if record["status"] != "ok" {
            return Err(conflict(
                "This calendar message is unsupported. No response was prepared.",
            ));
        }
        let own = &self.account["email"];
        let sender = &self.mail["address"];
        let organizer = &value["organizer"];
        let attendees = value["attendees"]
            .as_array()
            .map(Vec::as_slice)
            .unwrap_or_default();
        if value["method"] == "REPLY" {
            if !equal_address(organizer, own)
                || attendees.len() != 1
                || !equal_address(&attendees[0]["email"], sender)
            {
                return Err(conflict(
                    "The response identity does not match this account and sender.",
                ));
            }
        } else if !equal_address(organizer, sender)
            || !attendees
                .iter()
                .any(|person| equal_address(&person["email"], own))
        {
            return Err(conflict(
                "This account is not an identified attendee or the organizer does not match the sender.",
            ));
        }
        Ok(value)
    }

    fn review_token(&self, current: Option<&Value>) -> String {
        digest(json!([self.fingerprint, current]))
    }
}

impl Store {
    pub(super) fn calendar_delivery_invitation(
        &self,
        db: &Connection,
        account: &Value,
        payload: &Value,
    ) -> Result<Value> {
        let binding = &payload["calendarDraft"];
        let id = string(&binding["id"])?;
        let draft = get(&self.cipher, db, "draft", &id)?
            .map(drafts::normalize_to)
            .context("Missing invitation draft")?;
        ensure!(
            draft["accountId"] == account["id"]
                && draft["revision"] == binding["revision"]
                && draft["sendUnknown"] == true,
            "Invitation draft changed"
        );
        let mut expected = draft.clone();
        expected["calendarDraft"] = binding.clone();
        ensure!(
            outbox::send_payload(&expected).as_ref() == Some(payload),
            "Invitation draft changed"
        );
        let invitation = &draft["invitation"];
        drafts::invitation(invitation).context("Invalid calendar invitation")?;
        let context = &draft["calendarContext"];
        let event = get(
            &self.cipher,
            db,
            "calendarEvent",
            &string(&context["eventId"])?,
        )?
        .context("Calendar event unavailable")?;
        ensure!(
            event["accountId"] == account["id"]
                && event["revision"] == context["revision"]
                && event["sequence"] == invitation["sequence"],
            "Calendar event changed"
        );
        if let Some(id) = context.get("sourceMailId") {
            let source = self.invitation_source(db, &string(id)?)?;
            ensure!(
                source.account["id"] == account["id"]
                    && context["sourceFingerprint"] == source.fingerprint,
                "Invitation source changed"
            );
        }
        let owner = if invitation["method"] == "REPLY" {
            &invitation["attendees"][0]["email"]
        } else {
            &invitation["organizer"]
        };
        ensure!(
            equal_address(owner, &account["email"]),
            "Invitation belongs to another account"
        );
        Ok(invitation.clone())
    }

    fn create_invitation_draft(
        &self,
        db: &Connection,
        account: &Value,
        mut content: Value,
        invitation: Value,
        context: Value,
    ) -> Result<Value> {
        content["invitation"] = invitation;
        let (mut draft, _) = drafts::draft_content(content, false).ok_or(Rejected(
            StatusCode::BAD_REQUEST,
            "Invalid invitation request.",
        ))?;
        if all(&self.cipher, db, "draft")?
            .iter()
            .filter(|draft| draft["accountId"] == account["id"])
            .count()
            >= drafts::MAX_DRAFTS_PER_ACCOUNT
        {
            return Err(conflict(
                "Draft limit reached. Explicitly delete a draft before creating another.",
            )
            .into());
        }
        let id = Uuid::new_v4().to_string();
        for (key, value) in [
            ("calendarContext", context),
            ("id", json!(id)),
            ("accountId", account["id"].clone()),
            ("revision", json!(1)),
            ("updatedAt", json!(now_millis()?)),
            ("sendUnknown", json!(false)),
        ] {
            draft.insert(key.into(), value);
        }
        let draft = Value::Object(draft);
        self.put_record(db, "draft", &id, &draft)?;
        Ok(draft)
    }

    fn prepared_draft(&self, db: &Connection, operation: &Value) -> Result<Value> {
        let draft = get(&self.cipher, db, "draft", &string(&operation["draftId"])?)?
            .filter(|draft| draft["accountId"] == operation["accountId"])
            .ok_or(Rejected(StatusCode::NOT_FOUND, "Draft not found."))?;
        Ok(drafts::normalize_to(draft))
    }

    pub fn prepare_event_invitation(&self, id: &str, input: &Value) -> Result<Value> {
        let mut writer = self.open_writer()?;
        let db = writer.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let mut event = get(&self.cipher, &db, "calendarEvent", id)?
            .filter(|event| event["source"] == "local")
            .ok_or(Rejected(StatusCode::NOT_FOUND, "Local event not found."))?;
        if event.get("workSession").is_some() {
            return Err(
                conflict("Work sessions stay local and cannot prepare notifications.").into(),
            );
        }
        let expected = drafts::revision(&input["revision"]).context("Missing event revision")?;
        if drafts::revision(&event["revision"]) != Some(expected) {
            return Err(conflict("Event changed. Refresh before preparing a draft.").into());
        }
        let account = match event["accountId"].as_str() {
            Some(account) => get(&self.cipher, &db, "account", &string(&json!(account))?)?,
            None => None,
        }
        .ok_or_else(|| {
            conflict(
                "Choose a connected account by editing this event before preparing an invitation.",
            )
        })?;
        if !event["organizer"].is_null() && !equal_address(&event["organizer"], &account["email"]) {
            return Err(
                conflict("Only the organizer can prepare invitations or cancellations.").into(),
            );
        }
        let method = &input["method"];
        let key = digest(json!(["draft", account["id"], id, expected, method]));
        if let Some(existing) =
            get(&self.cipher, &db, "calendarOperation", &key)?.filter(|operation| {
                operation["draftId"]
                    .as_str()
                    .is_some_and(|id| !id.is_empty())
            })
        {
            return self.prepared_draft(&db, &existing);
        }
        if event["cancelled"] == true {
            return Err(conflict("This event was cancelled.").into());
        }
        let attendees: Vec<_> = event["attendees"]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|person| !equal_address(&person["email"], &account["email"]))
            .map(|person| json!({"email":person["email"],"response":"NEEDS-ACTION"}))
            .collect();
        let Some(first) = attendees.first() else {
            return Err(Rejected(
                StatusCode::BAD_REQUEST,
                "Add an attendee before preparing an invitation.",
            )
            .into());
        };
        let uid = event
            .get("uid")
            .cloned()
            .filter(|value| value.as_str().is_some_and(|text| !text.is_empty()))
            .unwrap_or_else(|| json!(wire_json::literal(&format!("{id}@emc2.invalid"))));
        let sequence = (expected - 1).max(
            event["sequence"]
                .as_u64()
                .map_or(0, |n| n.saturating_add(1)),
        );
        let mut invitation = json!({"uid":uid,"sequence":sequence,"method":method,"organizer":account["email"],"attendees":attendees,
            "title":event["title"],"start":event["start"],"end":event["end"],"allDay":event["allDay"]});
        for (field, target) in [
            ("location", "location"),
            ("description", "notes"),
            ("meetLink", "meetLink"),
        ] {
            if let Some(value) = event.get(field) {
                invitation[target] = value.clone();
            }
        }
        let show = |field: &str| event[field].as_str().unwrap_or_default();
        let title = show("title");
        let mut body = format!("{title}\n{} to {}", show("start"), show("end"));
        for (separator, field) in [("\n", "location"), ("\n\n", "description")] {
            let value = show(field);
            if !value.is_empty() {
                body.push_str(separator);
                body.push_str(value);
            }
        }
        let prefix = if method == "CANCEL" {
            "Cancelled"
        } else {
            "Invitation"
        };
        let draft = self.create_invitation_draft(&db, &account,
            json!({"to":[first["email"]],"cc":attendees.iter().skip(1).map(|person| &person["email"]).collect::<Vec<_>>(),
                "subject":format!("{prefix}: {title}"),"body":body}), invitation,
            json!({"eventId":event["id"],"revision":expected}))?;
        self.put_record(
            &db,
            "calendarOperation",
            &key,
            &json!({"id":key,"accountId":account["id"],"eventId":event["id"],"revision":expected,
            "kind":method,"draftId":draft["id"],"state":"complete"}),
        )?;
        event["uid"] = uid;
        event["sequence"] = sequence.into();
        event["organizer"] = account["email"].clone();
        self.put_record(&db, "calendarEvent", id, &event)?;
        db.commit()?;
        Ok(draft)
    }

    pub fn prepare_invitation_reply(&self, id: &str, input: &Value) -> Result<Value> {
        let mut writer = self.open_writer()?;
        let db = writer.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let source = self.invitation_source(&db, id)?;
        if input["fingerprint"] != source.fingerprint {
            return Err(conflict("Source email changed. Reopen it before responding.").into());
        }
        let invitation = source.invitation()?;
        if invitation["method"] != "REQUEST" {
            return Err(conflict("Only an invitation request can receive an RSVP draft.").into());
        }
        let mut matches = self.matching_invitation_events(&db, &source, invitation)?;
        if matches.len() > 1 {
            return Err(conflict(
                "More than one event matches this invitation. Review the calendar.",
            )
            .into());
        }
        let current = matches.pop();
        let sequence = invitation["sequence"]
            .as_u64()
            .context("Invalid invitation sequence")?;
        if current.as_ref().is_some_and(|event| {
            event["cancelled"] == true || event["sequence"].as_u64().unwrap_or(0) > sequence
        }) {
            return Err(conflict("A newer invitation or cancellation is already saved.").into());
        }
        let answer = &input["response"];
        let response = local_response(answer)?;
        let key = digest(json!([
            "reply",
            source.account["id"],
            invitation["uid"],
            sequence,
            source.fingerprint,
            answer
        ]));
        if let Some(operation) =
            get(&self.cipher, &db, "calendarOperation", &key)?.filter(|operation| {
                operation["draftId"]
                    .as_str()
                    .is_some_and(|id| !id.is_empty())
            })
        {
            if current
                .as_ref()
                .is_none_or(|event| event["myResponse"] != response)
            {
                return Err(conflict(
                    "A later response is already saved. Review the current event and drafts.",
                )
                .into());
            }
            return self.prepared_draft(&db, &operation);
        }
        if current.is_some() && input["reviewToken"] != source.review_token(current.as_ref()) {
            return Err(conflict("Review the unverified sender, current event and proposed changes before confirming.").into());
        }
        let show = |key: &str| invitation[key].as_str().unwrap_or_default();
        let instant = |value: &str| -> Result<chrono::DateTime<chrono::Utc>> {
            if invitation["allDay"] == true {
                Ok(chrono::NaiveDate::parse_from_str(value, "%Y-%m-%d")?
                    .and_hms_opt(0, 0, 0)
                    .unwrap()
                    .and_utc())
            } else {
                Ok(chrono::DateTime::parse_from_rfc3339(value)?.to_utc())
            }
        };
        if instant(show("end"))? - instant(show("start"))? > chrono::TimeDelta::days(14) {
            return Err(conflict("This invitation exceeds the local 14-day event limit.").into());
        }
        let event_id = current
            .as_ref()
            .and_then(|event| event["id"].as_str())
            .map(str::to_owned)
            .unwrap_or_else(|| {
                format!(
                    "invite:{}",
                    digest(json!([
                        source.account["id"],
                        invitation["uid"],
                        show("organizer").to_lowercase()
                    ]))
                )
            });
        let revision = current
            .as_ref()
            .and_then(|event| event["revision"].as_u64())
            .unwrap_or(0)
            .checked_add(1)
            .context("Invalid event revision")?;
        let attendees = invitation["attendees"]
            .as_array()
            .context("Missing attendees")?;
        let own = attendees
            .iter()
            .find(|person| equal_address(&person["email"], &source.account["email"]))
            .context("Missing attendee")?;
        let mut reply = invitation.clone();
        reply["method"] = "REPLY".into();
        reply["attendees"] = json!([{"email":own["email"],"response":answer}]);
        let verb = answer.as_str().context("Missing response")?;
        let mut content = json!({"to":[invitation["organizer"]],"cc":[],"subject":format!("{verb}: {}",show("title")),
            "body":format!("{}: {verb}\n{}\n{} to {}", source.account["email"].as_str().unwrap_or_default(),show("title"),show("start"),show("end"))});
        if let Some(message_id) = source
            .mail
            .get("messageId")
            .filter(|value| !value.is_null())
        {
            content["inReplyTo"] = message_id.clone();
            content["references"] = json!([message_id]);
        }
        if let Some(thread) = source.mail.get("threadId").filter(|value| !value.is_null()) {
            content["threadId"] = thread.clone();
        }
        let draft = self.create_invitation_draft(&db, &source.account, content, reply,
            json!({"eventId":event_id,"revision":revision,"sourceMailId":source.mail["id"],"sourceFingerprint":source.fingerprint}))?;
        let mut people = Vec::new();
        for person in attendees {
            let value = if equal_address(&person["email"], &own["email"]) {
                response
            } else {
                local_response(&person["response"])?
            };
            people.push(json!({"email":person["email"],"response":value}));
        }
        let mut event = json!({"id":event_id,"source":"local","accountId":source.account["id"],"sourceMailId":source.mail["id"],"uid":invitation["uid"],
            "sequence":sequence,"organizer":invitation["organizer"],"title":invitation["title"],"start":invitation["start"],"end":invitation["end"],
            "allDay":invitation["allDay"],"attendees":people,"myResponse":response,"revision":revision,"updatedAt":now_millis()?});
        for (field, target) in [
            ("location", "location"),
            ("notes", "description"),
            ("meetLink", "meetLink"),
        ] {
            if let Some(value) = invitation.get(field) {
                event[target] = value.clone();
            }
        }
        self.put_record(&db, "calendarEvent", &event_id, &event)?;
        self.put_record(&db, "calendarOperation", &key, &json!({"id":key,"accountId":source.account["id"],"eventId":event_id,"revision":revision,
            "kind":"REPLY","draftId":draft["id"],"state":"complete"}))?;
        db.commit()?;
        Ok(draft)
    }

    fn invitation_source(&self, db: &Connection, id: &str) -> Result<Source> {
        let missing = || {
            Rejected(
                StatusCode::NOT_FOUND,
                "Receiving account or source email unavailable.",
            )
        };
        let mail = get(&self.cipher, db, "mail", id)?
            .filter(|mail| mail["direction"] != "sent")
            .ok_or_else(missing)?;
        let account =
            get(&self.cipher, db, "account", &string(&mail["accountId"])?)?.ok_or_else(missing)?;
        let fingerprint = digest(json!([
            mail["id"],
            mail["accountId"],
            mail["remoteId"],
            mail["messageId"],
            mail["address"],
            mail["invitation"]
        ]));
        Ok(Source {
            mail,
            account,
            fingerprint,
        })
    }

    fn matching_invitation_events(
        &self,
        db: &Connection,
        source: &Source,
        invitation: &Value,
    ) -> Result<Vec<Value>> {
        Ok(all(&self.cipher, db, "calendarEvent")?
            .into_iter()
            .filter(|event| {
                event.get("workSession").is_none()
                    && event["accountId"] == source.account["id"]
                    && event["uid"] == invitation["uid"]
                    && equal_address(&event["organizer"], &invitation["organizer"])
            })
            .collect())
    }

    fn invitation_remote(
        &self,
        db: &Connection,
        source: &Source,
        invitation: &Value,
    ) -> Result<Option<Value>> {
        let mut remote = std::collections::HashMap::new();
        for window in all(&self.cipher, db, "googleCalendarWindow")? {
            if window["accountId"] != source.account["id"] || window["stale"] == true {
                continue;
            }
            for event in window["events"].as_array().into_iter().flatten() {
                if event["uid"] == invitation["uid"]
                    && equal_address(&event["organizer"], &invitation["organizer"])
                    && event["sequence"].as_i64().unwrap_or(0)
                        == invitation["sequence"].as_i64().unwrap_or(0)
                    && event["attendees"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .any(|person| {
                            person["self"] == true
                                && equal_address(&person["email"], &source.account["email"])
                        })
                {
                    remote.insert(string(&event["id"])?, event.clone());
                }
            }
        }
        Ok((remote.len() == 1).then(|| remote.into_values().next().unwrap()))
    }

    pub(super) fn invitation_remote_source(
        &self,
        db: &Connection,
        id: &str,
        fingerprint: &str,
    ) -> Result<(Value, Value)> {
        let source = self.invitation_source(db, id)?;
        if source.fingerprint != fingerprint {
            return Err(conflict("Source email changed. Reopen it before responding.").into());
        }
        let invitation = source.invitation()?;
        if invitation["method"] != "REQUEST" {
            return Err(conflict("Only invitation requests accept RSVP.").into());
        }
        let remote = self
            .invitation_remote(db, &source, invitation)?
            .ok_or_else(|| {
                conflict("No unique Google event matches. Prepare a local reply draft instead.")
            })?;
        Ok((source.account, remote))
    }

    pub fn review_invitation(&self, id: &str) -> Result<Value> {
        let mut reader = self.reader()?;
        let db = reader.db.transaction()?;
        let source = self.invitation_source(&db, id)?;
        let eligible = source.invitation();
        let mut result = json!({"fingerprint":source.fingerprint,"eligible":eligible.is_ok()});
        if let Some(invitation) = source.mail.get("invitation") {
            result["invitation"] = invitation.clone();
        }
        if let Ok(invitation) = eligible {
            let matches = self.matching_invitation_events(&db, &source, invitation)?;
            if matches.len() > 1 {
                return Err(conflict("More than one event matches. Review the calendar.").into());
            }
            let mut review =
                json!({"token":source.review_token(matches.first()),"proposed":invitation});
            if let Some(current) = matches.first() {
                review["current"] = current.clone();
            }
            result["review"] = review;
            let id = string(&source.account["id"])?;
            if get(&self.cipher, &db, "googleCalendar", &id)?
                .is_some_and(|value| value["access"] == true)
                && let Some(remote) = self.invitation_remote(&db, &source, invitation)?
            {
                result["google"] = remote;
            }
        }
        Ok(result)
    }

    pub fn apply_invitation(&self, id: &str, input: &Value) -> Result<Value> {
        let mut writer = self.open_writer()?;
        let db = writer.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let source = self.invitation_source(&db, id)?;
        if input["fingerprint"] != source.fingerprint {
            return Err(conflict("Source email changed. Reopen it before responding.").into());
        }
        let invitation = source.invitation()?;
        let method = invitation["method"].as_str().unwrap_or_default();
        if method == "REQUEST" {
            return Err(conflict("Choose an RSVP instead.").into());
        }
        let mut matches = self.matching_invitation_events(&db, &source, invitation)?;
        if matches.len() != 1 {
            return Err(conflict("No unique local event matches this message.").into());
        }
        let event = matches.pop().unwrap();
        if input["reviewToken"] != source.review_token(Some(&event)) {
            return Err(conflict("Review the unverified sender, current event and proposed changes before confirming.").into());
        }
        let sequence = invitation["sequence"]
            .as_u64()
            .context("Invalid invitation sequence")?;
        if event["sequence"].as_u64().unwrap_or(0) > sequence
            || method == "REPLY" && event["sequence"].as_u64() != Some(sequence)
        {
            return Err(conflict("This message does not match the current event sequence.").into());
        }
        let key = digest(json!(["apply", source.account["id"], source.fingerprint]));
        if get(&self.cipher, &db, "calendarOperation", &key)?.is_some() {
            return Ok(event);
        }
        let mut next = event.clone();
        match method {
            "CANCEL" => {
                next["cancelled"] = true.into();
                next["sequence"] = sequence.into();
            }
            "REPLY" => {
                let attendee = &invitation["attendees"][0];
                let response = local_response(&attendee["response"])?;
                let mut found = false;
                for person in next["attendees"].as_array_mut().into_iter().flatten() {
                    if equal_address(&person["email"], &attendee["email"]) {
                        person["response"] = response.into();
                        found = true;
                    }
                }
                if !found {
                    return Err(conflict("The sender is not an attendee of this event.").into());
                }
            }
            _ => {
                return Err(conflict(
                    "This calendar message is unsupported. No response was prepared.",
                )
                .into());
            }
        }
        let revision = event["revision"]
            .as_u64()
            .and_then(|value| value.checked_add(1))
            .context("Invalid event revision")?;
        let event_id = string(&event["id"])?;
        let mut saved = next.clone();
        saved["revision"] = revision.into();
        saved["updatedAt"] = now_millis()?.into();
        self.put_record(&db, "calendarEvent", &event_id, &saved)?;
        self.put_record(&db, "calendarOperation", &key, &json!({
            "id":key,"accountId":source.account["id"],"eventId":event["id"],"revision":event["revision"],
            "kind":"apply","state":"complete"
        }))?;
        db.commit()?;
        Ok(next)
    }
}
