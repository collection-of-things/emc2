use std::{
    collections::{HashMap, HashSet},
    fmt, io,
    pin::Pin,
    sync::{Arc, OnceLock},
    task::{Context as TaskContext, Poll, ready},
    time::Duration,
};

use anyhow::{Context, Result, ensure};
use async_imap::{Client, Session, extensions::idle::IdleResponse, types::NameAttribute};
use base64::{
    Engine,
    engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD},
};
use imap_proto::{
    AttributeValue, BodyParams, BodyStructure, ContentEncoding, MailboxDatum, MessageSection,
    Response, ResponseCode, SectionPath, Status, rfc4315::UidSetMember,
};
use rustls::{ClientConfig, RootCertStore, pki_types::ServerName};
use serde_json::{Value, json};
use tokio::{
    io::{AsyncRead, AsyncWrite, ReadBuf},
    net::TcpStream,
    time::timeout,
};
use tokio_rustls::{TlsConnector, client::TlsStream};

use super::{CONNECT, IO, endpoint, mime, string};
use crate::{mail_actions::RemoteIdentity, store::Store, wire_json};

type Imap<T = TlsStream<TcpStream>> = Session<Bounded<T>>;
const INBOX: &str = "INBOX";
const MAX_LINE: usize = 65_536;
const LIST_BATCH: u32 = 1024;
const MAX_IMAP_EXISTS: u32 = 500_000;
const FETCH_IO: Duration = Duration::from_secs(120);

fn parse_select_count(count: u32) -> Result<u32> {
    ensure!(count <= MAX_IMAP_EXISTS, "IMAP mailbox size exceeds limit");
    Ok(count)
}

async fn responses<T: AsyncRead + AsyncWrite + Unpin + Send>(
    session: &mut Imap<T>,
    command: impl AsRef<str>,
    mut visit: impl FnMut(&Response<'_>) -> Result<()>,
) -> Result<()> {
    let tag = session.run_command(command).await?;
    while let Some(raw) = session.read_response().await? {
        match raw.parsed() {
            Response::Done {
                tag: other,
                status,
                outcome,
            } if *other == tag => {
                ensure!(*status == Status::Ok, "IMAP command was not confirmed");
                if outcome.code.is_some() {
                    visit(raw.parsed())?;
                }
                return Ok(());
            }
            Response::Data {
                status: Status::Bye,
                ..
            } => break,
            response => visit(response)?,
        }
    }
    anyhow::bail!("IMAP command ended without confirmation")
}

fn listing_change(response: &Response<'_>) -> bool {
    matches!(
        response,
        Response::MailboxData(MailboxDatum::Exists(_))
            | Response::Expunge(_)
            | Response::Vanished { .. }
    )
}

struct Bounded<T> {
    stream: T,
    line: Vec<u8>,
    literal: usize,
    response_bytes: usize,
}

impl<T> fmt::Debug for Bounded<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Bounded IMAP stream")
    }
}

impl<T> Bounded<T> {
    fn new(stream: T) -> Self {
        Self {
            stream,
            line: Vec::new(),
            literal: 0,
            response_bytes: 0,
        }
    }

    fn check(&mut self, mut bytes: &[u8]) -> io::Result<()> {
        let too_large = || {
            io::Error::new(
                io::ErrorKind::InvalidData,
                "IMAP response exceeds configured limits",
            )
        };
        while !bytes.is_empty() {
            if self.literal != 0 {
                let take = self.literal.min(bytes.len());
                self.literal -= take;
                self.response_bytes += take;
                bytes = &bytes[take..];
                continue;
            }
            let end = bytes.iter().position(|&b| b == b'\n');
            let take = end.map_or(bytes.len(), |index| index + 1);
            self.line.extend_from_slice(&bytes[..take]);
            self.response_bytes += take;
            if self.line.len() > MAX_LINE || self.response_bytes > mime::RAW_LIMIT + 1 + MAX_LINE {
                return Err(too_large());
            }
            bytes = &bytes[take..];
            if end.is_some() {
                if let Some(count) = self.line.strip_suffix(b"}\r\n").and_then(|line| {
                    let open = line.iter().rposition(|&b| b == b'{')?;
                    let count = &line[open + 1..];
                    (!count.is_empty() && count.iter().all(u8::is_ascii_digit)).then_some(count)
                }) {
                    let count = std::str::from_utf8(count)
                        .unwrap()
                        .parse::<usize>()
                        .map_err(|_| too_large())?;
                    if count > mime::RAW_LIMIT + 1
                        || self.response_bytes + count > mime::RAW_LIMIT + 1 + MAX_LINE
                    {
                        return Err(too_large());
                    }
                    self.literal = count;
                } else {
                    self.response_bytes = 0;
                }
                self.line.clear();
            }
        }
        Ok(())
    }
}

impl<T: AsyncRead + Unpin> AsyncRead for Bounded<T> {
    fn poll_read(
        mut self: Pin<&mut Self>,
        cx: &mut TaskContext<'_>,
        output: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        let this = &mut *self;
        let before = output.filled().len();
        ready!(Pin::new(&mut this.stream).poll_read(cx, output))?;
        Poll::Ready(this.check(&output.filled()[before..]))
    }
}

impl<T: AsyncWrite + Unpin> AsyncWrite for Bounded<T> {
    fn poll_write(
        mut self: Pin<&mut Self>,
        cx: &mut TaskContext<'_>,
        bytes: &[u8],
    ) -> Poll<io::Result<usize>> {
        Pin::new(&mut self.stream).poll_write(cx, bytes)
    }
    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut TaskContext<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.stream).poll_flush(cx)
    }
    fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut TaskContext<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.stream).poll_shutdown(cx)
    }
}

async fn connect(account: &Value) -> Result<Imap> {
    timeout(CONNECT, async {
        static TLS: OnceLock<Option<Arc<ClientConfig>>> = OnceLock::new();
        let config = TLS
            .get_or_init(|| {
                let mut roots = RootCertStore::empty();
                roots.add_parsable_certificates(rustls_native_certs::load_native_certs().certs);
                if roots.is_empty() {
                    return None;
                }
                #[allow(deprecated)]
                let config = ClientConfig::builder_with_provider(Arc::new(
                    rustls::crypto::ring::default_provider(),
                ))
                .with_safe_default_protocol_versions()
                .ok()?
                .with_root_certificates(roots)
                .with_no_client_auth();
                Some(Arc::new(config))
            })
            .clone()
            .context("IMAP trust store unavailable")?;
        let (host, addresses) = endpoint(account, "imapHost", "imapPort", 993).await?;
        let stream = TcpStream::connect(addresses.as_slice()).await?;
        let tls = TlsConnector::from(config)
            .connect(ServerName::try_from(host)?, stream)
            .await?;
        let mut client = Client::new(Bounded::new(tls));
        let greeting = client
            .read_response()
            .await?
            .context("IMAP greeting unavailable")?;
        ensure!(
            matches!(
                greeting.parsed(),
                Response::Data {
                    status: Status::Ok,
                    ..
                }
            ),
            "IMAP greeting rejected"
        );
        let credentials = &account["credentials"];
        let username = credentials["username"]
            .as_str()
            .filter(|s| !s.is_empty())
            .map(|_| &credentials["username"])
            .unwrap_or(&account["email"]);
        client
            .login(string(username)?, string(&credentials["password"])?)
            .await
            .map_err(|_| anyhow::anyhow!("IMAP login failed"))
    })
    .await?
}

pub async fn sync(store: Arc<Store>, account: &Value) -> Result<Vec<String>> {
    let mut session = connect(account).await?;
    sync_inbox(&mut session, store, account).await
}

pub async fn verify(account: &Value) -> Result<()> {
    let mut session = connect(account).await?;
    timeout(IO, session.select("INBOX")).await??;
    let _ = timeout(CONNECT, session.logout()).await;
    Ok(())
}

async fn sync_inbox<S: AsyncRead + AsyncWrite + Unpin + Send>(
    session: &mut Imap<S>,
    store: Arc<Store>,
    account: &Value,
) -> Result<Vec<String>> {
    let initial = timeout(IO, inbox_snapshot(session)).await??;
    let (exists, validity, _) = initial;
    let cached = Arc::new(
        tokio::task::spawn_blocking({
            let store = store.clone();
            let account = account.clone();
            move || store.cached_provider_mail(&account)
        })
        .await??,
    );
    let mut seen = HashSet::new();
    let mut rows = Vec::new();
    for start in (1..=exists).step_by(LIST_BATCH as usize) {
        let end = start.saturating_add(LIST_BATCH - 1).min(exists);
        let mut sequences = HashSet::new();
        timeout(IO, async {
            responses(
                session,
                format!("FETCH {start}:{end} (UID FLAGS RFC822.SIZE)"),
                |response| {
                    ensure!(!listing_change(response), "IMAP listing changed");
                    let Response::Fetch(sequence, fields) = response else {
                        return Ok(());
                    };
                    ensure!(
                        (start..=end).contains(sequence) && sequences.insert(*sequence),
                        "IMAP listing changed"
                    );
                    let uid = fields
                        .iter()
                        .find_map(|field| match field {
                            AttributeValue::Uid(uid) if *uid != 0 => Some(*uid),
                            _ => None,
                        })
                        .context("Missing message UID")?;
                    let size = fields
                        .iter()
                        .find_map(|field| match field {
                            AttributeValue::Rfc822Size(size) => Some(*size),
                            _ => None,
                        })
                        .context("IMAP message size unavailable")?;
                    let flags = fields
                        .iter()
                        .find_map(|field| match field {
                            AttributeValue::Flags(flags) => Some(flags),
                            _ => None,
                        })
                        .context("IMAP message flags unavailable")?;
                    ensure!(
                        seen.len() < exists as usize && seen.insert(uid),
                        "IMAP listing changed"
                    );
                    rows.push((
                        uid,
                        size,
                        !flags.iter().any(|flag| flag.eq_ignore_ascii_case("\\Seen")),
                    ));
                    Ok(())
                },
            )
            .await
        })
        .await??;
    }
    ensure!(seen.len() == exists as usize, "IMAP listing incomplete");
    let mut batch = Vec::new();
    let mut fresh = Vec::new();
    for (uid, size, unread) in rows {
        let remote = format!("{validity}:{uid}");
        if cached.contains_key(&remote) {
            batch.push((remote, unread, None));
        } else {
            let oversized = size as usize > mime::RAW_LIMIT;
            let incoming = timeout(FETCH_IO, async {
                message_source(session, uid, oversized, true, |raw| {
                    if oversized {
                        mime::parse_headers(account, &remote, raw, unread)
                    } else {
                        mime::parse(account, &remote, raw, unread)
                    }
                })
                .await
            })
            .await??;
            batch.push((remote, unread, Some(incoming)));
        }
        if batch.len() >= 32
            || (size as usize <= mime::RAW_LIMIT && batch.last().is_some_and(|row| row.2.is_some()))
        {
            fresh.extend(
                save_batch(
                    store.clone(),
                    account.clone(),
                    std::mem::take(&mut batch),
                    cached.clone(),
                )
                .await?,
            );
        }
    }
    fresh.extend(save_batch(store.clone(), account.clone(), batch, cached.clone()).await?);
    let latest = timeout(IO, inbox_snapshot(session)).await??;
    if latest != initial {
        let _ = timeout(Duration::from_secs(2), session.logout()).await;
        if !fresh.is_empty() {
            return Ok(fresh);
        }
        anyhow::bail!("IMAP listing changed");
    }
    let _ = timeout(Duration::from_secs(2), session.logout()).await;
    let account = account.clone();
    tokio::task::spawn_blocking(move || {
        let prefix = format!("{validity}:");
        store.finish_provider_sync(
            &account,
            &cached,
            |remote| {
                remote
                    .strip_prefix(&prefix)
                    .and_then(|uid| uid.parse::<u32>().ok())
                    .is_some_and(|uid| seen.contains(&uid))
            },
            None,
        )
    })
    .await??;
    Ok(fresh)
}

