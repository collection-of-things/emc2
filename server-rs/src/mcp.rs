use laravel::{
    container::Inject,
    http::{IntoResponse, Method, Request, Response, StatusCode},
    routing::Router,
};
use serde_json::{Value, json};
use subtle::ConstantTimeEq;

pub(crate) mod mail;
pub(crate) mod privacy;
pub(crate) mod tools;

use crate::{
    drafts::json_input,
    http::handlers::{error, json_body, unreadable_store},
    outbox::{Dispatch, PAUSED},
    store::Store,
    wire_json,
};

pub struct Port(pub u16);

pub enum Access {
    Disabled,
    Unauthorized,
    Authorized,
}

pub fn defaults() -> Value {
    json!({"enabled":false,"allowSending":false,"token":null})
}

pub fn token_matches(bearer: &str, token: &Value) -> bool {
    token.as_str().is_some_and(|token| {
        !token.is_empty() && bool::from(bearer.as_bytes().ct_eq(token.as_bytes()))
    })
}

pub fn routes(router: &mut Router) {
    router.get("/api/mcp", get);
    router.patch("/api/mcp", patch);
    router.any("/mcp", serve);
}

async fn get(store: Inject<Store>, port: Inject<Port>) -> Response {
    if port.0 == 0 {
        return error(
            StatusCode::SERVICE_UNAVAILABLE,
            "MCP endpoint is unavailable.",
        );
    }
    match tokio::task::spawn_blocking(move || store.mcp_settings()).await {
        Ok(Ok(mut settings)) => {
            settings["endpoint"] = format!("http://127.0.0.1:{}/mcp", port.0).into();
            json_body(wire_json::encode(&settings))
        }
        _ => unreadable_store(),
    }
}

async fn patch(store: Inject<Store>, dispatch: Inject<Dispatch>, request: Request) -> Response {
    let Some(input) = json_input(&request).filter(|v| {
        v.as_object().is_some_and(|fields| {
            fields.iter().all(|(key, value)| {
                matches!(key.as_str(), "enabled" | "allowSending" | "regenerateToken")
                    && value.is_boolean()
            })
        })
    }) else {
        return error(StatusCode::BAD_REQUEST, "Invalid MCP settings.");
    };
    match tokio::task::spawn_blocking(move || {
        dispatch.while_running(|| store.update_mcp_settings(&input))
    })
    .await
    {
        Ok(Some(Ok(settings))) => json_body(wire_json::encode(&settings)),
        Ok(None) => error(StatusCode::SERVICE_UNAVAILABLE, PAUSED),
        _ => unreadable_store(),
    }
}

const VERSIONS: [&str; 5] = [
    "2025-11-25",
    "2025-06-18",
    "2025-03-26",
    "2024-11-05",
    "2024-10-07",
];

fn rpc_error(id: &Value, code: i32, message: &str) -> Value {
    json!({"jsonrpc":"2.0","id":id,"error":{"code":code,"message":message}})
}

fn protocol_error(status: StatusCode, code: i32, message: &str) -> Response {
    json_body(wire_json::encode(&rpc_error(&Value::Null, code, message))).with_status(status)
}

fn tool_result(value: Value, failed: bool) -> Value {
    let mut result = json!({"content":[{"type":"text","text":wire_json::encode(&value)}]});
    if failed {
        result["isError"] = true.into();
    }
    result
}

