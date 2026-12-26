use std::{collections::VecDeque, io::Write, sync::Mutex};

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

    /// Writes each batch of new mail to the tray's private pipe, one line per
    /// batch, so the tray can announce mail while no window is open.
    pub async fn announce(&self, mut output: impl Write) {
        let mut receiver = self.live.subscribe();
        loop {
            match receiver.recv().await {
                Ok(("new-mail", mail)) => {
                    let line = format!("NEW_MAIL {}\n", wire_json::encode(&mail));
                    let written = output.write_all(line.as_bytes());
                    if written.and_then(|()| output.flush()).is_err() {
                        break;
                    }
                }
                Ok(_) | Err(RecvError::Lagged(_)) => {}
                Err(RecvError::Closed) => break,
            }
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
        let mut kept: Vec<u16> = plain.encode_utf16().take(limit).collect();
        // Half an emoji would make the whole batch unreadable for the tray.
        kept.pop_if(|last| (0xd800..0xdc00).contains(last));
        Value::String(wire_json::from_units(kept.into_iter()))
    };
    json!({"id":mail["id"],"sender":field("sender",120),"subject":field("subject",160),"preview":field("preview",200)})
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn the_tray_pipe_gets_one_line_per_batch_and_no_other_event() {
        #[derive(Clone, Default)]
        struct Pipe(std::sync::Arc<Mutex<Vec<u8>>>);
        impl Write for Pipe {
            fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
                self.0.lock().unwrap().write(bytes)
            }
            fn flush(&mut self) -> std::io::Result<()> {
                Ok(())
            }
        }
        let events = Events::default();
        let pipe = Pipe::default();
        let send = async {
            tokio::task::yield_now().await;
            events.oauth(None);
            events.mail(Vec::new());
            events.mail(vec![json!({"id":"a","subject":"Two\nlines"}), json!({"id":"b"})]);
            tokio::task::yield_now().await;
        };
        tokio::select! {
            biased;
            () = events.announce(pipe.clone()) => unreachable!(),
            () = send => {}
        }
        let text = String::from_utf8(pipe.0.lock().unwrap().clone()).unwrap();
        assert_eq!(text.lines().count(), 1);
        let mail: Value = serde_json::from_str(text.strip_prefix("NEW_MAIL ").unwrap()).unwrap();
        assert_eq!(mail, json!([{"id":"a","subject":"Two\nlines"},{"id":"b"}]));
    }

    #[test]
    fn a_limit_never_cuts_an_emoji_in_half() {
        let cut = notification(&json!({"id":"a","subject":format!("{}👋", "x".repeat(159))}));
        let line = wire_json::encode(&json!([cut, {"id":"b"}]));
        let batch: Vec<Value> = serde_json::from_str(&line).unwrap();
        assert_eq!(batch.len(), 2);
        assert_eq!(batch[0]["subject"], "x".repeat(159));
        let whole = notification(&json!({"id":"a","subject":format!("{}👋", "x".repeat(158))}));
        assert!(whole["subject"].as_str().unwrap().ends_with('👋'));
    }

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
