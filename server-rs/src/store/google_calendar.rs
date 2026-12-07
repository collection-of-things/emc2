use super::*;
use crate::{
    google_calendar::{OfferBusy, Rsvp, Window},
    providers::{same_account, string},
};

type Problem = calendar::Problem;
fn failure(_: anyhow::Error) -> Problem {
    calendar::conflict(
        "Google Calendar could not be checked. No automatic retry was made. Review the saved operation before trying again.",
    )
}

fn digest(value: Value) -> String {
    hex::encode(Sha256::digest(wire_json::encode(&value)))
}

impl Store {
    pub(super) fn offer_busy_identities_current(
        &self,
        db: &Connection,
        busy: &OfferBusy,
    ) -> Result<bool> {
        for (account, connection) in &busy.identities {
            let id = string(&account["id"])?;
            if !get(&self.cipher, db, "account", &id)?
                .is_some_and(|value| same_account(&value, account))
                || !get(&self.cipher, db, "googleCalendar", &id)?.is_some_and(|value| {
                    value["freeBusyAccess"] == true
                        && value["generation"] == connection["generation"]
                })
            {
                return Ok(false);
            }
        }
        Ok(true)
    }

    pub fn google_rsvp_target(
        &self,
        id: &str,
        input: &Rsvp,
    ) -> std::result::Result<(Value, Value, Value), Problem> {
        let mut reader = self.reader().map_err(failure)?;
        let db = reader.db.transaction().map_err(|e| failure(e.into()))?;
        let (account, event) = if let Some(fingerprint) = &input.fingerprint {
            self.invitation_remote_source(&db, id, fingerprint)
                .map_err(|e| match e.downcast::<crate::workspace_edits::Rejected>() {
                    Ok(problem) => (problem.0, problem.1),
                    Err(error) => failure(error),
                })?
        } else {
            let event = all(&self.cipher, &db, "googleCalendarWindow")
                .map_err(failure)?
                .into_iter()
                .filter(|window| window["accountId"] == id && window["stale"] != true)
                .filter_map(|window| {
                    window["events"]
                        .as_array()?
                        .iter()
                        .find(|event| event["id"] == input.event_id)
                        .cloned()
                })
                .last()
                .ok_or_else(|| calendar::conflict("Sync this account before responding."))?;
            (
                get(&self.cipher, &db, "account", id)
                    .map_err(failure)?
                    .unwrap_or_default(),
                event,
            )
        };
        let unavailable =
            || calendar::conflict("Connect Google Calendar for this Gmail account first.");
        if account["provider"] != "gmail" {
            return Err(unavailable());
        }
        let connection = get(
            &self.cipher,
            &db,
            "googleCalendar",
            &string(&account["id"]).map_err(failure)?,
        )
        .map_err(failure)?
        .filter(|value| value["access"] == true)
        .ok_or_else(unavailable)?;
        Ok((account, connection, event))
    }

    pub fn google_rsvp_operation(
        &self,
        account: &Value,
        connection: &Value,
        event: &Value,
        id: &str,
        input: &Rsvp,
        persist: bool,
    ) -> std::result::Result<(Option<Value>, bool), Problem> {
        let mut writer = self.open_writer().map_err(failure)?;
        let db = writer
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(|e| failure(e.into()))?;
        if !self
            .google_current(&db, account, connection)
            .map_err(failure)?
        {
            return Err(calendar::conflict(
                "Google identity changed. Reconnect the selected account.",
            ));
        }
        if let Some(fingerprint) = &input.fingerprint {
            let same = self
                .invitation_remote_source(&db, id, fingerprint)
                .is_ok_and(|(current, cached)| {
                    same_account(&current, account) && cached["id"] == event["id"]
                });
            if !same {
                return Err(calendar::conflict(
                    "Source email changed. Reopen it before responding.",
                ));
            }
        }
        if event["accountId"] != account["id"]
            || event["source"] != "google"
            || ["calendarId", "remoteId", "uid"]
                .iter()
                .any(|key| event[*key].as_str().is_none_or(str::is_empty))
        {
            return Err(calendar::conflict(
                "No unique cached Google event is available. Prepare a local reply draft instead.",
            ));
        }
        let key = digest(json!(["google-rsvp", account["id"], input.request_id]));
        let mut details = vec![
            event["calendarId"].clone(),
            event["remoteId"].clone(),
            event["uid"].clone(),
            json!(input.answer),
        ];
        if let Some(fingerprint) = &input.fingerprint {
            details.extend([json!(id), json!(fingerprint)]);
        }
        let details = wire_json::literal(&wire_json::encode(&json!(details)));
        let saved = get(&self.cipher, &db, "calendarOperation", &key).map_err(failure)?;
        if let Some(saved) = saved {
            if saved["input"] != details {
                return Err(calendar::conflict(
                    "This RSVP request was used for different details.",
                ));
            }
            return Ok((Some(saved), false));
        }
        if all(&self.cipher, &db, "calendarOperation")
            .map_err(failure)?
            .iter()
            .any(|op| {
                op["accountId"] == account["id"]
                    && op["eventId"] == event["id"]
                    && op["state"] == "unknown"
            })
        {
            return Err(calendar::conflict(
                "The previous response has an unknown outcome. Reconcile it before another response.",
            ));
        }
        if !persist {
            return Ok((None, false));
        }
        let mut operation = json!({"id":key,"accountId":account["id"],"eventId":event["id"],"revision":event["revision"],
            "kind":"google-rsvp","state":"unknown","remoteId":event["remoteId"],"input":details,
            "requestId":input.request_id,"response":input.answer});
        if let Some(fingerprint) = &input.fingerprint {
            operation["sourceMailId"] = id.into();
            operation["sourceFingerprint"] = fingerprint.as_str().into();
        }
        self.put_record(&db, "calendarOperation", &key, &operation)
            .map_err(failure)?;
        db.commit().map_err(|e| failure(e.into()))?;
        Ok((Some(operation), true))
    }

