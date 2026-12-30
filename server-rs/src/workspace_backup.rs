use std::{
    collections::{HashMap, HashSet},
    sync::{LazyLock, Mutex},
};

use aes_gcm::aead::{AeadInPlace, KeyInit};
use aes_gcm::{Aes256Gcm, Nonce, Tag};
use anyhow::{Context, Result, anyhow, ensure};
use base64::{Engine, engine::general_purpose::STANDARD};
use laravel::{
    axum::{body::to_bytes, extract::Request},
    container::Inject,
    http::{Response, StatusCode, middleware::LimitBody},
    routing::Router,
};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use zeroize::Zeroizing;

use crate::{
    drafts,
    http::handlers::{error, json_body},
    outbox::Dispatch,
    store::{Store, now_millis},
    wire_json,
};

pub const MAX_BYTES: usize = 128 * 1024 * 1024;
pub const ATTACHMENT_BYTES: usize = 25 * 1024 * 1024;
const AAD: &[u8] = b"emc2-workspace-backup:1";
const FORMAT: &str = "emc2-workspace-backup";
const DAMAGED: &str = "Wrong passphrase or damaged backup file. Nothing was imported.";
const RECORDS: &str = "Invalid backup records. Nothing was imported.";
const VERSION: &str = "Unsupported backup format version. Update Emc² before importing this file.";
const UNAVAILABLE: &str = "Backup unavailable. Try again after the current operation.";
const INVALID_REQUEST: &str = "Invalid backup request or file exceeds the size limit.";
pub const KINDS: [&str; 9] = [
    "commitment",
    "project",
    "decision",
    "rule",
    "draft",
    "proposal",
    "template",
    "signature",
    "workspaceMailState",
];

pub struct Backup {
    running: std::sync::Arc<tokio::sync::Semaphore>,
    preview: Mutex<Option<Preview>>,
}

impl Default for Backup {
    fn default() -> Self {
        Self {
            running: std::sync::Arc::new(tokio::sync::Semaphore::new(1)),
            preview: Mutex::default(),
        }
    }
}

struct Preview {
    token: String,
    digest: [u8; 32],
    expires: u64,
}

#[derive(Clone, Copy)]
enum Action {
    Export,
    Preview,
    Import,
}

pub fn routes(router: &mut Router) {
    router
        .post("/api/workspace-backup/export", export)
        .middleware(LimitBody::none());
    router
        .post("/api/workspace-backup/preview", preview)
        .middleware(LimitBody::none());
    router
        .post("/api/workspace-backup/import", import)
        .middleware(LimitBody::none());
}

async fn export(
    store: Inject<Store>,
    dispatch: Inject<Dispatch>,
    backup: Inject<Backup>,
    request: Request,
) -> Response {
    run(store, dispatch, backup, request, Action::Export).await
}

async fn preview(
    store: Inject<Store>,
    dispatch: Inject<Dispatch>,
    backup: Inject<Backup>,
    request: Request,
) -> Response {
    run(store, dispatch, backup, request, Action::Preview).await
}

async fn import(
    store: Inject<Store>,
    dispatch: Inject<Dispatch>,
    backup: Inject<Backup>,
    request: Request,
) -> Response {
    run(store, dispatch, backup, request, Action::Import).await
}