fn rpc(request: &Value, store: &Store, dispatch: &Dispatch, bearer: &str) -> Option<Value> {
    let method = request["method"].as_str()?;
    let id = request.get("id")?;
    let params = &request["params"];
    let result = match method {
        "initialize" => {
            let Some(version) = params["protocolVersion"].as_str().filter(|_| {
                params["capabilities"].is_object()
                    && params["clientInfo"]["name"].is_string()
                    && params["clientInfo"]["version"].is_string()
            }) else {
                return Some(rpc_error(id, -32602, "Invalid params"));
            };
            let version = if VERSIONS.contains(&version) {
                version
            } else {
                VERSIONS[0]
            };
            json!({"protocolVersion":version,"capabilities":{"tools":{"listChanged":true}},"serverInfo":{"name":"emc2","version":"0.1.0"}})
        }
        "ping" => json!({}),
        "tools/list" => json!({"tools":*tools::INVENTORY}),
        "tools/call" => {
            let result = tools::call(store, bearer, params);
            if result["isError"] != true
                && matches!(
                    params["name"].as_str(),
                    Some(
                        "mark_handled" | "unmark_handled" | "set_inbox_rule" | "remove_inbox_rule"
                    )
                )
            {
                dispatch.events.changed();
            }
            result
        }
        _ => return Some(rpc_error(id, -32601, "Method not found")),
    };
    Some(json!({"jsonrpc":"2.0","id":id,"result":result}))
}

async fn serve(store: Inject<Store>, dispatch: Inject<Dispatch>, request: Request) -> Response {
    let mut auth = request.headers().get_all("authorization").iter();
    let bearer = auth
        .next()
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.strip_prefix("Bearer "))
        .filter(|_| auth.next().is_none())
        .unwrap_or_default()
        .to_owned();
    let read = store.clone();
    let token = bearer.clone();
    match tokio::task::spawn_blocking(move || read.mcp_context(&token)).await {
        Ok(Ok(Access::Authorized)) => (),
        Ok(Ok(Access::Disabled)) => return error(StatusCode::NOT_FOUND, "MCP is disabled."),
        Ok(Ok(Access::Unauthorized)) => {
            return error(StatusCode::UNAUTHORIZED, "Invalid MCP bearer token.")
                .with_header("www-authenticate", "Bearer");
        }
        _ => return unreadable_store(),
    }
    let mut origins = request.headers().get_all("origin").iter();
    let origin_allowed = origins
        .next()
        .is_none_or(|origin| origin.as_bytes() == b"null")
        && origins.next().is_none();
    let host = request
        .header("host")
        .and_then(|host| host.parse::<laravel::axum::http::uri::Authority>().ok());
    if !origin_allowed
        || !request.ip().is_loopback()
        || !host.is_some_and(|host| matches!(host.host(), "127.0.0.1" | "localhost"))
    {
        return error(
            StatusCode::FORBIDDEN,
            "Only local, non-browser MCP requests are allowed.",
        );
    }
    if dispatch.while_running(|| ()).is_none() {
        return error(StatusCode::SERVICE_UNAVAILABLE, PAUSED);
    }
    if *request.method() != Method::POST {
        return error(
            StatusCode::METHOD_NOT_ALLOWED,
            "Use MCP Streamable HTTP POST.",
        )
        .with_header("allow", "POST");
    }
    if !request.header("accept").is_some_and(|accept| {
        accept.contains("application/json") && accept.contains("text/event-stream")
    }) {
        return protocol_error(
            StatusCode::NOT_ACCEPTABLE,
            -32000,
            "Not Acceptable: Client must accept both application/json and text/event-stream",
        );
    }
    if !request.header("content-type").is_some_and(|value| {
        value
            .split(';')
            .next()
            .is_some_and(|value| value.trim().eq_ignore_ascii_case("application/json"))
    }) {
        return protocol_error(
            StatusCode::UNSUPPORTED_MEDIA_TYPE,
            -32000,
            "Unsupported Media Type: Content-Type must be application/json",
        );
    }
    let Some(input) = json_input(&request) else {
        return protocol_error(StatusCode::BAD_REQUEST, -32700, "Parse error: Invalid JSON");
    };
    let batch = input.as_array();
    let messages = batch.map_or_else(|| std::slice::from_ref(&input), Vec::as_slice);
    if messages.len() > 100 {
        return protocol_error(
            StatusCode::BAD_REQUEST,
            -32600,
            "Invalid Request: Batch must not exceed 100 messages",
        );
    }
    if !messages.iter().all(valid_message) {
        return protocol_error(
            StatusCode::BAD_REQUEST,
            -32700,
            "Parse error: Invalid JSON-RPC message",
        );
    }
    if messages
        .iter()
        .any(|msg| msg.get("id").is_some() && msg["method"] == "initialize")
    {
        if messages.len() != 1 {
            return protocol_error(
                StatusCode::BAD_REQUEST,
                -32600,
                "Invalid Request: Only one initialization request is allowed",
            );
        }
    } else if let Some(version) = request.header("mcp-protocol-version")
        && !VERSIONS.contains(&version)
    {
        return protocol_error(
            StatusCode::BAD_REQUEST,
            -32000,
            &format!(
                "Bad Request: Unsupported protocol version: {version} (supported versions: {})",
                VERSIONS.join(", ")
            ),
        );
    }
    let Ok(Some(mut answers)) = tokio::task::spawn_blocking(move || {
        run_batch(&dispatch, || {
            input
                .as_array()
                .map_or_else(|| std::slice::from_ref(&input), Vec::as_slice)
                .iter()
                .filter_map(|message| rpc(message, &store, &dispatch, &bearer))
                .collect::<Vec<_>>()
        })
    })
    .await
    else {
        return error(StatusCode::SERVICE_UNAVAILABLE, PAUSED);
    };
    if answers.is_empty() {
        return StatusCode::ACCEPTED.into_response();
    }
    let payload = if answers.len() == 1 {
        answers.pop().unwrap()
    } else {
        Value::Array(answers)
    };
    json_body(wire_json::encode(&payload))
}

