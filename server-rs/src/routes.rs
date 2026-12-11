use laravel::routing::Router;

use crate::drafts::{create_draft, delete_draft, list_drafts, read_draft, save_draft};
use crate::http::handlers::{bootstrap, csrf, mail_body, mail_state};
use crate::http::settings::{get_inbox_autopilot, put_inbox_autopilot};
use crate::mail_actions;
use crate::outbox;
use crate::providers;

pub fn api(route: &mut Router) {
    route.get("/api/csrf", csrf);
    crate::http::desktop::routes(route);
    crate::contacts::routes(route);
    crate::calendar::routes(route);
    crate::mcp::routes(route);
    crate::logos::routes(route);
    crate::saved_views::routes(route);
    crate::workspace::routes(route);
    crate::workspace_backup::routes(route);
    crate::workspace_edits::routes(route);
    crate::rules::routes(route);
    crate::reply_reminders::routes(route);
    crate::attachments::routes(route);
    crate::agents::routes(route);
    crate::messages::routes(route);
    crate::notification_policy::routes(route);
    crate::imap_folders::routes(route);
    crate::history_import::routes(route);
    crate::auto_labels::routes(route);
    route.get("/api/bootstrap", bootstrap);
    route.get("/api/state", mail_state);
    route.get("/api/desktop/events", crate::events::subscribe);
    route.post("/api/sync", providers::sync);
    route.post("/api/accounts/imap", providers::accounts::connect);
    route.patch("/api/accounts/imap", providers::rename_imap_id);
    route.delete("/api/accounts/imap", providers::remove_imap_id);
    route.post(
        "/api/accounts/{id}/reconnect",
        providers::accounts::reconnect,
    );
    route.post("/api/storage/compact", crate::http::maintenance::compact);
    route.patch("/api/accounts/{id}", providers::rename);
    route.delete("/api/accounts/{id}", providers::remove);
    route.post("/api/oauth/google/start", providers::oauth::start);
    route.get("/api/oauth/google", providers::oauth::consent);
    route.get("/api/oauth/google/callback", providers::oauth::callback);
    providers::microsoft_oauth::routes(route);
    route.get("/api/messages/{id}/body", mail_body);
    route.get(
        "/api/messages/{id}/conversation",
        crate::workspace::conversation,
    );
    route.get(
        "/api/messages/{id}/attachments/{attachment_id}",
        crate::http::handlers::mail_attachment,
    );
    route.get("/api/messages/search", crate::search::search);
    route.patch("/api/messages/{id}", mail_actions::apply);
    route.post("/api/messages/batch", mail_actions::batch::apply_batch);
    route.patch("/api/messages/batch", mail_actions::apply_batch_id);
    route.delete("/api/rules/{id}", mail_actions::delete_rule);
    route.post("/api/messages/{id}/undo", mail_actions::undo);
    route.get("/api/inbox-autopilot", get_inbox_autopilot);
    route.put("/api/inbox-autopilot", put_inbox_autopilot);
    route.post("/api/config", crate::http::settings::save_config);
    route.get(
        "/api/compose-preferences",
        crate::http::settings::get_compose,
    );
    route.put(
        "/api/compose-preferences",
        crate::http::settings::put_compose,
    );
    route.put("/api/privacy-words", crate::http::settings::put_privacy);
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
    route.post("/api/lifecycle/hold", outbox::hold);
    route.post("/api/lifecycle/resume", outbox::resume);
}

#[cfg(test)]
mod tests {
    use std::{collections::BTreeSet, path::Path, process::Command};

    use super::*;

    #[test]
    #[ignore = "cutover gate: invoke explicitly until the remaining routes are ported"]
    fn express_desktop_routes_have_rust_counterparts() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap();
        let mut command = Command::new("node");
        command.env_clear();
        for name in ["PATH", "SystemRoot", "WINDIR"] {
            if let Some(value) = std::env::var_os(name) {
                command.env(name, value);
            }
        }
        let node = command
            .current_dir(root)
            .args(["--import", "tsx", "server-rs/tests/express-routes.mjs"])
            .output()
            .unwrap();
        assert!(
            node.status.success(),
            "{}",
            String::from_utf8_lossy(&node.stderr)
        );
        let express: Vec<String> = serde_json::from_slice(&node.stdout).unwrap();
        let rust = laravel::Application::configure()
            .replace_env(laravel::config::Env::default())
            .with_routing(|routing, _| {
                routing.routes(api);
            })
            .create();
        let parameter = regex::Regex::new(r":\w+|\{[^/*][^/{}]*\}").unwrap();
        let wildcard = regex::Regex::new(r"\{\*\w+\}").unwrap();
        let normalize = |uri: &str| {
            let uri = wildcard.replace_all(uri, "{*}");
            parameter.replace_all(&uri, "{}").into_owned()
        };
        let available: BTreeSet<_> = rust
            .routes()
            .iter()
            .flat_map(|route| {
                route
                    .methods
                    .iter()
                    .map(|method| (method.as_str(), normalize(&route.uri)))
            })
            .collect();
        let missing: Vec<_> = express
            .iter()
            .filter(|entry| {
                let (method, uri) = entry.split_once(' ').unwrap();
                let uri = normalize(uri);
                !available.contains(&(method, uri.clone())) && !available.contains(&("ANY", uri))
            })
            .collect();
        if missing.is_empty() {
            println!(
                "0 of {} desktop Express routes have no Rust counterpart",
                express.len()
            );
        }
        assert!(
            missing.is_empty(),
            "{} of {} desktop Express routes have no Rust counterpart:\n{}",
            missing.len(),
            express.len(),
            missing
                .iter()
                .map(|r| r.as_str())
                .collect::<Vec<_>>()
                .join("\n")
        );
    }
}
