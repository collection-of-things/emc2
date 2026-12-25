use std::{
    future::Future,
    pin::Pin,
    sync::{
        Arc, LazyLock, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};

use laravel::container::Inject;
use laravel::http::{Request, Response, StatusCode};
use laravel::prelude::Params;
use serde_json::{Value, json};

use crate::{
    compose_markup, drafts,
    http::handlers::{error, json_body, unreadable_store},
    store::Store,
    wire_json,
};

pub const PAUSED: &str = "Mail is paused for an application update. Try again shortly.";

pub enum Mutation {
    Enqueue {
        payload: Value,
        source_id: String,
        revision: u64,
        at: Option<u64>,
    },
    Reschedule(String, u64),
    Edit(String),
    Discard(String, bool),
}

pub type Outcome = Result<Value, &'static str>;

pub type Deliver =
    Arc<dyn Fn(Value) -> Pin<Box<dyn Future<Output = Delivery> + Send>> + Send + Sync>;

#[cfg_attr(not(test), allow(dead_code))]
pub enum Delivery {
    Sent(Option<String>),
    Rejected,
    Unknown,
}

#[derive(Default)]
pub struct Dispatch {
    state: Mutex<DispatchState>,
    quit_hold: AtomicBool,
    finished: tokio::sync::Notify,
    pub events: crate::events::Events,
    pub deliver: Option<Deliver>,
    pub online: Option<Arc<dyn Fn() -> bool + Send + Sync>>,
    pub remote_provider: Option<crate::mail_actions::RemoteProvider>,
}

#[derive(Default)]
struct DispatchState {
    paused: bool,
    draining: usize,
    active: bool,
    maintenance: bool,
    mcp: usize,
    running: usize,
}

struct RunningGuard<'a>(&'a Dispatch);

impl Drop for RunningGuard<'_> {
    fn drop(&mut self) {
        self.0.state.lock().unwrap().running -= 1;
        self.0.finished.notify_waiters();
    }
}

pub struct Attempt<'a>(&'a Dispatch);

impl Drop for Attempt<'_> {
    fn drop(&mut self) {
        self.0.state.lock().unwrap().active = false;
        self.0.finished.notify_waiters();
    }
}

struct Drain(Arc<Dispatch>);

pub struct McpWork<'a>(&'a Dispatch);

impl Drop for McpWork<'_> {
    fn drop(&mut self) {
        self.0.state.lock().unwrap().mcp -= 1;
        self.0.finished.notify_waiters();
    }
}

pub struct Maintenance<'a>(&'a Dispatch);

impl Drop for Maintenance<'_> {
    fn drop(&mut self) {
        self.0.state.lock().unwrap().maintenance = false;
        self.0.finished.notify_waiters();
    }
}

impl Drop for Drain {
    fn drop(&mut self) {
        self.0.state.lock().unwrap().draining -= 1;
    }
}

impl Dispatch {
    fn quit_holding(&self) -> bool {
        self.quit_hold.load(Ordering::SeqCst)
    }

