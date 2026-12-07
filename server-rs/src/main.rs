mod agent_provider;
mod agents;
mod app;
mod attachments;
mod calendar;
mod compose_markup;
mod contacts;
mod drafts;
mod events;
mod google_calendar;
mod http;
mod ical;
mod invitations;
mod logos;
mod mail_actions;
mod mail_summary;
mod mcp;
mod message_content;
mod messages;
mod offers;
mod outbox;
mod provider_search;
mod providers;
mod routes;
mod rules;
mod saved_views;
mod search;
mod sorting;
mod store;
mod unsubscribe;
mod wire_json;
mod workspace;
mod workspace_backup;
mod workspace_edits;

use anyhow::{Context, Result};

#[tokio::main(flavor = "current_thread")]
async fn main() -> Result<()> {
    let port = std::env::var("SERVER_PORT")
        .unwrap_or_else(|_| "32145".into())
        .parse::<u16>()
        .context("Invalid SERVER_PORT")?;
    let settings = app::Settings::from_env(port)?;
    let store = store::Store::from_env()?;
    store.hold_outbox(true)?;
    let service = app::configure(settings, store, port)
        .serve(std::net::SocketAddr::from(([127, 0, 0, 1], port)));
    if std::env::var("MAIL_DESKTOP_SIDECAR").as_deref() == Ok("1") {
        let (parent_closed, closed) = tokio::sync::oneshot::channel();
        std::thread::spawn(move || {
            let _ = std::io::copy(&mut std::io::stdin().lock(), &mut std::io::sink());
            let _ = parent_closed.send(());
        });
        tokio::select! {
            result = service => result?,
            _ = closed => std::process::exit(0),
        }
    } else {
        service.await?;
    }
    Ok(())
}
