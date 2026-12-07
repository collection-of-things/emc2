use laravel::container::Inject;
use laravel::http::{IntoResponse, Json, Response, StatusCode};
use serde_json::json;

use crate::{app::Settings, store::Store};

pub async fn bootstrap(settings: Inject<Settings>, store: Inject<Store>) -> Response {
    match settings.bootstrap(&store) {
        Ok(status) => Json(status).into_response(),
        Err(_) => error(
            StatusCode::INTERNAL_SERVER_ERROR,
            "The mail store could not be read.",
        ),
    }
}

pub fn error(status: StatusCode, message: &str) -> Response {
    (status, Json(json!({ "error": message }))).into_response()
}