    pub fn track_mcp(&self) -> Option<McpWork<'_>> {
        let mut state = self.state.lock().unwrap();
        if state.paused || state.maintenance || self.quit_holding() {
            return None;
        }
        state.mcp += 1;
        Some(McpWork(self))
    }

    pub fn while_running<T>(&self, work: impl FnOnce() -> T) -> Option<T> {
        {
            let mut state = self.state.lock().unwrap();
            if state.paused || state.maintenance || self.quit_holding() {
                return None;
            }
            state.running += 1;
        }
        let _guard = RunningGuard(self);
        Some(work())
    }
    pub fn admit(&self) -> Result<Attempt<'_>, &'static str> {
        let mut state = self.state.lock().unwrap();
        if state.paused || state.maintenance || self.quit_holding() {
            return Err(PAUSED);
        }
        if state.active {
            return Err("Wait for the current send to finish.");
        }
        state.active = true;
        Ok(Attempt(self))
    }

    pub async fn admit_wait(&self, wait: Duration) -> Result<Attempt<'_>, &'static str> {
        let deadline = Instant::now() + wait;
        loop {
            let notified = self.finished.notified();
            match self.admit() {
                Ok(attempt) => return Ok(attempt),
                Err(PAUSED) => return Err(PAUSED),
                Err(busy) => {
                    let Some(remaining) = deadline.checked_duration_since(Instant::now()) else {
                        return Err(busy);
                    };
                    if tokio::time::timeout(remaining, notified).await.is_err() {
                        return self.admit();
                    }
                }
            }
        }
    }

    pub fn start_maintenance(&self) -> Option<Maintenance<'_>> {
        let mut state = self.state.lock().unwrap();
        if state.paused || state.maintenance || self.quit_holding() {
            return None;
        }
        state.maintenance = true;
        Some(Maintenance(self))
    }

    pub fn resume(&self) -> bool {
        let mut state = self.state.lock().unwrap();
        if state.draining != 0 || state.maintenance {
            return false;
        }
        state.paused = false;
        self.quit_hold.store(false, Ordering::SeqCst);
        true
    }

    pub async fn drained(&self) {
        self.wait_idle(true).await;
    }

    pub async fn shutdown_drain(&self, store: Arc<Store>) {
        self.quit_hold.store(true, Ordering::SeqCst);
        {
            let mut state = self.state.lock().unwrap();
            state.paused = true;
            state.draining += 1;
        }
        let _ = tokio::task::spawn_blocking(move || store.hold_outbox(false)).await;
        let _ = tokio::time::timeout(Duration::from_secs(30), self.drained()).await;
    }

    pub async fn wait_until_idle(&self) {
        self.wait_idle(false).await;
    }

    async fn wait_idle(&self, include_maintenance: bool) {
        loop {
            let finished = self.finished.notified();
            let done = {
                let state = self.state.lock().unwrap();
                !state.active
                    && state.mcp == 0
                    && state.running == 0
                    && !(include_maintenance && state.maintenance)
            };
            if done {
                return;
            }
            finished.await;
        }
    }

    pub async fn run(store: Arc<Store>, dispatch: Arc<Self>) {
        const TICK: Duration = Duration::from_millis(250);
        let mut previous = crate::store::now_millis().ok();
        let mut previous_mono = Instant::now();
        let mut worker: Option<tokio::task::JoinHandle<()>> = None;
        loop {
            tokio::time::sleep(TICK).await;
            let mono_now = Instant::now();
            let mono_elapsed = mono_now.duration_since(previous_mono).as_millis() as u64;
            previous_mono = mono_now;
            let Ok(now) = crate::store::now_millis() else {
                continue;
            };
            let recovering = previous.is_none_or(|prev| {
                now < prev || now.saturating_sub(prev).abs_diff(mono_elapsed) > 2000
            });
            previous = Some(now);
            if dispatch.while_running(|| ()).is_none() {
                continue;
            }
            let scan = store.clone();
            if recovering
                && !matches!(
                    tokio::task::spawn_blocking(move || scan.hold_outbox(false)).await,
                    Ok(Ok(_))
                )
            {
                tokio::time::sleep(Duration::from_secs(2)).await;
                continue;
            }
            if worker.as_ref().is_some_and(|worker| !worker.is_finished()) {
                continue;
            }
            if let Some(worker) = worker.take()
                && worker.await.is_err()
            {
                tokio::time::sleep(Duration::from_secs(2)).await;
                continue;
            }
            worker = Some(tokio::spawn(Self::dispatch_due(
                store.clone(),
                dispatch.clone(),
                now,
            )));
        }
    }

    async fn dispatch_due(store: Arc<Store>, dispatch: Arc<Self>, now: u64) {
        let scan = store.clone();
        let online = dispatch.online.as_ref().is_some_and(|online| online());
        let Ok(Ok(due)) = tokio::task::spawn_blocking(move || {
            if !online {
                scan.hold_due_scheduled_outbox(now)?;
            }
            scan.due_outbox(now)
        })
        .await
        else {
            return;
        };
        for id in due {
            let before = crate::store::now_millis().ok();
            if before.is_none_or(|before| before < now || before - now > 2000) {
                break;
            }
            let online = dispatch.online.as_ref().is_some_and(|online| online());
            let Ok(response) = submit_inner(
                store.clone().into(),
                dispatch.clone().into(),
                id,
                Some(online),
            )
            .await
            else {
                break;
            };
            if response.status().is_server_error() {
                let hold = store.clone();
                let _ = tokio::task::spawn_blocking(move || hold.hold_outbox(false)).await;
                break;
            }
        }
    }
}