async fn run(
    store: Inject<Store>,
    dispatch: Inject<Dispatch>,
    backup: Inject<Backup>,
    request: Request,
    action: Action,
) -> Response {
    let Ok(permit) = backup.running.clone().try_acquire_owned() else {
        return error(
            StatusCode::CONFLICT,
            "A backup operation is already running.",
        );
    };
    let input = if request
        .headers()
        .get("content-type")
        .and_then(|mime| mime.to_str().ok())
        .is_some_and(|mime| {
            mime.split(';')
                .next()
                .is_some_and(|kind| kind.trim().eq_ignore_ascii_case("application/json"))
        }) {
        match to_bytes(request.into_body(), 132 * 1024 * 1024).await {
            Ok(bytes) => Some(bytes),
            Err(_) => return error(StatusCode::BAD_REQUEST, INVALID_REQUEST),
        }
    } else {
        None
    };
    let result = tokio::task::spawn_blocking(move || {
        let _permit = permit;
        let mut state = backup
            .preview
            .lock()
            .map_err(|_| (StatusCode::SERVICE_UNAVAILABLE, UNAVAILABLE.to_owned()))?;
        let _attempt = dispatch
            .admit()
            .map_err(|_| (StatusCode::SERVICE_UNAVAILABLE, UNAVAILABLE.into()))?;
        let input = match input {
            Some(bytes) if !bytes.is_empty() => wire_json::decode(&bytes)
                .map_err(|_| (StatusCode::BAD_REQUEST, INVALID_REQUEST.to_owned()))?,
            _ => Value::Null,
        };
        execute(&store, &mut state, input, action)
            .map_err(|err| (StatusCode::BAD_REQUEST, err.to_string()))
    })
    .await;
    match result {
        Ok(Ok(value)) => json_body(wire_json::encode(&value)),
        Ok(Err((status, message))) => error(status, &message),
        Err(_) => error(StatusCode::SERVICE_UNAVAILABLE, UNAVAILABLE),
    }
}

fn execute(
    store: &Store,
    state: &mut Option<Preview>,
    mut input: Value,
    action: Action,
) -> Result<Value> {
    if matches!(action, Action::Export) {
        let payload = store.capture_workspace_backup()?;
        return Ok(json!({ "file": seal(payload, &input["passphrase"])? }));
    }
    let password = input
        .get_mut("passphrase")
        .map(Value::take)
        .unwrap_or_default();
    length(&password, 12, 1024).context("Use a passphrase of 12 to 1024 characters.")?;
    let file = input["file"].as_str().context(DAMAGED)?;
    let payload = open(file, &password)?;
    let digest = Sha256::digest(file.as_bytes()).into();
    let commit = matches!(action, Action::Import);
    let now = now_millis()?;
    if commit {
        ensure!(
            state.as_ref().is_some_and(|preview| {
                preview.expires >= now
                    && input["previewToken"] == preview.token
                    && preview.digest == digest
            }),
            "Preview this backup again before importing."
        );
        *state = None;
    }
    drop(input);
    let mut result = store.merge_workspace_backup(payload, commit)?;
    if !commit {
        let token = hex::encode(random::<32>()?);
        *state = Some(Preview {
            token: token.clone(),
            digest,
            expires: now_millis()? + 600_000,
        });
        result["previewToken"] = token.into();
    }
    Ok(result)
}

