use laravel::routing::Router;

use crate::http::handlers::bootstrap;

pub fn api(route: &mut Router) {
    route.get("/api/bootstrap", bootstrap);
}
