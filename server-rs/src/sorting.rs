use std::{
    sync::{Arc, OnceLock},
    time::Duration,
};

use anyhow::{Context, Result, ensure};
use reqwest::{Client, Url};
use serde_json::{Value, json};
use zeroize::Zeroizing;

use crate::{app::Settings, store::Store, wire_json};

pub async fn sort_fresh(
    store: Arc<Store>,
    settings: &Settings,
    account: &Value,
    ids: Vec<String>,
) -> Result<()> {
    if ids.is_empty() {
        return Ok(());
    }
    let read = store.clone();
    let config = tokio::task::spawn_blocking(move || read.provider_config()).await??;
    let Some(model) = settings.decision_model(&config)? else {
        return Ok(());
    };
    let mut ids = ids.into_iter();
    let mut workers = tokio::task::JoinSet::new();
    let model = Arc::new(model);
    let account = Arc::new(account.clone());
    let mut failure = None;
    loop {
        while failure.is_none() && workers.len() < 6 {
            let Some(id) = ids.next() else { break };
            let store = store.clone();
            let model = model.clone();
            let account = account.clone();
            workers.spawn(async move {
                let read = store.clone();
                let selected = account.clone();
                let (id, mail) = tokio::task::spawn_blocking(move || {
                    read.decision_mail(&selected, &id).map(|mail| (id, mail))
                })
                .await??;
                if let Some(mail) = mail {
                    let decision = model.classify(&mail).await?;
                    tokio::task::spawn_blocking(move || {
                        store.save_decision(&account, &id, &mail, &decision)
                    })
                    .await??;
                }
                anyhow::Ok(())
            });
        }
        let Some(result) = workers.join_next().await else {
            break;
        };
        if let Err(error) = result
            .map_err(anyhow::Error::from)
            .and_then(|result| result)
        {
            failure.get_or_insert(error);
        }
    }
    failure.map_or(Ok(()), Err)
}

pub struct Model {
    endpoint: Url,
    model: String,
    key: Zeroizing<String>,
}

impl Model {
    pub fn new(key: &str, endpoint: &str, model: &str) -> Result<Self> {
        let endpoint = Url::parse(endpoint)?;
        let loopback = matches!(
            endpoint.host_str(),
            Some("localhost" | "127.0.0.1" | "[::1]")
        );
        ensure!(
            (endpoint.scheme() == "https" || (loopback && endpoint.scheme() == "http"))
                && endpoint.host().is_some()
                && endpoint.username().is_empty()
                && endpoint.password().is_none()
                && endpoint.fragment().is_none(),
            "Decision model endpoint requires HTTPS, except on loopback"
        );
        Ok(Self {
            endpoint,
            model: model.to_owned(),
            key: Zeroizing::new(key.to_owned()),
        })
    }