fn run_batch<T>(dispatch: &Dispatch, work: impl FnOnce() -> T) -> Option<T> {
    let _guard = dispatch.track_mcp()?;
    Some(work())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{sync::Arc, time::Duration};

    #[test]
    fn mcp_batch_does_not_block_dispatch_admission() {
        let dispatch = Arc::new(Dispatch::default());
        let (begun, running) = std::sync::mpsc::channel();
        let (finish, waiting) = std::sync::mpsc::channel();
        let worker = dispatch.clone();
        let batch = std::thread::spawn(move || {
            run_batch(&worker, || {
                begun.send(()).unwrap();
                waiting.recv().unwrap();
            })
        });
        running.recv_timeout(Duration::from_secs(2)).unwrap();
        let (admitted, result) = std::sync::mpsc::channel();
        let worker = dispatch.clone();
        let admission = std::thread::spawn(move || {
            admitted.send(worker.admit().is_ok()).unwrap();
        });
        let admission_result = result.recv_timeout(Duration::from_secs(1));
        finish.send(()).unwrap();
        batch.join().unwrap().unwrap();
        admission.join().unwrap();
        assert_eq!(admission_result, Ok(true));
    }
}

fn valid_message(message: &Value) -> bool {
    let Some(fields) = message.as_object() else {
        return false;
    };
    let integer = |value: &Value| {
        value
            .as_f64()
            .is_some_and(|value| value.fract() == 0.0 && value.abs() <= 9_007_199_254_740_991.0)
    };
    let id = fields.get("id");
    if message["jsonrpc"] != "2.0" || id.is_some_and(|id| !id.is_string() && !integer(id)) {
        return false;
    }
    if message["method"].is_string() {
        return fields
            .keys()
            .all(|key| matches!(key.as_str(), "jsonrpc" | "id" | "method" | "params"))
            && message.get("params").is_none_or(Value::is_object);
    }
    if id.is_some() && message["result"].is_object() {
        return fields
            .keys()
            .all(|key| matches!(key.as_str(), "jsonrpc" | "id" | "result"));
    }
    fields
        .keys()
        .all(|key| matches!(key.as_str(), "jsonrpc" | "id" | "error"))
        && integer(&message["error"]["code"])
        && message["error"]["message"].is_string()
}
