use laravel::routing::Router;

use crate::drafts::{list_drafts, read_draft};
use crate::http::handlers::{bootstrap, csrf, mail_body, mail_state};
use crate::http::settings::{get_inbox_autopilot, put_inbox_autopilot};

pub fn api(route: &mut Router) {
    route.get("/api/csrf", csrf);
    route.get("/api/bootstrap", bootstrap);
    route.get("/api/state", mail_state);
    route.get("/api/messages/{id}/body", mail_body);
    route.get("/api/inbox-autopilot", get_inbox_autopilot);
    route.put("/api/inbox-autopilot", put_inbox_autopilot);
    route.get("/api/accounts/{account_id}/drafts", list_drafts);
    route.get("/api/accounts/{account_id}/drafts/{id}", read_draft);
}
