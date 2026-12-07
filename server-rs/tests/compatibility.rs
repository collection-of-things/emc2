use serde_json::Value;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpStream;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::Duration;
use tempfile::TempDir;

const RUST: &str = env!("CARGO_BIN_EXE_emc2-mail-service");

struct Fixture {
    temp: TempDir,
    profile: PathBuf,
    key: [u8; 32],
    token: String,
}

impl Fixture {
    fn new(variant: &str) -> Self {
        let temp = tempfile::tempdir().unwrap();
        let profile = temp.path().join("mail");
        let mut key = [0; 32];
        let mut token = [0; 32];
        getrandom::fill(&mut key).unwrap();
        getrandom::fill(&mut token).unwrap();
        let fixture = Self {
            temp,
            profile,
            key,
            token: hex::encode(token),
        };
        assert!(
            fixture
                .node("seed")
                .arg(variant)
                .status()
                .unwrap()
                .success()
        );
        fixture
    }

    fn command(&self, program: &str) -> Command {
        use base64::Engine;
        let mut command = Command::new(program);
        command.env_clear();
        for name in ["PATH", "SystemRoot", "WINDIR"] {
            if let Some(value) = std::env::var_os(name) {
                command.env(name, value);
            }
        }
        command
            .env("HOME", self.temp.path())
            .env("MAIL_DATA_DIR", &self.profile)
            .env(
                "MAIL_DATA_KEY",
                base64::engine::general_purpose::STANDARD.encode(self.key),
            )
            .env("MAIL_DESKTOP_TOKEN", &self.token)
            .env("SERVER_HOST", "0.0.0.0")
            .env("SERVER_PORT", "0")
            .env("APP_URL", "http://localhost:5173/ignored")
            .env("MAIL_RENDERER_ORIGIN", "http://localhost:5174");
        command
    }

    fn node(&self, mode: &str) -> Command {
        let mut command = self.command("node");
        let manifest = Path::new(env!("CARGO_MANIFEST_DIR"));
        command
            .current_dir(manifest.parent().unwrap())
            .args(["--import", "tsx"])
            .arg(manifest.join("tests/node-fixture.mjs"))
            .arg(mode)
            .arg(&self.profile);
        command
    }
}

struct Service {
    child: Child,
    port: u16,
}

impl Service {
    fn start(command: &mut Command) -> Self {
        let rust = command.get_program() == RUST;
        let mut child = if rust {
            command.stderr(Stdio::piped()).spawn().unwrap()
        } else {
            command.stdout(Stdio::piped()).spawn().unwrap()
        };
        let output: Box<dyn BufRead + Send> = if rust {
            Box::new(BufReader::new(child.stderr.take().unwrap()))
        } else {
            Box::new(BufReader::new(child.stdout.take().unwrap()))
        };
        let mut service = Self { child, port: 0 };
        let mut lines = output.lines();
        service.port = lines
            .by_ref()
            .find_map(|line| {
                let line = line.ok()?;
                if rust {
                    eprintln!("{line}");
                }
                let (_, suffix) = line.split_once("Server running at")?;
                let (_, port) = suffix.split_once("127.0.0.1:")?;
                port.chars()
                    .take_while(char::is_ascii_digit)
                    .collect::<String>()
                    .parse()
                    .ok()
            })
            .expect("service did not report a loopback port");
        std::thread::spawn(move || {
            for line in lines.map_while(Result::ok) {
                eprintln!("{line}");
            }
        });
        service
    }

    fn request(&self, method: &str, headers: &[(&str, &str)]) -> (u16, String, String) {
        self.request_path(method, "/api/bootstrap", headers)
    }

    fn request_path(
        &self,
        method: &str,
        path: &str,
        headers: &[(&str, &str)],
    ) -> (u16, String, String) {
        self.request_body(method, path, headers, None)
    }

    fn request_body(
        &self,
        method: &str,
        path: &str,
        headers: &[(&str, &str)],
        body: Option<&str>,
    ) -> (u16, String, String) {
        let mut stream = TcpStream::connect(("127.0.0.1", self.port)).unwrap();
        stream
            .set_read_timeout(Some(Duration::from_secs(10)))
            .unwrap();
        write!(stream, "{method} {path} HTTP/1.1\r\nConnection: close\r\n").unwrap();
        for (name, value) in headers {
            write!(stream, "{name}: {value}\r\n").unwrap();
        }
        if let Some(body) = body {
            write!(
                stream,
                "Content-Type: application/json\r\nContent-Length: {}\r\n\r\n{body}",
                body.len()
            )
            .unwrap();
        } else {
            write!(stream, "\r\n").unwrap();
        }
        let mut response = Vec::new();
        stream.read_to_end(&mut response).unwrap();
        let split = response
            .windows(4)
            .position(|bytes| bytes == b"\r\n\r\n")
            .unwrap();
        let headers = std::str::from_utf8(&response[..split])
            .unwrap()
            .to_ascii_lowercase();
        let mut raw = &response[split + 4..];
        let mut body = Vec::new();
        if headers.contains("transfer-encoding: chunked") {
            loop {
                let line = raw.windows(2).position(|bytes| bytes == b"\r\n").unwrap();
                let len =
                    usize::from_str_radix(std::str::from_utf8(&raw[..line]).unwrap(), 16).unwrap();
                if len == 0 {
                    break;
                }
                body.extend_from_slice(&raw[line + 2..line + 2 + len]);
                raw = &raw[line + 4 + len..];
            }
        } else {
            body.extend_from_slice(raw);
        }
        let status = headers.split_whitespace().nth(1).unwrap().parse().unwrap();
        (status, headers, String::from_utf8(body).unwrap())
    }
}