pub fn prepare(payload: &mut Value, targets: &[Value]) -> Result<usize> {
    #[derive(Default)]
    struct Node {
        child: HashMap<u8, usize>,
        index: Option<usize>,
    }
    let mut identities = HashMap::new();
    for target in targets {
        let provider = target["provider"].as_str().unwrap_or_default();
        let email = target["email"].as_str().unwrap_or_default().to_lowercase();
        identities
            .entry((provider, email))
            .and_modify(|mapping| *mapping = None)
            .or_insert(target["id"].as_str());
    }
    let accounts = payload["accounts"].as_array().context(RECORDS)?;
    let mut mapped = HashMap::new();
    let mut trie = vec![Node::default()];
    let mut account_chars = 0;
    for (index, account) in accounts.iter().enumerate() {
        let id = account["id"].as_str().context(RECORDS)?;
        account_chars += wire_json::units(id).count();
        ensure!(
            account_chars <= 200_000,
            "Backup account identifiers exceed safe limits. Nothing was imported."
        );
        let provider = account["provider"].as_str().context(RECORDS)?;
        let email = account["email"].as_str().context(RECORDS)?.to_lowercase();
        if let Some(Some(target)) = identities.get(&(provider, email)) {
            mapped.insert(id.to_owned(), *target);
        }
        let mut at = 0;
        for byte in id.bytes() {
            let next = if let Some(&next) = trie[at].child.get(&byte) {
                next
            } else {
                let next = trie.len();
                trie.push(Node::default());
                trie[at].child.insert(byte, next);
                next
            };
            at = next;
        }
        trie[at].index = Some(index);
    }
    let account_ids: Vec<String> = accounts
        .iter()
        .map(|a| a["id"].as_str().unwrap().to_owned())
        .collect();
    let mut missing = HashSet::new();
    let mut reference_chars = 0;
    let mut map_account = |value: &mut Value| -> Result<()> {
        let id = value.as_str().context(RECORDS)?;
        if let Some(&target) = mapped.get(id) {
            *value = target.into();
        } else {
            missing.insert(id.to_owned());
        }
        Ok(())
    };
    let mut map_mail = |value: &mut Value| -> Result<()> {
        let id = value.as_str().context(RECORDS)?;
        reference_chars += wire_json::units(id).count();
        ensure!(
            reference_chars <= 8_000_000,
            "Backup references exceed safe limits. Nothing was imported."
        );
        let mut node = 0;
        let mut best = None;
        let bytes = id.as_bytes();
        for (index, byte) in bytes.iter().enumerate() {
            let Some(&next) = trie[node].child.get(byte) else {
                break;
            };
            node = next;
            if bytes.get(index + 1) == Some(&b':')
                && let Some(candidate) = trie[node].index
                && best.is_none_or(|previous| candidate < previous)
            {
                best = Some(candidate);
            }
        }
        if let Some(index) = best {
            let source = &account_ids[index];
            if let Some(&target) = mapped.get(source) {
                *value = format!("{target}{}", &id[source.len()..]).into();
            }
        }
        Ok(())
    };
    for row in payload["records"].as_array_mut().context(RECORDS)? {
        let kind = row["kind"].as_str().context(RECORDS)?.to_owned();
        let v = &mut row["value"];
        if let Some(account) = v.get_mut("accountId") {
            map_account(account)?;
        }
        for account in v
            .get_mut("accountIds")
            .and_then(Value::as_array_mut)
            .into_iter()
            .flatten()
        {
            map_account(account)?;
        }
        if let Some(source) = v.get_mut("sourceMailId") {
            map_mail(source)?;
        }
        for field in ["sourceMailIds", "evidenceMailIds", "excludedMailIds"] {
            if let Some(items) = v.get_mut(field).and_then(Value::as_array_mut) {
                for id in items {
                    map_mail(id)?;
                }
            }
        }
        if let Some(history) = v.get_mut("history").and_then(Value::as_array_mut) {
            for entry in history {
                for id in entry["evidenceMailIds"].as_array_mut().context(RECORDS)? {
                    map_mail(id)?;
                }
            }
        }
        match kind.as_str() {
            "draft" => {
                let fields = v.as_object_mut().context(RECORDS)?;
                fields.shift_remove("invitation");
                fields.shift_remove("calendarContext");
            }
            "proposal" => {
                let fields = v["payload"].as_object_mut().context(RECORDS)?;
                fields.shift_remove("invitation");
                fields.shift_remove("calendarContext");
                if let Some(id) = fields.get_mut("accountId") {
                    map_account(id)?;
                }
                if let Some(id) = fields.get_mut("mailId") {
                    map_mail(id)?;
                }
                if matches!(v["status"].as_str(), Some("pending" | "executing")) {
                    v["status"] = "unknown".into();
                }
            }
            "workspaceMailState" => {
                map_mail(&mut v["id"])?;
                row["id"] = v["id"].clone();
            }
            "signature" => row["id"] = v["accountId"].clone(),
            _ => {}
        }
    }
    Ok(missing.len())
}

fn random<const N: usize>() -> Result<[u8; N]> {
    let mut bytes = [0; N];
    getrandom::fill(&mut bytes).map_err(|_| anyhow!("Cannot generate backup randomness."))?;
    Ok(bytes)
}

