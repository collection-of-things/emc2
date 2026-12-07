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
            {
                let mut remote = std::collections::HashMap::new();
                for window in all(&self.cipher, &db, "googleCalendarWindow")? {
                    if window["accountId"] != source.account["id"] || window["stale"] == true {
                        continue;
                    }
                    for event in window["events"].as_array().into_iter().flatten() {
                        if event["uid"] == invitation["uid"]
                            && equal_address(&event["organizer"], &invitation["organizer"])
                            && event["sequence"].as_u64().unwrap_or(0)
                                == invitation["sequence"].as_u64().unwrap_or(0)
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
                if remote.len() == 1 {
                    result["google"] = remote.into_values().next().unwrap();
                }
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
                let response = match attendee["response"].as_str() {
                    Some("ACCEPTED") => "accepted",
                    Some("TENTATIVE") => "tentative",
                    Some("DECLINED") => "declined",
                    Some("NEEDS-ACTION") => "needsAction",
                    _ => {
                        return Err(conflict(
                            "This calendar message is unsupported. No response was prepared.",
                        )
                        .into());
                    }
                };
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