impl Drop for Service {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn stable_bytes(body: &str) -> String {
    let payload: std::collections::BTreeMap<String, &serde_json::value::RawValue> =
        serde_json::from_str(body).unwrap();
    let csrf: &str = serde_json::from_str(payload["csrf"].get()).unwrap();
    assert_eq!(csrf.len(), 64);
    assert!(csrf.bytes().all(|byte| byte.is_ascii_hexdigit()));
    let draft_token: &str = serde_json::from_str(payload["draftToken"].get()).unwrap();
    assert!(uuid::Uuid::parse_str(draft_token).is_ok());
    body.replacen(csrf, "<csrf>", 1)
        .replacen(draft_token, "<draftToken>", 1)
}

#[test]
fn bootstrap_matches_node_bytes_with_independent_process_tokens() {
    for variant in ["empty", "full", "split-surrogate"] {
        let fixture = Fixture::new(variant);
        let db = fixture.profile.join("mail.sqlite");
        let bytes = std::fs::read(&db).unwrap();
        let headers = [
            ("Host", "localhost"),
            ("X-Desktop-Token", fixture.token.as_str()),
        ];
        let expected = {
            let node = Service::start(&mut fixture.node("serve"));
            let (status, _, body) = node.request("GET", &headers);
            assert_eq!(status, 200);
            stable_bytes(&body)
        };
        let mut rust = fixture.command(RUST);
        if variant == "full" {
            std::fs::write(fixture.profile.join("key"), fixture.key).unwrap();
            rust.env_remove("MAIL_DATA_KEY");
        }
        let service = Service::start(&mut rust);
        let (status, response_headers, body) = service.request("GET", &headers);
        assert_eq!(status, 200);
        assert!(response_headers.contains("cache-control: no-store"));
        assert!(!response_headers.contains("set-cookie:"));
        assert_eq!(stable_bytes(&body), expected);
        assert!(!body.contains("synthetic-only") && !body.contains("Synthetic draft"));
        assert_eq!(service.request("GET", &headers).2, body);
        drop(service);
        assert_eq!(std::fs::read(&db).unwrap(), bytes);
    }
}

#[test]
fn desktop_guards_match_node_errors_and_do_not_grant_cors() {
    let fixture = Fixture::new("full");
    let node = Service::start(&mut fixture.node("serve"));
    let rust = Service::start(&mut fixture.command(RUST));
    let local = ("Host", "127.0.0.1:32145");
    let token = ("X-Desktop-Token", fixture.token.as_str());
    let allowed = ("Origin", "http://localhost:5174");
    for (method, headers) in [
        ("GET", vec![local]),
        ("GET", vec![local, ("X-Desktop-Token", "wrong")]),
        ("GET", vec![("Host", "example.test"), token]),
        (
            "GET",
            vec![local, token, ("Origin", "https://example.test")],
        ),
        (
            "POST",
            vec![local, token, allowed, ("Sec-Fetch-Site", "same-origin")],
        ),
        ("POST", vec![local, token, ("X-CSRF-Token", "wrong")]),
        (
            "OPTIONS",
            vec![
                local,
                token,
                allowed,
                ("Access-Control-Request-Method", "POST"),
            ],
        ),
    ] {
        let (expected, _, expected_body) = node.request(method, &headers);
        let (actual, response_headers, actual_body) = rust.request(method, &headers);
        assert_eq!(expected, 403);
        assert_eq!(actual, expected);
        assert_eq!(actual_body, expected_body);
        assert!(response_headers.contains("cache-control: no-store"));
        assert!(!response_headers.contains("access-control-allow-origin:"));
    }
    let (status, response_headers, body) = rust.request("GET", &[local, token, allowed]);
    assert_eq!(status, 200);
    assert!(!response_headers.contains("access-control-allow-origin:"));
    let payload: Value = serde_json::from_str(&body).unwrap();
    let csrf = ("X-CSRF-Token", payload["csrf"].as_str().unwrap());
    assert_ne!(rust.request("POST", &[local, token, csrf]).0, 403);
}

#[test]
fn protected_profile_requires_the_handed_off_key() {
    let fixture = Fixture::new("full");
    std::fs::write(fixture.profile.join("key"), fixture.key).unwrap();
    let headers = [
        ("Host", "localhost"),
        ("X-Desktop-Token", fixture.token.as_str()),
    ];
    let raw = Service::start(fixture.command(RUST).env_remove("MAIL_DATA_KEY"));
    assert_eq!(raw.request("GET", &headers).0, 200);
    let protected = fixture.profile.join("key.protected");
    std::fs::write(&protected, "synthetic protected key").unwrap();
    let rejected = fixture
        .command(RUST)
        .env_remove("MAIL_DATA_KEY")
        .env("SERVER_PORT", raw.port.to_string())
        .output()
        .unwrap();
    assert!(!rejected.status.success());
    let error = String::from_utf8_lossy(&rejected.stderr);
    assert!(
        error.contains("The protected mail store requires MAIL_DATA_KEY"),
        "{error}"
    );
    let handed_off = Service::start(&mut fixture.command(RUST));
    assert_eq!(handed_off.request("GET", &headers).0, 200);
}

#[test]
fn unavailable_or_wrong_keys_do_not_create_storage() {
    let fixture = Fixture::new("full");
    let missing_key = fixture
        .command(RUST)
        .env_remove("MAIL_DATA_KEY")
        .output()
        .unwrap();
    assert!(!missing_key.status.success());
    assert!(!fixture.profile.join("key").exists());
    let wrong_key = fixture
        .command(RUST)
        .env(
            "MAIL_DATA_KEY",
            "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA=",
        )
        .output()
        .unwrap();
    assert!(!wrong_key.status.success());
    let missing = fixture.temp.path().join("absent");
    let missing_store = fixture
        .command(RUST)
        .env("MAIL_DATA_DIR", &missing)
        .output()
        .unwrap();
    assert!(!missing_store.status.success());
    assert!(!missing.exists());
}

#[test]
fn draft_reads_match_node_without_returning_other_accounts() {
    let fixture = Fixture::new("draft-reads");
    let headers = [
        ("Host", "localhost"),
        ("X-Desktop-Token", fixture.token.as_str()),
    ];
    let rust = Service::start(&mut fixture.command(RUST));
    let node = Service::start(&mut fixture.node("serve"));
    let base = "/api/accounts/first/drafts";
    let detail = format!("{base}/01000000-0000-4000-8000-000000000002");
    assert_eq!(
        rust.request_path("GET", &detail, &[("Host", "localhost")])
            .0,
        403
    );
    assert_eq!(
        rust.request_path(
            "GET",
            base,
            &[
                headers[0],
                headers[1],
                ("Origin", "https://untrusted.example.test"),
            ],
        )
        .0,
        403
    );
    for (path, status) in [
        (base.to_owned(), 200),
        (detail.clone(), 200),
        (format!("{base}/01000000-0000-4000-8000-000000000004"), 404),
        (format!("{base}/not-a-uuid"), 400),
        ("/api/accounts/missing/drafts".to_owned(), 404),
        (format!("/api/accounts/{}/drafts", "x".repeat(201)), 400),
    ] {
        let (node_status, _, expected) = node.request_path("GET", &path, &headers);
        let (rust_status, response_headers, actual) = rust.request_path("GET", &path, &headers);
        assert_eq!(node_status, status, "{expected}");
        assert_eq!(rust_status, status, "{actual}");
        assert_eq!(actual, expected);
        assert!(response_headers.contains("cache-control: no-store"));
        if path == base {
            assert!(!actual.contains("private end") && !actual.contains("bcc@example.test"));
            assert!(actual.contains(r" \ud83d"));
            assert!(!actual.contains("000000000004"));
            assert!(actual.find("000000000002") < actual.find("000000000003"));
            assert!(actual.find("000000000003") < actual.find("000000000001"));
        } else if path == detail {
            assert!(actual.contains(r#""to":["reader@example.test"]"#));
            assert!(actual.contains(r#""sendUnknown":true"#));
        }
    }
}

#[test]
fn standalone_google_oauth_defaults_to_the_rust_listener() {
    let fixture = Fixture::new("empty");
    let mut command = fixture.command(RUST);
    command
        .env_remove("APP_URL")
        .env("SERVER_PORT", "32145")
        .env("GOOGLE_CLIENT_ID", "synthetic-client")
        .env("GOOGLE_CLIENT_SECRET", "synthetic-only");
    let service = Service::start(&mut command);
    let headers = [
        ("Host", "127.0.0.1"),
        ("X-Desktop-Token", fixture.token.as_str()),
    ];
    let csrf: Value =
        serde_json::from_str(&service.request_path("GET", "/api/csrf", &headers).2).unwrap();
    let headers = [
        headers[0],
        headers[1],
        ("X-CSRF-Token", csrf["csrf"].as_str().unwrap()),
    ];
    let (status, _, body) =
        service.request_body("POST", "/api/oauth/google/start", &headers, Some("{}"));
    assert_eq!(status, 200, "{body}");
    let start: Value = serde_json::from_str(&body).unwrap();
    let (status, response, _) =
        service.request_path("GET", start["url"].as_str().unwrap(), &[headers[0]]);
    assert_eq!(status, 302);
    assert!(
        response.contains(&format!(
            "redirect_uri=http%3a%2f%2f127.0.0.1%3a{}%2fapi%2foauth%2fgoogle%2fcallback",
            service.port
        )),
        "OAuth did not advertise the Rust listener"
    );
}

#[test]
fn google_oauth_requires_authenticated_start_and_single_use_browser_state() {
    for node in [true, false] {
        let fixture = Fixture::new("empty");
        let mut command = if node {
            fixture.node("serve")
        } else {
            fixture.command(RUST)
        };
        command
            .env("GOOGLE_CLIENT_ID", "synthetic-client")
            .env("GOOGLE_CLIENT_SECRET", "synthetic-only");
        let service = Service::start(&mut command);
        let public = [("Host", "localhost")];
        let mut desktop = vec![
            ("Host", "localhost"),
            ("X-Desktop-Token", fixture.token.as_str()),
        ];
        let start = "/api/oauth/google/start";
        assert_eq!(
            service.request_body("POST", start, &public, Some("{}")).0,
            403
        );
        assert_eq!(
            service.request_body("POST", start, &desktop, Some("{}")).0,
            403
        );
        let csrf: Value =
            serde_json::from_str(&service.request_path("GET", "/api/csrf", &desktop).2).unwrap();
        desktop.push(("X-CSRF-Token", csrf["csrf"].as_str().unwrap()));
        let begin = || {
            let (status, _, body) =
                service.request_body("POST", start, &desktop, Some(r#"{"calendar":true}"#));
            assert_eq!(status, 200, "{body}");
            let result: Value = serde_json::from_str(&body).unwrap();
            result["url"].as_str().unwrap().to_owned()
        };
        let path = begin();
        assert_eq!(
            service
                .request_path("GET", &path, &[("Host", "example.test")])
                .0,
            403
        );
        assert_eq!(
            service
                .request_path(
                    "GET",
                    &path,
                    &[("Host", "localhost"), ("Origin", "https://example.test")]
                )
                .0,
            403
        );
        let (status, headers, _) = service.request_path("GET", &path, &public);
        assert_eq!(status, 302);
        assert!(headers.contains("https://accounts.google.com/"));
        assert!(headers.contains("calendar.freebusy"));
        assert!(headers.contains("httponly") && headers.contains("samesite=lax"));
        assert_eq!(service.request_path("GET", &path, &public).0, 400);
        let cookie = headers
            .lines()
            .find_map(|line| line.strip_prefix("set-cookie: "))
            .unwrap()
            .split(';')
            .next()
            .unwrap();
        let state = cookie.strip_prefix("oauth_state=").unwrap();
        let callback = format!("/api/oauth/google/callback?state={state}&error=access_denied");
        let headers = [("Host", "localhost"), ("Cookie", cookie)];
        let (status, _, body) = service.request_path("GET", &callback, &headers);
        assert_eq!(status, 400);
        assert_eq!(
            body,
            "Google sign-in was cancelled. Return to Emc² to try again."
        );
        let (status, _, body) = service.request_path("GET", &callback, &headers);
        assert_eq!(status, 400);
        assert_eq!(
            body,
            "Invalid or expired sign-in. Return to the app and try again."
        );
    }
}

#[test]
fn empty_sync_matches_node_and_persists_the_sync_time() {
    for node in [true, false] {
        let fixture = Fixture::new("empty");
        let mut command = if node {
            fixture.node("serve")
        } else {
            fixture.command(RUST)
        };
        let service = Service::start(&mut command);
        let mut headers = vec![
            ("Host", "localhost"),
            ("X-Desktop-Token", fixture.token.as_str()),
        ];
        let (status, _, _) = service.request_path("POST", "/api/sync", &headers);
        assert_eq!(status, 403);
        let (status, _, body) = service.request_path("GET", "/api/csrf", &headers);
        assert_eq!(status, 200);
        let csrf: Value = serde_json::from_str(&body).unwrap();
        headers.push(("X-CSRF-Token", csrf["csrf"].as_str().unwrap()));
        let (status, _, body) = service.request_path("POST", "/api/sync", &headers);
        assert_eq!(status, 200);
        assert_eq!(
            serde_json::from_str::<Value>(&body).unwrap(),
            serde_json::json!({"errors":[]})
        );
        drop(service);
        let restarted = Service::start(&mut command);
        let (status, _, body) = restarted.request("GET", &headers[..2]);
        assert_eq!(status, 200);
        assert!(
            serde_json::from_str::<Value>(&body).unwrap()["lastSync"]
                .as_u64()
                .unwrap()
                > 0
        );
    }
}

#[test]
fn outbox_drain_holds_pending_and_blocks_new_writes_until_resumed() {
    let fixture = Fixture::new("draft-mutations");
    let service = Service::start(&mut fixture.command(RUST));
    let mut headers = vec![
        ("Host", "localhost"),
        ("X-Desktop-Token", fixture.token.as_str()),
    ];
    let (_, _, csrf) = service.request_path("GET", "/api/csrf", &headers);
    let csrf: Value = serde_json::from_str(&csrf).unwrap();
    headers.push(("X-CSRF-Token", csrf["csrf"].as_str().unwrap()));
    let write = |method, path, input: &Value| {
        let (status, _, body) =
            service.request_body(method, path, &headers, Some(&input.to_string()));
        (status, serde_json::from_str::<Value>(&body).unwrap())
    };
    let content = serde_json::json!({"to":["synthetic@example.test"],"subject":"Subject","body":"Synthetic body"});
    let (status, draft) = write("POST", "/api/accounts/first/drafts", &content);
    assert_eq!(status, 201);
    let mut payload = content.clone();
    payload["accountId"] = draft["accountId"].clone();
    let request =
        serde_json::json!({"payload":payload,"sourceDraftId":draft["id"],"sourceRevision":1});
    let (status, queued) = write("POST", "/api/send", &request);
    assert_eq!(status, 202);
    assert_eq!(queued["entry"]["review"], false);
    assert_eq!(
        service
            .request_path("POST", "/api/lifecycle/drain", &headers[..2])
            .0,
        403
    );
    assert_eq!(
        service
            .request_path("POST", "/api/lifecycle/drain", &headers)
            .0,
        200
    );
    assert_eq!(write("POST", "/api/send", &request).0, 503);
    assert_eq!(write("POST", "/api/accounts/first/drafts", &content).0, 503);
    let (status, _, body) = service.request_path("GET", "/api/outbox", &headers);
    assert_eq!(status, 200);
    let records: Value = serde_json::from_str(&body).unwrap();
    let entry = records
        .as_array()
        .unwrap()
        .iter()
        .find(|entry| entry["id"] == queued["entry"]["id"])
        .unwrap();
    assert_eq!(entry["review"], true);
    assert_eq!(entry["state"], "pending");
    assert_eq!(
        service
            .request_path("POST", "/api/lifecycle/resume", &headers)
            .0,
        200
    );
    assert_eq!(write("POST", "/api/accounts/first/drafts", &content).0, 201);
}

#[test]
fn local_mail_snooze_and_undo_match_node() {
    let run = |fixture: &Fixture, mut command: Command, until| {
        let service = Service::start(&mut command);
        let mut headers = vec![
            ("Host", "localhost"),
            ("X-Desktop-Token", fixture.token.as_str()),
        ];
        let (_, _, csrf) = service.request_path("GET", "/api/csrf", &headers);
        let csrf: Value = serde_json::from_str(&csrf).unwrap();
        headers.push(("X-CSRF-Token", csrf["csrf"].as_str().unwrap()));
        let path = "/api/messages/synthetic%2F%E2%98%80";
        let undo_path = format!("{path}/undo");
        let write = |method, path, input: &Value| {
            let (status, _, body) =
                service.request_body(method, path, &headers, Some(&input.to_string()));
            (status, serde_json::from_str::<Value>(&body).unwrap())
        };
        let (status, result) = write(
            "PATCH",
            path,
            &serde_json::json!({"action":"snooze","until":until}),
        );
        assert_eq!(status, 200, "{result}");
        let mut receipt = result["undo"].clone();
        assert_eq!(receipt["id"], "synthetic/☀");
        assert_eq!(receipt["accountId"], "imap");
        let token = receipt["token"].clone();
        receipt.as_object_mut().unwrap().shift_remove("id");
        receipt["token"] = "invalid".into();
        let rejected = write("POST", &undo_path, &receipt);
        assert_eq!(rejected.0, 409);
        receipt["token"] = token;
        assert_eq!(
            write("POST", &undo_path, &receipt),
            (200, serde_json::json!({"ok":true}))
        );
        assert_eq!(write("POST", &undo_path, &receipt), rejected);
        rejected
    };
    let until = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_millis() as u64
        + 3_600_000;
    let rust_fixture = Fixture::new("body");
    let node_fixture = Fixture::new("body");
    assert_eq!(
        run(&rust_fixture, rust_fixture.command(RUST), until),
        run(&node_fixture, node_fixture.node("serve"), until)
    );
}

#[test]
fn stale_pin_undo_cannot_reverse_a_newer_pin() {
    for node in [true, false] {
        let fixture = Fixture::new("body");
        let mut command = if node {
            fixture.node("serve")
        } else {
            fixture.command(RUST)
        };
        let service = Service::start(&mut command);
        let mut headers = vec![
            ("Host", "localhost"),
            ("X-Desktop-Token", fixture.token.as_str()),
        ];
        let (_, _, csrf) = service.request_path("GET", "/api/csrf", &headers);
        let csrf: Value = serde_json::from_str(&csrf).unwrap();
        headers.push(("X-CSRF-Token", csrf["csrf"].as_str().unwrap()));
        let path = "/api/messages/synthetic%2F%E2%98%80";
        let undo_path = format!("{path}/undo");
        let action = |action| {
            let input = serde_json::json!({"action":action}).to_string();
            let (status, _, body) = service.request_body("PATCH", path, &headers, Some(&input));
            assert_eq!(status, 200, "{body}");
            let result: Value = serde_json::from_str(&body).unwrap();
            let receipt = &result["undo"];
            assert!(receipt["token"].is_string());
            serde_json::json!({"accountId":receipt["accountId"],"token":receipt["token"]})
                .to_string()
        };
        action("unpin");
        let first = action("pin");
        action("unpin");
        let latest = action("pin");
        assert_eq!(
            service
                .request_body("POST", &undo_path, &headers, Some(&first))
                .0,
            409,
            "Node: {node}"
        );
        assert_eq!(
            service
                .request_body("POST", &undo_path, &headers, Some(&latest))
                .0,
            200,
            "Node: {node}"
        );
    }
}

#[test]
fn pending_outbox_matches_node_and_is_held_after_restart() {
    let run = |fixture: &Fixture, mut command: Command| {
        let service = Service::start(&mut command);
        let mut headers = vec![
            ("Host", "localhost"),
            ("X-Desktop-Token", fixture.token.as_str()),
        ];
        let (_, _, csrf) = service.request_path("GET", "/api/csrf", &headers);
        let csrf: Value = serde_json::from_str(&csrf).unwrap();
        headers.push(("X-CSRF-Token", csrf["csrf"].as_str().unwrap()));
        let write = |method, path, input: &Value| {
            let (status, _, body) =
                service.request_body(method, path, &headers, Some(&input.to_string()));
            (status, serde_json::from_str::<Value>(&body).unwrap())
        };
        let mut payload = serde_json::json!({"to":["synthetic@example.test"],"subject":"Subject","body":"Synthetic body"});
        let (status, draft) = write("POST", "/api/accounts/first/drafts", &payload);
        assert_eq!(status, 201, "{draft}");
        payload["accountId"] = draft["accountId"].clone();
        let at = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_millis() as u64
            + 3_600_000;
        let request = serde_json::json!({"payload":payload,"sourceDraftId":draft["id"],"sourceRevision":1,"scheduleAt":at});
        let (status, queued) = write("POST", "/api/send", &request);
        assert_eq!(status, 202, "{queued}");
        assert_eq!(write("POST", "/api/send", &request), (202, queued.clone()));
        assert!(queued["entry"].get("draft").is_none() && queued["entry"].get("payload").is_none());
        assert_eq!(queued["entry"]["state"], "pending");
        assert_eq!(queued["entry"]["review"], false);
        assert_eq!(queued["entry"]["dueAt"], at);
        let mut different = request.clone();
        different["payload"]["body"] = "Different".into();
        let rejected = write("POST", "/api/send", &different);
        assert_eq!(rejected.0, 400);
        drop(service);
        let service = Service::start(&mut command);
        let (status, _, body) = service.request_path("GET", "/api/outbox", &headers[..2]);
        assert_eq!(status, 200);
        let items: Value = serde_json::from_str(&body).unwrap();
        let entry = items
            .as_array()
            .unwrap()
            .iter()
            .find(|entry| entry["id"] == queued["entry"]["id"])
            .unwrap();
        assert_eq!(entry["state"], "pending");
        assert_eq!(entry["review"], true);
        assert_eq!(entry["dueAt"], at);
        let mut entry = entry.clone();
        for field in [
            "id",
            "dueAt",
            "scheduledFor",
            "sourceDraftId",
            "createdAt",
            "updatedAt",
        ] {
            entry.as_object_mut().unwrap().shift_remove(field);
        }
        (rejected, entry)
    };
    let rust_fixture = Fixture::new("draft-mutations");
    let node_fixture = Fixture::new("draft-mutations");
    assert_eq!(
        run(&rust_fixture, rust_fixture.command(RUST)),
        run(&node_fixture, node_fixture.node("serve"))
    );
}

#[test]
fn draft_creation_and_saves_match_node_and_persist() {
    let run = |fixture: &Fixture, mut command: Command| {
        let service = Service::start(&mut command);
        let mut headers = vec![
            ("Host", "localhost"),
            ("X-Desktop-Token", fixture.token.as_str()),
        ];
        let (_, _, csrf) = service.request_path("GET", "/api/csrf", &headers);
        let csrf: Value = serde_json::from_str(&csrf).unwrap();
        headers.push(("X-CSRF-Token", csrf["csrf"].as_str().unwrap()));
        let base = "/api/accounts/first/drafts";
        let write = |method, path, content: &Value| {
            let (status, _, body) =
                service.request_body(method, path, &headers, Some(&content.to_string()));
            (status, serde_json::from_str::<Value>(&body).unwrap())
        };
        let mut content = serde_json::json!({
            "to": ["synthetic@example.test"], "bcc": ["private@example.test"], "subject": "Draft",
            "body": "Hello\n- World\n> Done", "html": "<div>Hello</div><ul><li><strong>World</strong></li></ul><blockquote>Done</blockquote>",
            "attachments": [{"filename":"synthetic.txt","contentType":"text/plain","content":"dGVzdA=="}],
        });
        let mut results = Vec::new();
        for (field, bad) in [
            ("body", serde_json::json!("Wrong alternative")),
            ("html", serde_json::json!("<div onload=\"x\">Hello</div>")),
            ("id", serde_json::json!("caller-given-id")),
            (
                "attachments",
                serde_json::json!([{"filename":"synthetic.txt","contentType":"text/plain","content":"dGVzdB=="}]),
            ),
        ] {
            let mut invalid = content.clone();
            invalid[field] = bad;
            let response = write("POST", base, &invalid);
            assert_eq!(response.0, 400, "{}", response.1);
            results.push(response);
        }
        let (status, created) = write("POST", base, &content);
        assert_eq!(status, 201, "{created}");
        assert_eq!(created["revision"], 1);
        assert_eq!(created["sendUnknown"], false);
        let id = created["id"].as_str().unwrap();
        assert!(uuid::Uuid::parse_str(id).is_ok());
        let path = format!("{base}/{id}");
        content["revision"] = 1.into();
        content["sendUnknown"] = true.into();
        let (status, saved) = write("PUT", &path, &content);
        assert_eq!(status, 200, "{saved}");
        assert_eq!(saved["revision"], 2);
        assert_eq!(saved["sendUnknown"], true);
        let stale = write("PUT", &path, &content);
        assert_eq!(stale.0, 409);
        results.push(stale);
        content["revision"] = 2.into();
        content["sendUnknown"] = false.into();
        let clear = write("PUT", &path, &content);
        assert_eq!(clear.0, 409);
        results.push(clear);
        drop(service);
        let service = Service::start(&mut command);
        let (status, _, body) = service.request_path("GET", &path, &headers[..2]);
        assert_eq!(status, 200);
        assert_eq!(serde_json::from_str::<Value>(&body).unwrap(), saved);
        for mut state in [created, saved] {
            let fields = state.as_object_mut().unwrap();
            fields.shift_remove("id");
            fields.shift_remove("updatedAt");
            results.push((200, state));
        }
        results
    };
    let rust_fixture = Fixture::new("draft-mutations");
    let node_fixture = Fixture::new("draft-mutations");
    assert_eq!(
        run(&rust_fixture, rust_fixture.command(RUST)),
        run(&node_fixture, node_fixture.node("serve")),
    );
}

#[test]
fn draft_deletion_preserves_revision_uncertainty_and_outbox_guards() {
    let rust_fixture = Fixture::new("draft-mutations");
    let node_fixture = Fixture::new("draft-mutations");
    let rust = Service::start(&mut rust_fixture.command(RUST));
    let node = Service::start(&mut node_fixture.node("serve"));
    let delete = |service: &Service, fixture: &Fixture, suffix, body: &str, with_csrf| {
        let mut headers = vec![
            ("Host", "localhost"),
            ("X-Desktop-Token", fixture.token.as_str()),
        ];
        let (_, _, csrf) = service.request_path("GET", "/api/csrf", &headers);
        let csrf: Value = serde_json::from_str(&csrf).unwrap();
        if with_csrf {
            headers.push(("X-CSRF-Token", csrf["csrf"].as_str().unwrap()));
        }
        let path =
            format!("/api/accounts/first/drafts/01000000-0000-4000-8000-00000000000{suffix}");
        let (status, _, body) = service.request_body("DELETE", &path, &headers, Some(body));
        (status, body)
    };
    for (id, body, csrf, status) in [
        (1, r#"{"revision":1}"#, false, 403),
        (1, r#"{"revision":1,"confirmUnknown":false}"#, true, 400),
        (1, r#"{"revision":2}"#, true, 409),
        (2, r#"{"revision":1}"#, true, 409),
        (3, r#"{"revision":1,"confirmUnknown":true}"#, true, 409),
        (4, r#"{"revision":1,"confirmUnknown":true}"#, true, 404),
        (1, r#"{"revision":1}"#, true, 200),
        (2, r#"{"revision":1,"confirmUnknown":true}"#, true, 200),
        (2, r#"{"revision":1,"confirmUnknown":true}"#, true, 404),
    ] {
        let expected = delete(&node, &node_fixture, id, body, csrf);
        assert_eq!(expected.0, status, "{}", expected.1);
        assert_eq!(delete(&rust, &rust_fixture, id, body, csrf), expected);
    }
    drop(rust);
    let rust = Service::start(&mut rust_fixture.command(RUST));
    let path = "/api/accounts/first/drafts";
    let list = |service: &Service, fixture: &Fixture| {
        let headers = [
            ("Host", "localhost"),
            ("X-Desktop-Token", fixture.token.as_str()),
        ];
        let (status, _, body) = service.request_path("GET", path, &headers);
        assert_eq!(status, 200);
        body
    };
    assert_eq!(list(&rust, &rust_fixture), list(&node, &node_fixture));
}

#[test]
fn inbox_autopilot_writes_match_node_and_survive_restart() {
    let fixture = Fixture::new("empty");
    let headers = [
        ("Host", "localhost"),
        ("X-Desktop-Token", fixture.token.as_str()),
    ];
    let path = "/api/inbox-autopilot";
    let rust = Service::start(&mut fixture.command(RUST));
    let node = Service::start(&mut fixture.node("serve"));
    let get = |service: &Service| {
        let (status, response_headers, body) = service.request_path("GET", path, &headers);
        assert_eq!(status, 200, "{body}");
        assert!(response_headers.contains("cache-control: no-store"));
        body
    };
    let csrf = |service: &Service| {
        let (_, _, body) = service.request_path("GET", "/api/csrf", &headers);
        serde_json::from_str::<Value>(&body).unwrap()["csrf"]
            .as_str()
            .unwrap()
            .to_owned()
    };
    let put = |service: &Service, token: &str, json: &str| {
        let mut auth = headers.to_vec();
        auth.push(("X-CSRF-Token", token));
        let (status, _, body) = service.request_body("PUT", path, &auth, Some(json));
        (status, body)
    };
    let state = |service: &Service| {
        let (_, _, body) = service.request_path("GET", "/api/state", &headers);
        serde_json::from_str::<Value>(&body).unwrap()
    };
    let initial = get(&node);
    assert_eq!(get(&rust), initial);
    let rust_csrf = csrf(&rust);
    let node_csrf = csrf(&node);
    for invalid in [
        "{}",
        r#"{"enabled":true,"tabs":[]}"#,
        r#"{"enabled":true,"tabs":["primary"]}"#,
        r#"{"enabled":false,"tabs":["social","social"]}"#,
        r#"{"enabled":false,"tabs":["social"],"extra":1}"#,
    ] {
        let expected = put(&node, &node_csrf, invalid);
        assert_eq!(expected.0, 400);
        assert_eq!(put(&rust, &rust_csrf, invalid), expected);
    }
    let updated = r#"{"enabled":true,"tabs":["transactions","updates"]}"#;
    let (status, _, _) = rust.request_body("PUT", path, &headers, Some(updated));
    assert_eq!(status, 403);
    assert_eq!(get(&rust), initial);
    let before = state(&rust);
    assert_eq!(put(&rust, &rust_csrf, updated), (200, updated.into()));
    let after = state(&rust);
    assert_eq!(after["draftToken"], before["draftToken"]);
    assert_eq!(after["mailCursor"], before["mailCursor"]);
    assert_eq!(
        after["inboxAutopilot"],
        serde_json::from_str::<Value>(updated).unwrap()
    );
    drop(rust);
    drop(node);
    let node = Service::start(&mut fixture.node("serve"));
    let rust = Service::start(&mut fixture.command(RUST));
    assert_eq!(get(&node), updated);
    assert_eq!(get(&rust), updated);
    assert_eq!(put(&node, &csrf(&node), &initial), (200, initial.clone()));
    assert_eq!(get(&rust), initial);
}

#[test]
fn local_body_and_csrf_match_node() {
    let fixture = Fixture::new("body");
    let headers = [
        ("Host", "localhost"),
        ("X-Desktop-Token", fixture.token.as_str()),
    ];
    let rust = Service::start(&mut fixture.command(RUST));
    let node = Service::start(&mut fixture.node("serve"));
    for service in [&node, &rust] {
        let (status, response_headers, body) = service.request_path("GET", "/api/csrf", &headers);
        assert_eq!(status, 200);
        assert!(response_headers.contains("cache-control: no-store"));
        let bootstrap = service.request("GET", &headers).2;
        let bootstrap: Value = serde_json::from_str(&bootstrap).unwrap();
        let csrf: Value = serde_json::from_str(&body).unwrap();
        assert_eq!(csrf, serde_json::json!({ "csrf": bootstrap["csrf"] }));
    }
    let state: Value =
        serde_json::from_str(&node.request_path("GET", "/api/state", &headers).2).unwrap();
    let version = state["messages"][0]["contentVersion"].as_str().unwrap();
    let body_path = "/api/messages/synthetic%2F%E2%98%80/body";
    for (path, status) in [
        (
            format!("{body_path}?accountId=imap&contentVersion={version}"),
            200,
        ),
        (
            format!("{body_path}?accountId=other&contentVersion={version}"),
            404,
        ),
        (
            format!("{body_path}?accountId=imap&contentVersion=stale"),
            409,
        ),
        (
            format!("/api/messages/missing/body?accountId=imap&contentVersion={version}"),
            404,
        ),
        (
            format!("{body_path}?accountId=imap&accountId=other&contentVersion={version}"),
            400,
        ),
        (format!("{body_path}?accountId=&contentVersion="), 400),
        (body_path.to_owned(), 400),
    ] {
        let (node_status, _, expected) = node.request_path("GET", &path, &headers);
        let (rust_status, response_headers, actual) = rust.request_path("GET", &path, &headers);
        assert_eq!(node_status, status, "{expected}");
        assert_eq!(rust_status, status, "{actual}");
        assert_eq!(actual, expected);
        assert!(response_headers.contains("cache-control: no-store"));
        if status == 200 {
            assert!(actual.contains(r"Synthetic body \ud83d"));
            assert_eq!(
                rust.request_path("GET", &path, &[("Host", "localhost")]).0,
                403
            );
        }
    }
}

#[test]
fn native_reader_matches_node() {
    let fixture = Fixture::new("native");
    let headers = [
        ("Host", "localhost"),
        ("X-Desktop-Token", fixture.token.as_str()),
    ];
    let rust = Service::start(&mut fixture.command(RUST));
    let node = Service::start(&mut fixture.node("serve"));
    let state: Value =
        serde_json::from_str(&node.request_path("GET", "/api/state", &headers).2).unwrap();
    let messages = state["messages"].as_array().unwrap();
    assert_eq!(messages.len(), 2);
    for message in messages {
        let id = message["id"].as_str().unwrap();
        let version = message["contentVersion"].as_str().unwrap();
        for (options, expected_status) in [
            ("", 200),
            ("&privacy=1", 200),
            ("&privacy=1&images=1", 200),
            ("&images=0", 200),
            ("&privacy=2", 400),
        ] {
            let path = format!(
                "/api/messages/{id}/body?accountId=imap&contentVersion={version}&view=native{options}"
            );
            let (status, _, expected) = node.request_path("GET", &path, &headers);
            assert_eq!(status, expected_status);
            let (status, response_headers, actual) = rust.request_path("GET", &path, &headers);
            assert_eq!(status, expected_status, "{actual}");
            assert!(response_headers.contains("cache-control: no-store"));
            assert_eq!(
                serde_json::from_str::<Value>(&actual).unwrap(),
                serde_json::from_str::<Value>(&expected).unwrap(),
                "{path}"
            );
        }
    }
}

fn native_variant_bodies(variant: &str, id: &str, options: &str) -> (Value, Value) {
    let fixture = Fixture::new(variant);
    let headers = [
        ("Host", "localhost"),
        ("X-Desktop-Token", fixture.token.as_str()),
    ];
    let rust = Service::start(&mut fixture.command(RUST));
    let node = Service::start(&mut fixture.node("serve"));
    let state: Value =
        serde_json::from_str(&node.request_path("GET", "/api/state", &headers).2).unwrap();
    let version = state["messages"][0]["contentVersion"].as_str().unwrap();
    let path = format!(
        "/api/messages/{id}/body?accountId=imap&contentVersion={version}&view=native{options}"
    );
    let read = |service: &Service| {
        let (status, _, body) = service.request_path("GET", &path, &headers);
        assert_eq!(status, 200, "{body}");
        serde_json::from_str::<Value>(&body).unwrap()
    };
    (read(&rust), read(&node))
}

#[test]
fn native_reader_matches_node_for_privacy_phrase_whitespace() {
    let (actual, expected) = native_variant_bodies("native-whitespace", "whitespace", "&privacy=1");
    let subject = expected["subject"].as_str().unwrap();
    assert!(!subject.contains('\u{feff}'));
    assert!(subject.contains("Private\u{85}project"));
    assert_eq!(actual, expected);
}

#[test]
fn native_reader_matches_node_for_uppercase_tracking_image_dimensions() {
    let (actual, expected) = native_variant_bodies("native-uppercase-size", "tracking-image", "");
    assert_eq!(expected["text"], "Stored plain text");
    assert_eq!(expected["nodes"], serde_json::json!([]));
    assert_eq!(actual, expected);
}

#[test]
fn native_reader_matches_node_for_allowed_and_dropped_html() {
    let (actual, expected) = native_variant_bodies("native-content-policy", "policy", "");
    assert_eq!(
        expected["nodes"],
        serde_json::json!([{"kind":"element","tag":"span","children":[
            {"kind":"element","tag":"strong","children":[{"kind":"text","text":"Kept"}]},
            {"kind":"element","tag":"a","href":"https://example.org/","children":[{"kind":"text","text":"Link"}]}
        ]}])
    );
    assert_eq!(actual, expected);
}

#[test]
fn state_matches_node_and_refreshes_after_external_commits() {
    let fixture = Fixture::new("state");
    let db = fixture.profile.join("mail.sqlite");
    let before = std::fs::read(&db).unwrap();
    let headers = [
        ("Host", "localhost"),
        ("X-Desktop-Token", fixture.token.as_str()),
    ];
    let read = |service: &Service, path: &str| {
        let (status, response_headers, body) = service.request_path("GET", path, &headers);
        assert_eq!(status, 200, "{body}");
        assert!(response_headers.contains("cache-control: no-store"));
        assert!(!body.contains("Synthetic body not in summary") && !body.contains("Not projected"));
        serde_json::from_str::<Value>(&body).unwrap()
    };
    let normalize = |mut state: Value| {
        for field in ["csrf", "draftToken", "mailCursor"] {
            state.as_object_mut().unwrap().shift_remove(field);
        }
        state
    };
    let delta = |snapshot: &Value| {
        format!(
            "/api/state?mailCursor={}",
            snapshot["mailCursor"].as_str().unwrap()
        )
    };
    let rust = Service::start(&mut fixture.command(RUST));
    assert_eq!(
        rust.request_path("GET", "/api/state", &[("Host", "localhost")])
            .0,
        403
    );
    let cold = read(&rust, "/api/state");
    assert_eq!(cold["mailMode"], "snapshot");
    assert_eq!(cold["messages"].as_array().unwrap().len(), 8);
    assert_eq!(cold["messages"][0]["preview"], "Cached synthetic preview");
    assert_eq!(cold["messages"][1]["inboxTab"], "social");
    assert_eq!(cold["messages"][2]["inboxTab"], "primary");
    assert_eq!(cold["messages"][3]["inboxTab"], "primary");
    assert_eq!(read(&rust, "/api/state"), cold);
    let unchanged = read(&rust, &delta(&cold));
    assert_eq!(unchanged["mailMode"], "delta");
    assert_eq!(unchanged["messages"], serde_json::json!([]));
    assert_eq!(read(&rust, "/api/state?mailCursor=invalid"), cold);
    assert_eq!(std::fs::read(&db).unwrap(), before);
    {
        let node = Service::start(&mut fixture.node("serve"));
        let expected = read(&node, "/api/state");
        for (id, tab) in [
            ("z-code-before-20", "primary"),
            ("z-code-before-21", "promotions"),
            ("z-code-after-20", "primary"),
            ("z-code-after-21", "promotions"),
        ] {
            let inbox_tab = |state: &Value| {
                state["messages"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .find(|mail| mail["id"] == id)
                    .unwrap()["inboxTab"]
                    .clone()
            };
            assert_eq!(inbox_tab(&expected), tab, "Node: {id}");
            assert_eq!(inbox_tab(&cold), tab, "Rust: {id}");
        }
        assert_eq!(normalize(cold.clone()), normalize(expected.clone()));
        assert_eq!(
            normalize(unchanged),
            normalize(read(&node, &delta(&expected)))
        );
    }
    assert!(fixture.node("change").status().unwrap().success());
    let refreshed = read(&rust, &delta(&cold));
    assert_eq!(refreshed["mailMode"], "snapshot");
    assert_ne!(refreshed["mailCursor"], cold["mailCursor"]);
    assert_eq!(refreshed["messages"][0]["id"], "b-missing");
    assert_eq!(refreshed["messages"][3]["id"], "z-added");
    let node = Service::start(&mut fixture.node("serve"));
    assert_eq!(normalize(refreshed), normalize(read(&node, "/api/state")));
}