    pub fn google_insert_account(&self, id: &str) -> std::result::Result<(Value, Value), Problem> {
        let mut reader = self.reader().map_err(failure)?;
        let db = reader.db.transaction().map_err(|e| failure(e.into()))?;
        let event = get(&self.cipher, &db, "calendarEvent", id)
            .map_err(failure)?
            .unwrap_or_default();
        if event.get("workSession").is_some() {
            return Err(calendar::conflict(
                "Work sessions stay local and cannot notify Google.",
            ));
        }
        let id = event["accountId"]
            .as_str()
            .filter(|id| !id.is_empty())
            .ok_or_else(|| {
                calendar::conflict("Choose a connected Gmail account on this event first.")
            })?;
        let unavailable =
            || calendar::conflict("Connect Google Calendar for this Gmail account first.");
        let account = get(&self.cipher, &db, "account", id)
            .map_err(failure)?
            .filter(|value| value["provider"] == "gmail")
            .ok_or_else(unavailable)?;
        let connection = get(&self.cipher, &db, "googleCalendar", id)
            .map_err(failure)?
            .filter(|value| value["access"] == true)
            .ok_or_else(unavailable)?;
        Ok((account, connection))
    }

    fn google_current(&self, db: &Connection, account: &Value, connection: &Value) -> Result<bool> {
        let id = string(&account["id"])?;
        Ok(get(&self.cipher, db, "account", &id)?
            .is_some_and(|value| same_account(&value, account))
            && get(&self.cipher, db, "googleCalendar", &id)?.is_some_and(|value| {
                value["access"] == true && value["generation"] == connection["generation"]
            }))
    }

    pub fn google_connection_current(&self, account: &Value, connection: &Value) -> Result<bool> {
        let mut reader = self.reader()?;
        let db = reader.db.transaction()?;
        self.google_current(&db, account, connection)
    }

