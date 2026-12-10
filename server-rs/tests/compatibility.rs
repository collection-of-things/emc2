use serde_json::Value;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpStream;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::Duration;
use tempfile::TempDir;

const RUST: &str = env!("CARGO_BIN_EXE_emc2-mail-service");

#[test]
fn quit_hold_blocks_admission_until_resumed() {
    let fixture = Fixture::new("empty");
    let service = Service::start(&mut fixture.command(RUST));
    let desktop = [
        ("Host", "localhost"),
        ("X-Desktop-Token", fixture.token.as_str()),
    ];
    let bootstrap: Value = serde_json::from_str(&service.request("GET", &desktop).2).unwrap();
    let authenticated = [
        desktop[0],
        desktop[1],
        ("X-CSRF-Token", bootstrap["csrf"].as_str().unwrap()),
    ];
    assert_eq!(
        service
            .request_path("POST", "/api/lifecycle/hold?quit=1", &authenticated)
            .0,
        200
    );
    assert_eq!(
        service.request_path("POST", "/api/sync", &authenticated).0,
        503
    );
    assert_eq!(
        service
            .request_path("POST", "/api/lifecycle/resume", &authenticated)
            .0,
        200
    );
    assert_eq!(
        service.request_path("POST", "/api/sync", &authenticated).0,
        200
    );
}