fn key(password: &Value, salt: &[u8]) -> Result<Aes256Gcm> {
    let password =
        length(password, 12, 1024).context("Use a passphrase of 12 to 1024 characters.")?;
    let password = Zeroizing::new(String::from_utf16_lossy(
        &wire_json::units(password).collect::<Vec<_>>(),
    ));
    let mut key = Zeroizing::new([0u8; 32]);
    let params = scrypt::Params::new(17, 8, 1).unwrap();
    scrypt::scrypt(password.as_bytes(), salt, &params, key.as_mut())
        .map_err(|_| anyhow!("Cannot derive backup key."))?;
    Ok(Aes256Gcm::new((&*key).into()))
}

fn seal(payload: Value, password: &Value) -> Result<String> {
    let salt = random::<32>()?;
    let nonce = random::<12>()?;
    let cipher = key(password, &salt)?;
    let mut bytes = Zeroizing::new(wire_json::encode(&payload).into_bytes());
    drop(payload);
    ensure!(
        bytes.len().div_ceil(3) * 4 <= MAX_BYTES,
        "Backup exceeds the 128 MiB file limit."
    );
    let tag = cipher
        .encrypt_in_place_detached(Nonce::from_slice(&nonce), AAD, &mut bytes)
        .map_err(|_| anyhow!("Cannot encrypt backup."))?;
    let file = json!({
        "format": FORMAT, "version": 1,
        "kdf": { "name": "scrypt", "N": 131072, "r": 8, "p": 1, "salt": STANDARD.encode(salt) },
        "iv": STANDARD.encode(nonce), "tag": STANDARD.encode(tag), "data": STANDARD.encode(&*bytes),
    })
    .to_string();
    ensure!(
        file.len() <= MAX_BYTES,
        "Backup exceeds the 128 MiB file limit."
    );
    Ok(file)
}

fn open(file: &str, password: &Value) -> Result<Value> {
    length(password, 12, 1024).context("Use a passphrase of 12 to 1024 characters.")?;
    ensure!(file.len() <= MAX_BYTES, DAMAGED);
    let envelope: Value = serde_json::from_str(file).map_err(|_| anyhow!(DAMAGED))?;
    ensure!(integer(&envelope["version"], 1) == Some(1), VERSION);
    let kdf = &envelope["kdf"];
    ensure!(
        envelope["format"] == FORMAT
            && kdf["name"] == "scrypt"
            && integer(&kdf["N"], 131072) == Some(131072)
            && integer(&kdf["r"], 8) == Some(8)
            && integer(&kdf["p"], 1) == Some(1),
        DAMAGED
    );
    let salt = decode_field(&kdf["salt"], 32)?;
    let nonce = decode_field(&envelope["iv"], 12)?;
    let tag = decode_field(&envelope["tag"], 16)?;
    let mut bytes = Zeroizing::new(
        STANDARD
            .decode(envelope["data"].as_str().context(DAMAGED)?)
            .map_err(|_| anyhow!(DAMAGED))?,
    );
    drop(envelope);
    key(password, &salt)?
        .decrypt_in_place_detached(
            Nonce::from_slice(&nonce),
            AAD,
            &mut bytes,
            Tag::from_slice(&tag),
        )
        .map_err(|_| anyhow!(DAMAGED))?;
    let payload = wire_json::decode(&bytes).map_err(|_| anyhow!(DAMAGED))?;
    ensure!(
        integer(&payload["manifest"]["formatVersion"], 1) == Some(1),
        VERSION
    );
    validate(payload)
}

fn decode_field(value: &Value, size: usize) -> Result<Vec<u8>> {
    let encoded = value.as_str().context(DAMAGED)?;
    ensure!(encoded.len() == size.div_ceil(3) * 4, DAMAGED);
    let bytes = STANDARD.decode(encoded).map_err(|_| anyhow!(DAMAGED))?;
    ensure!(bytes.len() == size, DAMAGED);
    Ok(bytes)
}

pub fn counts() -> Value {
    Value::Object(
        KINDS
            .into_iter()
            .map(|kind| (kind.into(), 0.into()))
            .collect(),
    )
}

fn length(value: &Value, min: usize, max: usize) -> Option<&str> {
    let text = value.as_str()?;
    (min..=max)
        .contains(&wire_json::units(text).take(max + 1).count())
        .then_some(text)
}

