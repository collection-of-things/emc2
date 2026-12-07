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
mod native_privacy;
mod native_reader;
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
    app::configure(settings, store, port)
        .serve(std::net::SocketAddr::from(([127, 0, 0, 1], port)))
        .await?;
    Ok(())
}
