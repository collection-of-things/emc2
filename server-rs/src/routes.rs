use laravel::routing::Router;

use crate::drafts::{create_draft, delete_draft, list_drafts, read_draft, save_draft};
use crate::http::handlers::{bootstrap, csrf, mail_body, mail_state};
use crate::http::settings::{get_inbox_autopilot, put_inbox_autopilot};
use crate::mail_actions;
use crate::outbox;
use crate::providers;

pub fn api(route: &mut Router) {
    route.get("/api/csrf", csrf);
    route.get("/api/bootstrap", bootstrap);
    route.get("/api/state", mail_state);
    route.post("/api/sync", providers::sync);
    route.post("/api/oauth/google/start", providers::oauth::start);
    route.get("/api/oauth/google", providers::oauth::consent);
    route.get("/api/oauth/google/callback", providers::oauth::callback);
    route.get("/api/messages/{id}/body", mail_body);
    route.patch("/api/messages/{id}", mail_actions::apply);
    route.post("/api/messages/{id}/undo", mail_actions::undo);
    route.get("/api/inbox-autopilot", get_inbox_autopilot);
    route.put("/api/inbox-autopilot", put_inbox_autopilot);
    route.get("/api/accounts/{account_id}/drafts", list_drafts);
    route.post("/api/accounts/{account_id}/drafts", create_draft);
    route.get("/api/accounts/{account_id}/drafts/{id}", read_draft);
    route.put("/api/accounts/{account_id}/drafts/{id}", save_draft);
    route.delete("/api/accounts/{account_id}/drafts/{id}", delete_draft);
    route.post("/api/send", outbox::enqueue);
    route.get("/api/outbox", outbox::list);
    route.post("/api/outbox/{id}/send", outbox::submit);
    route.post("/api/outbox/{id}/reschedule", outbox::reschedule);
    route.post("/api/outbox/{id}/edit", outbox::edit);
    route.delete("/api/outbox/{id}", outbox::discard);
    route.post("/api/lifecycle/drain", outbox::drain);
    route.post("/api/lifecycle/resume", outbox::resume);
}