fn integer(value: &Value, max: u64) -> Option<u64> {
    let number = value.as_f64()?;
    (number.fract() == 0.0 && (0.0..=max as f64).contains(&number)).then_some(number as u64)
}

fn time(value: &Value) -> Option<u64> {
    integer(value, 253_402_300_799_999)
}

fn id(value: &Value) -> Option<&str> {
    length(value, 1, 2000)
}

fn text(value: &Value) -> Option<&str> {
    length(value, 0, 1_000_000)
}

fn ids(value: &Value) -> Option<()> {
    let items = value.as_array()?;
    (items.len() <= 100_000 && items.iter().all(|item| id(item).is_some())).then_some(())
}

fn options(value: &Value, choices: &[&str]) -> Option<()> {
    choices.contains(&value.as_str()?).then_some(())
}

fn shape(value: &mut Value, required: &[&str], optional: &[&str], strict: bool) -> Option<()> {
    let fields = value.as_object_mut()?;
    if required.iter().any(|key| !fields.contains_key(*key)) {
        return None;
    }
    let known = |key: &str| required.contains(&key) || optional.contains(&key);
    if strict && fields.keys().any(|key| !known(key)) {
        return None;
    }
    fields.retain(|key, _| known(key));
    Some(())
}

fn valid_optional<T>(
    value: &Value,
    field: &str,
    check: impl FnOnce(&Value) -> Option<T>,
) -> Option<()> {
    if let Some(value) = value.get(field) {
        check(value)?;
    }
    Some(())
}

fn valid_deadline(value: &Value) -> Option<()> {
    valid_optional(value, "dueAt", time)?;
    valid_optional(value, "followUpAt", time)?;
    static DATE: LazyLock<regex::Regex> =
        LazyLock::new(|| regex::Regex::new(r"^[0-9]{4}-[0-9]{2}-[0-9]{2}$").unwrap());
    valid_optional(value, "dueDate", |d| {
        DATE.is_match(d.as_str()?).then_some(())
    })
}

fn valid_commitment(v: &mut Value, history: bool) -> Option<()> {
    let core = ["text", "reason", "status", "evidenceMailIds"];
    let deadlines = ["dueAt", "dueDate", "followUpAt"];
    if history {
        shape(v, &[&core[..], &["at"]].concat(), &deadlines, false)?;
        time(&v["at"])?;
    } else {
        shape(
            v,
            &[
                &core[..],
                &[
                    "id",
                    "accountId",
                    "sourceMailId",
                    "revision",
                    "updatedAt",
                    "history",
                ],
            ]
            .concat(),
            &[&deadlines[..], &["projectId", "sourceUnavailable"]].concat(),
            false,
        )?;
        id(&v["accountId"])?;
        id(&v["sourceMailId"])?;
        time(&v["revision"])?;
        time(&v["updatedAt"])?;
        valid_optional(v, "projectId", |v| id(v).map(|_| ()))?;
        valid_optional(v, "sourceUnavailable", Value::as_bool)?;
        for entry in v["history"].as_array_mut()? {
            valid_commitment(entry, true)?;
        }
    }
    options(
        &v["status"],
        &["needs-reply", "needs-work", "waiting", "done", "cancelled"],
    )?;
    text(&v["text"])?;
    text(&v["reason"])?;
    ids(&v["evidenceMailIds"])?;
    valid_deadline(v)
}