pub async fn submit(
    store: Inject<Store>,
    dispatch: Inject<Dispatch>,
    Params(id): Params<String>,
) -> Response {
    if !drafts::draft_id(&id) {
        return error(StatusCode::BAD_REQUEST, "Invalid outbox request.");
    }
    match tokio::spawn(submit_inner(store, dispatch, id, None)).await {
        Ok(Ok(response)) => response,
        Ok(Err(message)) => error(StatusCode::SERVICE_UNAVAILABLE, message),
        _ => error(
            StatusCode::INTERNAL_SERVER_ERROR,
            "The send outcome could not be saved. Do not resend.",
        ),
    }
}

async fn submit_inner(
    store: Inject<Store>,
    dispatch: Inject<Dispatch>,
    id: String,
    scheduled: Option<bool>,
) -> Result<Response, &'static str> {
    let Some(deliver) = dispatch.deliver.as_ref() else {
        return Ok(error(
            StatusCode::SERVICE_UNAVAILABLE,
            "Mail delivery is not available in this service.",
        ));
    };
    let _attempt = if scheduled.is_none() {
        dispatch.admit_wait(Duration::from_secs(5)).await?
    } else {
        dispatch.admit()?
    };
    let begin_store = store.clone();
    let begin_id = id.clone();
    let begin_dispatch = dispatch.clone();
    let Ok(Ok(begun)) = tokio::task::spawn_blocking(move || {
        begin_store.begin_submission(&begin_id, scheduled, || !begin_dispatch.quit_holding())
    })
    .await
    else {
        return Ok(error(
            StatusCode::INTERNAL_SERVER_ERROR,
            "The mail store could not be written.",
        ));
    };
    let payload = match begun {
        Ok(payload) => payload,
        Err(message) => return Ok(error(StatusCode::BAD_REQUEST, message)),
    };
    dispatch.events.changed();
    let delivery = deliver(payload).await;
    Ok(
        match tokio::task::spawn_blocking(move || store.finish_submission(&id, delivery)).await {
            Ok(Ok(())) => {
                dispatch.events.changed();
                json_body(r#"{"ok":true}"#.into())
            }
            _ => error(
                StatusCode::INTERNAL_SERVER_ERROR,
                "The send outcome could not be saved. Do not resend.",
            ),
        },
    )
}

pub async fn drain(store: Inject<Store>, dispatch: Inject<Dispatch>) -> Response {
    let dispatch: Arc<Dispatch> = dispatch.into();
    match tokio::spawn(drain_inner(store, dispatch)).await {
        Ok(response) => response,
        Err(_) => error(
            StatusCode::INTERNAL_SERVER_ERROR,
            "Mail work could not be drained.",
        ),
    }
}

pub async fn hold(store: Inject<Store>, dispatch: Inject<Dispatch>, request: Request) -> Response {
    if request.uri().query() == Some("quit=1") {
        dispatch.quit_hold.store(true, Ordering::SeqCst);
    }
    match tokio::task::spawn_blocking(move || store.hold_outbox(false)).await {
        Ok(Ok(pending)) => json_body(json!({"pending":pending}).to_string()),
        _ => unreadable_store(),
    }
}

