use laravel::routing::Router;

use crate::http::handlers::{bootstrap, csrf, mail_body, mail_state};

pub fn api(route: &mut Router) {
    route.get("/api/csrf", csrf);
    route.get("/api/bootstrap", bootstrap);
    route.get("/api/state", mail_state);
    route.get("/api/messages/{id}/body", mail_body);
}