fn valid_rule(v: &mut Value) -> Option<()> {
    shape(
        v,
        &["id", "sender", "instruction", "category", "relevance"],
        &[
            "tab",
            "accountId",
            "condition",
            "createdAt",
            "excludedMailIds",
            "agentId",
        ],
        true,
    )?;
    static EMAIL: LazyLock<regex::Regex> = LazyLock::new(|| {
        regex::Regex::new(
        r"^(?:[A-Za-z0-9_+'-]+\.)*[A-Za-z0-9_+'-]*[A-Za-z0-9_+-]@(?:[A-Za-z0-9][A-Za-z0-9-]*\.)+[A-Za-z]{2,}$"
    ).unwrap()
    });
    EMAIL
        .is_match(length(&v["sender"], 1, 320)?)
        .then_some(())?;
    let instruction = v["instruction"].as_str()?.trim().to_owned();
    length(&Value::String(instruction.clone()), 1, 500)?;
    v["instruction"] = instruction.into();
    options(&v["category"], &["important", "other"])?;
    (1..=3)
        .contains(&integer(&v["relevance"], 3)?)
        .then_some(())?;
    valid_optional(v, "tab", |v| {
        options(
            v,
            &[
                "primary",
                "social",
                "promotions",
                "newsletters",
                "transactions",
                "updates",
            ],
        )
    })?;
    valid_optional(v, "createdAt", time)?;
    valid_optional(v, "excludedMailIds", ids)?;
    for field in ["accountId", "agentId"] {
        valid_optional(v, field, |v| id(v).map(|_| ()))?;
    }
    if let Some(condition) = v.get_mut("condition") {
        if matches!(
            condition["field"].as_str(),
            Some("hasAttachment" | "directQuestion")
        ) {
            shape(condition, &["field"], &[], true)?;
        } else {
            shape(condition, &["field", "contains"], &[], true)?;
            options(&condition["field"], &["subject", "body", "recipient"])?;
            let contains = condition["contains"].as_str()?.trim().to_owned();
            length(&Value::String(contains.clone()), 1, 300)?;
            condition["contains"] = contains.into();
        }
    }
    Some(())
}

pub fn valid_attachment_file(file: &Value) -> Option<usize> {
    let filename = length(&file["filename"], 1, 255)?;
    let media = length(&file["contentType"], 1, 127)?;
    static MEDIA: LazyLock<regex::Regex> = LazyLock::new(|| {
        regex::Regex::new(r"^[A-Za-z0-9_!#$&^.+-]+/[A-Za-z0-9_!#$&^.+-]+$").unwrap()
    });
    if matches!(filename, "." | "..")
        || filename.chars().any(|c| {
            c <= '\u{1f}'
                || matches!(c, '\u{7f}' | '/' | '\\' | ':')
                || crate::providers::mime::is_bidi_or_format(c)
        })
        || !MEDIA.is_match(media)
    {
        return None;
    }
    let data = file["content"].as_str()?;
    if file.as_object()?.len() != 3
        || data.len() > ATTACHMENT_BYTES.div_ceil(3) * 4
        || data.len() % 4 != 0
    {
        return None;
    }
    let alphabet = |b: u8| match b {
        b'A'..=b'Z' => Some(b - b'A'),
        b'a'..=b'z' => Some(b - b'a' + 26),
        b'0'..=b'9' => Some(b - b'0' + 52),
        b'+' => Some(62),
        b'/' => Some(63),
        _ => None,
    };
    let plain = data.trim_end_matches('=');
    let padding = data.len() - plain.len();
    if padding > 2 || !plain.bytes().all(|b| alphabet(b).is_some()) {
        return None;
    }
    if padding != 0 && alphabet(*plain.as_bytes().last()?)? & ((1 << (padding * 2)) - 1) != 0 {
        return None;
    }
    let size = data.len() / 4 * 3 - padding;
    (size <= ATTACHMENT_BYTES).then_some(size)
}

