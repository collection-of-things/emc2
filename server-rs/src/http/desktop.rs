use std::path::{Component, Path, PathBuf};

use laravel::{
    container::Inject,
    http::{File, IntoResponse, Response, StatusCode},
    routing::{Params, Router},
};
use serde_json::json;

use super::handlers::{error, json_body};

const CSP: &str = "default-src 'self'; script-src 'self'; style-src 'self'; img-src 'self' blob: data: https:; worker-src 'self'; connect-src 'self'; object-src 'none'; media-src data:; base-uri 'none'; frame-ancestors 'none'";

pub struct Assets {
    root: Option<PathBuf>,
}

impl Assets {
    pub fn from_env() -> Self {
        let directory = std::env::var_os("MAIL_STATIC_DIR")
            .filter(|dir| !dir.is_empty())
            .map_or_else(|| PathBuf::from("dist"), PathBuf::from);
        Self {
            root: directory.canonicalize().ok().filter(|dir| dir.is_dir()),
        }
    }
}

pub fn routes(router: &mut Router) {
    router.get("/api/phone-access", phone_status);
    router.post("/api/phone-access/enable", phone_manage);
    router.post("/api/phone-access/disable", phone_manage);
    router.get("/", index);
    router.get("/{*path}", asset);
}

async fn phone_status() -> Response {
    json_body(json!({
        "supported":false,
        "state":"unavailable",
        "canManage":false,
        "message":"Phone access is configured in the browser web app running on a Tailscale host."
    }).to_string())
}

async fn phone_manage() -> Response {
    error(
        StatusCode::FORBIDDEN,
        "Manage phone access from the signed-in localhost browser on the host.",
    )
}

async fn index(assets: Inject<Assets>) -> Response {
    serve(assets, String::new()).await
}

async fn asset(assets: Inject<Assets>, Params(path): Params<String>) -> Response {
    if path == "api" || path.starts_with("api/") || path == "mcp" {
        return error(StatusCode::NOT_FOUND, "Not found.");
    }
    serve(assets, path).await
}

async fn serve(assets: Inject<Assets>, path: String) -> Response {
    match tokio::task::spawn_blocking(move || {
        let root = assets.root.as_ref()?;
        let safe = !path.split('/').any(|part| part.starts_with('.')) && Path::new(&path).components().all(|component| {
            matches!(component, Component::Normal(name)
                if !name.to_string_lossy().starts_with('.') && !name.to_string_lossy().contains(['\\', ':']))
        });
        if !safe {
            return None;
        }
        let candidate = root.join(path);
        let candidate = if candidate.is_dir() { candidate.join("index.html") } else { candidate };
        let find = |file: PathBuf| file.canonicalize().ok().filter(|path| path.starts_with(root) && path.is_file());
        find(candidate).or_else(|| find(root.join("index.html")))
    }).await {
        Ok(Some(file)) => File::new(file).into_response()
            .with_header("content-security-policy", CSP)
            .with_header("x-content-type-options", "nosniff"),
        _ => error(StatusCode::NOT_FOUND, "Not found."),
    }
}