    pub async fn classify(&self, mail: &Value) -> Result<Value> {
        static CLIENT: OnceLock<Option<Client>> = OnceLock::new();
        let client = CLIENT
            .get_or_init(|| {
                Client::builder()
                    .no_proxy()
                    .redirect(reqwest::redirect::Policy::none())
                    .retry(reqwest::retry::never())
                    .timeout(Duration::from_secs(20))
                    .build()
                    .ok()
            })
            .as_ref()
            .context("Decision model transport unavailable")?;
        let field = |key| mail[key].as_str().unwrap_or_default();
        let subject = wire_json::from_units(wire_json::units(field("subject")).take(300));
        let state = format!(
            "From: {}\nSubject: {subject}\n\n{}",
            field("address"),
            field("preview")
        );
        let request = json!({
            "model": self.model, "state": state,
            "questions": {
                "category": {"type":"choice","instructions":"Does this email want something from me, or is it automated mail I can scan later?",
                    "criteria":{"important":"Human correspondence, or mail asking me for a decision, a reply or an action",
                                "other":"Automated mail: notifications, newsletters, promotions, receipts or confirmations"}},
                "relevance": {"type":"score","instructions":"How much does this email deserve my attention today?",
                    "criteria":["Bulk or promotional mail with nothing for me to do","A routine update or notification I should be aware of","Mail needing my attention, a decision or a reply soon"]},
                "reason": {"type":"choice","instructions":"What is this email, in the shortest useful phrase?",
                    "criteria":{"Needs a reply":"Someone is waiting on an answer from me","Action needed":"I have to do something: pay, confirm, review or sign",
                        "Security alert":"A sign-in, password, code or account warning","Receipt":"A payment, order, invoice or subscription receipt",
                        "Scheduling":"A meeting, invitation or calendar change","Newsletter":"A digest, newsletter or product announcement",
                        "Notification":"An automated status or activity update","Promotion":"A sale, discount or marketing offer"}}
            }
        });
        let mut response = client
            .post(self.endpoint.clone())
            .bearer_auth(self.key.as_str())
            .header("content-type", "application/json")
            .body(wire_json::encode(&request))
            .send()
            .await?;
        ensure!(
            response.status().is_success(),
            "Decision model declined the request"
        );
        const LIMIT: usize = 128 * 1024;
        let mut bytes = Vec::new();
        while let Some(chunk) = response.chunk().await? {
            ensure!(
                chunk.len() <= LIMIT - bytes.len(),
                "Decision model response exceeds its limit"
            );
            bytes.extend_from_slice(&chunk);
        }
        let result = wire_json::decode(&bytes)?;
        let answers = &result["answers"];
        ensure!(
            result["model"].is_string()
                && answers["category"]["type"] == "choice"
                && answers["reason"]["type"] == "choice"
                && answers["relevance"]["type"] == "score",
            "Invalid decision model response"
        );
        let category = answers["category"]["choice"]
            .as_str()
            .filter(|value| matches!(*value, "important" | "other"))
            .context("Invalid category")?;
        let score = answers["relevance"]["score"]
            .as_f64()
            .context("Invalid relevance")?;
        let reason = answers["reason"]["choice"]
            .as_str()
            .context("Invalid reason")?;
        let reason = if request["questions"]["reason"]["criteria"]
            .get(reason)
            .is_some()
        {
            reason
        } else {
            "Potential correspondence"
        };
        Ok(
            json!({"category":category,"relevance":((score + 0.5).floor() + 1.0).clamp(1.0,3.0) as u8,"reason":reason}),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::{
        io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader},
        net::TcpListener,
    };

    #[tokio::test]
    async fn decision_model_sends_only_summary_fields_and_maps_the_answer() {
        let listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
        let endpoint = format!("http://{}/decision", listener.local_addr().unwrap());
        let server = tokio::spawn(async move {
            let (socket, _) = listener.accept().await.unwrap();
            let mut socket = BufReader::new(socket);
            let mut line = String::new();
            socket.read_line(&mut line).await.unwrap();
            assert_eq!(line.trim_end(), "POST /decision HTTP/1.1");
            let mut size = None;
            let mut authorized = false;
            loop {
                line.clear();
                assert_ne!(socket.read_line(&mut line).await.unwrap(), 0);
                if line == "\r\n" {
                    break;
                }
                let header = line.trim_end().to_ascii_lowercase();
                authorized |= header == "authorization: bearer synthetic";
                if let Some(length) = header.strip_prefix("content-length: ") {
                    size = Some(length.parse().unwrap());
                }
            }
            assert!(authorized);
            let mut body = vec![0; size.unwrap()];
            socket.read_exact(&mut body).await.unwrap();
            let request = wire_json::decode(&body).unwrap();
            assert_eq!(request["model"], "synthetic-model");
            assert_eq!(
                request["state"],
                "From: sender@example.test\nSubject: Subject\n\nPreview"
            );
            assert_eq!(request["questions"]["relevance"]["type"], "score");
            let body = json!({"model":"synthetic-model","answers":{
                "category":{"type":"choice","choice":"important"},
                "relevance":{"type":"score","score":1.5},
                "reason":{"type":"choice","choice":"Scheduling"}
            }})
            .to_string();
            socket
                .get_mut()
                .write_all(
                    format!(
                        "HTTP/1.1 200 OK\r\nConnection: close\r\nContent-Length: {}\r\n\r\n{body}",
                        body.len()
                    )
                    .as_bytes(),
                )
                .await
                .unwrap();
        });
        let model = Model::new("synthetic", &endpoint, "synthetic-model").unwrap();
        let decision = model.classify(&json!({
            "address":"sender@example.test", "subject":"Subject", "preview":"Preview", "body":"Not shared"
        })).await.unwrap();
        assert_eq!(
            decision,
            json!({"category":"important","relevance":3,"reason":"Scheduling"})
        );
        server.await.unwrap();
    }
}