fn valid_content(v: &mut Value, draft: bool) -> Option<()> {
    let fields = v.as_object_mut()?;
    if let Some(to) = fields.get_mut("to")
        && to.is_string()
    {
        *to = Value::Array(vec![to.take()]);
    }
    id(fields.get("accountId")?)?;
    if draft {
        let did = id(fields.get("id")?)?;
        if !drafts::draft_id(did) {
            return None;
        }
        time(fields.get("revision")?)?;
        time(fields.get("updatedAt")?)?;
        fields.get("sendUnknown")?.as_bool()?;
        if let Some(context) = fields.get_mut("calendarContext") {
            shape(
                context,
                &["eventId", "revision"],
                &["sourceMailId", "sourceFingerprint"],
                false,
            )?;
            id(&context["eventId"])?;
            time(&context["revision"])?;
            valid_optional(context, "sourceMailId", |v| id(v).map(|_| ()))?;
            valid_optional(context, "sourceFingerprint", |v| text(v).map(|_| ()))?;
        }
    }
    if let Some(files) = fields.get("attachments") {
        let files = files.as_array()?;
        if files.len() > 20
            || files
                .iter()
                .map(valid_attachment_file)
                .sum::<Option<usize>>()?
                > ATTACHMENT_BYTES
        {
            return None;
        }
    }
    let context = if draft {
        &[
            "id",
            "accountId",
            "revision",
            "updatedAt",
            "calendarContext",
        ][..]
    } else {
        &["accountId"][..]
    };
    let content = fields
        .iter()
        .filter(|(name, _)| !context.contains(&name.as_str()) && name.as_str() != "attachments")
        .map(|(name, value)| (name.clone(), value.clone()))
        .collect();
    drafts::validate_backup_content(Value::Object(content))
}

fn valid_record(kind: &str, v: &mut Value) -> Option<()> {
    match kind {
        "commitment" => valid_commitment(v, false)?,
        "project" => {
            shape(
                v,
                &[
                    "id",
                    "name",
                    "sourceMailIds",
                    "accountIds",
                    "crossAccountConfirmed",
                    "revision",
                    "updatedAt",
                ],
                &[],
                false,
            )?;
            text(&v["name"])?;
            ids(&v["sourceMailIds"])?;
            ids(&v["accountIds"])?;
            v["crossAccountConfirmed"].as_bool()?;
            time(&v["revision"])?;
            time(&v["updatedAt"])?;
        }
        "decision" => {
            shape(
                v,
                &["id", "projectId", "text", "sourceMailIds", "createdAt"],
                &[],
                false,
            )?;
            id(&v["projectId"])?;
            text(&v["text"])?;
            ids(&v["sourceMailIds"])?;
            time(&v["createdAt"])?;
        }
        "rule" => valid_rule(v)?,
        "draft" => valid_content(v, true)?,
        "proposal" => {
            shape(
                v,
                &[
                    "id",
                    "agentId",
                    "accountId",
                    "action",
                    "payload",
                    "digest",
                    "createdAt",
                    "status",
                ],
                &[
                    "sourceMailId",
                    "sourceFingerprint",
                    "sourceChanged",
                    "origin",
                    "receipt",
                ],
                false,
            )?;
            id(&v["agentId"])?;
            id(&v["accountId"])?;
            options(&v["action"], &["send", "draft", "archive", "read"])?;
            options(
                &v["status"],
                &[
                    "pending",
                    "executing",
                    "succeeded",
                    "failed",
                    "unknown",
                    "rejected",
                ],
            )?;
            time(&v["createdAt"])?;
            text(&v["digest"])?;
            valid_optional(v, "sourceMailId", |v| id(v).map(|_| ()))?;
            valid_optional(v, "sourceFingerprint", |v| text(v).map(|_| ()))?;
            valid_optional(v, "sourceChanged", Value::as_bool)?;
            valid_optional(v, "origin", |v| options(v, &["app"]))?;
            if valid_content(&mut v["payload"], false).is_none() {
                shape(&mut v["payload"], &["mailId"], &[], false)?;
                id(&v["payload"]["mailId"])?;
            }
            if let Some(receipt) = v.get_mut("receipt") {
                shape(receipt, &["at", "message"], &["draftId"], false)?;
                time(&receipt["at"])?;
                text(&receipt["message"])?;
                valid_optional(receipt, "draftId", |v| id(v).map(|_| ()))?;
            }
        }
        "template" => {
            shape(v, &["id", "name", "subject", "body"], &[], false)?;
            for field in ["name", "subject", "body"] {
                text(&v[field])?;
            }
        }
        "signature" => {
            shape(v, &["accountId", "body"], &[], false)?;
            id(&v["accountId"])?;
            text(&v["body"])?;
        }
        "workspaceMailState" => {
            shape(
                v,
                &["id", "accountId", "snoozedUntil"],
                &["pinned", "handled"],
                false,
            )?;
            id(&v["accountId"])?;
            if !v["snoozedUntil"].is_null() {
                time(&v["snoozedUntil"])?;
            }
            valid_optional(v, "pinned", Value::as_bool)?;
            if let Some(handled) = v.get_mut("handled") {
                shape(
                    handled,
                    &["at", "by"],
                    &["agentId", "agentName", "reason"],
                    true,
                )?;
                time(&handled["at"])?;
                options(&handled["by"], &["you", "agent", "autopilot"])?;
                valid_optional(handled, "agentId", |v| id(v).map(|_| ()))?;
                valid_optional(handled, "agentName", |v| length(v, 0, 2000).map(|_| ()))?;
                valid_optional(handled, "reason", |v| length(v, 0, 500).map(|_| ()))?;
            }
        }
        _ => return None,
    }
    Some(())
}