async fn drain_inner(store: Inject<Store>, dispatch: Arc<Dispatch>) -> Response {
    let admission = dispatch.clone();
    let Ok((guard, held)) = tokio::task::spawn_blocking(move || {
        {
            let mut state = admission.state.lock().unwrap();
            state.paused = true;
            state.draining += 1;
        }
        (Drain(admission), store.hold_outbox(false))
    })
    .await
    else {
        return error(
            StatusCode::INTERNAL_SERVER_ERROR,
            "Mail work could not be drained.",
        );
    };
    if held.is_err() {
        return error(
            StatusCode::INTERNAL_SERVER_ERROR,
            "The mail store could not be written.",
        );
    }
    if tokio::time::timeout(Duration::from_secs(30), dispatch.drained())
        .await
        .is_err()
    {
        return error(
            StatusCode::SERVICE_UNAVAILABLE,
            "Mail work did not finish before the update deadline.",
        );
    }
    drop(guard);
    json_body(r#"{"ok":true}"#.into())
}

pub async fn resume(
    store: Inject<Store>,
    settings: Inject<crate::app::Settings>,
    dispatch: Inject<Dispatch>,
) -> Response {
    if dispatch.resume() {
        crate::history_import::resume_running(store.into(), settings.into(), dispatch.into());
        json_body(r#"{"ok":true}"#.into())
    } else {
        error(StatusCode::SERVICE_UNAVAILABLE, PAUSED)
    }
}

pub async fn list(store: Inject<Store>) -> Response {
    match tokio::task::spawn_blocking(move || store.outbox_status()).await {
        Ok(Ok(value)) => json_body(wire_json::encode(&value)),
        _ => unreadable_store(),
    }
}

pub async fn enqueue(
    store: Inject<Store>,
    dispatch: Inject<Dispatch>,
    request: Request,
) -> Response {
    let mutation = drafts::json_input(&request).and_then(|input| {
        let fields = input.as_object()?;
        if fields.keys().any(|name| {
            !matches!(
                name.as_str(),
                "payload" | "sourceDraftId" | "sourceRevision" | "scheduleAt"
            )
        }) {
            return None;
        }
        let id = fields.get("sourceDraftId")?.as_str()?;
        if !drafts::draft_id(id) {
            return None;
        }
        let at = match fields.get("scheduleAt") {
            Some(value) => Some(drafts::revision(value)?),
            None => None,
        };
        Some(Mutation::Enqueue {
            payload: send_payload(fields.get("payload")?)?,
            source_id: id.to_owned(),
            revision: drafts::revision(fields.get("sourceRevision")?)?,
            at,
        })
    });
    mutate(store, dispatch, mutation, StatusCode::ACCEPTED).await
}

pub async fn reschedule(
    store: Inject<Store>,
    dispatch: Inject<Dispatch>,
    Params(id): Params<String>,
    request: Request,
) -> Response {
    let mutation = drafts::json_input(&request).and_then(|input| {
        if !drafts::draft_id(&id) || input.as_object()?.len() != 1 {
            return None;
        }
        Some(Mutation::Reschedule(
            id,
            drafts::revision(input.get("at")?)?,
        ))
    });
    mutate(store, dispatch, mutation, StatusCode::OK).await
}

pub async fn edit(
    store: Inject<Store>,
    dispatch: Inject<Dispatch>,
    Params(id): Params<String>,
) -> Response {
    let mutation = drafts::draft_id(&id).then_some(Mutation::Edit(id));
    mutate(store, dispatch, mutation, StatusCode::OK).await
}

pub async fn discard(
    store: Inject<Store>,
    dispatch: Inject<Dispatch>,
    Params(id): Params<String>,
    request: Request,
) -> Response {
    let mutation = drafts::json_input(&request).and_then(|input| {
        if !drafts::draft_id(&id) || input.as_object()?.keys().any(|key| key != "confirmUnknown") {
            return None;
        }
        let confirm = match input.get("confirmUnknown") {
            None => false,
            Some(value) => value.as_bool()?,
        };
        Some(Mutation::Discard(id, confirm))
    });
    mutate(store, dispatch, mutation, StatusCode::OK).await
}

async fn mutate(
    store: Inject<Store>,
    dispatch: Inject<Dispatch>,
    mutation: Option<Mutation>,
    status: StatusCode,
) -> Response {
    let Some(mutation) = mutation else {
        return error(StatusCode::BAD_REQUEST, "Invalid outbox request.");
    };
    match tokio::task::spawn_blocking(move || {
        dispatch.while_running(|| {
            let result = store.mutate_outbox(mutation);
            if matches!(result, Ok(Ok(_))) {
                dispatch.events.changed();
            }
            result
        })
    })
    .await
    {
        Ok(Some(Ok(Ok(value)))) => json_body(wire_json::encode(&value)).with_status(status),
        Ok(Some(Ok(Err(message)))) => error(StatusCode::BAD_REQUEST, message),
        Ok(None) => error(
            StatusCode::SERVICE_UNAVAILABLE,
            "Mail is paused for an application update. Try again shortly.",
        ),
        _ => error(
            StatusCode::INTERNAL_SERVER_ERROR,
            "The mail store could not be written.",
        ),
    }
}

pub fn status(mut entry: Value) -> Value {
    if let Some(entry) = entry.as_object_mut() {
        entry.shift_remove("draft");
        entry.shift_remove("payload");
    }
    entry
}

pub fn future(at: u64, now: u64) -> bool {
    at > now && at <= now + 366 * 86_400_000
}

pub fn queued(entry: Value) -> Value {
    json!({"queued": true, "entry": status(entry)})
}

fn bounded(value: &Value, max: usize) -> Option<&str> {
    let value = value.as_str()?;
    (wire_json::units(value).take(max + 1).count() <= max).then_some(value)
}

fn no_control(text: &str) -> bool {
    !text.chars().any(|ch| ch <= '\u{1f}' || ch == '\u{7f}')
}

pub fn send_payload(input: &Value) -> Option<Value> {
    static EMAIL: LazyLock<regex::Regex> = LazyLock::new(|| {
        regex::Regex::new(r"(?i-u)^[A-Z0-9_'+.-]*[A-Z0-9_+-]@([A-Z0-9][A-Z0-9-]*\.)+[A-Z]{2,}$")
            .unwrap()
    });
    let input = input.as_object()?;
    let fields = [
        "accountId",
        "calendarDraft",
        "to",
        "bcc",
        "cc",
        "attachments",
        "references",
        "subject",
        "body",
        "html",
        "inReplyTo",
        "threadId",
    ];
    input.get("accountId")?.as_str()?;
    for name in ["to", "bcc", "cc"] {
        let Some(value) = input.get(name) else {
            if name == "to" {
                return None;
            } else {
                continue;
            }
        };
        let values = value.as_array()?;
        if values.len() > 100 || (name == "to" && values.is_empty()) {
            return None;
        }
        for item in values {
            let text = bounded(item, 320)?;
            if !EMAIL.is_match(text) || text.starts_with('.') || text.contains("..") {
                return None;
            }
        }
    }
    if let Some(calendar) = input.get("calendarDraft") {
        if calendar.as_object()?.len() != 2 || !drafts::draft_id(calendar.get("id")?.as_str()?) {
            return None;
        }
        drafts::revision(calendar.get("revision")?)?;
    }
    if let Some(attachments) = input.get("attachments") {
        drafts::attachments(attachments)?;
    }
    if let Some(refs) = input.get("references") {
        let refs = refs.as_array()?;
        if refs.len() > 100 {
            return None;
        }
        for reference in refs {
            if !no_control(bounded(reference, 998)?) {
                return None;
            }
        }
    }
    if !no_control(bounded(input.get("subject")?, 998)?) {
        return None;
    }
    let body = bounded(input.get("body")?, 1_000_000)?;
    if body.is_empty() {
        return None;
    }
    if let Some(html) = input.get("html")
        && !compose_markup::matches(html.as_str()?, body)
    {
        return None;
    }
    if let Some(reference) = input.get("inReplyTo")
        && !no_control(bounded(reference, 998)?)
    {
        return None;
    }
    if let Some(thread) = input.get("threadId") {
        bounded(thread, 100)?;
    }
    let value = Value::Object(
        fields
            .into_iter()
            .filter_map(|field| input.get(field).cloned().map(|value| (field.into(), value)))
            .collect(),
    );
    (wire_json::encode(&value).len() <= 1_900_000).then_some(value)
}