async fn inbox_snapshot<S: AsyncRead + AsyncWrite + Unpin + Send>(
    session: &mut Imap<S>,
) -> Result<(u32, u32, Option<u32>)> {
    mailbox_snapshot(session, "EXAMINE INBOX").await
}

async fn mailbox_snapshot<S: AsyncRead + AsyncWrite + Unpin + Send>(
    session: &mut Imap<S>,
    command: &str,
) -> Result<(u32, u32, Option<u32>)> {
    let (mut exists, mut validity, mut next) = (None, None, None);
    responses(session, command, |response| {
        match response {
            Response::MailboxData(MailboxDatum::Exists(count)) => {
                let count = parse_select_count(*count)?;
                ensure!(exists.replace(count).is_none(), "IMAP listing changed");
            }
            Response::Done { outcome, .. }
            | Response::Data {
                status: Status::Ok,
                outcome,
            } => {
                let field = match outcome.code {
                    Some(ResponseCode::UidValidity(uid)) => Some((&mut validity, uid)),
                    Some(ResponseCode::UidNext(uid)) => Some((&mut next, uid)),
                    _ => None,
                };
                if let Some((slot, uid)) = field {
                    ensure!(
                        uid != 0 && slot.replace(uid).is_none_or(|old| old == uid),
                        "IMAP listing changed"
                    );
                }
            }
            Response::Expunge(_) | Response::Vanished { .. } => {
                anyhow::bail!("IMAP listing changed")
            }
            _ => (),
        }
        Ok(())
    })
    .await?;
    Ok((
        exists.context("IMAP message count unavailable")?,
        validity.context("IMAP UID validity unavailable")?,
        next,
    ))
}

async fn message_source<S: AsyncRead + AsyncWrite + Unpin + Send, T>(
    session: &mut Imap<S>,
    uid: u32,
    header: bool,
    stable_listing: bool,
    parse: impl Fn(&[u8]) -> Result<T>,
) -> Result<T> {
    let query = if header {
        "(UID BODY.PEEK[HEADER])".to_owned()
    } else {
        format!("(UID BODY.PEEK[]<0.{}>)", mime::RAW_LIMIT + 1)
    };
    let mut value = None;
    responses(session, format!("UID FETCH {uid} {query}"), |response| {
        ensure!(
            !stable_listing || !listing_change(response),
            "IMAP listing changed"
        );
        let Response::Fetch(_, fields) = response else {
            return Ok(());
        };
        let Some(data) = fields.iter().find_map(|field| match field {
            AttributeValue::BodySection {
                section,
                index,
                data: Some(data),
            } if (header
                && matches!(section, Some(SectionPath::Full(MessageSection::Header)))
                && index.is_none())
                || (!header && section.is_none() && *index == Some(0)) =>
            {
                Some(data)
            }
            _ => None,
        }) else {
            return Ok(());
        };
        ensure!(
            value.is_none()
                && fields
                    .iter()
                    .any(|field| matches!(field, AttributeValue::Uid(found) if *found == uid)),
            "IMAP message identity changed"
        );
        value = Some(parse(data)?);
        Ok(())
    })
    .await?;
    value.context("IMAP message source unavailable")
}

async fn save_batch(
    store: Arc<Store>,
    account: Value,
    batch: Vec<(String, bool, Option<mime::Incoming>)>,
    cached: Arc<HashMap<String, String>>,
) -> Result<Vec<String>> {
    if batch.is_empty() {
        return Ok(Vec::new());
    }
    tokio::task::spawn_blocking(move || store.save_provider_batch(&account, batch, &cached)).await?
}

pub async fn watch_once(account: &Value, reconcile: impl AsyncFnOnce()) -> Result<()> {
    let mut session = connect(account).await?;
    let capabilities = timeout(IO, session.capabilities()).await??;
    if !capabilities.has_str("IDLE") {
        reconcile().await;
        tokio::time::sleep(Duration::from_secs(60)).await;
        return Ok(());
    }
    timeout(IO, inbox_snapshot(&mut session)).await??;
    {
        let mut idle = session.idle();
        timeout(IO, idle.init()).await??;
        reconcile().await;
        idle_loop(idle).await
    }
}

async fn idle_loop<S: AsyncRead + AsyncWrite + Unpin + Send>(
    mut idle: async_imap::extensions::idle::Handle<Bounded<S>>,
) -> Result<()> {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(300);
    loop {
        let response = {
            let (wait, _stop) = idle.wait_with_timeout(Duration::from_secs(300));
            timeout(
                deadline.saturating_duration_since(tokio::time::Instant::now()),
                wait,
            )
            .await
        };
        match response {
            Ok(Ok(IdleResponse::NewData(data))) => match data.parsed() {
                Response::Fetch(_, flags)
                    if flags
                        .iter()
                        .any(|field| matches!(field, AttributeValue::Flags(_))) =>
                {
                    break;
                }
                response if listing_change(response) => break,
                Response::Data {
                    status: Status::Bye,
                    ..
                } => anyhow::bail!("IMAP watch disconnected"),
                _ => (),
            },
            Ok(Ok(IdleResponse::Timeout)) | Err(_) => break,
            _ => anyhow::bail!("IMAP watch ended"),
        }
    }
    let _ = timeout(Duration::from_secs(2), idle.done()).await;
    Ok(())
}

async fn list<S: AsyncRead + AsyncWrite + Unpin + Send>(
    session: &mut Imap<S>,
) -> Result<Vec<(String, Vec<NameAttribute<'static>>)>> {
    let mut result = Vec::new();
    responses(session, "LIST \"\" \"*\"", |response| {
        if let Response::MailboxData(MailboxDatum::List(folder)) = response {
            ensure!(result.len() < 10000, "Too many IMAP folders");
            result.push((
                folder.name.to_string(),
                folder
                    .name_attributes
                    .iter()
                    .cloned()
                    .map(NameAttribute::into_owned)
                    .collect(),
            ));
        }
        Ok(())
    })
    .await?;
    Ok(result)
}

