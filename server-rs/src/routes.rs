use laravel::routing::Router;

use crate::http::handlers::{bootstrap, mail_state};

pub fn api(route: &mut Router) {
    route.get("/api/bootstrap", bootstrap);
    route.get("/api/state", mail_state);
}