    pub fn begin_google_insert(
        &self,
        account: &Value,
        connection: &Value,
        event_id: &str,
        expected: u64,
        reconcile: bool,
    ) -> std::result::Result<(Value, Option<Value>), Problem> {
        use laravel::http::StatusCode;
        let mut writer = self.open_writer().map_err(failure)?;
        let db = writer
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(|e| failure(e.into()))?;
        let changed =
            || calendar::conflict("Event or selected account changed. Refresh before sending.");
        if !self
            .google_current(&db, account, connection)
            .map_err(failure)?
        {
            return Err(changed());
        }
        let event = get(&self.cipher, &db, "calendarEvent", event_id)
            .map_err(failure)?
            .filter(|event| {
                event["accountId"] == account["id"]
                    && event["source"] == "local"
                    && event["cancelled"] != true
                    && event.get("workSession").is_none()
                    && drafts::revision(&event["revision"]) == Some(expected)
            })
            .ok_or_else(changed)?;
        let own = account["email"].as_str().unwrap_or_default();
        if event["organizer"]
            .as_str()
            .is_some_and(|email| !email.is_empty() && !email.eq_ignore_ascii_case(own))
        {
            return Err(calendar::conflict(
                "Only the organizer can create this Google meeting.",
            ));
        }
        let id = digest(json!(["google-insert", account["id"], event_id]));
        let remote = format!("emc2{}", digest(json!([account["id"], event_id])));
        let saved = if let Some(saved) =
            get(&self.cipher, &db, "calendarOperation", &id).map_err(failure)?
        {
            Some(saved)
        } else {
            all(&self.cipher, &db, "calendarOperation")
                .map_err(failure)?
                .into_iter()
                .find(|op| op["kind"] == "google-insert" && op["eventId"] == event_id)
        };
        if saved.as_ref().is_some_and(|op| {
            op["id"] != id
                || op["accountId"] != account["id"]
                || op["eventId"] != event_id
                || op["kind"] != "google-insert"
        }) {
            return Err(calendar::conflict(
                "The submitted operation belongs to another account.",
            ));
        }
        let people: Vec<_> = event["attendees"]
            .as_array()
            .into_iter()
            .flatten()
            .map(|person| &person["email"])
            .collect();
        let input = wire_json::literal(&wire_json::encode(&json!([
            event["title"],
            event["start"],
            event["end"],
            event["allDay"],
            event["location"],
            event["description"],
            people
        ])));
        if reconcile {
            let saved = saved
                .filter(|op| op["remoteId"].is_string() && op["input"].is_string())
                .ok_or_else(|| calendar::conflict("No submitted operation to reconcile."))?;
            let lookup = (saved["state"] != "complete").then_some(Value::Null);
            return Ok((saved, lookup));
        }
        if let Some(saved) = saved {
            if saved["input"] != input {
                return Err(calendar::conflict(
                    "A different version was already submitted. Review the Google event before making changes.",
                ));
            }
            return Ok((saved, None));
        }
        let attendees: Vec<_> = people
            .into_iter()
            .filter(|email| {
                email
                    .as_str()
                    .is_some_and(|email| !email.eq_ignore_ascii_case(own))
            })
            .map(|email| json!({"email":email}))
            .collect();
        if attendees.is_empty() {
            return Err((
                StatusCode::BAD_REQUEST,
                "Add an attendee before notifying people.",
            ));
        }
        let operation = json!({"id":id,"accountId":account["id"],"eventId":event_id,"revision":expected,"kind":"google-insert",
            "state":"unknown","remoteId":remote,"input":input});
        let date = if event["allDay"] == true {
            "date"
        } else {
            "dateTime"
        };
        let mut payload = json!({"id":remote,"summary":event["title"],"start":{(date):event["start"]},"end":{(date):event["end"]},
            "attendees":attendees,"conferenceData":{"createRequest":{"requestId":digest(json!(["conference",account["id"],event_id])),
                "conferenceSolutionKey":{"type":"hangoutsMeet"}}},"extendedProperties":{"private":{"emc2Operation":id}}});
        for field in ["description", "location"] {
            if let Some(value) = event.get(field) {
                payload[field] = value.clone();
            }
        }
        self.put_record(&db, "calendarOperation", &id, &operation)
            .map_err(failure)?;
        db.commit().map_err(|e| failure(e.into()))?;
        Ok((operation, Some(payload)))
    }

    pub fn complete_google_operation(
        &self,
        account: &Value,
        connection: &Value,
        operation: &Value,
        event: Value,
    ) -> Result<Value> {
        let id = string(&operation["id"])?;
        let mut writer = self.open_writer()?;
        let db = writer.transaction_with_behavior(TransactionBehavior::Immediate)?;
        if !self.google_current(&db, account, connection)?
            || get(&self.cipher, &db, "calendarOperation", &id)?.as_ref() != Some(operation)
        {
            return Ok(operation.clone());
        }
        let mut completed = operation.clone();
        completed["state"] = "complete".into();
        completed["result"] = event.clone();
        self.put_record(&db, "calendarOperation", &id, &completed)?;
        let account_id = string(&account["id"])?;
        let all_day = event["allDay"] == true;
        let start = calendar::timestamp(&event["start"], all_day).context("Invalid event date")?;
        let end = calendar::timestamp(&event["end"], all_day).context("Invalid event date")?;
        for mut window in all(&self.cipher, &db, "googleCalendarWindow")?
            .into_iter()
            .filter(|item| item["accountId"] == account["id"])
        {
            let (from, to) = (string(&window["from"])?, string(&window["to"])?);
            let include = calendar::instant(&from)
                .is_some_and(|from| end > from.timestamp_millis())
                && calendar::instant(&to).is_some_and(|to| start < to.timestamp_millis());
            let events = window["events"]
                .as_array_mut()
                .context("Invalid cached events")?;
            events.retain(|item| item["id"] != event["id"]);
            if include {
                events.push(event.clone());
            }
            self.put_record(
                &db,
                "googleCalendarWindow",
                &calendar::window_key(&account_id, &from, &to),
                &window,
            )?;
        }
        db.commit()?;
        Ok(completed)
    }