fn role(
    folders: &[(String, Vec<NameAttribute<'static>>)],
    flag: NameAttribute<'static>,
) -> Result<Option<String>> {
    let mut candidates = folders
        .iter()
        .filter(|(_, attributes)| attributes.contains(&flag));
    let Some((name, attributes)) = candidates.next() else {
        return Ok(None);
    };
    ensure!(
        candidates.next().is_none()
            && !name.is_empty()
            && !name.eq_ignore_ascii_case(INBOX)
            && selectable(attributes),
        "Ambiguous or unsafe IMAP folder"
    );
    Ok(Some(name.clone()))
}

fn selectable(attributes: &[NameAttribute<'_>]) -> bool {
    !attributes.iter().any(|flag| match flag {
        NameAttribute::NoSelect => true,
        NameAttribute::Extension(flag) => flag.eq_ignore_ascii_case("\\NonExistent"),
        _ => false,
    })
}

async fn standard_folder<S: AsyncRead + AsyncWrite + Unpin + Send>(
    session: &mut Imap<S>,
    folders: &[(String, Vec<NameAttribute<'static>>)],
    name: &str,
) -> Result<String> {
    if let Some((_, attributes)) = folders.iter().find(|(folder, _)| folder == name) {
        ensure!(unflagged_folder(attributes), "Unsafe IMAP folder");
    } else {
        session.create(name).await?;
    }
    Ok(name.into())
}

fn unflagged_folder(attributes: &[NameAttribute<'_>]) -> bool {
    selectable(attributes)
        && !attributes.iter().any(|attribute| {
            matches!(
                attribute,
                NameAttribute::All
                    | NameAttribute::Archive
                    | NameAttribute::Drafts
                    | NameAttribute::Junk
                    | NameAttribute::Sent
                    | NameAttribute::Trash
            )
        })
}

pub async fn save_sent(account: &Value, raw: &[u8]) -> Result<()> {
    let mut session = connect(account).await?;
    let folders = list(&mut session).await?;
    let sent = match role(&folders, NameAttribute::Sent)? {
        Some(folder) => folder,
        None => standard_folder(&mut session, &folders, "Sent").await?,
    };
    session.append(&sent, Some("(\\Seen)"), None, raw).await?;
    session.logout().await?;
    Ok(())
}

pub async fn sent(account: &Value, bound: usize) -> Result<(Vec<mime::Incoming>, bool)> {
    let mut session = connect(account).await?;
    let result = timeout(
        Duration::from_secs(120),
        read_sent(&mut session, account, bound),
    )
    .await??;
    let _ = timeout(Duration::from_secs(2), session.logout()).await;
    Ok(result)
}

pub async fn search(
    account: &Value,
    queries: &[String],
    ids: &HashSet<String>,
    message_ids: &HashSet<String>,
) -> Result<crate::provider_search::Found> {
    let mut session = connect(account).await?;
    let found = timeout(
        Duration::from_secs(120),
        read_search(&mut session, account, queries, ids, message_ids),
    )
    .await??;
    let _ = timeout(Duration::from_secs(2), session.logout()).await;
    Ok(found)
}

pub async fn recover_content(account: &Value, mail: &Value) -> Result<mime::Incoming> {
    let remote = string(&mail["remoteId"])?;
    ensure!(
        mail["direction"] != "sent" && !remote.starts_with("sent:"),
        "Content recovery for this Sent email is unsupported. Sync Sent again."
    );
    ensure!(
        mail["archived"] != true,
        "Content is unavailable for this older archived IMAP email."
    );
    let (validity, uid) = remote
        .split_once(':')
        .and_then(|(validity, uid)| {
            let validity = validity.parse::<u32>().ok()?;
            let uid = uid.parse::<u32>().ok()?;
            (validity != 0 && uid != 0).then_some((validity, uid))
        })
        .context("Email identifiers are unavailable. Sync and try again.")?;
    let mut session = connect(account).await?;
    let incoming = timeout(IO, async {
        let initial = mailbox_snapshot(&mut session, "EXAMINE \"INBOX\"").await?;
        ensure!(
            initial.1 == validity,
            "Mailbox identifiers changed. Sync before loading content."
        );
        let incoming = message_source(&mut session, uid, false, true, |raw| {
            mime::parse(account, &remote, raw, mail["unread"] == true)
        })
        .await?;
        ensure!(
            mail["messageId"].is_null() || incoming.mail["messageId"] == mail["messageId"],
            "Email identity changed. Content was not loaded."
        );
        Ok::<_, anyhow::Error>(incoming)
    })
    .await??;
    let _ = timeout(Duration::from_secs(2), session.logout()).await;
    Ok(incoming)
}

pub async fn recover_attachment(account: &Value, mail: &Value, file: &Value) -> Result<Vec<u8>> {
    use crate::workspace_edits::Rejected;
    use laravel::http::StatusCode;
    let bad_identity = || {
        Rejected(
            StatusCode::BAD_REQUEST,
            "Mailbox identity unavailable. Sync before downloading.",
        )
    };
    let path = if mail["mailbox"].is_null() {
        ensure!(mail["archived"] != true, bad_identity());
        INBOX.to_owned()
    } else {
        string(&mail["mailbox"]["path"]).map_err(|_| bad_identity())?
    };
    let remote = if mail["mailbox"].is_null() {
        string(&mail["remoteId"])?
    } else {
        let uid = &mail["mailbox"]["uid"];
        format!(
            "{}:{}",
            string(&mail["mailbox"]["uidValidity"])?,
            uid.as_str()
                .map(str::to_owned)
                .unwrap_or_else(|| uid.to_string())
        )
    };
    let (validity, uid) = remote
        .split_once(':')
        .and_then(|(a, b)| {
            let (a, b) = (a.parse::<u32>().ok()?, b.parse::<u32>().ok()?);
            (a != 0 && b != 0).then_some((a, b))
        })
        .ok_or_else(bad_identity)?;
    let mut session = connect(account).await?;
    let bytes = read_attachment(&mut session, &path, validity, uid, mail, file).await?;
    let _ = timeout(Duration::from_secs(2), session.logout()).await;
    Ok(bytes)
}

async fn read_attachment<S: AsyncRead + AsyncWrite + Unpin + Send>(
    session: &mut Imap<S>,
    path: &str,
    validity: u32,
    uid: u32,
    mail: &Value,
    file: &Value,
) -> Result<Vec<u8>> {
    use crate::{
        attachments::{MAX, provider_filename},
        workspace_edits::Rejected,
    };
    use laravel::http::StatusCode;
    let (_, current, _) =
        mailbox_snapshot(session, &format!("EXAMINE {}", quote_mailbox(path)?)).await?;
    ensure!(
        validity == current,
        Rejected(
            StatusCode::BAD_REQUEST,
            "Mailbox identifiers changed. Sync before downloading."
        )
    );
    let mut found = None;
    let ambiguous = || {
        Rejected(
            StatusCode::BAD_REQUEST,
            "Attachment part identity is ambiguous. Sync before downloading.",
        )
    };
    responses(
        session,
        format!("UID FETCH {uid} (UID ENVELOPE BODYSTRUCTURE)"),
        |response| {
            let Response::Fetch(_, fields) = response else {
                return Ok(());
            };
            let envelope = fields.iter().find_map(|field| match field {
                AttributeValue::Envelope(value) => Some(value),
                _ => None,
            });
            let tree = fields.iter().find_map(|field| match field {
                AttributeValue::BodyStructure(value) => Some(value),
                _ => None,
            });
            let (Some(envelope), Some(tree)) = (envelope, tree) else {
                return Ok(());
            };
            ensure!(
                fields
                    .iter()
                    .any(|field| matches!(field, AttributeValue::Uid(found) if *found == uid))
                    && (mail["messageId"].is_null()
                        || envelope
                            .message_id
                            .as_deref()
                            .and_then(|value| std::str::from_utf8(value).ok())
                            .is_some_and(|value| mail["messageId"] == wire_json::literal(value))),
                Rejected(StatusCode::BAD_REQUEST, "Email identity changed.")
            );
            let mut stack = vec![(Vec::<u32>::new(), tree)];
            while let Some((mut indexes, body)) = stack.pop() {
                ensure!(indexes.len() < 32, ambiguous());
                let (common, other) = match body {
                    BodyStructure::Multipart { bodies, .. } => {
                        for (i, child) in bodies.iter().enumerate() {
                            let mut path = indexes.clone();
                            path.push(i as u32 + 1);
                            stack.push((path, child));
                        }
                        continue;
                    }
                    BodyStructure::Message {
                        common,
                        other,
                        body,
                        ..
                    } => {
                        if indexes.is_empty() {
                            indexes.push(1);
                        }
                        let mut path = indexes.clone();
                        if !matches!(**body, BodyStructure::Multipart { .. }) {
                            path.push(1);
                        }
                        stack.push((path, body));
                        (common, other)
                    }
                    BodyStructure::Text { common, other, .. }
                    | BodyStructure::Basic { common, other, .. } => (common, other),
                };
                if indexes.is_empty() {
                    indexes.push(1);
                }
                let part = indexes
                    .iter()
                    .map(u32::to_string)
                    .collect::<Vec<_>>()
                    .join(".");
                let filename = common
                    .disposition
                    .as_ref()
                    .and_then(|d| part_parameter(&d.params, "filename"))
                    .or_else(|| part_parameter(&common.ty.params, "name"));
                if filename.is_some_and(|filename| file["filename"] == provider_filename(filename))
                    && (file["remotePart"].is_null() || file["remotePart"] == part)
                {
                    ensure!(
                        found
                            .replace((
                                indexes,
                                part,
                                other.octets as usize,
                                match &other.transfer_encoding {
                                    ContentEncoding::SevenBit => ContentEncoding::SevenBit,
                                    ContentEncoding::EightBit => ContentEncoding::EightBit,
                                    ContentEncoding::Binary => ContentEncoding::Binary,
                                    ContentEncoding::Base64 => ContentEncoding::Base64,
                                    ContentEncoding::QuotedPrintable =>
                                        ContentEncoding::QuotedPrintable,
                                    ContentEncoding::Other(_) =>
                                        anyhow::bail!("Unsupported attachment encoding"),
                                }
                            ))
                            .is_none(),
                        ambiguous()
                    );
                }
            }
            Ok(())
        },
    )
    .await?;
    let (indexes, part, encoded_size, encoding) = found.ok_or_else(ambiguous)?;
    const CHUNK: usize = 65_536;
    ensure!(
        encoded_size <= MAX * 4,
        Rejected(StatusCode::BAD_REQUEST, "Attachment byte limit exceeded.")
    );
    let mut data = Vec::new();
    for offset in (0..encoded_size).step_by(CHUNK) {
        let count = (encoded_size - offset).min(CHUNK);
        let mut fetched = false;
        responses(
            session,
            format!("UID FETCH {uid} (UID BODY.PEEK[{part}]<{offset}.{count}>)"),
            |response| {
                let Response::Fetch(_, fields) = response else {
                    return Ok(());
                };
                let Some(chunk) = fields.iter().find_map(|field| match field {
                    AttributeValue::BodySection {
                        section: Some(SectionPath::Part(path, None)),
                        index: Some(start),
                        data: Some(data),
                    } if path == &indexes && *start as usize == offset => Some(data),
                    _ => None,
                }) else {
                    return Ok(());
                };
                ensure!(
                    !fetched
                        && chunk.len() == count
                        && fields.iter().any(
                            |field| matches!(field, AttributeValue::Uid(found) if *found == uid)
                        ),
                    "Attachment source changed"
                );
                fetched = true;
                data.extend_from_slice(chunk);
                Ok(())
            },
        )
        .await?;
        ensure!(
            fetched,
            Rejected(
                StatusCode::BAD_REQUEST,
                "Attachment part is no longer available. Sync before downloading."
            )
        );
    }
    let bytes = match encoding {
        ContentEncoding::Base64 => {
            data.retain(|b| !b.is_ascii_whitespace());
            STANDARD.decode(data)?
        }
        ContentEncoding::QuotedPrintable => {
            quoted_printable::decode(data, quoted_printable::ParseMode::Robust)?
        }
        ContentEncoding::SevenBit | ContentEncoding::EightBit | ContentEncoding::Binary => data,
        ContentEncoding::Other(_) => anyhow::bail!("Unsupported attachment encoding"),
    };
    ensure!(
        bytes.len() <= MAX,
        Rejected(StatusCode::BAD_REQUEST, "Attachment byte limit exceeded.")
    );
    Ok(bytes)
}

fn part_parameter<'a>(params: &'a BodyParams<'_>, name: &str) -> Option<&'a str> {
    params
        .as_ref()?
        .iter()
        .find(|(key, _)| key.eq_ignore_ascii_case(name))
        .map(|(_, value)| value.as_ref())
}

async fn read_search<S: AsyncRead + AsyncWrite + Unpin + Send>(
    session: &mut Imap<S>,
    account: &Value,
    queries: &[String],
    ids: &HashSet<String>,
    message_ids: &HashSet<String>,
) -> Result<crate::provider_search::Found> {
    use crate::provider_search::{Found, LIMIT};
    let folders = list(session).await?;
    let roles: &[(&str, NameAttribute<'static>)] = if account["provider"] == "gmail-imap" {
        &[("all", NameAttribute::All)]
    } else {
        &[
            ("archive", NameAttribute::Archive),
            ("sent", NameAttribute::Sent),
        ]
    };
    let mut boxes = Vec::new();
    for (name, flag) in roles {
        if let Some(path) = role(&folders, flag.clone()).unwrap_or_default() {
            boxes.push((*name, path));
        }
    }
    if boxes.is_empty() {
        return Err(crate::workspace_edits::Rejected(
            laravel::http::StatusCode::BAD_REQUEST,
            "This account declares no archive or Sent folder to search.",
        )
        .into());
    }
    let account_id = string(&account["id"])?;
    let mut found = Found {
        messages: vec![],
        examined: 0,
        complete: true,
        mailboxes: Some(vec![]),
    };
    let mut seen = HashSet::new();
    for (name, path) in boxes {
        if found.examined >= LIMIT {
            found.complete = false;
            break;
        }
        let command = format!("EXAMINE {}", quote_mailbox(&path)?);
        let initial = mailbox_snapshot(session, &command).await?;
        let (_, validity, _) = initial;
        found.mailboxes.as_mut().unwrap().push(name);
        let charset = if queries.iter().all(|query| query.is_ascii()) {
            ""
        } else {
            "CHARSET UTF-8 "
        };
        let mut matches: Option<HashSet<u32>> = None;
        for query in queries {
            let mut listed = None;
            responses(
                session,
                format!("UID SEARCH {charset}{query}"),
                |response| {
                    ensure!(!listing_change(response), "Search mailbox changed");
                    if let Response::MailboxData(MailboxDatum::Search(uids)) = response {
                        ensure!(
                            listed.replace(uids.clone()).is_none(),
                            "Duplicate IMAP search results"
                        );
                    }
                    Ok(())
                },
            )
            .await?;
            let mut uids = listed.context("IMAP search results unavailable")?;
            const SEARCH_RESULTS_MAX: usize = 10_000;
            if uids.len() > SEARCH_RESULTS_MAX {
                found.complete = false;
                uids.select_nth_unstable_by(SEARCH_RESULTS_MAX, |a, b| b.cmp(a));
                uids.truncate(SEARCH_RESULTS_MAX);
            }
            matches = Some(match matches {
                None => uids.into_iter().collect(),
                Some(previous) => uids
                    .into_iter()
                    .filter(|uid| previous.contains(uid))
                    .collect(),
            });
        }
        let mut uids: Vec<_> = matches
            .context("IMAP search terms unavailable")?
            .into_iter()
            .collect();
        uids.retain(|uid| *uid != 0);
        uids.sort_unstable_by(|a, b| b.cmp(a));
        let remaining = LIMIT - found.examined;
        found.complete &= uids.len() <= remaining;
        uids.truncate(remaining);
        found.examined += uids.len();
        let folder = URL_SAFE_NO_PAD.encode(path.as_bytes());
        let prefix = if name == "sent" { "sent" } else { "mailbox" };
        for uid in uids {
            let remote = format!("{prefix}:{folder}:{validity}:{uid}");
            if ids.contains(&format!("{account_id}:{remote}")) {
                continue;
            }
            let mut envelope = None;
            responses(
                session,
                format!("UID FETCH {uid} (UID FLAGS ENVELOPE)"),
                |response| {
                    ensure!(!listing_change(response), "Search mailbox changed");
                    if let Response::Fetch(_, fields) = response {
                        ensure!(
                            fields.iter().any(
                                |field| matches!(field, AttributeValue::Uid(found) if *found == uid)
                            ),
                            "Search message identity changed"
                        );
                        let (mut message_id, mut unread) = (None, None);
                        for field in fields {
                            match field {
                                AttributeValue::Envelope(value) => {
                                    message_id = value
                                        .message_id
                                        .as_deref()
                                        .and_then(|id| std::str::from_utf8(id).ok())
                                        .map(str::to_owned);
                                }
                                AttributeValue::Flags(flags) => {
                                    unread = Some(
                                        !flags
                                            .iter()
                                            .any(|flag| flag.eq_ignore_ascii_case("\\Seen")),
                                    )
                                }
                                _ => {}
                            }
                        }
                        ensure!(
                            envelope
                                .replace((message_id, unread.context("Message flags unavailable")?))
                                .is_none(),
                            "Search message identity changed"
                        );
                    }
                    Ok(())
                },
            )
            .await?;
            let (message_id, unread) = envelope.context("Search message identity unavailable")?;
            if message_id.is_some_and(|id| message_ids.contains(&id) || !seen.insert(id)) {
                continue;
            }
            let mut incoming = message_source(session, uid, false, true, |raw| {
                mime::parse(account, &remote, raw, unread)
            })
            .await?;
            if name == "sent" {
                incoming.mail["direction"] = "sent".into();
            }
            incoming.mail["mailbox"] = json!({"path":wire_json::literal(&path),"uidValidity":validity.to_string(),"uid":uid});
            found.messages.push(incoming);
        }
        ensure!(
            mailbox_snapshot(session, &command).await? == initial,
            "Search mailbox changed"
        );
    }
    Ok(found)
}

async fn read_sent<S: AsyncRead + AsyncWrite + Unpin + Send>(
    session: &mut Imap<S>,
    account: &Value,
    bound: usize,
) -> Result<(Vec<mime::Incoming>, bool)> {
    let folders = list(session).await?;
    let path = match role(&folders, NameAttribute::Sent)? {
        Some(path) => path,
        None => {
            let mut candidates = folders.iter().filter(|(path, _)| {
                let name = path.rsplit('/').next().unwrap_or(path);
                matches!(
                    name.trim().to_lowercase().as_str(),
                    "sent" | "sent items" | "sent messages" | "sent mail"
                )
            });
            let (path, attributes) = candidates.next().context("Sent folder unavailable")?;
            ensure!(
                candidates.next().is_none() && selectable(attributes),
                "Ambiguous or unsafe Sent folder"
            );
            path.clone()
        }
    };
    let command = format!("EXAMINE {}", quote_mailbox(&path)?);
    let initial = mailbox_snapshot(session, &command).await?;
    let (exists, validity, _) = initial;
    let count = exists.min(bound as u32);
    let mut messages = Vec::new();
    let mut seen = HashSet::new();
    let mut sequences = HashSet::new();
    if count != 0 {
        let start = exists - count + 1;
        responses(
            session,
            format!("FETCH {start}:{exists} (UID FLAGS)"),
            |response| {
                ensure!(!listing_change(response), "Sent mailbox changed");
                if let Response::Fetch(sequence, fields) = response {
                    ensure!(
                        (start..=exists).contains(sequence) && sequences.insert(*sequence),
                        "Sent mailbox changed"
                    );
                    let uid = fields
                        .iter()
                        .find_map(|field| match field {
                            AttributeValue::Uid(uid) if *uid != 0 => Some(*uid),
                            _ => None,
                        })
                        .context("Sent message UID missing")?;
                    let flags = fields
                        .iter()
                        .find_map(|field| match field {
                            AttributeValue::Flags(flags) => Some(flags),
                            _ => None,
                        })
                        .context("Sent message flags missing")?;
                    ensure!(seen.insert(uid), "Duplicate Sent message");
                    messages.push((
                        uid,
                        !flags.iter().any(|flag| flag.eq_ignore_ascii_case("\\Seen")),
                    ));
                }
                Ok(())
            },
        )
        .await?;
    }
    ensure!(
        messages.len() == count as usize,
        "Incomplete Sent mailbox listing"
    );
    let mut imported = Vec::new();
    let folder = URL_SAFE_NO_PAD.encode(path.as_bytes());
    for (uid, unread) in messages {
        let remote = format!("sent:{folder}:{validity}:{uid}");
        let mut incoming = message_source(session, uid, false, true, |raw| {
            mime::parse(account, &remote, raw, unread)
        })
        .await?;
        incoming.mail["direction"] = "sent".into();
        incoming.mail["mailbox"] = json!({"path": wire_json::literal(&path), "uidValidity": validity.to_string(), "uid": uid});
        imported.push(incoming);
    }
    ensure!(
        mailbox_snapshot(session, &command).await? == initial,
        "Sent mailbox changed"
    );
    Ok((imported, exists > count))
}

fn quote_mailbox(mailbox: &str) -> Result<String> {
    ensure!(
        !mailbox.chars().any(char::is_control),
        "Invalid IMAP mailbox name"
    );
    Ok(format!(
        "\"{}\"",
        mailbox.replace('\\', "\\\\").replace('"', "\\\"")
    ))
}

fn only_uid(set: &[UidSetMember]) -> Option<u32> {
    match set {
        [UidSetMember::Uid(uid)] if *uid != 0 => Some(*uid),
        [UidSetMember::UidRange(range)] if range.start() == range.end() && *range.start() != 0 => {
            Some(*range.start())
        }
        _ => None,
    }
}

async fn move_message<T: AsyncRead + AsyncWrite + Unpin + Send>(
    session: &mut Imap<T>,
    copy: bool,
    uid: u32,
    mailbox: &str,
) -> Result<Option<(u32, u32)>> {
    let verb = if copy { "COPY" } else { "MOVE" };
    let tag = session
        .run_command(format!("UID {verb} {uid} {}", quote_mailbox(mailbox)?))
        .await?;
    let mut destination = None;
    while let Some(raw) = session.read_response().await? {
        let (outcome, done) = match raw.parsed() {
            Response::Done {
                tag: other,
                status,
                outcome,
            } if *other == tag => {
                ensure!(
                    *status == Status::Ok,
                    "IMAP server did not confirm the move"
                );
                (outcome, true)
            }
            Response::Data {
                status: Status::Ok,
                outcome,
            } => (outcome, false),
            Response::Data {
                status: Status::Bye,
                ..
            } => break,
            _ => continue,
        };
        if let Some(ResponseCode::CopyUid(validity, source, target)) = &outcome.code {
            if *validity != 0 && only_uid(source) == Some(uid) {
                destination = only_uid(target).map(|id| (*validity, id));
            }
        }
        if done {
            return Ok(destination);
        }
    }
    anyhow::bail!("IMAP action is unconfirmed")
}

pub async fn update(account: &Value, mail: &Value, action: &str) -> Result<RemoteIdentity> {
    let remote = string(&mail["remoteId"])?;
    let archived = mail["archived"] == true;
    ensure!(
        mail["direction"] != "sent"
            && !remote.starts_with("sent:")
            && (archived || mail.get("mailbox").is_none()),
        "Cannot change Sent mail"
    );
    let (path, validity, uid) = if archived {
        let binding = &mail["mailbox"];
        (
            string(&binding["path"])?,
            string(&binding["uidValidity"])?.parse::<u32>()?,
            u32::try_from(binding["uid"].as_u64().context("Missing archive UID")?)?,
        )
    } else {
        let (validity, uid) = remote.split_once(':').context("Invalid IMAP UID")?;
        (INBOX.into(), validity.parse::<u32>()?, uid.parse::<u32>()?)
    };
    ensure!(
        validity != 0 && uid != 0 && (!archived || !path.eq_ignore_ascii_case(INBOX)),
        "Invalid IMAP identity"
    );
    let mut session = connect(account).await?;
    let capabilities = session.capabilities().await?;
    let can_move = capabilities.has_str("MOVE")
        || (capabilities.has_str("IMAP4REV2") && !capabilities.has_str("IMAP4REV1"));
    select_writable(&mut session, &path, validity).await?;
    if archived || (action == "trash" && mail.get("messageId").is_some()) {
        let expected = string(&mail["messageId"])?;
        ensure!(
            expected.len() <= 998
                && !expected
                    .chars()
                    .any(|c| c.is_whitespace() || c.is_control()),
            "Invalid Message-ID"
        );
        message_source(&mut session, uid, true, false, |raw| {
            let parsed = mail_parser::MessageParser::default()
                .parse_headers(raw)
                .context("Invalid IMAP header")?;
            let id = parsed.message_id().context("IMAP Message-ID unavailable")?;
            ensure!(
                id == expected || format!("<{id}>") == expected,
                "IMAP message identity changed"
            );
            Ok(())
        })
        .await?;
    }
    apply_selected(
        &mut session,
        account,
        &path,
        archived,
        uid,
        action,
        &capabilities,
        can_move,
    )
    .await
}

async fn select_writable<S: AsyncRead + AsyncWrite + Unpin + Send>(
    session: &mut Imap<S>,
    path: &str,
    validity: u32,
) -> Result<()> {
    let mut selected_validity = None;
    responses(
        session,
        format!("SELECT {}", quote_mailbox(path)?),
        |response| {
            match response {
                Response::Done { outcome, .. }
                | Response::Data {
                    status: Status::Ok,
                    outcome,
                } => match outcome.code {
                    Some(ResponseCode::UidValidity(uid)) => {
                        ensure!(
                            selected_validity.is_none_or(|previous| previous == uid),
                            "Conflicting IMAP UID validity"
                        );
                        selected_validity = Some(uid);
                    }
                    Some(ResponseCode::ReadOnly) => anyhow::bail!("IMAP mailbox is read-only"),
                    _ => (),
                },
                _ => (),
            }
            Ok(())
        },
    )
    .await?;
    ensure!(
        selected_validity == Some(validity),
        "IMAP UID validity changed"
    );
    Ok(())
}

async fn apply_selected<S: AsyncRead + AsyncWrite + Unpin + Send>(
    session: &mut Imap<S>,
    account: &Value,
    path: &str,
    archived: bool,
    uid: u32,
    action: &str,
    capabilities: &async_imap::types::Capabilities,
    can_move: bool,
) -> Result<RemoteIdentity> {
    let gmail = account["provider"] == "gmail-imap";
    let archive_role = if gmail {
        NameAttribute::All
    } else {
        NameAttribute::Archive
    };
    let folders = if archived || matches!(action, "archive" | "inbox" | "trash") {
        list(session).await?
    } else {
        Vec::new()
    };
    if archived {
        let declared = role(&folders, archive_role.clone())?;
        let fallback = !gmail
            && path == "Archive"
            && folders
                .iter()
                .any(|(folder, attributes)| folder == path && unflagged_folder(attributes));
        let custom = folders.iter().any(|(folder, attributes)| {
            folder == path
                && !folder.eq_ignore_ascii_case(INBOX)
                && selectable(attributes)
                && declared_folder_roles(attributes).is_empty()
        });
        ensure!(
            declared.as_deref() == Some(path) || fallback || custom,
            "Archive folder changed"
        );
    }
    let mut identity = RemoteIdentity::default();
    match action {
        "read" | "unread" => {
            let operation = if action == "read" { '+' } else { '-' };
            responses(
                session,
                format!("UID STORE {uid} {operation}FLAGS.SILENT (\\Seen)"),
                |_| Ok(()),
            )
            .await?;
        }
        "archive" | "inbox" | "trash" => {
            let copy = action == "inbox" && gmail;
            ensure!(copy || can_move, "IMAP MOVE unavailable");
            let target = match action {
                "trash" => {
                    role(&folders, NameAttribute::Trash)?.context("Trash folder unavailable")?
                }
                "inbox" => {
                    ensure!(
                        archived
                            && (gmail || capabilities.has_str("MOVE"))
                            && capabilities.has_str("UIDPLUS"),
                        "Confirmed destination UID unavailable"
                    );
                    INBOX.to_owned()
                }
                _ => {
                    ensure!(!archived, "Already archived");
                    match role(&folders, archive_role)? {
                        Some(folder) => folder,
                        None if !gmail => standard_folder(session, &folders, "Archive").await?,
                        _ => anyhow::bail!("Archive folder unavailable"),
                    }
                }
            };
            ensure!(path != target, "Unsafe IMAP move target");
            let destination = move_message(session, copy, uid, &target).await?;
            if action == "inbox" {
                let (validity, uid) =
                    destination.context("IMAP move completed without new identifiers")?;
                identity.remote_id = Some(format!("{validity}:{uid}").into());
            } else if action == "archive" {
                if let Some((validity, uid)) = destination {
                    identity.mailbox = Some(
                        json!({"path":wire_json::literal(&target),"uidValidity":validity.to_string(),"uid":uid}),
                    );
                }
            }
        }
        _ => anyhow::bail!("Unsupported IMAP action"),
    }
    Ok(identity)
}

use crate::workspace_edits::Rejected;
use laravel::http::StatusCode;

pub const FOLDER_LIMIT: usize = 500;
pub const FOLDER_BROWSE_LIMIT: usize = 50;

pub struct RebindEntry {
    pub id: String,
    pub uid: u32,
    pub unread: bool,
}

pub struct BrowseResult {
    pub total: u32,
    pub validity: String,
    pub present: Vec<u32>,
    pub messages: Vec<mime::Incoming>,
    pub rebind: Vec<RebindEntry>,
    pub elsewhere: usize,
}

pub struct MovedIdentity {
    pub path: String,
    pub uid_validity: String,
    pub uid: u32,
    pub inbox: Option<mime::Incoming>,
}

fn declared_folder_roles(attributes: &[NameAttribute<'_>]) -> Vec<&'static str> {
    let mut roles = Vec::new();
    for attr in attributes {
        let role = match attr {
            NameAttribute::Archive => Some("archive"),
            NameAttribute::All => Some("all"),
            NameAttribute::Sent => Some("sent"),
            NameAttribute::Drafts => Some("drafts"),
            NameAttribute::Trash => Some("trash"),
            NameAttribute::Junk => Some("junk"),
            NameAttribute::Flagged => Some("flagged"),
            NameAttribute::Extension(ext) if ext.eq_ignore_ascii_case("\\Important") => {
                Some("important")
            }
            _ => None,
        };
        if let Some(r) = role
            && !roles.contains(&r)
        {
            roles.push(r);
        }
    }
    roles
}

fn is_non_existent(attributes: &[NameAttribute<'_>]) -> bool {
    attributes
        .iter()
        .any(|a| matches!(a, NameAttribute::Extension(ext) if ext.eq_ignore_ascii_case("\\NonExistent")))
}

fn split_folder_parent(path: &str, delimiter: Option<&str>) -> (String, Option<String>) {
    if path.eq_ignore_ascii_case(INBOX) {
        return ("Inbox".into(), None);
    }
    if let Some(delim) = delimiter.filter(|d| !d.is_empty())
        && let Some((parent, name)) = path.rsplit_once(delim)
        && !parent.is_empty()
    {
        let display = if name.is_empty() { path } else { name };
        return (display.into(), Some(parent.into()));
    }
    (path.into(), None)
}

pub fn classify_folders(
    listed: &[(String, Option<String>, Vec<NameAttribute<'static>>)],
) -> Vec<Value> {
    let parents: HashSet<String> = listed
        .iter()
        .filter_map(|(path, delim, _)| split_folder_parent(path, delim.as_deref()).1)
        .collect();
    let existing: Vec<_> = listed
        .iter()
        .filter(|(path, _, attrs)| !path.is_empty() && (!is_non_existent(attrs) || parents.contains(path)))
        .collect();
    let mut counts: HashMap<&'static str, usize> = HashMap::new();
    for (_, _, attrs) in &existing {
        for role in declared_folder_roles(attrs) {
            *counts.entry(role).or_insert(0) += 1;
        }
    }
    existing
        .into_iter()
        .map(|(path, delim, attrs)| {
            let is_inbox = path.eq_ignore_ascii_case(INBOX);
            let declared = declared_folder_roles(attrs);
            let unique: Vec<_> = declared
                .iter()
                .copied()
                .filter(|role| counts.get(role) == Some(&1))
                .collect();
            let role = if is_inbox {
                Some("inbox")
            } else if unique.len() == 1 {
                Some(unique[0])
            } else {
                None
            };
            let ambiguous = !is_inbox && !declared.is_empty() && role.is_none();
            let selectable = selectable(attrs);
            let own_view = matches!(
                role,
                Some("inbox" | "sent" | "drafts" | "trash" | "junk")
            );
            let not_destination = matches!(
                role,
                Some("archive" | "sent" | "drafts" | "trash" | "junk" | "all" | "flagged" | "important")
            );
            let (name, parent) = split_folder_parent(path, delim.as_deref());
            let mut obj = serde_json::Map::new();
            obj.insert("path".into(), wire_json::literal(path).into());
            obj.insert("name".into(), wire_json::literal(&name).into());
            if let Some(parent) = parent {
                obj.insert("parent".into(), wire_json::literal(&parent).into());
            }
            if let Some(role) = role {
                obj.insert("role".into(), role.into());
            }
            obj.insert("selectable".into(), selectable.into());
            obj.insert("browsable".into(), (selectable && !ambiguous && !own_view).into());
            obj.insert(
                "destination".into(),
                (selectable && !ambiguous && !not_destination).into(),
            );
            Value::Object(obj)
        })
        .collect()
}

async fn list_with_delimiter<S: AsyncRead + AsyncWrite + Unpin + Send>(
    session: &mut Imap<S>,
) -> Result<Vec<(String, Option<String>, Vec<NameAttribute<'static>>)>> {
    let mut result = Vec::new();
    responses(session, "LIST \"\" \"*\"", |response| {
        if let Response::MailboxData(MailboxDatum::List(folder)) = response {
            ensure!(result.len() < 10000, "Too many IMAP folders");
            result.push((
                folder.name.to_string(),
                folder.delimiter.as_deref().map(str::to_owned),
                folder
                    .name_attributes
                    .iter()
                    .cloned()
                    .map(NameAttribute::into_owned)
                    .collect(),
            ));
        }
        Ok(())
    })
    .await?;
    Ok(result)
}

async fn examine_mailbox<S: AsyncRead + AsyncWrite + Unpin + Send>(
    session: &mut Imap<S>,
    path: &str,
) -> Result<(u32, u32)> {
    let mut exists = 0_u32;
    let mut validity = None;
    responses(
        session,
        format!("EXAMINE {}", quote_mailbox(path)?),
        |response| {
            match response {
                Response::MailboxData(MailboxDatum::Exists(n)) => {
                    exists = parse_select_count(*n)?;
                }
                Response::Done { outcome, .. }
                | Response::Data {
                    status: Status::Ok,
                    outcome,
                } => {
                    if let Some(ResponseCode::UidValidity(uid)) = outcome.code {
                        validity = Some(uid);
                    }
                }
                _ => (),
            }
            Ok(())
        },
    )
    .await?;
    let validity = validity.filter(|v| *v != 0).ok_or(Rejected(
        StatusCode::BAD_REQUEST,
        "This folder's identifiers are unavailable. Try again later.",
    ))?;
    Ok((exists, validity))
}

pub async fn list_folders(account: &Value) -> Result<Value> {
    let account_id = string(&account["id"])?;
    let mut session = connect(account).await?;
    let raw = timeout(IO, list_with_delimiter(&mut session)).await??;
    let _ = timeout(Duration::from_secs(2), session.logout()).await;
    let all_folders = classify_folders(&raw);
    let complete = all_folders.len() <= FOLDER_LIMIT;
    let folders: Vec<Value> = all_folders.into_iter().take(FOLDER_LIMIT).collect();
    Ok(json!({
        "accountId": account_id,
        "folders": folders,
        "limit": FOLDER_LIMIT,
        "complete": complete,
    }))
}

fn is_unfiled_cached(mail: &Value) -> bool {
    mail["archived"] == true
        && mail.get("mailbox").is_none_or(Value::is_null)
        && mail["direction"] != "sent"
        && mail["remoteId"].as_str().is_some_and(|r| {
            r.split_once(':')
                .is_some_and(|(v, u)| !v.is_empty() && v.chars().all(|c| c.is_ascii_digit()) && u.parse::<u32>().is_ok_and(|n| n > 0))
        })
}

pub async fn browse_folder(account: &Value, path: &str, cached: &[Value]) -> Result<BrowseResult> {
    let account_id = string(&account["id"])?;
    let mut session = connect(account).await?;
    let raw = timeout(IO, list_with_delimiter(&mut session)).await??;
    let folders = classify_folders(&raw);
    let folder = folders
        .iter()
        .take(FOLDER_LIMIT)
        .find(|f| f["path"] == path)
        .ok_or(Rejected(
            StatusCode::BAD_REQUEST,
            "This folder is no longer available. Refresh the folder list.",
        ))?;
    if folder["browsable"] != true {
        let msg = if folder["selectable"] == true {
            "This folder has its own view."
        } else {
            "This folder only contains other folders."
        };
        return Err(Rejected(StatusCode::BAD_REQUEST, msg).into());
    }
    let (exists, validity_num) = timeout(IO, examine_mailbox(&mut session, path)).await??;
    let validity = validity_num.to_string();
    let encoded_path = base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(path.as_bytes());
    let make_remote_id = |uid: u32| format!("mailbox:{encoded_path}:{validity}:{uid}");

    let current: Vec<&Value> = cached
        .iter()
        .filter(|m| {
            m["mailbox"]["path"].as_str() != Some(path)
                || m["mailbox"]["uidValidity"].as_str() == Some(validity.as_str())
        })
        .collect();
    let mut ids: HashSet<String> = HashSet::new();
    let mut bound: HashSet<String> = HashSet::new();
    let mut by_message_id: HashMap<String, (String, bool)> = HashMap::new();
    for m in current {
        if let Some(id) = m["id"].as_str() {
            ids.insert(id.to_owned());
        }
        if let Some(remote) = m["remoteId"].as_str() {
            ids.insert(format!("{account_id}:{remote}"));
        }
        if let (Some(mp), Some(mv), Some(mu)) = (
            m["mailbox"]["path"].as_str(),
            m["mailbox"]["uidValidity"].as_str(),
            m["mailbox"]["uid"].as_u64(),
        ) {
            bound.insert(format!("{mp}\n{mv}\n{mu}"));
        }
        if let Some(mid) = m["messageId"].as_str().filter(|s| !s.is_empty())
            && let Some(id) = m["id"].as_str()
        {
            by_message_id.insert(mid.to_owned(), (id.to_owned(), is_unfiled_cached(m)));
        }
    }

    let mut present: Vec<u32> = Vec::new();
    let mut seen_present: HashSet<u32> = HashSet::new();
    let mut wanted: Vec<(u32, bool, bool)> = Vec::new();
    let mut rebind: Vec<RebindEntry> = Vec::new();
    let mut elsewhere = 0_usize;

    if exists > 0 {
        let start = exists.saturating_sub(FOLDER_BROWSE_LIMIT as u32).saturating_add(1);
        let range = format!("{start}:*");
        let mut fetched_rows: Vec<(u32, Option<String>, u32, bool)> = Vec::new();
        timeout(IO, async {
            responses(
                &mut session,
                format!("FETCH {range} (UID ENVELOPE RFC822.SIZE FLAGS)"),
                |response| {
                    let Response::Fetch(_, fields) = response else {
                        return Ok(());
                    };
                    let uid = fields
                        .iter()
                        .find_map(|f| match f {
                            AttributeValue::Uid(u) => Some(*u),
                            _ => None,
                        })
                        .filter(|u| *u > 0)
                        .ok_or(Rejected(
                            StatusCode::BAD_REQUEST,
                            "This folder changed while it was read. Try again.",
                        ))?;
                    let msg_id = fields.iter().find_map(|f| match f {
                        AttributeValue::Envelope(env) => env
                            .message_id
                            .as_deref()
                            .and_then(|b| std::str::from_utf8(b).ok())
                            .map(str::to_owned),
                        _ => None,
                    });
                    let size = fields
                        .iter()
                        .find_map(|f| match f {
                            AttributeValue::Rfc822Size(s) => Some(*s),
                            _ => None,
                        })
                        .unwrap_or(0);
                    let unread = fields
                        .iter()
                        .find_map(|f| match f {
                            AttributeValue::Flags(flags) => {
                                Some(!flags.iter().any(|fl| fl.eq_ignore_ascii_case("\\Seen")))
                            }
                            _ => None,
                        })
                        .unwrap_or(true);
                    ensure!(
                        seen_present.insert(uid) && present.len() < FOLDER_BROWSE_LIMIT,
                        Rejected(
                            StatusCode::BAD_REQUEST,
                            "This folder changed while it was read. Try again.",
                        )
                    );
                    present.push(uid);
                    fetched_rows.push((uid, msg_id, size, unread));
                    Ok(())
                },
            )
            .await
        })
        .await??;

        for (uid, msg_id, size, unread) in fetched_rows {
            let remote = make_remote_id(uid);
            if ids.contains(&format!("{account_id}:{remote}"))
                || bound.contains(&format!("{path}\n{validity}\n{uid}"))
            {
                continue;
            }
            if let Some(ref mid) = msg_id
                && let Some((copy_id, unfiled)) = by_message_id.get(mid).cloned()
            {
                if unfiled {
                    rebind.push(RebindEntry {
                        id: copy_id,
                        uid,
                        unread,
                    });
                    by_message_id.insert(mid.clone(), (String::new(), false));
                } else {
                    elsewhere += 1;
                }
                continue;
            }
            if let Some(mid) = msg_id {
                by_message_id.insert(mid, (String::new(), false));
            }
            wanted.push((uid, (size as usize) > mime::RAW_LIMIT, unread));
        }
    }

    let mut messages: Vec<mime::Incoming> = Vec::new();
    for (uid, oversized, unread) in wanted {
        let remote = make_remote_id(uid);
        let mut incoming = timeout(IO, async {
            message_source(&mut session, uid, oversized, true, |raw| {
                if oversized {
                    mime::parse_headers(account, &remote, raw, unread)
                } else {
                    mime::parse(account, &remote, raw, unread)
                }
            })
            .await
        })
        .await??;
        incoming.mail["mailbox"] = json!({
            "path": wire_json::literal(path),
            "uidValidity": validity,
            "uid": uid,
        });
        messages.push(incoming);
    }

    let _ = timeout(Duration::from_secs(2), session.logout()).await;
    Ok(BrowseResult {
        total: exists,
        validity,
        present,
        messages,
        rebind,
        elsewhere,
    })
}

pub async fn move_mail(
    account: &Value,
    mail: &Value,
    destination: &str,
) -> Result<Option<MovedIdentity>> {
    let remote = string(&mail["remoteId"])?;
    if mail["direction"] == "sent" || remote.starts_with("sent:") {
        return Err(Rejected(
            StatusCode::BAD_REQUEST,
            "Sent email cannot be moved here. Move it in your provider.",
        )
        .into());
    }
    let (source_path, source_validity, source_uid) = if mail["mailbox"].is_object() {
        let p = string(&mail["mailbox"]["path"])?;
        let v = string(&mail["mailbox"]["uidValidity"])?
            .parse::<u32>()
            .map_err(|_| {
                Rejected(
                    StatusCode::BAD_REQUEST,
                    "This email has no confirmed folder. Open its folder, then move it.",
                )
            })?;
        let u = mail["mailbox"]["uid"]
            .as_u64()
            .and_then(|n| u32::try_from(n).ok())
            .filter(|n| *n > 0)
            .ok_or(Rejected(
                StatusCode::BAD_REQUEST,
                "This email has no confirmed folder. Open its folder, then move it.",
            ))?;
        (p, v, u)
    } else if mail["archived"] != true {
        let (v, u) = remote
            .split_once(':')
            .and_then(|(v, u)| Some((v.parse::<u32>().ok()?, u.parse::<u32>().ok()?)))
            .filter(|(v, u)| *v > 0 && *u > 0)
            .ok_or(Rejected(
                StatusCode::BAD_REQUEST,
                "This email has no confirmed folder. Open its folder, then move it.",
            ))?;
        (INBOX.to_owned(), v, u)
    } else {
        return Err(Rejected(
            StatusCode::BAD_REQUEST,
            "This email has no confirmed folder. Open its folder, then move it.",
        )
        .into());
    };
    if mail["archived"] == true
        && mail["messageId"]
            .as_str()
            .is_none_or(|s| s.trim().is_empty())
    {
        return Err(Rejected(
            StatusCode::BAD_REQUEST,
            "This email has no Message-ID. Move it in your provider.",
        )
        .into());
    }

    let mut session = connect(account).await?;
    let capabilities = timeout(IO, session.capabilities()).await??;
    let can_move = capabilities.has_str("MOVE")
        || (capabilities.has_str("IMAP4REV2") && !capabilities.has_str("IMAP4REV1"));
    if !can_move {
        let _ = timeout(Duration::from_secs(2), session.logout()).await;
        return Err(Rejected(
            StatusCode::BAD_REQUEST,
            "This server does not support safe moves. Move this email in your provider.",
        )
        .into());
    }
    let raw = timeout(IO, list_with_delimiter(&mut session)).await??;
    let folders = classify_folders(&raw);
    let target = folders
        .iter()
        .take(FOLDER_LIMIT)
        .find(|f| f["path"] == destination)
        .ok_or(Rejected(
            StatusCode::BAD_REQUEST,
            "This folder is no longer available. Refresh the folder list.",
        ))?;
    if target["destination"] != true {
        return Err(Rejected(
            StatusCode::BAD_REQUEST,
            "Mail cannot be moved to this folder here.",
        )
        .into());
    }
    let target_path = string(&target["path"])?;
    if target_path == source_path
        || (target_path.eq_ignore_ascii_case(INBOX) && source_path.eq_ignore_ascii_case(INBOX))
    {
        return Err(Rejected(
            StatusCode::BAD_REQUEST,
            "This email is already in that folder.",
        )
        .into());
    }

    timeout(
        IO,
        select_writable(&mut session, &source_path, source_validity),
    )
    .await??;
    if let Some(expected) = mail["messageId"].as_str().filter(|s| !s.is_empty()) {
        timeout(
            IO,
            message_source(&mut session, source_uid, true, false, |raw| {
                let parsed = mail_parser::MessageParser::default()
                    .parse_headers(raw)
                    .context("Invalid IMAP header")?;
                let id = parsed.message_id().context("IMAP Message-ID unavailable")?;
                ensure!(
                    id == expected || format!("<{id}>") == expected,
                    Rejected(
                        StatusCode::BAD_REQUEST,
                        "Email identity changed. It was not moved.",
                    )
                );
                Ok(())
            }),
        )
        .await??;
    }

    let moved = timeout(
        IO,
        move_message(&mut session, false, source_uid, &target_path),
    )
    .await??;
    let mut result = moved.map(|(new_validity, new_uid)| MovedIdentity {
        path: target_path.clone(),
        uid_validity: new_validity.to_string(),
        uid: new_uid,
        inbox: None,
    });

    if let Some(ref mut ident) = result
        && ident.path.eq_ignore_ascii_case(INBOX)
        && let Ok(Ok((_exists, inbox_validity))) =
            timeout(IO, examine_mailbox(&mut session, INBOX)).await
        && inbox_validity.to_string() == ident.uid_validity
    {
        let inbox_remote = format!("{}:{}", ident.uid_validity, ident.uid);
        let meta = timeout(IO, async {
            let mut size: Option<u32> = None;
            let mut unread = false;
            responses(
                &mut session,
                format!("UID FETCH {} (UID FLAGS RFC822.SIZE)", ident.uid),
                |response| {
                    if let Response::Fetch(_, attributes) = response {
                        let mut matched = false;
                        let mut row_size = None;
                        let mut seen = false;
                        for attr in attributes {
                            match attr {
                                AttributeValue::Uid(u) if *u == ident.uid => matched = true,
                                AttributeValue::Rfc822Size(s) => row_size = Some(*s),
                                AttributeValue::Flags(flags) => {
                                    seen = flags
                                        .iter()
                                        .any(|f| f.eq_ignore_ascii_case("\\Seen"));
                                }
                                _ => {}
                            }
                        }
                        if matched {
                            size = row_size;
                            unread = !seen;
                        }
                    }
                    Ok(())
                },
            )
            .await?;
            Ok::<_, anyhow::Error>((size, unread))
        })
        .await;
        let (oversized, unread) = match meta {
            Ok(Ok((Some(s), u))) => ((s as usize) > mime::RAW_LIMIT, u),
            _ => (false, mail["unread"] == true),
        };
        if let Ok(Ok(incoming)) = timeout(IO, async {
            message_source(&mut session, ident.uid, oversized, true, |raw| {
                if oversized {
                    mime::parse_headers(account, &inbox_remote, raw, unread)
                } else {
                    mime::parse(account, &inbox_remote, raw, unread)
                }
            })
            .await
        })
        .await
        {
            let expected = mail["messageId"].as_str().filter(|s| !s.is_empty());
            if expected.is_none() || incoming.mail["messageId"].as_str() == expected {
                ident.inbox = Some(incoming);
            }
        }
    }

    let _ = timeout(Duration::from_secs(2), session.logout()).await;
    Ok(result)
}

pub async fn fetch_history_page(
    account: &Value,
    folder: &str,
    cursor: Option<&Value>,
    known_ids: &HashSet<String>,
    known_message_ids: &HashSet<String>,
) -> Result<crate::store::history_import::HistoryPage> {
    use crate::history_import::HistoryFolderUnavailable;
    use crate::store::history_import::{HistoryPage, history_folder_label};

    const HISTORY_BATCH: u32 = 10;
    let account_id = string(&account["id"])?;
    let provider = account["provider"].as_str().unwrap_or("imap");
    let label = history_folder_label(folder, provider);

    let mut session = connect(account).await?;
    let folders = timeout(IO, list(&mut session)).await??;
    let target_path = if folder == "sent" {
        role(&folders, NameAttribute::Sent)?
    } else {
        let attr = if provider == "gmail-imap" {
            NameAttribute::All
        } else {
            NameAttribute::Archive
        };
        match role(&folders, attr)? {
            Some(path) => Some(path),
            None if provider != "gmail-imap" => folders
                .iter()
                .find(|(p, attrs)| p == "Archive" && unflagged_folder(attrs))
                .map(|(p, _)| p.clone()),
            None => None,
        }
    };
    let Some(path) = target_path else {
        let _ = timeout(Duration::from_secs(2), session.logout()).await;
        return Err(HistoryFolderUnavailable(format!(
            "A unique selectable {label} folder is unavailable."
        ))
        .into());
    };

    let (exists, uid_validity) = timeout(IO, examine_mailbox(&mut session, &path)).await??;
    if uid_validity == 0 {
        let _ = timeout(Duration::from_secs(2), session.logout()).await;
        return Err(HistoryFolderUnavailable(format!(
            "{label} mailbox identity is unavailable."
        ))
        .into());
    }
    let validity = uid_validity.to_string();

    let saved = cursor.filter(|c| c["kind"] == "imap");
    if let Some(cp) = saved
        && (cp["path"].as_str() != Some(path.as_str())
            || cp["uidValidity"].as_str() != Some(validity.as_str()))
    {
        let _ = timeout(Duration::from_secs(2), session.logout()).await;
        return Err(HistoryFolderUnavailable(format!(
            "{label} mailbox identity changed. Previously imported mail was kept."
        ))
        .into());
    }

    let mut high = exists;
    if let Some(through_uid) = saved.and_then(|c| c["throughUid"].as_u64()).and_then(|u| u32::try_from(u).ok()) {
        let mut low = 0_u32;
        while low < high {
            let middle = low + (high - low).div_ceil(2);
            let mut found_uid = None;
            timeout(
                IO,
                responses(&mut session, format!("FETCH {middle} (UID)"), |response| {
                    if let Response::Fetch(seq, attrs) = response
                        && *seq == middle
                    {
                        for attr in attrs {
                            if let AttributeValue::Uid(u) = attr {
                                found_uid = Some(*u);
                            }
                        }
                    }
                    Ok(())
                }),
            )
            .await??;
            let Some(u) = found_uid.filter(|u| *u > 0) else {
                anyhow::bail!("History mailbox changed during retrieval.");
            };
            if u <= through_uid {
                low = middle;
            } else {
                high = middle - 1;
            }
        }
    }

    if high == 0 {
        let _ = timeout(Duration::from_secs(2), session.logout()).await;
        return Ok(HistoryPage {
            messages: Vec::new(),
            examined: 0,
            skipped_oversized: 0,
            next: None,
        });
    }

    let first = high.saturating_sub(HISTORY_BATCH - 1).max(1);
    let encoded_path = base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(path.as_bytes());
    let prefix = if folder == "sent" { "sent" } else { "mailbox" };
    let make_remote = |uid: u32| format!("{prefix}:{encoded_path}:{validity}:{uid}");

    let mut rows: Vec<(u32, u32, bool, Option<String>)> = Vec::new();
    let mut seen_uids = HashSet::new();
    timeout(
        IO,
        responses(
            &mut session,
            format!("FETCH {first}:{high} (UID FLAGS RFC822.SIZE ENVELOPE)"),
            |response| {
                if let Response::Fetch(_, attrs) = response {
                    let mut uid = None;
                    let mut size = 0_u32;
                    let mut seen = false;
                    let mut mid = None;
                    for attr in attrs {
                        match attr {
                            AttributeValue::Uid(u) => uid = Some(*u),
                            AttributeValue::Rfc822Size(s) => size = *s,
                            AttributeValue::Flags(flags) => {
                                seen = flags.iter().any(|f| f.eq_ignore_ascii_case("\\Seen"));
                            }
                            AttributeValue::Envelope(env) => {
                                if let Some(raw_mid) = env.message_id.as_deref()
                                    && let Ok(s) = std::str::from_utf8(raw_mid)
                                    && !s.trim().is_empty()
                                {
                                    mid = Some(s.trim().to_owned());
                                }
                            }
                            _ => {}
                        }
                    }
                    if let Some(u) = uid.filter(|u| *u > 0)
                        && seen_uids.insert(u)
                    {
                        ensure!(
                            rows.len() < (HISTORY_BATCH as usize) * 2,
                            "IMAP history page response exceeded expected row limit"
                        );
                        rows.push((u, size, !seen, mid));
                    }
                }
                Ok(())
            },
        ),
    )
    .await??;

    let min_uid = rows.iter().map(|(u, _, _, _)| *u).min();
    let mut messages = Vec::new();
    let mut skipped_oversized = 0_u64;
    for (uid, size, unread, mid) in &rows {
        let remote = make_remote(*uid);
        if known_ids.contains(&format!("{account_id}:{remote}")) {
            continue;
        }
        if let Some(m) = mid
            && known_message_ids.contains(m)
        {
            continue;
        }
        if (*size as usize) > mime::RAW_LIMIT {
            skipped_oversized += 1;
            continue;
        }
        let mut incoming = timeout(IO, async {
            message_source(&mut session, *uid, false, false, |raw| {
                mime::parse(account, &remote, raw, *unread)
            })
            .await
        })
        .await??;
        if folder == "sent" {
            incoming.mail["direction"] = "sent".into();
        }
        incoming.mail["mailbox"] = json!({
            "path": wire_json::literal(&path),
            "uidValidity": validity,
            "uid": *uid,
        });
        messages.push(incoming);
    }

    let _ = timeout(Duration::from_secs(2), session.logout()).await;
    let next = if first > 1
        && let Some(min) = min_uid
        && min > 1
    {
        Some(json!({
            "kind": "imap",
            "path": path,
            "uidValidity": validity,
            "throughUid": min - 1,
        }))
    } else {
        None
    };

    Ok(HistoryPage {
        messages,
        examined: rows.len() as u64,
        skipped_oversized,
        next,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader, DuplexStream, duplex};

    #[tokio::test]
    async fn provider_search_reads_uncached_archive_mail_without_marking_it_read() {
        let snapshot = "* 2 EXISTS\r\n* OK [UIDVALIDITY 4] valid\r\n* OK [UIDNEXT 8] next\r\n$TAG OK [READ-ONLY] selected\r\n";
        let raw = "From: sender@example.test\r\nTo: reader@example.test\r\nSubject: Search evidence\r\n\r\nSynthetic body";
        let command = format!("UID FETCH 7 (UID BODY.PEEK[]<0.{}>)", mime::RAW_LIMIT + 1);
        let mut session = scripted(vec![
            ("LOGIN \"synthetic-user\" \"synthetic-password\"", "$TAG OK login\r\n".into()),
            ("LIST \"\" \"*\"", "* LIST (\\Archive) \"/\" \"Archive\"\r\n$TAG OK list\r\n".into()),
            ("EXAMINE \"Archive\"", snapshot.into()),
            ("UID SEARCH SUBJECT \"Search\"", "* SEARCH 6 7\r\n$TAG OK search\r\n".into()),
            ("UID FETCH 7 (UID FLAGS ENVELOPE)", "* 2 FETCH (UID 7 FLAGS () ENVELOPE (NIL NIL NIL NIL NIL NIL NIL NIL NIL \"<new@example.test>\"))\r\n$TAG OK fetched\r\n".into()),
            (&command, format!("* 2 FETCH (UID 7 BODY[]<0> {{{}}}\r\n{raw})\r\n$TAG OK fetched\r\n", raw.len())),
            ("EXAMINE \"Archive\"", snapshot.into()),
        ]).await;
        let account = json!({"id":"synthetic","email":"reader@example.test","provider":"imap"});
        let found = read_search(
            &mut session,
            &account,
            &[r#"SUBJECT "Search""#.into()],
            &HashSet::from(["synthetic:mailbox:QXJjaGl2ZQ:4:6".into()]),
            &HashSet::new(),
        )
        .await
        .unwrap();
        assert_eq!(found.examined, 2);
        assert!(found.complete);
        assert_eq!(found.mailboxes, Some(vec!["archive"]));
        assert_eq!(found.messages.len(), 1);
        assert_eq!(found.messages[0].mail["remoteId"], "mailbox:QXJjaGl2ZQ:4:7");
        assert_eq!(found.messages[0].mail["unread"], true);
    }

    #[tokio::test]
    async fn attachment_download_confirms_part_and_uses_peek() {
        let mut session = scripted(vec![
            ("LOGIN \"synthetic-user\" \"synthetic-password\"", "$TAG OK login\r\n".into()),
            ("EXAMINE \"INBOX\"", "* 1 EXISTS\r\n* OK [UIDVALIDITY 4] valid\r\n$TAG OK [READ-ONLY] selected\r\n".into()),
            ("UID FETCH 7 (UID ENVELOPE BODYSTRUCTURE)", "* 1 FETCH (UID 7 ENVELOPE (NIL NIL NIL NIL NIL NIL NIL NIL NIL \"<synthetic@example.test>\") BODYSTRUCTURE (\"APPLICATION\" \"OCTET-STREAM\" (\"NAME\" \"notes.txt\") NIL NIL \"BASE64\" 4))\r\n$TAG OK fetched\r\n".into()),
            ("UID FETCH 7 (UID BODY.PEEK[1]<0.4>)", "* 1 FETCH (UID 7 BODY[1]<0> {4}\r\nYWJj)\r\n$TAG OK fetched\r\n".into()),
        ]).await;
        let mail = json!({"messageId":"<synthetic@example.test>"});
        let file = json!({"filename":"notes.txt","remotePart":"1"});
        assert_eq!(
            read_attachment(&mut session, "INBOX", 4, 7, &mail, &file)
                .await
                .unwrap(),
            b"abc"
        );
    }

    #[tokio::test]
    async fn sent_import_reads_latest_message_without_changing_flags() {
        let snapshot = "* 2 EXISTS\r\n* OK [UIDVALIDITY 4] valid\r\n* OK [UIDNEXT 8] next\r\n$TAG OK [READ-ONLY] selected\r\n";
        let raw = "From: reader@example.test\r\nTo: sender@example.test\r\nSubject: Sent evidence\r\n\r\nSynthetic body";
        let command = format!("UID FETCH 7 (UID BODY.PEEK[]<0.{}>)", mime::RAW_LIMIT + 1);
        let mut session = scripted(vec![
            (
                "LOGIN \"synthetic-user\" \"synthetic-password\"",
                "$TAG OK login\r\n".into(),
            ),
            (
                "LIST \"\" \"*\"",
                "* LIST (\\Sent) \"/\" \"Sent\"\r\n$TAG OK list\r\n".into(),
            ),
            ("EXAMINE \"Sent\"", snapshot.into()),
            (
                "FETCH 2:2 (UID FLAGS)",
                "* 2 FETCH (UID 7 FLAGS (\\Seen))\r\n$TAG OK fetched\r\n".into(),
            ),
            (
                &command,
                format!(
                    "* 2 FETCH (UID 7 BODY[]<0> {{{}}}\r\n{raw})\r\n$TAG OK fetched\r\n",
                    raw.len()
                ),
            ),
            ("EXAMINE \"Sent\"", snapshot.into()),
        ])
        .await;
        let account = json!({"id":"synthetic","email":"reader@example.test","provider":"imap"});
        let (messages, truncated) = read_sent(&mut session, &account, 1).await.unwrap();
        assert!(truncated);
        assert_eq!(messages.len(), 1);
        assert_eq!(messages[0].mail["remoteId"], "sent:U2VudA:4:7");
        assert_eq!(messages[0].mail["unread"], false);
    }

    #[tokio::test]
    async fn archived_mail_in_unflagged_archive_can_be_marked_read() {
        let mut session = scripted(vec![
            (
                "LOGIN \"synthetic-user\" \"synthetic-password\"",
                "$TAG OK login\r\n".into(),
            ),
            (
                "CAPABILITY",
                "* CAPABILITY IMAP4rev1 MOVE UIDPLUS\r\n$TAG OK capabilities\r\n".into(),
            ),
            (
                "LIST \"\" \"*\"",
                "* LIST () \"/\" \"Archive\"\r\n$TAG OK list\r\n".into(),
            ),
            (
                "UID STORE 7 +FLAGS.SILENT (\\Seen)",
                "$TAG OK stored\r\n".into(),
            ),
        ])
        .await;
        let capabilities = session.capabilities().await.unwrap();
        apply_selected(
            &mut session,
            &json!({"provider":"imap"}),
            "Archive",
            true,
            7,
            "read",
            &capabilities,
            true,
        )
        .await
        .unwrap();
    }

    async fn scripted(script: Vec<(&str, String)>) -> Imap<DuplexStream> {
        let (client, peer) = duplex(4096);
        let script: Vec<_> = script
            .into_iter()
            .map(|(command, reply)| (command.to_owned(), reply))
            .collect();
        tokio::spawn(async move {
            let mut peer = BufReader::new(peer);
            for (expected, reply) in script {
                let mut line = String::new();
                peer.read_line(&mut line).await.unwrap();
                let (tag, command) = line.trim_end().split_once(' ').unwrap();
                assert_eq!(command, expected);
                peer.write_all(reply.replace("$TAG", tag).as_bytes())
                    .await
                    .unwrap();
            }
        });
        Client::new(Bounded::new(client))
            .login("synthetic-user", "synthetic-password")
            .await
            .unwrap()
    }

    #[tokio::test]
    async fn watch_ignores_unrelated_responses_and_reconciles_inbox_flags() {
        let (client, peer) = duplex(4096);
        let peer = tokio::spawn(async move {
            let mut peer = BufReader::new(peer);
            let mut line = String::new();
            for (expected, reply) in [
                ("LOGIN \"synthetic\" \"synthetic\"", "$TAG OK logged in\r\n"),
                (
                    "IDLE",
                    "+ idling\r\n* 1 RECENT\r\n* 1 FETCH (UID 7 FLAGS (\\Seen))\r\n",
                ),
            ] {
                line.clear();
                peer.read_line(&mut line).await.unwrap();
                let (tag, command) = line.trim_end().split_once(' ').unwrap();
                assert_eq!(command, expected);
                peer.write_all(reply.replace("$TAG", tag).as_bytes())
                    .await
                    .unwrap();
                if expected == "IDLE" {
                    let tag = tag.to_owned();
                    line.clear();
                    peer.read_line(&mut line).await.unwrap();
                    assert_eq!(line, "DONE\r\n");
                    peer.write_all(format!("{tag} OK done\r\n").as_bytes())
                        .await
                        .unwrap();
                }
            }
        });
        let session = Client::new(Bounded::new(client))
            .login("synthetic", "synthetic")
            .await
            .unwrap();
        let mut idle = session.idle();
        idle.init().await.unwrap();
        timeout(Duration::from_secs(1), idle_loop(idle))
            .await
            .unwrap()
            .unwrap();
        peer.await.unwrap();
    }

    #[tokio::test]
    async fn sync_imports_mime_and_reconciles_flags_and_missing_messages() {
        let profile = tempfile::tempdir().unwrap();
        let account = json!({"id":"synthetic","provider":"imap","email":"reader@example.test"});
        let store = Arc::new(Store::synthetic_provider_store(profile.path(), &account));
        let snapshot = "* 1 EXISTS\r\n* OK [UIDVALIDITY 2] current\r\n* OK [UIDNEXT 8] next\r\n$TAG OK examine\r\n";
        let raw = "From: Sender <sender@example.test>\r\nTo: reader@example.test\r\nSubject: Synthetic invoice\r\nMessage-ID: <id@example.test>\r\n\r\nSynthetic body\r\n";
        for (first, expected_unread) in [(true, true), (false, false)] {
            let mut script = vec![
                (
                    "LOGIN \"synthetic-user\" \"synthetic-password\"",
                    "$TAG OK login\r\n".into(),
                ),
                ("EXAMINE INBOX", snapshot.into()),
                (
                    "FETCH 1:1 (UID FLAGS RFC822.SIZE)",
                    format!(
                        "* 1 FETCH (UID 7 FLAGS ({}) RFC822.SIZE {})\r\n$TAG OK listing\r\n",
                        if first { "" } else { "\\Seen" },
                        raw.len()
                    ),
                ),
            ];
            if first {
                script.push((
                    "UID FETCH 7 (UID BODY.PEEK[]<0.8388609>)",
                    format!(
                        "* 1 FETCH (UID 7 BODY[]<0> {{{}}}\r\n{raw})\r\n$TAG OK source\r\n",
                        raw.len()
                    ),
                ));
            }
            script.push(("EXAMINE INBOX", snapshot.into()));
            script.push(("LOGOUT", "* BYE closing\r\n$TAG OK logout\r\n".into()));
            sync_inbox(&mut scripted(script).await, store.clone(), &account)
                .await
                .unwrap();
            let state = store.mail_state(None).unwrap();
            let messages: Value = serde_json::from_str(&state.messages.unwrap()).unwrap();
            assert_eq!(messages[0]["id"], "synthetic:2:7");
            assert_eq!(messages[0]["subject"], "Synthetic invoice");
            assert_eq!(messages[0]["unread"], expected_unread);
            assert_eq!(messages[0]["archived"], false);
        }
        let empty = snapshot.replacen("* 1 EXISTS", "* 0 EXISTS", 1);
        let mut session = scripted(vec![
            (
                "LOGIN \"synthetic-user\" \"synthetic-password\"",
                "$TAG OK login\r\n".into(),
            ),
            ("EXAMINE INBOX", empty.clone()),
            ("EXAMINE INBOX", empty),
            ("LOGOUT", "* BYE closing\r\n$TAG OK logout\r\n".into()),
        ])
        .await;
        sync_inbox(&mut session, store.clone(), &account)
            .await
            .unwrap();
        let messages: Value =
            serde_json::from_str(&store.mail_state(None).unwrap().messages.unwrap()).unwrap();
        assert_eq!(messages[0]["archived"], true);
    }

    #[tokio::test]
    async fn list_rejects_folders_from_an_unconfirmed_listing() {
        let mut session = scripted(vec![
            (
                "LOGIN \"synthetic-user\" \"synthetic-password\"",
                "$TAG OK login\r\n".into(),
            ),
            (
                "LIST \"\" \"*\"",
                "* LIST (\\Trash) \"/\" \"Trash\"\r\n$TAG NO list failed\r\n".into(),
            ),
        ])
        .await;
        assert!(list(&mut session).await.is_err());
    }

    #[tokio::test]
    async fn snapshots_and_writable_selections_require_confirmed_identity() {
        let mut session = scripted(vec![
            ("LOGIN \"synthetic-user\" \"synthetic-password\"", "$TAG OK login\r\n".into()),
            ("EXAMINE INBOX", "* 0 EXISTS\r\n* OK [UIDVALIDITY 20] valid\r\n* OK [UIDNEXT 12] next\r\n$TAG OK [READ-ONLY] examine\r\n".into()),
            ("EXAMINE INBOX", "* OK [UIDVALIDITY 20] valid\r\n$TAG OK examine\r\n".into()),
            ("SELECT \"Archive\"", "* OK [UIDVALIDITY 20] valid\r\n$TAG OK [READ-ONLY] select\r\n".into()),
        ]).await;
        assert_eq!(
            inbox_snapshot(&mut session).await.unwrap(),
            (0, 20, Some(12))
        );
        assert!(inbox_snapshot(&mut session).await.is_err());
        assert!(select_writable(&mut session, "Archive", 20).await.is_err());
    }

    #[tokio::test]
    async fn fetch_and_move_require_matching_uid_and_tagged_success() {
        let header = "Message-ID: <synthetic@example.test>\r\n\r\n";
        let mut session = scripted(vec![
            (
                "LOGIN \"synthetic-user\" \"synthetic-password\"",
                "$TAG OK login\r\n".into(),
            ),
            (
                "UID FETCH 7 (UID BODY.PEEK[HEADER])",
                format!(
                    "* 1 FETCH (UID 8 BODY[HEADER] {{{}}}\r\n{header})\r\n$TAG OK fetch\r\n",
                    header.len()
                ),
            ),
        ])
        .await;
        assert!(
            message_source(&mut session, 7, true, false, |_| Ok(()))
                .await
                .is_err()
        );

        let mut session = scripted(vec![
            (
                "LOGIN \"synthetic-user\" \"synthetic-password\"",
                "$TAG OK login\r\n".into(),
            ),
            (
                "UID FETCH 7 (UID BODY.PEEK[]<0.8388609>)",
                format!(
                    "* 1 FETCH (UID 7 BODY[]<0> {{{}}}\r\n{header})\r\n$TAG OK fetch\r\n",
                    header.len()
                ),
            ),
        ])
        .await;
        assert_eq!(
            message_source(&mut session, 7, false, true, |data| Ok(data.to_vec()))
                .await
                .unwrap(),
            header.as_bytes()
        );

        let mut session = scripted(vec![
            (
                "LOGIN \"synthetic-user\" \"synthetic-password\"",
                "$TAG OK login\r\n".into(),
            ),
            (
                "UID MOVE 7 \"Archive\"",
                "* OK [COPYUID 20 7 12] moved\r\n$TAG OK move\r\n".into(),
            ),
            (
                "UID COPY 12 \"INBOX\"",
                "$TAG OK [COPYUID 3 13 9] copy\r\n".into(),
            ),
            (
                "UID MOVE 12 \"Trash\"",
                "* OK [COPYUID 21 12 2] moving\r\n$TAG NO move failed\r\n".into(),
            ),
        ])
        .await;
        assert_eq!(
            move_message(&mut session, false, 7, "Archive")
                .await
                .unwrap(),
            Some((20, 12))
        );
        assert_eq!(
            move_message(&mut session, true, 12, INBOX).await.unwrap(),
            None
        );
        assert!(
            move_message(&mut session, false, 12, "Trash")
                .await
                .is_err()
        );
    }

    #[test]
    fn rejects_ambiguous_or_unselectable_roles_and_bounds_literals() {
        use NameAttribute::{Archive, Extension, NoSelect};
        for folders in [
            vec![
                ("First".into(), vec![Archive]),
                ("Second".into(), vec![Archive]),
            ],
            vec![("First".into(), vec![Archive, NoSelect])],
            vec![(
                "First".into(),
                vec![Archive, Extension("\\NonExistent".into())],
            )],
            vec![("inbox".into(), vec![Archive])],
        ] {
            assert!(role(&folders, Archive).is_err());
        }
        let mut bounded = Bounded::new(());
        assert!(bounded.check(&vec![b'x'; MAX_LINE + 1]).is_err());
        assert!(
            Bounded::new(())
                .check(format!("* 1 FETCH (BODY[] {{{}}}\r\n", mime::RAW_LIMIT + 2).as_bytes())
                .is_err()
        );
    }
}
