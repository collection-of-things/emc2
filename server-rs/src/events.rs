use std::{collections::VecDeque, sync::Mutex};

use laravel::{
    container::Inject,
    http::sse::{Event, EventStream},
    stream::stream,
};
use serde_json::{Value, json};
use tokio::sync::broadcast::{self, Sender, error::RecvError};

use crate::{compose_markup::js_whitespace, store::Store, wire_json};

pub struct Events {
    arrivals: Mutex<(u64, VecDeque<Value>)>,
    live: Sender<(&'static str, Value)>,
}

impl Default for Events {
    fn default() -> Self {
        Self {
            arrivals: Mutex::default(),
            live: broadcast::channel(64).0,
        }
    }
}

impl Events {
    pub fn mail(&self, fresh: Vec<Value>) {
        if !fresh.is_empty() {
            let mut arrivals = self.arrivals.lock().unwrap();
            for mail in &fresh {
                arrivals.0 += 1;
                let sequence = arrivals.0;
                arrivals
                    .1
                    .push_back(json!({"sequence":sequence,"mail":mail}));
                if arrivals.1.len() > 1000 {
                    arrivals.1.pop_front();
                }
            }
        }
        self.changed();
        if !fresh.is_empty() {
            let _ = self.live.send(("new-mail", json!(fresh)));
        }
    }

    pub fn changed(&self) {
        let _ = self.live.send(("mail-changed", Value::Null));
    }

    pub fn oauth(&self, error: Option<&str>) {
        let _ = self.live.send(("oauth", json!(error)));
    }

    pub fn prune(&self, store: &Store) -> anyhow::Result<()> {
        self.snapshot(store).map(|_| ())
    }

    pub fn state(&self, store: &Store, status: &mut Value) -> anyhow::Result<()> {
        Self::write_state(&self.snapshot(store)?, status);
        Ok(())
    }

    fn snapshot(&self, store: &Store) -> anyhow::Result<(u64, VecDeque<Value>)> {
        let (sequence, mut history) = self.arrivals.lock().unwrap().clone();
        if !history.is_empty() {
            let ids = history
                .iter()
                .filter_map(|entry| crate::providers::string(&entry["mail"]["id"]).ok())
                .collect::<Vec<_>>();
            let missing = store.missing_mail_ids(ids.iter().map(String::as_str))?;
            let exists = |entry: &Value| {
                crate::providers::string(&entry["mail"]["id"])
                    .is_ok_and(|id| !missing.contains(id.as_str()))
            };
            history.retain(exists);
            self.arrivals.lock().unwrap().1.retain(|entry| {
                entry["sequence"].as_u64().is_some_and(|n| n > sequence) || exists(entry)
            });
        }
        Ok((sequence, history))
    }

    fn write_state(arrivals: &(u64, VecDeque<Value>), status: &mut Value) {
        status["unreadArrivals"] = json!(arrivals.0);
        status["mailArrivals"] = json!(arrivals.1);
    }
}

pub async fn subscribe(
    dispatch: Inject<crate::outbox::Dispatch>,
    settings: Inject<crate::app::Settings>,
) -> EventStream {
    let mut receiver = dispatch.events.live.subscribe();
    let generation = settings.current_token_generation();
    EventStream::new(stream! {
        yield Event::new("ready", "null");
        loop {
            if settings.current_token_generation() != generation {
                break;
            }
            match receiver.recv().await {
                Ok((name, data)) => {
                    if settings.current_token_generation() != generation {
                        break;
                    }
                    yield Event::new(name, wire_json::encode(&data));
                }
                Err(RecvError::Lagged(_)) => {
                    if settings.current_token_generation() != generation {
                        break;
                    }
                    yield Event::new("mail-changed", "null");
                }
                Err(RecvError::Closed) => break,
            }
        }
    })
    .without_end_event()
}

pub fn notification(mail: &Value) -> Value {
    let field = |name: &str, limit| {
        let raw = mail[name].as_str().unwrap_or_default();
        let raw = wire_json::units(raw).take(8192).collect::<Vec<_>>();
        let raw = String::from_utf16_lossy(&raw);
        let mut stripped = String::new();
        let mut remaining = raw.as_str();
        while let Some((text, after)) = remaining.split_once('<') {
            stripped.push_str(text);
            stripped.push(' ');
            if let Some((_, tail)) = after.split_once('>') {
                remaining = tail;
            } else {
                stripped.push('<');
                remaining = after;
                break;
            }
        }
        stripped.push_str(remaining);
        let plain = stripped
            .split(|c: char| {
                js_whitespace(c)
                    || c.is_control()
                    || matches!(c, '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
            })
            .filter(|part| !part.is_empty())
            .collect::<Vec<_>>()
            .join(" ");
        Value::String(wire_json::from_units(plain.encode_utf16().take(limit)))
    };
    json!({"id":mail["id"],"sender":field("sender",120),"subject":field("subject",160),"preview":field("preview",200)})
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn arrivals_publish_bounded_plain_text_and_retain_the_latest_sequences() {
        let events = Events::default();
        let mut receiver = events.live.subscribe();
        let fresh = notification(&json!({
            "id":"fresh", "sender":"Alice", "subject":"<b> Synthetic</b>",
            "preview":format!("line\u{202e}{}","x".repeat(400)), "body":"not for notifications"
        }));
        assert_eq!(
            fresh,
            json!({"id":"fresh","sender":"Alice","subject":"Synthetic","preview":format!("line {}","x".repeat(195))})
        );
        events.mail(vec![fresh.clone(); 1001]);
        assert_eq!(receiver.try_recv().unwrap(), ("mail-changed", Value::Null));
        assert_eq!(
            receiver.try_recv().unwrap(),
            ("new-mail", json!(vec![fresh; 1001]))
        );
        let mut state = json!({});
        Events::write_state(&events.arrivals.lock().unwrap(), &mut state);
        assert_eq!(state["unreadArrivals"], 1001);
        let history = state["mailArrivals"].as_array().unwrap();
        assert_eq!(history.len(), 1000);
        assert_eq!(history[0]["sequence"], 2);
        assert_eq!(history[999]["sequence"], 1001);
    }
}