    pub fn calendar_connection(&self, id: &str) -> Result<(Option<Value>, Option<Value>)> {
        let mut reader = self.reader()?;
        let db = reader.db.transaction()?;
        Ok((
            get(&self.cipher, &db, "account", id)?,
            get(&self.cipher, &db, "googleCalendar", id)?,
        ))
    }

    pub fn save_calendar_window(
        &self,
        account: &Value,
        connection: &Value,
        range: &calendar::Range,
        result: std::result::Result<Window, &'static str>,
    ) -> Result<bool> {
        let id = string(&account["id"])?;
        let mut writer = self.open_writer()?;
        let db = writer.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let current = get(&self.cipher, &db, "account", &id)?;
        let Some(mut saved) = get(&self.cipher, &db, "googleCalendar", &id)?
            .filter(|saved| saved["generation"] == connection["generation"])
        else {
            return Ok(false);
        };
        if !current.is_some_and(|current| same_account(&current, account)) {
            return Ok(false);
        }
        let key = calendar::window_id(&id, range);
        let ok = match result {
            Ok(window) => {
                self.put_record(
                    &db,
                    "googleCalendarWindow",
                    &key,
                    &json!({"accountId":account["id"],"from":range.from,
                    "to":range.to,"events":window.events,"syncedAt":now_millis()?,"stale":false}),
                )?;
                saved["calendars"] = window.calendars.into();
                saved["selectedIds"] = window.selected.into();
                saved
                    .as_object_mut()
                    .context("Invalid calendar connection")?
                    .shift_remove("error");
                let mut windows: Vec<_> = all(&self.cipher, &db, "googleCalendarWindow")?
                    .into_iter()
                    .filter(|window| window["accountId"] == account["id"])
                    .collect();
                windows.sort_by_key(|window| {
                    std::cmp::Reverse(window["syncedAt"].as_u64().unwrap_or(0))
                });
                for window in windows.into_iter().skip(6) {
                    remove_record(
                        &db,
                        "googleCalendarWindow",
                        &calendar::window_key(
                            &id,
                            &string(&window["from"])?,
                            &string(&window["to"])?,
                        ),
                    )?;
                }
                true
            }
            Err(reason) => {
                if reason == "needs-consent" {
                    saved["access"] = false.into();
                }
                saved["error"] = reason.into();
                if let Some(mut window) = get(&self.cipher, &db, "googleCalendarWindow", &key)? {
                    window["stale"] = true.into();
                    window["error"] = reason.into();
                    self.put_record(&db, "googleCalendarWindow", &key, &window)?;
                }
                false
            }
        };
        self.put_record(&db, "googleCalendar", &id, &saved)?;
        db.commit()?;
        Ok(ok)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn calendar_refresh_cannot_restore_an_invalidated_selection() {
        let directory = tempfile::tempdir().unwrap();
        let account = json!({"id":"synthetic","email":"reader@example.test","provider":"gmail","credentials":{}});
        let store = Store::synthetic_provider_store(directory.path(), &account);
        let original = json!({"accountId":"synthetic","access":true,"generation":"initial","calendars":[{"id":"main"}]});
        let writer = store.open_writer().unwrap();
        store
            .put_record(&writer, "googleCalendar", "synthetic", &original)
            .unwrap();
        let range =
            calendar::calendar_range(Some("2025-07-01T00:00:00Z"), Some("2025-07-31T00:00:00Z"))
                .unwrap();
        let window = || Window {
            calendars: vec![json!({"id":"main","name":"Calendar","selected":true})],
            selected: vec![json!("main")],
            events: Vec::new(),
        };
        assert!(
            store
                .save_calendar_window(&account, &original, &range, Ok(window()))
                .unwrap()
        );
        assert!(
            store
                .select_calendars("synthetic", Vec::new())
                .unwrap()
                .is_ok()
        );
        assert!(
            !store
                .save_calendar_window(&account, &original, &range, Ok(window()))
                .unwrap()
        );
        assert!(
            !store
                .save_calendar_window(&account, &original, &range, Err("needs-consent"))
                .unwrap()
        );
        let (_, connection) = store.calendar_connection("synthetic").unwrap();
        assert_eq!(connection.unwrap()["access"], true);
        let (_, view) = store.calendar_events(&range).unwrap().unwrap();
        assert_eq!(view["google"][0]["syncedAt"], 0);
        assert_eq!(view["google"][0]["selectedIds"], json!([]));
    }
}