#[test]
fn desktop_sidecar_opens_a_fresh_profile_and_exits_when_its_parent_pipe_closes() {
    let fixture = Fixture::new("empty");
    let profile = fixture.temp.path().join("fresh");
    std::fs::create_dir(&profile).unwrap();
    let mut service = Service::start(
        fixture
            .command(RUST)
            .env("MAIL_DATA_DIR", &profile)
            .env("MAIL_DESKTOP_SIDECAR", "1")
            .stdin(Stdio::piped()),
    );
    let desktop = [
        ("Host", "localhost"),
        ("X-Desktop-Token", fixture.token.as_str()),
    ];
    let (code, _, body) = service.request("GET", &desktop);
    assert_eq!(code, 200);
    assert!(profile.join("mail.sqlite").exists());
    let bootstrap: Value = serde_json::from_str(&body).unwrap();
    assert_eq!(
        service
            .request_path("POST", "/api/lifecycle/hold", &desktop)
            .0,
        403
    );
    let authenticated = [
        desktop[0],
        desktop[1],
        ("X-CSRF-Token", bootstrap["csrf"].as_str().unwrap()),
    ];
    assert_eq!(
        service
            .request_path("POST", "/api/lifecycle/hold", &authenticated)
            .2,
        r#"{"pending":0}"#
    );
    assert_eq!(
        service
            .request_path("POST", "/api/lifecycle/drain", &authenticated)
            .0,
        200
    );
    drop(service.child.stdin.take());
    for _ in 0..100 {
        if let Some(status) = service.child.try_wait().unwrap() {
            assert!(status.success());
            return;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    panic!("Sidecar remained running after parent pipe closed");
}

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

    fn desktop_events(&self, token: &str) -> BufReader<TcpStream> {
        let mut stream = TcpStream::connect(("127.0.0.1", self.port)).unwrap();
        stream
            .set_read_timeout(Some(Duration::from_secs(5)))
            .unwrap();
        write!(stream, "GET /api/desktop/events HTTP/1.1\r\nHost: localhost\r\nX-Desktop-Token: {token}\r\n\r\n").unwrap();
        let mut stream = BufReader::new(stream);
        assert_eq!(
            stream.by_ref().lines().next().unwrap().unwrap(),
            "HTTP/1.1 200 OK"
        );
        assert_eq!(next_event(&mut stream), ("ready".into(), Value::Null));
        stream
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
            .set_read_timeout(Some(Duration::from_secs(60)))
            .unwrap();
        write!(stream, "{method} {path} HTTP/1.1\r\nConnection: close\r\n").unwrap();
        for (name, value) in headers {
            write!(stream, "{name}: {value}\r\n").unwrap();
        }
        if let Some(body) = body {
            if !headers
                .iter()
                .any(|(name, _)| name.eq_ignore_ascii_case("Content-Type"))
            {
                write!(stream, "Content-Type: application/json\r\n").unwrap();
            }
            write!(stream, "Content-Length: {}\r\n\r\n{body}", body.len()).unwrap();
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

fn next_event(stream: &mut impl BufRead) -> (String, Value) {
    let mut event = String::new();
    for line in stream.lines() {
        let line = line.unwrap();
        if let Some(name) = line.strip_prefix("event:") {
            event = name.trim().into();
        } else if let Some(data) = line.strip_prefix("data:") {
            return (event, serde_json::from_str(data.trim()).unwrap());
        }
    }
    panic!("Desktop event stream ended");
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
fn encrypted_workspace_backups_cross_backends_and_bind_import_to_preview() {
    use serde_json::json;
    fn post(service: &Service, fixture: &Fixture, action: &str, input: &Value) -> (u16, Value) {
        let base = [
            ("Host", "localhost"),
            ("X-Desktop-Token", fixture.token.as_str()),
        ];
        let (_, _, body) = service.request("GET", &base);
        let bootstrap: Value = serde_json::from_str(&body).unwrap();
        let headers = [
            base[0],
            base[1],
            ("X-CSRF-Token", bootstrap["csrf"].as_str().unwrap()),
        ];
        let (status, _, body) = service.request_body(
            "POST",
            &format!("/api/workspace-backup/{action}"),
            &headers,
            Some(&input.to_string()),
        );
        (status, serde_json::from_str(&body).unwrap())
    }
    const PASSWORD: &str = "synthetic passphrase 😀 only";
    let source = Fixture::new("backup-source");
    for source_rust in [false, true] {
        let service = if source_rust {
            Service::start(&mut source.command(RUST))
        } else {
            Service::start(&mut source.node("serve"))
        };
        let (status, sealed) = post(&service, &source, "export", &json!({"passphrase":PASSWORD}));
        assert_eq!(status, 200, "{sealed}");
        assert!(
            !sealed["file"]
                .as_str()
                .unwrap()
                .contains("Private draft body")
        );
        drop(service);
        let target = Fixture::new(if source_rust {
            "backup-node"
        } else {
            "backup-rust"
        });
        let service = if source_rust {
            Service::start(&mut target.node("serve"))
        } else {
            Service::start(&mut target.command(RUST))
        };
        let mut input = json!({"passphrase":PASSWORD, "file":sealed["file"]});
        let (status, rejected) = post(&service, &target, "import", &input);
        assert_eq!(status, 400, "{rejected}");
        assert_eq!(
            rejected["error"],
            "Preview this backup again before importing."
        );
        let (status, preview) = post(&service, &target, "preview", &input);
        assert_eq!(status, 200, "{preview}");
        assert_eq!(preview["missingAccounts"], 0);
        for kind in ["draft", "signature", "proposal", "workspaceMailState"] {
            assert_eq!(preview["added"][kind], 1);
        }
        let base = [
            ("Host", "localhost"),
            ("X-Desktop-Token", target.token.as_str()),
        ];
        let (_, _, body) = service.request("GET", &base);
        assert_eq!(
            serde_json::from_str::<Value>(&body).unwrap()["draftCount"],
            0
        );
        input["previewToken"] = preview["previewToken"].clone();
        let mut wrong_file = input.clone();
        wrong_file["file"] = format!("{}\n", input["file"].as_str().unwrap()).into();
        let (status, rejected) = post(&service, &target, "import", &wrong_file);
        assert_eq!(status, 400, "{rejected}");
        assert_eq!(
            rejected["error"],
            "Preview this backup again before importing."
        );
        let (status, imported) = post(&service, &target, "import", &input);
        assert_eq!(status, 200, "{imported}");
        assert_eq!(imported["added"], preview["added"]);
        let (status, rejected) = post(&service, &target, "import", &input);
        assert_eq!(status, 400, "{rejected}");
        let account = if source_rust {
            "backup-node"
        } else {
            "backup-rust"
        };
        let (status, _, body) = service.request_path(
            "GET",
            &format!("/api/accounts/{account}/drafts/05000000-0000-4000-8000-000000000001"),
            &base,
        );
        assert_eq!(status, 200, "{body}");
        let draft: Value = serde_json::from_str(&body).unwrap();
        assert_eq!(draft["accountId"], account);
        assert_eq!(draft["attachments"][0]["size"], 70000);
        assert_eq!(draft["sendUnknown"], true);
        let (status, _, body) = service.request_path("GET", "/api/agent/proposals", &base);
        assert_eq!(status, 200, "{body}");
        let proposals: Value = serde_json::from_str(&body).unwrap();
        assert_eq!(proposals[0]["payload"]["mailId"], format!("{account}:mail"));
        assert_eq!(proposals[0]["status"], "unknown");
        let (_, _, body) = service.request("GET", &base);
        assert_eq!(
            serde_json::from_str::<Value>(&body).unwrap()["composePreferences"]["signatures"]
                [account],
            "Synthetic signature"
        );
    }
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
fn desktop_assets_and_phone_status_preserve_desktop_boundaries() {
    let fixture = Fixture::new("empty");
    let assets = fixture.temp.path().join("assets");
    std::fs::create_dir(&assets).unwrap();
    std::fs::write(assets.join("index.html"), "<h1>Synthetic renderer</h1>").unwrap();
    std::fs::write(assets.join("main.js"), "export const synthetic = true;").unwrap();
    std::fs::write(assets.join(".private"), "private").unwrap();
    let rust = Service::start(fixture.command(RUST).env("MAIL_STATIC_DIR", &assets));
    let local = [("Host", "localhost")];
    for path in ["/", "/settings/storage"] {
        let (status, headers, body) = rust.request_path("GET", path, &local);
        assert_eq!(status, 200, "{body}");
        assert!(
            headers
                .to_ascii_lowercase()
                .contains("content-security-policy: default-src 'self'")
        );
        assert_eq!(body, "<h1>Synthetic renderer</h1>");
    }
    assert_eq!(
        rust.request_path("GET", "/main.js", &local).2,
        "export const synthetic = true;"
    );
    assert_eq!(rust.request_path("GET", "/.private", &local).0, 404);
    assert_eq!(
        rust.request_path("GET", "/", &[("Host", "other.test")]).0,
        403
    );
    let desktop = [local[0], ("X-Desktop-Token", fixture.token.as_str())];
    let node = Service::start(&mut fixture.node("serve"));
    let phone = "/api/phone-access";
    assert_eq!(rust.request_path("GET", phone, &local).0, 403);
    let read = |service: &Service| {
        let (status, _, body) = service.request_path("GET", phone, &desktop);
        assert_eq!(status, 200, "{body}");
        serde_json::from_str::<Value>(&body).unwrap()
    };
    assert_eq!(read(&rust), read(&node));
    for service in [&rust, &node] {
        let csrf: Value =
            serde_json::from_str(&service.request_path("GET", "/api/csrf", &desktop).2).unwrap();
        let headers = [
            desktop[0],
            desktop[1],
            ("X-CSRF-Token", csrf["csrf"].as_str().unwrap()),
        ];
        for path in ["/api/phone-access/enable", "/api/phone-access/disable"] {
            assert_eq!(
                service
                    .request_body("POST", path, &headers, Some(r#"{"confirm":true}"#))
                    .0,
                403
            );
        }
    }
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
fn logo_reads_match_node_using_only_synthetic_cached_images() {
    let fixture = Fixture::new("empty");
    let logos = fixture.profile.join("logos");
    std::fs::create_dir(&logos).unwrap();
    let image = "<svg xmlns=\"http://www.w3.org/2000/svg\"/>";
    std::fs::write(logos.join("synthetic.example.svg"), image).unwrap();
    let node = Service::start(&mut fixture.node("serve"));
    let rust = Service::start(&mut fixture.command(RUST));
    let auth = [
        ("Host", "localhost"),
        ("X-Desktop-Token", fixture.token.as_str()),
    ];
    for service in [&node, &rust] {
        let (status, headers, body) =
            service.request_path("GET", "/api/logo/synthetic.example", &auth);
        assert_eq!((status, body.as_str()), (200, image));
        assert!(headers.contains("cache-control: public, max-age=604800"));
        assert!(headers.contains("content-type: image/svg+xml"));
        assert!(headers.contains("x-content-type-options: nosniff"));
        assert!(headers.contains(
            "content-security-policy: default-src 'none'; style-src 'unsafe-inline'; sandbox"
        ));
        let (status, headers, _) = service.request_path("GET", "/api/logo/gmail.com", &auth);
        assert_eq!(status, 404);
        assert!(headers.contains("cache-control: public, max-age=600"));
    }
    assert_eq!(
        rust.request_path(
            "GET",
            "/api/logo/synthetic.example",
            &[("Host", "localhost")]
        )
        .0,
        403
    );
    assert_eq!(rust.request_path("POST", "/api/logos/sync", &auth).0, 403);
}

#[test]
fn mcp_is_local_disabled_by_default_and_uses_separate_bearer_auth() {
    for node in [true, false] {
        let fixture = Fixture::new("empty");
        let mut command = if node {
            fixture.node("serve")
        } else {
            fixture.command(RUST)
        };
        let service = Service::start(&mut command);
        let desktop = [
            ("Host", "localhost"),
            ("X-Desktop-Token", fixture.token.as_str()),
        ];
        let csrf: Value =
            serde_json::from_str(&service.request_path("GET", "/api/csrf", &desktop).2).unwrap();
        let settings_headers = [
            desktop[0],
            desktop[1],
            ("X-CSRF-Token", csrf["csrf"].as_str().unwrap()),
        ];
        let initialize = r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-03-26","capabilities":{},"clientInfo":{"name":"synthetic","version":"1"}}}"#;
        let base = [
            ("Host", "localhost"),
            ("Accept", "application/json, text/event-stream"),
        ];
        let request = |headers: &[(&str, &str)]| {
            service.request_body("POST", "/mcp", headers, Some(initialize))
        };
        assert_eq!(request(&base).0, 404);
        assert_eq!(
            service
                .request_body("PATCH", "/api/mcp", &desktop, Some(r#"{"enabled":true}"#))
                .0,
            403
        );
        let (code, _, body) = service.request_body(
            "PATCH",
            "/api/mcp",
            &settings_headers,
            Some(r#"{"enabled":true}"#),
        );
        assert_eq!(code, 200);
        let settings: Value = serde_json::from_str(&body).unwrap();
        assert_eq!(settings["allowSending"], false);
        let bearer = format!("Bearer {}", settings["token"].as_str().unwrap());
        let (code, headers, _) = request(&base);
        assert_eq!(code, 401);
        assert!(headers.contains("www-authenticate: bearer"));
        let authenticated = [base[0], base[1], ("Authorization", bearer.as_str())];
        assert_eq!(
            request(&[
                authenticated[0],
                authenticated[1],
                authenticated[2],
                ("Origin", "https://example.test")
            ])
            .0,
            403
        );
        assert_eq!(
            request(&[("Host", "example.test"), authenticated[1], authenticated[2]]).0,
            403
        );
        assert_eq!(request(&[authenticated[0], authenticated[2]]).0, 406);
        let (code, headers, body) = request(&authenticated);
        assert_eq!(code, 200, "{body}");
        assert!(headers.contains("content-type: application/json"));
        assert!(headers.contains("cache-control: no-store"));
        let result: Value = serde_json::from_str(&body).unwrap();
        assert_eq!(result["result"]["protocolVersion"], "2025-03-26");
        assert!(!headers.contains("mcp-session-id:"));
        assert_eq!(service.request_path("GET", "/mcp", &authenticated).0, 405);
        let (code, _, body) = service.request_body(
            "POST",
            "/mcp",
            &authenticated,
            Some(r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#),
        );
        assert_eq!((code, body.as_str()), (202, ""));
        let (code, _, body) = service.request_body(
            "POST",
            "/mcp",
            &authenticated,
            Some(r#"[{"jsonrpc":"2.0","id":3,"method":"ping"},{"jsonrpc":"2.0","id":4,"method":"ping"}]"#),
        );
        assert_eq!(code, 200);
        let replies: Vec<Value> = serde_json::from_str(&body).unwrap();
        assert_eq!(replies.len(), 2);
        assert!(
            replies
                .iter()
                .any(|reply| reply["id"] == 3 && reply["result"].is_object())
        );
        assert!(
            replies
                .iter()
                .any(|reply| reply["id"] == 4 && reply["result"].is_object())
        );
        let (code, _, body) = request(&authenticated);
        assert_eq!(code, 200, "{body}");
        let (code, _, body) = service.request_body("POST", "/mcp", &authenticated,
            Some(r#"{"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"list_accounts","arguments":{}}}"#));
        assert_eq!(code, 200);
        let result: Value = serde_json::from_str(&body).unwrap();
        assert_eq!(result["result"]["isError"], true);
        assert!(
            result["result"]["content"][0]["text"]
                .as_str()
                .unwrap()
                .contains("MCP_ASSISTANT_REQUIRED")
        );
        let (code, _, _) = service.request_body(
            "PATCH",
            "/api/mcp",
            &settings_headers,
            Some(r#"{"regenerateToken":true}"#),
        );
        assert_eq!(code, 200);
        assert_eq!(request(&authenticated).0, 401);
    }
}

#[test]
fn mcp_listing_validates_arguments_for_a_list_only_grant() {
    use serde_json::json;
    for node in [true, false] {
        let fixture = Fixture::new("mcp-list-only");
        let service = Service::start(&mut if node {
            fixture.node("serve")
        } else {
            fixture.command(RUST)
        });
        let desktop = [
            ("Host", "localhost"),
            ("X-Desktop-Token", fixture.token.as_str()),
        ];
        let csrf: Value =
            serde_json::from_str(&service.request_path("GET", "/api/csrf", &desktop).2).unwrap();
        assert_eq!(
            service
                .request_body(
                    "PATCH",
                    "/api/mcp",
                    &[
                        desktop[0],
                        desktop[1],
                        ("X-CSRF-Token", csrf["csrf"].as_str().unwrap())
                    ],
                    Some(r#"{"enabled":true}"#),
                )
                .0,
            200,
        );
        let bearer = format!("Bearer {}", fixture.token);
        let call = |name, arguments| {
            let request = json!({"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":name,"arguments":arguments}});
            let (status, _, body) = service.request_body(
                "POST",
                "/mcp",
                &[
                    ("Host", "localhost"),
                    ("Accept", "application/json, text/event-stream"),
                    ("Authorization", &bearer),
                ],
                Some(&request.to_string()),
            );
            assert_eq!(status, 200);
            serde_json::from_str::<Value>(&body).unwrap()["result"].clone()
        };
        let normal = call("list_emails", json!({}));
        assert_ne!(normal["isError"], true);
        assert_eq!(
            call("search_emails", json!({"query":"example"}))["isError"],
            true
        );
        let undeclared = call("list_emails", json!({"query":"example"}));
        if node {
            assert_eq!(undeclared, normal);
        } else {
            assert_eq!(undeclared["isError"], true);
        }
    }
}

#[test]
fn mcp_scoped_tool_inventory_results_and_workflow_match_node() {
    use serde_json::json;
    let mut reference: Option<Vec<Value>> = None;
    for node in [true, false] {
        let fixture = Fixture::new("mcp");
        let service = Service::start(&mut if node {
            fixture.node("serve")
        } else {
            fixture.command(RUST)
        });
        let desktop = [
            ("Host", "localhost"),
            ("X-Desktop-Token", fixture.token.as_str()),
        ];
        let csrf: Value =
            serde_json::from_str(&service.request_path("GET", "/api/csrf", &desktop).2).unwrap();
        let desktop = [
            desktop[0],
            desktop[1],
            ("X-CSRF-Token", csrf["csrf"].as_str().unwrap()),
        ];
        let (status, _, body) =
            service.request_body("PATCH", "/api/mcp", &desktop, Some(r#"{"enabled":true}"#));
        assert_eq!(status, 200);
        assert_eq!(
            serde_json::from_str::<Value>(&body).unwrap()["allowSending"],
            false
        );
        let bearer = format!("Bearer {}", fixture.token);
        let headers = [
            ("Host", "localhost"),
            ("Accept", "application/json, text/event-stream"),
            ("Authorization", bearer.as_str()),
        ];
        let rpc = |method, params| {
            let request = json!({"jsonrpc":"2.0","id":1,"method":method,"params":params});
            let (status, _, body) =
                service.request_body("POST", "/mcp", &headers, Some(&request.to_string()));
            assert_eq!(status, 200, "{method}");
            serde_json::from_str::<Value>(&body).unwrap()["result"].clone()
        };
        let mut output = vec![rpc("tools/list", json!({}))];
        assert_eq!(output[0]["tools"].as_array().unwrap().len(), 19);
        let call = |name, args| {
            let reply = rpc("tools/call", json!({"name":name,"arguments":args}));
            let payload: Value =
                serde_json::from_str(reply["content"][0]["text"].as_str().unwrap()).unwrap();
            (payload, reply["isError"] == true)
        };
        for (tool, args) in [
            ("get_connection_status", json!({})),
            ("list_accounts", json!({"redact":true})),
            ("list_emails", json!({"view":"all","limit":1,"redact":true})),
            (
                "search_emails",
                json!({"query":"vineyarrd","syntax":"app","pinnedOnly":true}),
            ),
            ("read_email", json!({"id":"source","redact":true})),
            ("get_thread", json!({"id":"source","redact":true})),
        ] {
            let (result, failed) = call(tool, args);
            assert!(!failed, "{tool}: {result}");
            output.push(result);
        }
        let (second, failed) = call("list_emails", json!({"offset":1,"limit":1}));
        assert!(!failed);
        assert_eq!(second["emails"][0]["id"], "source");
        assert_eq!(
            call("list_emails", json!({"offset":1.0,"limit":1.0})),
            (second, false)
        );
        let denied = call("read_email", json!({"id":"private"}));
        assert!(denied.1);
        assert_eq!(denied.0["code"], "MCP_PERMISSION_REQUIRED");
        output.push(denied.0);
        for (tool, args, code) in [
            (
                "unmark_handled",
                json!({"id":"reply"}),
                "MCP_HANDLED_REFUSED",
            ),
            (
                "remove_inbox_rule",
                json!({"id":"teach"}),
                "MCP_RULE_REFUSED",
            ),
        ] {
            let (result, failed) = call(tool, args);
            assert!(failed, "{tool}: {result}");
            assert_eq!(result["code"], code);
            output.push(result);
        }
        let (rule, failed) = call(
            "set_inbox_rule",
            json!({"accountId":"imap","sender":"writer@example.test","tab":"primary","reason":"Primary sender"}),
        );
        assert!(!failed, "set_inbox_rule: {rule}");
        assert_eq!(
            call("list_inbox_rules", json!({"accountId":"imap"})).0["rules"][0],
            rule["rule"]
        );
        assert_eq!(
            call("remove_inbox_rule", json!({"id":rule["rule"]["id"]})),
            (json!({"ok":true}), false)
        );
        let (mark, failed) = call(
            "mark_handled",
            json!({"id":"source","reason":"Synthetic reason"}),
        );
        assert!(!failed, "mark_handled: {mark}");
        assert_eq!(mark["email"]["handled"]["by"], "agent");
        assert_eq!(
            call("unmark_handled", json!({"id":"source"})),
            (json!({"email":{"id":"source","handled":null}}), false)
        );
        let create = json!({"accountId":"imap","requestId":"cb000000-0000-4000-8000-000000000001","name":"Synthetic project","sourceMailIds":["source"]});
        let (project, failed) = call("create_project", create.clone());
        assert!(!failed, "create_project: {project}");
        assert_eq!(call("create_project", create), (project.clone(), false));
        let mut project_record = project.clone();
        project_record
            .as_object_mut()
            .unwrap()
            .shift_remove("updatedAt");
        output.push(project_record);
        let track = json!({"accountId":"imap","requestId":"cb000000-0000-4000-8000-000000000002","text":"Synthetic work","reason":"Synthetic reason","status":"waiting","sourceMailId":"source","dueDate":"2027-01-01","projectId":project["id"]});
        let (commitment, failed) = call("track_commitment", track.clone());
        assert!(!failed, "track_commitment: {commitment}");
        assert_eq!(call("track_commitment", track), (commitment.clone(), false));
        assert_eq!(
            call("list_projects", json!({"accountId":"imap"})).0["projects"][0],
            project
        );
        assert_eq!(
            call("list_commitments", json!({"accountId":"imap"})).0["commitments"][0],
            commitment
        );
        for (tool, args, action) in [
            ("read_email", json!({"id":"source","markRead":true}), "read"),
            ("mark_read", json!({"id":"source"}), "read"),
            ("archive_email", json!({"id":"source"}), "archive"),
            (
                "propose_draft",
                json!({"accountId":"imap","sourceMailId":"source","content":{"to":"writer@example.test","body":"Draft","subject":"Draft"}}),
                "draft",
            ),
            (
                "reply_to_email",
                json!({"id":"source","body":"Reply","replyAll":true}),
                "send",
            ),
        ] {
            let (proposal, failed) = call(tool, args);
            assert!(!failed, "{tool}: {proposal}");
            assert_eq!(proposal["action"], action);
            assert_eq!(proposal["status"], "pending");
            output.push(json!({"action":action,"payload":proposal["payload"],"sourceFingerprint":proposal["sourceFingerprint"]}));
            if action == "send" {
                let approve = json!({"digest":proposal["digest"]});
                let (status, _, body) = service.request_body(
                    "POST",
                    &format!(
                        "/api/agent/proposals/{}/approve",
                        proposal["id"].as_str().unwrap()
                    ),
                    &desktop,
                    Some(&approve.to_string()),
                );
                assert_eq!(status, 200);
                let approved: Value = serde_json::from_str(&body).unwrap();
                assert_eq!(approved["status"], "succeeded");
                assert!(approved["receipt"]["draftId"].is_string());
            }
        }
        if let Some(expected) = &reference {
            for (i, (expected, actual)) in expected.iter().zip(&output).enumerate() {
                assert_eq!(expected, actual, "MCP parity case {i}");
            }
        } else {
            reference = Some(output);
        }
    }
}

#[test]
fn compose_and_privacy_settings_match_node_and_persist() {
    for node in [true, false] {
        let fixture = Fixture::new("draft-reads");
        let start = || {
            Service::start(&mut if node {
                fixture.node("serve")
            } else {
                fixture.command(RUST)
            })
        };
        let service = start();
        let desktop = [
            ("Host", "localhost"),
            ("X-Desktop-Token", fixture.token.as_str()),
        ];
        let get_bootstrap = |service: &Service| {
            let (status, _, body) = service.request("GET", &desktop);
            assert_eq!(status, 200);
            serde_json::from_str::<Value>(&body).unwrap()
        };
        let initial = get_bootstrap(&service);
        let headers = [
            desktop[0],
            desktop[1],
            ("X-CSRF-Token", initial["csrf"].as_str().unwrap()),
        ];
        let compose = "/api/compose-preferences";
        let privacy = "/api/privacy-words";
        let put = |path, input| service.request_body("PUT", path, &headers, Some(input));
        assert_eq!(
            put(
                compose,
                r#"{"templates":[],"signatures":{"missing":"hello"}}"#
            )
            .0,
            400
        );
        assert_eq!(
            put(
                compose,
                r#"{"templates":[],"signatures":{},"undoSendSeconds":30}"#
            )
            .0,
            200
        );
        let (status, _, body) = put(
            compose,
            r#"{"templates":[{"id":"one","name":" Greeting ","subject":"Hello","body":"Hi"}],"signatures":{"first":"Regards"}}"#,
        );
        assert_eq!(status, 200, "{body}");
        let saved: Value = serde_json::from_str(&body).unwrap();
        assert_eq!(saved["undoSendSeconds"], 30);
        assert_eq!(saved["templates"][0]["name"], "Greeting");
        assert_eq!(
            service
                .request_body(
                    "PUT",
                    privacy,
                    &desktop,
                    Some(r#"{"hidden":[],"visible":[]}"#)
                )
                .0,
            403
        );
        assert_eq!(
            put(
                privacy,
                r#"{"hidden":["Synthetic Name"],"visible":["synthetic name"]}"#
            )
            .0,
            400
        );
        let (status, _, body) = put(
            privacy,
            r#"{"hidden":[" Synthetic  Name ","synthetic name"],"visible":["Team"]}"#,
        );
        assert_eq!(status, 200, "{body}");
        let words: Value = serde_json::from_str(&body).unwrap();
        assert_eq!(
            words,
            serde_json::json!({"hidden":["synthetic name"],"visible":["Team"]})
        );
        drop(service);
        let service = start();
        let reopened = get_bootstrap(&service);
        assert_eq!(reopened["privacyWords"], words);
        assert_eq!(reopened["composePreferences"], saved);
        let (status, _, body) = service.request_path("GET", compose, &desktop);
        assert_eq!(status, 200);
        assert_eq!(serde_json::from_str::<Value>(&body).unwrap(), saved);
    }
}

#[test]
fn preview_rejects_connection_updates_like_node() {
    for node in [true, false] {
        let fixture = Fixture::new("empty");
        let mut command = if node {
            fixture.node("serve")
        } else {
            fixture.command(RUST)
        };
        let service = Service::start(command.env("EMC2_PREVIEW_READ_ONLY_CONFIG", "1"));
        let desktop = [
            ("Host", "localhost"),
            ("X-Desktop-Token", fixture.token.as_str()),
        ];
        let before: Value = serde_json::from_str(&service.request("GET", &desktop).2).unwrap();
        let headers = [
            desktop[0],
            desktop[1],
            ("X-CSRF-Token", before["csrf"].as_str().unwrap()),
        ];
        let (status, _, body) = service.request_body(
            "POST",
            "/api/config",
            &headers,
            Some(r#"{"jevProvider":"vercel"}"#),
        );
        assert_eq!(status, 400, "{body}");
        assert_eq!(
            serde_json::from_str::<Value>(&body).unwrap(),
            serde_json::json!({"error":"Change connection settings in the Electron app."})
        );
        drop(service);
        let service = Service::start(command.env_remove("EMC2_PREVIEW_READ_ONLY_CONFIG"));
        let after: Value = serde_json::from_str(&service.request("GET", &desktop).2).unwrap();
        assert_eq!(after["jevProvider"], before["jevProvider"]);
    }
}

#[test]
fn connection_settings_match_node_and_do_not_reuse_another_vendors_key() {
    for node in [true, false] {
        let fixture = Fixture::new("empty");
        let mut command = if node {
            fixture.node("serve")
        } else {
            fixture.command(RUST)
        };
        let service = Service::start(&mut command);
        let desktop = [
            ("Host", "localhost"),
            ("X-Desktop-Token", fixture.token.as_str()),
        ];
        let bootstrap = || {
            let (status, _, body) = service.request("GET", &desktop);
            assert_eq!(status, 200);
            assert!(!body.contains("synthetic-credential"));
            serde_json::from_str::<Value>(&body).unwrap()
        };
        let first = bootstrap();
        let headers = [
            desktop[0],
            desktop[1],
            ("X-CSRF-Token", first["csrf"].as_str().unwrap()),
        ];
        let configure = |input: &str, headers: &[(&str, &str)]| {
            service
                .request_body("POST", "/api/config", headers, Some(input))
                .0
        };
        let input = r#"{"jevProvider":"vercel","jevApiKey":"synthetic-credential"}"#;
        assert_eq!(configure(input, &desktop), 403);
        assert_eq!(configure(input, &headers), 200);
        let configured = bootstrap();
        assert_eq!(configured["jevProvider"], "vercel");
        assert_eq!(configured["jevConfigured"], true);
        assert_eq!(configure(r#"{"jevProvider":"openrouter"}"#, &headers), 200);
        let switched = bootstrap();
        assert_eq!(switched["jevProvider"], "openrouter");
        assert_eq!(switched["jevConfigured"], false);
        drop(service);
        let other = Service::start(&mut if node {
            fixture.command(RUST)
        } else {
            fixture.node("serve")
        });
        let (status, _, body) = other.request("GET", &desktop);
        assert_eq!(status, 200);
        let reopened: Value = serde_json::from_str(&body).unwrap();
        assert_eq!(reopened["jevProvider"], "openrouter");
        assert_eq!(reopened["jevConfigured"], false);
    }
}

#[test]
fn local_calendar_events_match_node_revision_and_time_guards() {
    let mut outcomes = Vec::new();
    for node in [true, false] {
        let fixture = Fixture::new("draft-reads");
        let mut command = if node {
            fixture.node("serve")
        } else {
            fixture.command(RUST)
        };
        let service = Service::start(&mut command);
        let desktop = [
            ("Host", "localhost"),
            ("X-Desktop-Token", fixture.token.as_str()),
        ];
        let csrf: Value =
            serde_json::from_str(&service.request_path("GET", "/api/csrf", &desktop).2).unwrap();
        let headers = [
            desktop[0],
            desktop[1],
            ("X-CSRF-Token", csrf["csrf"].as_str().unwrap()),
        ];
        let route = "/api/calendar/events";
        let range = "/api/calendar/events?from=2025-07-01T00:00:00Z&to=2025-08-02T00:00:00Z";
        let input = serde_json::json!({"id":"bdc635ad-7acf-4639-a481-5b4f1ba40239","title":" Synthetic meeting ",
            "start":"2025-07-04T10:00:00+02:00","end":"2025-07-04T11:00:00+02:00","allDay":false,
            "accountId":"first","attendees":["guest@example.test","GUEST@example.test"]});
        let invalid = serde_json::json!({"title":"Invalid","start":"2025-02-29","end":"2025-03-01","allDay":true});
        assert_eq!(
            service
                .request_body("POST", route, &headers, Some(&invalid.to_string()))
                .0,
            400
        );
        assert_eq!(
            service
                .request_body("POST", route, &desktop, Some(&input.to_string()))
                .0,
            403
        );
        let (status, _, body) =
            service.request_body("POST", route, &headers, Some(&input.to_string()));
        assert_eq!(status, 201, "{body}");
        assert_eq!(
            service
                .request_body("POST", route, &headers, Some(&input.to_string()))
                .0,
            200
        );
        let normalize = |mut event: Value| {
            event.as_object_mut().unwrap().shift_remove("updatedAt");
            event
        };
        let created = normalize(serde_json::from_str(&body).unwrap());
        assert_eq!(
            created["attendees"],
            serde_json::json!([{"email":"guest@example.test"}])
        );
        assert_eq!(created["title"], "Synthetic meeting");
        let (status, _, body) = service.request_path("GET", range, &desktop);
        assert_eq!(status, 200, "{body}");
        let results: Value = serde_json::from_str(&body).unwrap();
        assert_eq!(results["events"].as_array().unwrap().len(), 1);
        assert_eq!(normalize(results["events"][0].clone()), created);
        let resource = format!("{route}/{}", input["id"].as_str().unwrap());
        let mut edit = input;
        edit.as_object_mut().unwrap().shift_remove("id");
        edit["title"] = "Edited synthetic meeting".into();
        edit["revision"] = 1.into();
        let (status, _, body) =
            service.request_body("PATCH", &resource, &headers, Some(&edit.to_string()));
        assert_eq!(status, 200, "{body}");
        assert_eq!(
            service
                .request_body("DELETE", &resource, &headers, Some(r#"{"revision":1}"#))
                .0,
            409
        );
        assert_eq!(
            service
                .request_body("DELETE", &resource, &headers, Some(r#"{"revision":2}"#))
                .0,
            200
        );
        outcomes.push((created, normalize(serde_json::from_str(&body).unwrap())));
    }
    assert_eq!(outcomes[0], outcomes[1]);
}

#[test]
fn calendar_availability_matches_node_and_persists_across_backends() {
    let fixture = Fixture::new("attachment-download");
    let input = serde_json::json!({
        "days":[1,3,5],"start":"09:00","end":"17:30",
        "durationMinutes":30,"bufferMinutes":10,"timeZone":"America/New_York"
    });
    let route = "/api/calendar/availability";
    let desktop = [
        ("Host", "localhost"),
        ("X-Desktop-Token", fixture.token.as_str()),
    ];
    let mut invalid = input.clone();
    invalid["days"] = serde_json::json!([1, 1]);
    let mut offers = Vec::new();
    for node in [false, true] {
        let service = Service::start(&mut if node {
            fixture.node("serve")
        } else {
            fixture.command(RUST)
        });
        let csrf: Value =
            serde_json::from_str(&service.request_path("GET", "/api/csrf", &desktop).2).unwrap();
        let auth = [
            desktop[0],
            desktop[1],
            ("X-CSRF-Token", csrf["csrf"].as_str().unwrap()),
        ];
        if !node {
            assert_eq!(
                service
                    .request_body("PUT", route, &desktop, Some(&input.to_string()))
                    .0,
                403
            );
            let (status, _, body) =
                service.request_body("PUT", route, &auth, Some(&input.to_string()));
            assert_eq!(status, 200, "{body}");
            assert_eq!(serde_json::from_str::<Value>(&body).unwrap(), input);
        }
        let (status, _, body) = service.request_path(
            "GET",
            "/api/calendar/offers?sourceMailId=with-files",
            &desktop,
        );
        assert_eq!(status, 200, "{body}");
        let offer: Value = serde_json::from_str(&body).unwrap();
        assert_eq!(offer["settings"], input);
        offers.push(offer);
        let (status, _, body) =
            service.request_body("PUT", route, &auth, Some(&invalid.to_string()));
        assert_eq!(status, 400, "{body}");
        assert_eq!(
            serde_json::from_str::<Value>(&body).unwrap()["error"],
            "Check working days, hours, meeting length, buffer and IANA time zone."
        );
    }
    assert_eq!(offers[0], offers[1]);
}

#[test]
fn agent_reviews_match_node_without_enabling_mcp_or_sending() {
    for node in [true, false] {
        let fixture = Fixture::new("agent-reviews");
        let service = Service::start(&mut if node {
            fixture.node("serve")
        } else {
            fixture.command(RUST)
        });
        let desktop = [
            ("Host", "localhost"),
            ("X-Desktop-Token", fixture.token.as_str()),
        ];
        let csrf: Value =
            serde_json::from_str(&service.request_path("GET", "/api/csrf", &desktop).2).unwrap();
        let auth = [
            desktop[0],
            desktop[1],
            ("X-CSRF-Token", csrf["csrf"].as_str().unwrap()),
        ];
        let approve = |action: &str| {
            let input = serde_json::json!({"digest":"a".repeat(64)}).to_string();
            service.request_body(
                "POST",
                &format!("/api/agent/proposals/{action}/approve"),
                &auth,
                Some(&input),
            )
        };
        let (status, _, body) = approve("send");
        assert_eq!(status, 403, "{body}");
        let (status, _, body) = approve("draft");
        assert_eq!(status, 200, "{body}");
        let served: Value = serde_json::from_str(&body).unwrap();
        assert_eq!(served["status"], "succeeded");
        let draft = served["receipt"]["draftId"].as_str().unwrap();
        assert_eq!(approve("draft").0, 409);
        let path = format!("/api/accounts/imap/drafts/{draft}");
        let (status, _, body) = service.request_path("GET", &path, &desktop);
        assert_eq!(status, 200, "{body}");
        let saved: Value = serde_json::from_str(&body).unwrap();
        assert_eq!(saved["body"], "Synthetic draft.");
        let (status, _, body) = service.request_body(
            "POST",
            "/api/agent/grants/assistant/automation/scan",
            &auth,
            Some("{}"),
        );
        assert_eq!(status, 400, "{body}");
        let (status, _, body) = service.request_body(
            "POST",
            "/api/agent/grants/assistant/provider/prepare",
            &auth,
            Some(r#"{"sourceMailId":"source","revision":"2f2db13a-f141-4b69-975a-189bb84290e6"}"#),
        );
        assert_eq!(status, 409, "{body}");
    }
}

#[test]
fn local_offers_match_node_from_check_through_booking() {
    let mut results = Vec::new();
    for node in [true, false] {
        let fixture = Fixture::new("attachment-download");
        let service = Service::start(&mut if node {
            fixture.node("serve")
        } else {
            fixture.command(RUST)
        });
        let desktop = [
            ("Host", "localhost"),
            ("X-Desktop-Token", fixture.token.as_str()),
        ];
        let csrf: Value =
            serde_json::from_str(&service.request_path("GET", "/api/csrf", &desktop).2).unwrap();
        let auth = [
            desktop[0],
            desktop[1],
            ("X-CSRF-Token", csrf["csrf"].as_str().unwrap()),
        ];
        let call = |method: &str, path: &str, value: Value, expected| {
            let (status, _, body) =
                service.request_body(method, path, &auth, Some(&value.to_string()));
            assert_eq!(status, expected, "{path}: {body}");
            serde_json::from_str::<Value>(&body).unwrap()
        };
        call(
            "PUT",
            "/api/calendar/availability",
            serde_json::json!({
                "days":[0,1,2,3,4,5,6],"start":"09:00","end":"10:00","durationMinutes":30,"bufferMinutes":5,"timeZone":"America/New_York"
            }),
            200,
        );
        let listed: Value = serde_json::from_str(
            &service
                .request_path(
                    "GET",
                    "/api/calendar/offers?sourceMailId=with-files",
                    &desktop,
                )
                .2,
        )
        .unwrap();
        let id = "2f2db13a-f141-4b69-975a-189bb84290e6";
        let check = serde_json::json!({"sourceMailId":"with-files","fingerprint":listed["fingerprint"],"id":id,
            "firstDay":"2099-07-01","lastDay":"2099-07-01","google":[]});
        let mut offer = call("POST", "/api/calendar/offers/check", check.clone(), 200);
        assert_eq!(offer["slots"].as_array().unwrap().len(), 2);
        assert_eq!(
            call("POST", "/api/calendar/offers/check", check, 200),
            offer
        );
        let draft_input = serde_json::json!({"sourceMailId":"with-files","fingerprint":listed["fingerprint"],"selected":[1,0]});
        let draft_path = format!("/api/calendar/offers/{id}/draft");
        let mut draft = call("POST", &draft_path, draft_input.clone(), 200);
        assert_eq!(call("POST", &draft_path, draft_input, 200), draft);
        let book_input = serde_json::json!({"sourceMailId":"with-files","fingerprint":listed["fingerprint"],"slot":1});
        let book_path = format!("/api/calendar/offers/{id}/book");
        let mut event = call("POST", &book_path, book_input.clone(), 200);
        assert_eq!(event["start"], offer["slots"][1]["start"]);
        assert_eq!(call("POST", &book_path, book_input, 200), event);
        for value in [&mut draft, &mut event] {
            value.as_object_mut().unwrap().shift_remove("id");
            value.as_object_mut().unwrap().shift_remove("updatedAt");
        }
        offer.as_object_mut().unwrap().shift_remove("createdAt");
        results.push((offer, draft, event));
    }
    assert_eq!(results[0], results[1]);
}

#[test]
fn calendar_invitation_review_and_apply_match_node() {
    let mut responses = Vec::new();
    for node in [true, false] {
        let fixture = Fixture::new("calendar-invitation");
        let service = Service::start(&mut if node {
            fixture.node("serve")
        } else {
            fixture.command(RUST)
        });
        let desktop = [
            ("Host", "localhost"),
            ("X-Desktop-Token", fixture.token.as_str()),
        ];
        let csrf: Value =
            serde_json::from_str(&service.request_path("GET", "/api/csrf", &desktop).2).unwrap();
        let auth = [
            desktop[0],
            desktop[1],
            ("X-CSRF-Token", csrf["csrf"].as_str().unwrap()),
        ];
        let base = "/api/calendar/invitations";
        let get = |id| {
            let (status, _, body) = service.request_path("GET", &format!("{base}/{id}"), &desktop);
            assert_eq!(status, 200, "{body}");
            serde_json::from_str::<Value>(&body).unwrap()
        };
        let review = get("notice");
        assert_eq!(review["eligible"], true);
        let mismatch = get("mismatch");
        assert_eq!(mismatch["eligible"], false);
        assert!(mismatch.get("review").is_none());
        let apply = format!("{base}/notice/apply");
        let mut input = serde_json::json!({"fingerprint":review["fingerprint"]});
        assert_eq!(
            service
                .request_body("POST", &apply, &auth, Some(&input.to_string()))
                .0,
            409
        );
        input["reviewToken"] = review["review"]["token"].clone();
        let (status, _, body) =
            service.request_body("POST", &apply, &auth, Some(&input.to_string()));
        assert_eq!(status, 200, "{body}");
        let applied: Value = serde_json::from_str(&body).unwrap();
        assert_eq!(applied["cancelled"], true);
        assert_eq!(
            service
                .request_body("POST", &apply, &auth, Some(&input.to_string()))
                .0,
            409
        );
        let current = get("notice")["review"]["current"].clone();
        assert_eq!(current["revision"], 2);
        assert_eq!(current["cancelled"], true);
        let prepare = |path: &str, input: Value| {
            let request = || service.request_body("POST", path, &auth, Some(&input.to_string()));
            let (status, _, body) = request();
            assert_eq!(status, 200, "{path}: {body}");
            let draft: Value = serde_json::from_str(&body).unwrap();
            let (status, _, replay) = request();
            assert_eq!(status, 200, "{path}: {replay}");
            assert_eq!(serde_json::from_str::<Value>(&replay).unwrap(), draft);
            let mut draft = draft.as_object().unwrap().clone();
            draft.shift_remove("id");
            draft.shift_remove("updatedAt");
            Value::Object(draft)
        };
        let outgoing = prepare(
            "/api/calendar/events/own-event/invitation",
            serde_json::json!({"revision":1,"method":"REQUEST"}),
        );
        assert_eq!(
            outgoing["invitation"]["attendees"][0]["email"],
            "guest@example.test"
        );
        let request = get("request");
        let google_reply = service.request_body(
            "POST",
            &format!("{base}/request/google-rsvp"),
            &auth,
            Some(&serde_json::json!({"fingerprint":request["fingerprint"],"response":"ACCEPTED","requestId":"2f2db13a-f141-4b69-975a-189bb84290e6"}).to_string()),
        );
        assert_eq!(google_reply.0, 409, "{}", google_reply.2);
        assert_eq!(
            serde_json::from_str::<Value>(&google_reply.2).unwrap()["error"],
            "No unique Google event matches. Prepare a local reply draft instead."
        );
        let reply = prepare(
            "/api/calendar/invitations/request/reply",
            serde_json::json!({"fingerprint":request["fingerprint"],"response":"ACCEPTED"}),
        );
        assert_eq!(reply["invitation"]["attendees"][0]["response"], "ACCEPTED");
        assert_eq!(
            get("request")["review"]["current"]["myResponse"],
            "accepted"
        );
        responses.push((review, mismatch, applied, outgoing, reply));
    }
    assert_eq!(responses[0], responses[1]);
}

#[test]
fn workspace_reads_and_conversations_match_node() {
    let fixture = Fixture::new("workspace");
    let node = Service::start(&mut fixture.node("serve"));
    let rust = Service::start(&mut fixture.command(RUST));
    let desktop = [
        ("Host", "localhost"),
        ("X-Desktop-Token", fixture.token.as_str()),
    ];
    for path in [
        "/api/workspace",
        "/api/agent/proposals",
        "/api/messages/source/conversation",
        "/api/messages/absent/conversation",
    ] {
        let (status, _, body) = node.request_path("GET", path, &desktop);
        assert_eq!(
            status,
            if path.contains("/absent/") { 400 } else { 200 },
            "{path}: {body}"
        );
        let (actual_status, _, actual) = rust.request_path("GET", path, &desktop);
        assert_eq!(actual_status, status, "{path}: {actual}");
        assert_eq!(
            serde_json::from_str::<Value>(&actual).unwrap(),
            serde_json::from_str::<Value>(&body).unwrap(),
            "{path}"
        );
    }
    let (_, _, body) = rust.request_path("GET", "/api/workspace", &desktop);
    let snapshot: Value = serde_json::from_str(&body).unwrap();
    assert_eq!(snapshot["commitments"][0]["sourceUnavailable"], false);
    assert_eq!(snapshot["commitments"][1]["sourceUnavailable"], true);
    assert_eq!(snapshot["proposals"][0]["sourceChanged"], false);
    assert_eq!(snapshot["proposals"][0]["origin"], "app");
    assert_eq!(snapshot["proposals"][1]["sourceChanged"], true);
    assert_eq!(snapshot["proposals"][2]["sourceChanged"], true);
    for service in [&node, &rust] {
        let csrf: Value =
            serde_json::from_str(&service.request_path("GET", "/api/csrf", &desktop).2).unwrap();
        let (status, _, body) = service.request_body(
            "POST",
            "/api/messages/source/conversation/expand",
            &[
                desktop[0],
                desktop[1],
                ("X-CSRF-Token", csrf["csrf"].as_str().unwrap()),
            ],
            Some("{}"),
        );
        assert_eq!(status, 400);
        assert_eq!(
            serde_json::from_str::<Value>(&body).unwrap(),
            serde_json::json!({"error":"On-demand expansion requires a Gmail conversation."})
        );
        let headers = [
            desktop[0],
            desktop[1],
            ("X-CSRF-Token", csrf["csrf"].as_str().unwrap()),
        ];
        let (status, _, _) = service.request_body(
            "POST",
            "/api/accounts/imap/sent/sync",
            &headers,
            Some(r#"{"bound":101}"#),
        );
        assert_eq!(status, 400);
        let (status, _, body) = service.request_body(
            "POST",
            "/api/accounts/imap/sent/sync",
            &headers,
            Some(r#"{"bound":2}"#),
        );
        assert_eq!(status, 200, "{body}");
        let mut coverage: Value = serde_json::from_str(&body).unwrap();
        assert!(
            coverage
                .as_object_mut()
                .unwrap()
                .remove("observedAt")
                .unwrap()
                .is_number()
        );
        assert_eq!(
            coverage,
            serde_json::json!({"accountId":"imap","count":0,"bound":2,"truncated":true,"error":"Sent import failed. Existing evidence is retained; coverage is unknown."})
        );
    }
}

#[test]
fn cached_attachment_download_matches_node() {
    for node in [true, false] {
        let fixture = Fixture::new("attachment-download");
        let service = Service::start(&mut if node {
            fixture.node("serve")
        } else {
            fixture.command(RUST)
        });
        let desktop = [
            ("Host", "localhost"),
            ("X-Desktop-Token", fixture.token.as_str()),
        ];
        let download = |id| {
            service.request_path(
                "GET",
                &format!("/api/messages/with-files/attachments/{id}"),
                &desktop,
            )
        };
        for file in ["direct", "chunked"] {
            let (status, headers, body) = download(file);
            assert_eq!(status, 200, "{body}");
            assert_eq!(body, "Synthetic attachment\n");
            assert!(headers.contains("content-type: application/octet-stream"));
            assert!(headers.contains(
                "content-disposition: attachment; filename*=utf-8''caf%c3%a9%20notes.txt"
            ));
            assert!(headers.contains("x-content-type-options: nosniff"));
            assert!(headers.contains("content-security-policy: default-src 'none'; sandbox"));
        }
        assert_eq!(download("missing").0, 404);
        assert_eq!(download("wrong-account").0, 404);
    }
}

#[test]
fn workspace_edits_match_node_source_and_revision_guards() {
    for node in [true, false] {
        let fixture = Fixture::new("work-sessions");
        let service = Service::start(&mut if node {
            fixture.node("serve")
        } else {
            fixture.command(RUST)
        });
        let desktop = [
            ("Host", "localhost"),
            ("X-Desktop-Token", fixture.token.as_str()),
        ];
        let csrf: Value =
            serde_json::from_str(&service.request_path("GET", "/api/csrf", &desktop).2).unwrap();
        let headers = [
            desktop[0],
            desktop[1],
            ("X-CSRF-Token", csrf["csrf"].as_str().unwrap()),
        ];
        let write = |method: &str, path: &str, body: Value, expected| {
            let (status, _, result) =
                service.request_body(method, path, &headers, Some(&body.to_string()));
            assert_eq!(status, expected, "{result}");
            serde_json::from_str::<Value>(&result).unwrap()
        };
        let project = write(
            "POST",
            "/api/projects",
            serde_json::json!({
                "name":"  Test Project  ", "sourceMailIds":["task-mail"]
            }),
            201,
        );
        assert_eq!(project["name"], "Test Project");
        assert_eq!(project["crossAccountConfirmed"], false);
        let project_id = project["id"].as_str().unwrap();
        let project_path = format!("/api/projects/{project_id}");
        let decision = write(
            "POST",
            &format!("{project_path}/decisions"),
            serde_json::json!({
                "text":"Synthetic decision", "sourceMailIds":["task-mail"]
            }),
            201,
        );
        assert_eq!(decision["projectId"], project_id);
        let project = write(
            "PATCH",
            &project_path,
            serde_json::json!({"name":"Renamed","revision":1}),
            200,
        );
        assert_eq!(project["revision"], 2);
        write(
            "PATCH",
            &project_path,
            serde_json::json!({"name":"Stale","revision":1}),
            409,
        );
        let task = write(
            "POST",
            "/api/commitments",
            serde_json::json!({
                "accountId":"imap", "sourceMailId":"task-mail", "text":"Synthetic task",
                "reason":"Synthetic reason", "status":"needs-work", "dueDate":"2025-07-04",
                "projectId":project_id
            }),
            201,
        );
        assert_eq!(task["dueAt"], 1751630400000_i64);
        assert_eq!(task["history"][0]["dueDate"], "2025-07-04");
        let task_path = format!("/api/commitments/{}", task["id"].as_str().unwrap());
        write(
            "PATCH",
            &task_path,
            serde_json::json!({"revision":1,"evidenceMailIds":["missing"]}),
            400,
        );
        let task = write(
            "PATCH",
            &task_path,
            serde_json::json!({"revision":1,"dueDate":null,"projectId":null}),
            200,
        );
        assert_eq!(task["revision"], 2);
        assert!(
            task.get("dueAt").is_none()
                && task.get("dueDate").is_none()
                && task.get("projectId").is_none()
        );
        assert_eq!(task["history"].as_array().unwrap().len(), 2);
    }
}

#[test]
fn saved_views_match_node_revision_guards() {
    for node in [true, false] {
        let fixture = Fixture::new("empty");
        let service = Service::start(&mut if node {
            fixture.node("serve")
        } else {
            fixture.command(RUST)
        });
        let desktop = [
            ("Host", "localhost"),
            ("X-Desktop-Token", fixture.token.as_str()),
        ];
        let csrf: Value =
            serde_json::from_str(&service.request_path("GET", "/api/csrf", &desktop).2).unwrap();
        let headers = [
            desktop[0],
            desktop[1],
            ("X-CSRF-Token", csrf["csrf"].as_str().unwrap()),
        ];
        let base = "/api/saved-views";
        let definition = serde_json::json!({
            "view":"inbox","tab":"primary","query":"café","accountFilter":"all",
            "labelFilter":"all","readFilter":"all","relevanceFilter":"all","sort":"newest",
        });
        let body = serde_json::json!({"name":"  Coffee  ","definition":definition}).to_string();
        assert_eq!(
            service.request_body("POST", base, &desktop, Some(&body)).0,
            403
        );
        let (status, _, body) = service.request_body("POST", base, &headers, Some(&body));
        assert_eq!(status, 201, "{body}");
        let view: Value = serde_json::from_str(&body).unwrap();
        assert_eq!(view["name"], "Coffee");
        assert_eq!(view["revision"], 1);
        assert_eq!(view["definition"], definition);
        let path = format!("{base}/{}", view["id"].as_str().unwrap());
        assert_eq!(
            service
                .request_body(
                    "PATCH",
                    &path,
                    &headers,
                    Some(r#"{"name":"Tea","revision":1}"#)
                )
                .0,
            200
        );
        assert_eq!(
            service
                .request_body("DELETE", &path, &headers, Some(r#"{"revision":1}"#))
                .0,
            409
        );
        let views: Value =
            serde_json::from_str(&service.request_path("GET", base, &desktop).2).unwrap();
        assert_eq!(views[0]["name"], "Tea");
        assert_eq!(views[0]["revision"], 2);
        assert_eq!(
            service
                .request_body("DELETE", &path, &headers, Some(r#"{"revision":2}"#))
                .0,
            200
        );
        assert_eq!(
            service
                .request_body("DELETE", &path, &headers, Some(r#"{"revision":2}"#))
                .0,
            404
        );
    }
}

#[test]
fn cached_search_matches_node() {
    let mut outputs = Vec::new();
    for node in [true, false] {
        let fixture = Fixture::new("search");
        let service = Service::start(&mut if node {
            fixture.node("serve")
        } else {
            fixture.command(RUST)
        });
        let headers = [
            ("Host", "localhost"),
            ("X-Desktop-Token", fixture.token.as_str()),
        ];
        let state: Value =
            serde_json::from_str(&service.request_path("GET", "/api/state", &headers).2).unwrap();
        let results: Vec<_> = [
            "subject:cafe account:cafe is:pinned",
            "body:\"blue grape\" -is:read",
            "is:read after:2023-01-01",
            "recepit",
            "synthetic account:cafe",
            "before:2023-02-31",
            "เกง",
            "\"",
        ]
        .into_iter()
        .map(|query| {
            let query_string: String = url::form_urlencoded::Serializer::new(String::new())
                .append_pair("query", query)
                .finish();
            let (status, _, body) = service.request_path(
                "GET",
                &format!("/api/messages/search?{query_string}"),
                &headers,
            );
            assert_eq!(status, 200, "{query}: {body}");
            let mut data: Value = serde_json::from_str(&body).unwrap();
            assert_eq!(data["mailCursor"], state["mailCursor"], "{query}");
            assert_eq!(data["draftToken"], state["draftToken"], "{query}");
            data.as_object_mut().unwrap().shift_remove("mailCursor");
            data.as_object_mut().unwrap().shift_remove("draftToken");
            data
        })
        .collect();
        assert_eq!(results[0]["matches"][0]["id"], "alpha");
        assert_eq!(results[2]["matches"][0]["id"], "beta");
        assert_eq!(results[3]["typos"], true);
        let matches = results[4]["matches"].as_array().unwrap();
        assert_eq!(matches.len(), 4);
        assert_eq!(matches[0]["id"], "alpha");
        assert!(
            matches[1..]
                .iter()
                .all(|item| item["kind"] == "draft" && item["accountId"] == "first")
        );
        assert!(results[5]["error"].is_string());
        assert_eq!(results[6]["matches"], serde_json::json!([]));
        outputs.push(results);
    }
    assert_eq!(outputs[0], outputs[1]);
}

#[test]
fn account_removal_matches_node_and_preserves_other_accounts() {
    for node in [true, false] {
        let fixture = Fixture::new("account-removal");
        let service = Service::start(&mut if node {
            fixture.node("serve")
        } else {
            fixture.command(RUST)
        });
        let desktop = [
            ("Host", "localhost"),
            ("X-Desktop-Token", fixture.token.as_str()),
        ];
        let csrf: Value =
            serde_json::from_str(&service.request_path("GET", "/api/csrf", &desktop).2).unwrap();
        let headers = [
            desktop[0],
            desktop[1],
            ("X-CSRF-Token", csrf["csrf"].as_str().unwrap()),
        ];
        let route = "/api/accounts/imap";
        assert_eq!(service.request_path("DELETE", route, &desktop).0, 403);
        let (status, _, body) = service.request_path("DELETE", route, &headers);
        assert_eq!(status, 200, "{body}");
        assert_eq!(service.request_path("DELETE", route, &headers).0, 400);
        let (_, _, body) = service.request("GET", &desktop);
        let bootstrap: Value = serde_json::from_str(&body).unwrap();
        assert_eq!(bootstrap["accounts"].as_array().unwrap().len(), 1);
        assert_eq!(bootstrap["accounts"][0]["id"], "other");
        let db = rusqlite::Connection::open(fixture.profile.join("mail.sqlite")).unwrap();
        let count = |sql: &str| db.query_row(sql, [], |row| row.get::<_, i64>(0)).unwrap();
        assert_eq!(count("SELECT COUNT(*) FROM attachment_chunks"), 0);
        assert_eq!(
            count("SELECT COUNT(*) FROM records WHERE kind='mail' AND id='with-files'"),
            0
        );
        assert_eq!(
            count("SELECT COUNT(*) FROM records WHERE kind='mail' AND id='retained'"),
            1
        );
        assert_eq!(
            count("SELECT COUNT(*) FROM records WHERE kind='attachment'"),
            1
        );
    }
}

#[test]
fn account_names_match_node_and_do_not_expose_credentials() {
    for node in [true, false] {
        let fixture = Fixture::new("draft-reads");
        let mut command = if node {
            fixture.node("serve")
        } else {
            fixture.command(RUST)
        };
        let service = Service::start(&mut command);
        let desktop = [
            ("Host", "localhost"),
            ("X-Desktop-Token", fixture.token.as_str()),
        ];
        let csrf: Value =
            serde_json::from_str(&service.request_path("GET", "/api/csrf", &desktop).2).unwrap();
        let headers = [
            desktop[0],
            desktop[1],
            ("X-CSRF-Token", csrf["csrf"].as_str().unwrap()),
        ];
        let route = "/api/accounts/first";
        let rename = |body| service.request_body("PATCH", route, &headers, Some(body));
        let account = || {
            let (status, _, body) = service.request_path("GET", "/api/bootstrap", &desktop);
            assert_eq!(status, 200, "{body}");
            serde_json::from_str::<Value>(&body).unwrap()["accounts"]
                .as_array()
                .unwrap()
                .iter()
                .find(|account| account["id"] == "first")
                .unwrap()
                .clone()
        };
        let original = account();
        assert!(original.get("credentials").is_none());
        assert_eq!(
            service
                .request_body("PATCH", route, &desktop, Some(r#"{"name":"Work"}"#))
                .0,
            403
        );
        assert_eq!(rename(r#"{"name":"Work\u202e"}"#).0, 400);
        assert_eq!(rename(r#"{"name":"Work","credentials":{}}"#).0, 400);
        assert_eq!(account(), original);
        let (status, _, body) = rename(r#"{"name":"  Work 東京  "}"#);
        assert_eq!(status, 200, "{body}");
        let mut expected = original.clone();
        expected["name"] = "Work 東京".into();
        assert_eq!(account(), expected);
        assert_eq!(rename(r#"{"name":"   "}"#).0, 200);
        assert_eq!(account(), original);
    }
}

#[test]
fn calendar_selection_invalidates_cached_windows_and_operations_hide_internal_fields() {
    for node in [true, false] {
        let fixture = Fixture::new("calendar-selection");
        let mut command = if node {
            fixture.node("serve")
        } else {
            fixture.command(RUST)
        };
        let service = Service::start(&mut command);
        let desktop = [
            ("Host", "localhost"),
            ("X-Desktop-Token", fixture.token.as_str()),
        ];
        let (status, _, body) = service.request_path(
            "GET",
            "/api/calendar/operations?eventId=synthetic",
            &desktop,
        );
        assert_eq!(status, 200, "{body}");
        assert_eq!(
            serde_json::from_str::<Value>(&body).unwrap(),
            serde_json::json!([{"id":"operation","kind":"google-insert","state":"unknown"}])
        );
        let range = "/api/calendar/events?from=2025-07-01T00:00:00Z&to=2025-08-02T00:00:00Z";
        let current = || {
            let (status, _, body) = service.request_path("GET", range, &desktop);
            assert_eq!(status, 200, "{body}");
            serde_json::from_str::<Value>(&body).unwrap()["google"][0].clone()
        };
        assert_eq!(current()["syncedAt"], 1);
        let csrf: Value =
            serde_json::from_str(&service.request_path("GET", "/api/csrf", &desktop).2).unwrap();
        let headers = [
            desktop[0],
            desktop[1],
            ("X-CSRF-Token", csrf["csrf"].as_str().unwrap()),
        ];
        let select = |input| {
            service.request_body("PATCH", "/api/calendar/google/gmail", &headers, Some(input))
        };
        for (path, input, expected) in [
            (
                "/api/calendar/google/gmail/rsvp",
                r#"{"eventId":"absent","response":"accepted","requestId":"2f2db13a-f141-4b69-975a-189bb84290e6"}"#,
                "Sync this account before responding.",
            ),
            (
                "/api/calendar/events/absent/google",
                r#"{"revision":1}"#,
                "Choose a connected Gmail account on this event first.",
            ),
        ] {
            let (status, _, body) = service.request_body("POST", path, &headers, Some(input));
            assert_eq!(status, 409, "{body}");
            assert_eq!(
                serde_json::from_str::<Value>(&body).unwrap()["error"],
                expected
            );
        }
        assert_eq!(select(r#"{"selectedIds":["unlisted"]}"#).0, 400);
        assert_eq!(current()["syncedAt"], 1);
        assert_eq!(select(r#"{"selectedIds":["main","main"]}"#).0, 200);
        let calendar = current();
        assert_eq!(calendar["selectedIds"], serde_json::json!(["main"]));
        assert_eq!(calendar["syncedAt"], 0);
        assert_eq!(calendar["stale"], true);
        let input = r#"{"from":"2025-07-01T00:00:00Z","to":"2025-08-02T00:00:00Z"}"#;
        let (status, _, body) = service.request_body(
            "POST",
            "/api/calendar/google/absent/sync",
            &headers,
            Some(input),
        );
        assert_eq!(status, 404, "{body}");
        assert_eq!(
            serde_json::from_str::<Value>(&body).unwrap()["error"],
            "Choose a Gmail account."
        );
    }
}

#[test]
fn work_sessions_match_node_overlap_and_replay_guards() {
    let mut outcomes = Vec::new();
    for node in [true, false] {
        let fixture = Fixture::new("work-sessions");
        let mut command = if node {
            fixture.node("serve")
        } else {
            fixture.command(RUST)
        };
        let service = Service::start(&mut command);
        let desktop = [
            ("Host", "localhost"),
            ("X-Desktop-Token", fixture.token.as_str()),
        ];
        let csrf: Value =
            serde_json::from_str(&service.request_path("GET", "/api/csrf", &desktop).2).unwrap();
        let headers = [
            desktop[0],
            desktop[1],
            ("X-CSRF-Token", csrf["csrf"].as_str().unwrap()),
        ];
        let route = "/api/calendar/work-sessions";
        let mut input = serde_json::json!({
            "id":"bdc635ad-7acf-4639-a481-5b4f1ba40239","commitmentId":"task","commitmentRevision":1,
            "start":"2025-07-05T01:00:00Z","end":"2025-07-05T02:00:00Z","busy":true,"timeZone":"America/New_York"
        });
        let write = |method, path, body: &Value| {
            service.request_body(method, path, &headers, Some(&body.to_string()))
        };
        assert_eq!(write("POST", route, &input).0, 409);
        input["busy"] = false.into();
        let (status, _, created) = write("POST", route, &input);
        assert_eq!(status, 201, "{created}");
        let id = input["id"].as_str().unwrap();
        let resource = format!("{route}/{id}");
        let finish = format!("{resource}/finish");
        assert_eq!(
            write("POST", &finish, &serde_json::json!({"revision":1})).0,
            200
        );
        assert_eq!(
            write("DELETE", &resource, &serde_json::json!({"revision":1})).0,
            409
        );
        assert_eq!(
            write("DELETE", &resource, &serde_json::json!({"revision":2})).0,
            200
        );
        let (status, _, replay) = write("POST", route, &input);
        assert_eq!(status, 200, "{replay}");
        let (status, _, list) =
            service.request_path("GET", &format!("{route}?commitmentId=task"), &desktop);
        assert_eq!(status, 200, "{list}");
        assert_eq!(
            serde_json::from_str::<Value>(&list).unwrap(),
            serde_json::json!({"sessions":[],"available":true})
        );
        let normalize = |body: &str| {
            let mut event: Value = serde_json::from_str(body).unwrap();
            event.as_object_mut().unwrap().shift_remove("updatedAt");
            event
        };
        let replay = normalize(&replay);
        assert_eq!(replay["workSession"]["status"], "removed");
        outcomes.push((normalize(&created), replay));
    }
    assert_eq!(outcomes[0], outcomes[1]);
}

#[test]
fn account_connection_guards_match_node_without_contacting_providers() {
    for node in [true, false] {
        let fixture = Fixture::new("attachment-download");
        let service = Service::start(&mut if node {
            fixture.node("serve")
        } else {
            fixture.command(RUST)
        });
        let auth = [
            ("Host", "localhost"),
            ("X-Desktop-Token", fixture.token.as_str()),
        ];
        let csrf: Value =
            serde_json::from_str(&service.request_path("GET", "/api/csrf", &auth).2).unwrap();
        let auth = [
            auth[0],
            auth[1],
            ("X-CSRF-Token", csrf["csrf"].as_str().unwrap()),
        ];
        let post = |path, body, expected, error| {
            let (status, _, body) = service.request_body("POST", path, &auth, Some(body));
            assert_eq!(status, expected, "{body}");
            assert!(body.contains(error), "{body}");
        };
        post(
            "/api/accounts/imap",
            r#"{"provider":"gmail-imap","email":"new@example.test","password":"invalid"}"#,
            400,
            "16-letter Google app password",
        );
        post(
            "/api/accounts/imap",
            r#"{"provider":"imap","email":"new@example.test","password":"synthetic"}"#,
            400,
            "Enter both IMAP and SMTP server names",
        );
        post(
            "/api/accounts/imap",
            r#"{"provider":"fastmail","email":"Fixture@example.test","password":"synthetic"}"#,
            400,
            "already connected using another connection method",
        );
        post(
            "/api/accounts/missing/reconnect",
            "{}",
            404,
            "Account not found",
        );
        post(
            "/api/accounts/imap/reconnect",
            r#"{"email":"new@example.test"}"#,
            400,
            "Retry uses the saved account credentials",
        );
    }
}

#[test]
fn cached_content_and_recovery_guards_match_node() {
    for node in [true, false] {
        let fixture = Fixture::new("message-content");
        let service = Service::start(&mut if node {
            fixture.node("serve")
        } else {
            fixture.command(RUST)
        });
        let auth = [
            ("Host", "localhost"),
            ("X-Desktop-Token", fixture.token.as_str()),
        ];
        let csrf: Value =
            serde_json::from_str(&service.request_path("GET", "/api/csrf", &auth).2).unwrap();
        let auth = [
            auth[0],
            auth[1],
            ("X-CSRF-Token", csrf["csrf"].as_str().unwrap()),
        ];
        for (method, path, status, expected) in [
            (
                "POST",
                "/api/messages/cached/content",
                200,
                serde_json::json!({"html":"<p>Cached content</p>","images":[],"attachments":[]}),
            ),
            (
                "POST",
                "/api/messages/cached/attachments/missing/download",
                400,
                serde_json::json!({"error":"Attachment metadata unavailable. The message may not have been parsed."}),
            ),
            (
                "POST",
                "/api/messages/cached/images",
                200,
                serde_json::json!({"images":[]}),
            ),
            (
                "POST",
                "/api/messages/archived/content",
                400,
                serde_json::json!({"error":"Content is unavailable for this older archived IMAP email."}),
            ),
            (
                "GET",
                "/api/messages/cached/remote-image?src=https%3A%2F%2Fimages.example.com%2Fmissing",
                404,
                serde_json::json!({"error":"This email does not contain that image."}),
            ),
        ] {
            let (actual, _, body) = service.request_path(method, path, &auth);
            assert_eq!(actual, status, "{path}: {body}");
            assert_eq!(serde_json::from_str::<Value>(&body).unwrap(), expected);
        }
    }
}

#[test]
fn provider_search_rejects_device_only_terms_and_missing_accounts() {
    for node in [true, false] {
        let fixture = Fixture::new("unsubscribe");
        let service = Service::start(&mut if node {
            fixture.node("serve")
        } else {
            fixture.command(RUST)
        });
        let auth = [
            ("Host", "localhost"),
            ("X-Desktop-Token", fixture.token.as_str()),
        ];
        let csrf: Value =
            serde_json::from_str(&service.request_path("GET", "/api/csrf", &auth).2).unwrap();
        let auth = [
            auth[0],
            auth[1],
            ("X-CSRF-Token", csrf["csrf"].as_str().unwrap()),
        ];
        for (query, expected) in [
            (
                "account:work is:pinned",
                "Add a search term the provider can match.",
            ),
            ("subject:invoice", "Account not found."),
        ] {
            let input = serde_json::json!({"query":query}).to_string();
            let (status, _, body) =
                service.request_body("POST", "/api/accounts/missing/search", &auth, Some(&input));
            assert_eq!(status, 400, "{body}");
            let body: Value = serde_json::from_str(&body).unwrap();
            assert_eq!(body["error"], expected);
        }
    }
}

#[test]
fn unsubscribe_requires_current_confirmation_and_creates_only_a_draft() {
    for node in [true, false] {
        let fixture = Fixture::new("unsubscribe");
        let service = Service::start(&mut if node {
            fixture.node("serve")
        } else {
            fixture.command(RUST)
        });
        let auth = [
            ("Host", "localhost"),
            ("X-Desktop-Token", fixture.token.as_str()),
        ];
        let csrf: Value =
            serde_json::from_str(&service.request_path("GET", "/api/csrf", &auth).2).unwrap();
        let auth = [
            auth[0],
            auth[1],
            ("X-CSRF-Token", csrf["csrf"].as_str().unwrap()),
        ];
        let request = |path, input: Value, expected| {
            let (status, _, body) =
                service.request_body("POST", path, &auth, Some(&input.to_string()));
            assert_eq!(status, expected, "{path}: {body}");
            serde_json::from_str::<Value>(&body).unwrap()
        };
        let action = serde_json::json!({"kind":"mailto","address":"list@example.test","subject":"Unsubscribe","body":"Please remove me."});
        let path = "/api/messages/subscription/unsubscribe";
        request(
            path,
            serde_json::json!({"confirmed":false,"expected":action}),
            400,
        );
        let mut stale = action.clone();
        stale["address"] = "other@example.test".into();
        request(
            path,
            serde_json::json!({"confirmed":true,"expected":stale}),
            409,
        );
        request(
            "/api/messages/missing/unsubscribe",
            serde_json::json!({"confirmed":true,"expected":action}),
            404,
        );
        let result = request(
            path,
            serde_json::json!({"confirmed":true,"expected":action}),
            200,
        );
        assert_eq!(result["kind"], "draft");
        assert_eq!(result["draft"]["accountId"], "imap");
        assert_eq!(
            result["draft"]["to"],
            serde_json::json!(["list@example.test"])
        );
        assert_eq!(result["draft"]["subject"], action["subject"]);
        assert_eq!(result["draft"]["body"], action["body"]);
        let (status, _, drafts) = service.request_path("GET", "/api/accounts/imap/drafts", &auth);
        assert_eq!(status, 200);
        assert_eq!(
            serde_json::from_str::<Value>(&drafts)
                .unwrap()
                .as_array()
                .unwrap()
                .len(),
            1
        );
    }
}

#[test]
fn forward_uses_html_only_when_cached_plain_text_is_missing_like_node() {
    let run = |node| {
        let fixture = Fixture::new("forward-html");
        let service = Service::start(&mut if node {
            fixture.node("serve")
        } else {
            fixture.command(RUST)
        });
        let auth = [
            ("Host", "localhost"),
            ("X-Desktop-Token", fixture.token.as_str()),
        ];
        let csrf: Value =
            serde_json::from_str(&service.request_path("GET", "/api/csrf", &auth).2).unwrap();
        let auth = [
            auth[0],
            auth[1],
            ("X-CSRF-Token", csrf["csrf"].as_str().unwrap()),
        ];
        [
            ("plain-forward", "\n\n  "),
            ("html-forward", "\n\nComplete & formatted\nsecond line"),
            ("preview-forward", "\n\nPreview"),
        ]
        .map(|(id, expected)| {
            let path = format!("/api/messages/{id}/forward");
            let (status, _, body) = service.request_body("POST", &path, &auth, Some("{}"));
            assert_eq!(status, 201, "{body}");
            let mut draft: Value = serde_json::from_str(&body).unwrap();
            assert!(
                draft["body"].as_str().unwrap().ends_with(expected),
                "{draft}"
            );
            for field in ["id", "updatedAt"] {
                draft.as_object_mut().unwrap().shift_remove(field);
            }
            draft
        })
    };
    assert_eq!(run(true), run(false));
}

#[test]
fn forward_batch_and_assistant_grants_match_node() {
    for node in [true, false] {
        let fixture = Fixture::new("attachment-download");
        let service = Service::start(&mut if node {
            fixture.node("serve")
        } else {
            fixture.command(RUST)
        });
        let auth = [
            ("Host", "localhost"),
            ("X-Desktop-Token", fixture.token.as_str()),
        ];
        let csrf: Value =
            serde_json::from_str(&service.request_path("GET", "/api/csrf", &auth).2).unwrap();
        let auth = [
            auth[0],
            auth[1],
            ("X-CSRF-Token", csrf["csrf"].as_str().unwrap()),
        ];
        let request = |method, path: &str, body: Option<&str>, status| {
            let (actual, _, body) = service.request_body(method, path, &auth, body);
            assert_eq!(actual, status, "{path}: {body}");
            serde_json::from_str::<Value>(&body).unwrap()
        };
        let draft = request("POST", "/api/messages/with-files/forward", Some("{}"), 201);
        assert_eq!(draft["accountId"], "imap");
        assert_eq!(draft["revision"], 1);
        assert_eq!(draft["to"], serde_json::json!([]));
        assert!(draft["subject"].as_str().unwrap().starts_with("Fwd: "));
        assert!(
            draft["body"]
                .as_str()
                .unwrap()
                .contains("Synthetic body not in summary")
        );
        assert_eq!(draft["attachments"].as_array().unwrap().len(), 2);
        let batch = request(
            "POST",
            "/api/messages/batch",
            Some(
                r#"{"items":[{"id":"with-files","accountId":"imap"},{"id":"missing","accountId":"imap"}],"operation":{"action":"pin"}}"#,
            ),
            200,
        );
        assert_eq!(
            batch,
            serde_json::json!({"results":[{"id":"with-files","accountId":"imap","status":"done"},{"id":"missing","accountId":"imap","status":"failed"}]})
        );
        let grant = request(
            "POST",
            "/api/agent/grants",
            Some(r#"{"name":" Synthetic assistant ","accountIds":["imap"]}"#),
            201,
        );
        assert_eq!(grant["name"], "Synthetic assistant");
        assert_eq!(grant["token"].as_str().unwrap().len(), 64);
        assert_eq!(
            grant["tools"],
            serde_json::json!([
                "list_accounts",
                "list_emails",
                "search_emails",
                "read_email",
                "get_thread"
            ])
        );
        assert_eq!(
            request("GET", "/api/agent/grants", None, 200),
            serde_json::json!([grant])
        );
        let path = format!("/api/agent/grants/{}", grant["id"].as_str().unwrap());
        let provider = format!("{path}/provider");
        let automation = format!("{path}/automation");
        assert_eq!(request("GET", &provider, None, 200), Value::Null);
        assert_eq!(request("GET", &automation, None, 200), Value::Null);
        let saved = request(
            "PUT",
            &provider,
            Some(
                r#"{"provider":"custom","baseURL":"https://provider.example.test/v1/","model":" fixture ","apiKey":"synthetic-key","revision":null}"#,
            ),
            200,
        );
        assert_eq!(saved["baseURL"], "https://provider.example.test/v1");
        assert_eq!(saved["model"], "fixture");
        assert_eq!(saved["hasKey"], true);
        assert!(saved.get("apiKey").is_none());
        assert_eq!(request("GET", &provider, None, 200), saved);
        let changed =
            serde_json::json!({"provider":"openai","model":"fixture","revision":saved["revision"]})
                .to_string();
        request("PUT", &provider, Some(&changed), 400);
        assert_eq!(request("GET", &provider, None, 200), saved);
        let settings = r#"{"enabled":true,"scope":"important","instruction":"","dailyLimit":20,"revision":null}"#;
        request("PUT", &automation, Some(settings), 403);
        request(
            "PATCH",
            &path,
            Some(r#"{"tools":["read_email","propose_draft"]}"#),
            200,
        );
        let options = request("PUT", &automation, Some(settings), 200);
        assert_eq!(options["enabled"], true);
        assert_eq!(request("GET", &automation, None, 200), options);
        request("PUT", &automation, Some(settings), 409);
        let revision = serde_json::json!({"revision":saved["revision"]}).to_string();
        assert_eq!(
            request("DELETE", &provider, Some(&revision), 200),
            serde_json::json!({"ok":true})
        );
        assert_eq!(request("GET", &provider, None, 200), Value::Null);
        assert_eq!(
            request(
                "PATCH",
                &path,
                Some(r#"{"tools":["read_email","read_email"]}"#),
                200
            )["tools"],
            serde_json::json!(["read_email"])
        );
        assert_eq!(request("GET", &automation, None, 200)["enabled"], false);
        assert_eq!(
            request("DELETE", &path, None, 200),
            serde_json::json!({"ok":true})
        );
        assert_eq!(
            request("GET", "/api/agent/grants", None, 200),
            serde_json::json!([])
        );
    }
}

#[test]
fn upload_and_storage_maintenance_follow_the_node_contract() {
    for node in [true, false] {
        let fixture = Fixture::new("storage-maintenance");
        let service = Service::start(&mut if node {
            fixture.node("serve")
        } else {
            fixture.command(RUST)
        });
        let auth = [
            ("Host", "localhost"),
            ("X-Desktop-Token", fixture.token.as_str()),
        ];
        let csrf: Value =
            serde_json::from_str(&service.request_path("GET", "/api/csrf", &auth).2).unwrap();
        let auth = [
            auth[0],
            auth[1],
            ("X-CSRF-Token", csrf["csrf"].as_str().unwrap()),
        ];
        let upload_headers = [
            auth[0],
            auth[1],
            auth[2],
            ("Content-Type", "application/octet-stream"),
        ];
        let (status, _, body) = service.request_body(
            "POST",
            "/api/accounts/imap/attachments?filename=caf%C3%A9.txt&contentType=text%2Fplain",
            &upload_headers,
            Some("synthetic attachment contents"),
        );
        assert_eq!(status, 201, "{body}");
        let done: Value = serde_json::from_str(&body).unwrap();
        assert_eq!(done["filename"], "café.txt");
        assert_eq!(done["contentType"], "text/plain");
        assert_eq!(done["size"], "synthetic attachment contents".len());
        assert!(done["id"].is_string());
        assert_eq!(
            service
                .request_body("POST", "/api/storage/compact", &auth, Some("{}"))
                .0,
            400
        );
        let (status, _, body) = service.request_body(
            "POST",
            "/api/storage/compact",
            &auth,
            Some(r#"{"confirm":true}"#),
        );
        assert_eq!(status, 200, "{body}");
        let done: Value = serde_json::from_str(&body).unwrap();
        assert_eq!(done["removedAttachments"], 1);
        assert!(done["vacuumed"].is_boolean());
        assert!(done["beforeBytes"].as_u64().unwrap() >= done["afterBytes"].as_u64().unwrap());
        assert_eq!(
            service
                .request_path("GET", "/api/messages/with-files/attachments/direct", &auth)
                .2,
            "Synthetic attachment\n"
        );
    }
}

#[test]
fn teaching_rules_matches_node_and_requires_current_preview() {
    use serde_json::json;
    let mut previews = Vec::new();
    for node in [true, false] {
        let fixture = Fixture::new("sorting");
        let service = Service::start(&mut if node {
            fixture.node("serve")
        } else {
            fixture.command(RUST)
        });
        let desktop = [
            ("Host", "localhost"),
            ("X-Desktop-Token", fixture.token.as_str()),
        ];
        let csrf: Value =
            serde_json::from_str(&service.request_path("GET", "/api/csrf", &desktop).2).unwrap();
        let headers = [
            desktop[0],
            desktop[1],
            ("X-CSRF-Token", csrf["csrf"].as_str().unwrap()),
        ];
        let post = |path: &str, input: &Value, expected| {
            let (status, _, body) =
                service.request_body("POST", path, &headers, Some(&input.to_string()));
            assert_eq!(status, expected, "{body}");
            serde_json::from_str::<Value>(&body).unwrap()
        };
        let mut input = json!({"sender":"sender@example.test","accountId":"imap","instruction":"  Synthetic Teach rule  ","category":"important","relevance":3,"condition":{"contains":"invoice","field":"subject"}});
        let preview = post("/api/rules/preview", &input, 200);
        assert_eq!(preview["count"], 1);
        assert_eq!(preview["examples"][0]["id"], "invoice");
        assert_eq!(preview["rule"]["instruction"], "Synthetic Teach rule");
        input["previewDigest"] = preview["digest"].clone();
        input["applyExisting"] = true.into();
        let mut changed = input.clone();
        changed["instruction"] = "Changed rule".into();
        post("/api/rules", &changed, 409);
        assert_eq!(post("/api/rules", &input, 200), json!({"ok":true}));
        post("/api/rules", &input, 409);
        let state: Value =
            serde_json::from_str(&service.request_path("GET", "/api/state", &desktop).2).unwrap();
        let invoice = state["messages"]
            .as_array()
            .unwrap()
            .iter()
            .find(|mail| mail["id"] == "invoice")
            .unwrap();
        assert_eq!(invoice["reason"], "Synthetic Teach rule");
        previews.push(preview);
    }
    assert_eq!(previews[0], previews[1]);
}

#[test]
fn deleting_rules_reclassifies_only_matching_mail_with_node_priority() {
    let mut outcomes = Vec::new();
    for node in [true, false] {
        let fixture = Fixture::new("sorting");
        let mut command = if node {
            fixture.node("serve")
        } else {
            fixture.command(RUST)
        };
        let service = Service::start(&mut command);
        let desktop = [
            ("Host", "localhost"),
            ("X-Desktop-Token", fixture.token.as_str()),
        ];
        let csrf: Value =
            serde_json::from_str(&service.request_path("GET", "/api/csrf", &desktop).2).unwrap();
        let headers = [
            desktop[0],
            desktop[1],
            ("X-CSRF-Token", csrf["csrf"].as_str().unwrap()),
        ];
        let read = || {
            let (status, _, body) = service.request_path("GET", "/api/state", &desktop);
            assert_eq!(status, 200, "{body}");
            let state: Value = serde_json::from_str(&body).unwrap();
            state["messages"]
                .as_array()
                .unwrap()
                .iter()
                .map(|mail| {
                    (
                        mail["id"].as_str().unwrap().to_owned(),
                        mail["reason"].as_str().unwrap().to_owned(),
                    )
                })
                .collect::<std::collections::BTreeMap<_, _>>()
        };
        assert_eq!(
            service
                .request_path("DELETE", "/api/rules/teach", &desktop)
                .0,
            403
        );
        assert_eq!(
            service
                .request_path("DELETE", "/api/rules/teach", &headers)
                .0,
            200
        );
        let after_teach = read();
        assert_eq!(after_teach["invoice"], "Assistant rule");
        assert_eq!(after_teach["sale"], "Newsletter or promotion");
        assert_eq!(after_teach["unrelated"], "");
        assert_eq!(
            service
                .request_path("DELETE", "/api/rules/assistant", &headers)
                .0,
            200
        );
        let after_assistant = read();
        assert_eq!(after_assistant["invoice"], "May need your attention");
        outcomes.push((after_teach, after_assistant));
    }
    assert_eq!(outcomes[0], outcomes[1]);
}

#[test]
fn saved_contacts_match_node_guards_and_persist_in_the_encrypted_profile() {
    for node in [true, false] {
        let fixture = Fixture::new("draft-mutations");
        let mut command = if node {
            fixture.node("serve")
        } else {
            fixture.command(RUST)
        };
        let service = Service::start(&mut command);
        let route = "/api/contacts";
        let desktop = [
            ("Host", "localhost"),
            ("X-Desktop-Token", fixture.token.as_str()),
        ];
        let csrf: Value =
            serde_json::from_str(&service.request_path("GET", "/api/csrf", &desktop).2).unwrap();
        let headers = [
            desktop[0],
            desktop[1],
            ("X-CSRF-Token", csrf["csrf"].as_str().unwrap()),
        ];
        let input = r#"{"name":"  Synthetic Person  ","email":"synthetic@example.test","accountId":"first"}"#;
        assert_eq!(service.request_path("GET", route, &desktop[..1]).0, 403);
        assert_eq!(
            service.request_body("POST", route, &desktop, Some(input)).0,
            403
        );
        let (status, _, body) = service.request_body("POST", route, &headers, Some(input));
        assert_eq!(status, 201, "{body}");
        let original: Value = serde_json::from_str(&body).unwrap();
        assert_eq!(original["name"], "Synthetic Person");
        assert_eq!(original["kind"], "saved");
        assert_eq!(original["accountId"], "first");
        let id = original["id"].as_str().unwrap();
        let resource = format!("{route}/{id}");
        let duplicate = r#"{"name":"","email":"SYNTHETIC@example.test","accountId":"first"}"#;
        assert_eq!(
            service
                .request_body("POST", route, &headers, Some(duplicate))
                .0,
            409
        );
        let suggestions = "/api/contacts/suggestions?query=person&accountId=first";
        let (status, _, body) = service.request_path("GET", suggestions, &desktop);
        assert_eq!(status, 200);
        assert_eq!(
            serde_json::from_str::<Value>(&body).unwrap(),
            serde_json::json!([original])
        );
        let edited = r#"{"name":"Synthetic Updated","email":"updated@example.test"}"#;
        assert_eq!(
            service
                .request_body("PUT", &resource, &headers, Some(edited))
                .0,
            200
        );
        drop(service);
        let service = Service::start(&mut command);
        let persisted: Value =
            serde_json::from_str(&service.request_path("GET", route, &desktop).2).unwrap();
        assert_eq!(persisted["saved"][0]["id"], id);
        assert_eq!(persisted["saved"][0]["email"], "updated@example.test");
        let csrf: Value =
            serde_json::from_str(&service.request_path("GET", "/api/csrf", &desktop).2).unwrap();
        let headers = [
            desktop[0],
            desktop[1],
            ("X-CSRF-Token", csrf["csrf"].as_str().unwrap()),
        ];
        let import = serde_json::json!({"accountId":"first","format":"csv",
            "content":"Name,E-mail 1 - Value\nChanged,updated@example.test\nFresh,fresh@example.test\nBad,invalid"});
        let preview_path = "/api/contacts/import/preview";
        let commit_path = "/api/contacts/import";
        let (status, _, body) =
            service.request_body("POST", preview_path, &headers, Some(&import.to_string()));
        assert_eq!(status, 200, "{body}");
        let preview: Value = serde_json::from_str(&body).unwrap();
        assert_eq!(preview["added"], 1);
        assert_eq!(preview["changed"], 1);
        assert_eq!(preview["skipped"], 1);
        assert_eq!(
            service.request_path("GET", route, &desktop).2,
            persisted.to_string()
        );
        let mut stale = import.clone();
        stale["revision"] = "0".repeat(64).into();
        assert_eq!(
            service
                .request_body("POST", commit_path, &headers, Some(&stale.to_string()))
                .0,
            409
        );
        let mut commit = import;
        commit["revision"] = preview["revision"].clone();
        assert_eq!(
            service
                .request_body("POST", commit_path, &headers, Some(&commit.to_string()))
                .0,
            200
        );
        assert_eq!(service.request_path("DELETE", &resource, &headers).0, 200);
        assert_eq!(service.request_path("DELETE", &resource, &headers).0, 404);
    }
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
        let oauth_events = fixture.temp.path().join("oauth-events.jsonl");
        command
            .env("SYNTHETIC_OAUTH_EVENTS", &oauth_events)
            .env("GOOGLE_CLIENT_ID", "synthetic-client")
            .env("GOOGLE_CLIENT_SECRET", "synthetic-only");
        let service = Service::start(&mut command);
        let public = [("Host", "localhost")];
        let mut events = if node {
            None
        } else {
            assert_eq!(
                service
                    .request_path("GET", "/api/desktop/events", &public)
                    .0,
                403
            );
            Some(service.desktop_events(&fixture.token))
        };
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
        let reported = if let Some(events) = &mut events {
            let (name, data) = next_event(events);
            assert_eq!(name, "oauth");
            data
        } else {
            serde_json::from_slice(&std::fs::read(&oauth_events).unwrap()).unwrap()
        };
        assert_eq!(reported, "Google sign-in was cancelled.");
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
fn desktop_draft_mutations_notify_after_commit_like_node() {
    for node in [true, false] {
        let fixture = Fixture::new("draft-mutations");
        let changes = fixture.temp.path().join("mail-changed.jsonl");
        let service = Service::start(&mut if node {
            let mut command = fixture.node("serve");
            command.env("SYNTHETIC_MAIL_CHANGED_EVENTS", &changes);
            command
        } else {
            fixture.command(RUST)
        });
        let mut events = (!node).then(|| service.desktop_events(&fixture.token));
        let mut headers = vec![
            ("Host", "localhost"),
            ("X-Desktop-Token", fixture.token.as_str()),
        ];
        let (_, _, csrf) = service.request_path("GET", "/api/csrf", &headers);
        let csrf: Value = serde_json::from_str(&csrf).unwrap();
        headers.push(("X-CSRF-Token", csrf["csrf"].as_str().unwrap()));
        let write = |method, path, input: &Value, expected_status| {
            let (status, _, body) =
                service.request_body(method, path, &headers, Some(&input.to_string()));
            assert_eq!(status, expected_status, "{method} {path}: {body}");
            serde_json::from_str::<Value>(&body).unwrap()
        };
        let state = || {
            let (status, _, body) = service.request_path("GET", "/api/state", &headers[..2]);
            assert_eq!(status, 200, "{body}");
            serde_json::from_str::<Value>(&body).unwrap()
        };
        let initial = state();
        let initial_count = initial["draftCount"].as_u64().unwrap();
        let mut expected_callbacks = String::new();
        let mut changed = |count| {
            if let Some(events) = &mut events {
                assert_eq!(next_event(events), ("mail-changed".into(), Value::Null));
            } else {
                expected_callbacks.push_str("[]\n");
                assert_eq!(
                    std::fs::read_to_string(&changes).unwrap(),
                    expected_callbacks
                );
            }
            let state = state();
            assert_eq!(state["draftCount"], initial_count + count);
            state["draftToken"].clone()
        };

        let base = "/api/accounts/first/drafts";
        let mut content = serde_json::json!({"to":["synthetic@example.test"],"subject":"Subject","body":"Synthetic body"});
        let draft = write("POST", base, &content, 201);
        let created = changed(1);
        assert_ne!(created, initial["draftToken"]);
        let path = format!("{base}/{}", draft["id"].as_str().unwrap());
        content["revision"] = 1.into();
        content["body"] = "Updated synthetic body".into();
        write("PUT", &path, &content, 200);
        let saved = changed(1);
        assert_ne!(saved, created);
        write("DELETE", &path, &serde_json::json!({"revision":1}), 409);
        write("DELETE", &path, &serde_json::json!({"revision":2}), 200);
        assert_ne!(changed(0), saved);

        content.as_object_mut().unwrap().shift_remove("revision");
        let draft = write("POST", base, &content, 201);
        let created = changed(1);
        content["accountId"] = "first".into();
        let scheduled = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_millis() as u64
            + 60_000;
        let queued = write(
            "POST",
            "/api/send",
            &serde_json::json!({
                "payload":content,"sourceDraftId":draft["id"],"sourceRevision":1,"scheduleAt":scheduled
            }),
            202,
        );
        changed(1);
        let path = format!("/api/outbox/{}", queued["entry"]["id"].as_str().unwrap());
        write("DELETE", &path, &serde_json::json!({}), 200);
        assert_ne!(changed(0), created);
        if let Some(events) = &mut events {
            events
                .get_ref()
                .set_read_timeout(Some(Duration::from_millis(200)))
                .unwrap();
            for line in events.lines() {
                match line {
                    Ok(line) => assert!(
                        !line.starts_with("event:"),
                        "Unexpected desktop event: {line}"
                    ),
                    Err(error)
                        if matches!(
                            error.kind(),
                            std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut
                        ) =>
                    {
                        break;
                    }
                    Err(error) => panic!("{error}"),
                }
            }
        }
    }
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