pub fn validate(mut payload: Value) -> Result<Value> {
    fn validate_shape(payload: &mut Value) -> Option<()> {
        shape(payload, &["manifest", "accounts", "records"], &[], true)?;
        let manifest = &mut payload["manifest"];
        shape(
            manifest,
            &["formatVersion", "appVersion", "createdAt", "counts"],
            &[],
            true,
        )?;
        if integer(&manifest["formatVersion"], 1) != Some(1) {
            return None;
        }
        length(&manifest["appVersion"], 0, 100)?;
        let created = manifest["createdAt"].as_str()?;
        if !created.ends_with('Z') || chrono::DateTime::parse_from_rfc3339(created).is_err() {
            return None;
        }
        let expected = manifest["counts"].as_object()?.clone();
        let accounts = payload["accounts"].as_array_mut()?;
        if accounts.len() > 10_000 {
            return None;
        }
        let mut seen_accounts = HashSet::new();
        for account in accounts {
            shape(account, &["id", "email", "provider"], &["imapIdentity"], true)?;
            if !seen_accounts.insert(id(&account["id"])?.to_owned()) {
                return None;
            }
            length(&account["email"], 0, 320)?;
            options(
                &account["provider"],
                &[
                    "gmail",
                    "microsoft",
                    "gmail-imap",
                    "icloud",
                    "fastmail",
                    "yahoo",
                    "imap",
                ],
            )?;
        }
        let records = payload["records"].as_array_mut()?;
        if records.len() > 100_000 {
            return None;
        }
        let mut seen_records = HashSet::new();
        let mut counted = counts();
        let mut legacy_counts: std::collections::HashMap<String, u64> =
            std::collections::HashMap::new();
        let mut kept = Vec::with_capacity(records.len());
        for mut row in std::mem::take(records) {
            shape(&mut row, &["kind", "id", "value"], &[], true)?;
            let kind = row["kind"].as_str()?.to_owned();
            let record_id = id(&row["id"])?.to_owned();
            if !seen_records.insert((kind.clone(), record_id.clone())) {
                return None;
            }
            if matches!(kind.as_str(), "autoLabel" | "inboxTabOverride") {
                *legacy_counts.entry(kind).or_insert(0) += 1;
                continue;
            }
            let v = &mut row["value"];
            valid_record(&kind, v)?;
            if v[if kind == "signature" {
                "accountId"
            } else {
                "id"
            }] != record_id
            {
                return None;
            }
            counted[&kind] = (counted[&kind].as_u64()? + 1).into();
            kept.push(row);
        }
        *records = kept;
        (KINDS.into_iter().all(|kind| {
            expected.get(kind).and_then(|n| integer(n, 100_000)) == counted[kind].as_u64()
        }) && expected.iter().all(|(kind, count)| {
            KINDS.contains(&kind.as_str())
                || (matches!(kind.as_str(), "autoLabel" | "inboxTabOverride")
                    && integer(count, 100_000) == Some(*legacy_counts.get(kind).unwrap_or(&0)))
        }))
        .then_some(())
    }
    validate_shape(&mut payload).context(RECORDS)?;
    Ok(payload)
}
