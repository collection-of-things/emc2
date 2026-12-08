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

use std::{
    io::Read,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
};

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
    let desktop_online = (std::env::var("MAIL_DESKTOP_SIDECAR").as_deref() == Ok("1"))
        .then(|| Arc::new(AtomicBool::new(false)));
    let drain_on_exit = std::env::var("MAIL_DESKTOP_DRAIN_ON_EXIT").as_deref() == Ok("1");
    let (app, store, dispatch) = app::configure(settings, store, port, desktop_online.clone());
    let service = app.serve(std::net::SocketAddr::from(([127, 0, 0, 1], port)));
    if let Some(online) = desktop_online {
        let (parent_closed, closed) = tokio::sync::oneshot::channel();
        std::thread::spawn(move || {
            read_parent_online(std::io::stdin().lock(), &online);
            let _ = parent_closed.send(());
        });
        tokio::select! {
            result = service => result?,
            _ = closed => {
                if drain_on_exit {
                    dispatch.shutdown_drain(store).await;
                }
                std::process::exit(0);
            }
        }
    } else {
        service.await?;
    }
    Ok(())
}

fn read_parent_online(input: impl Read, online: &AtomicBool) {
    for byte in input.bytes().map_while(|byte| byte.ok()) {
        match byte {
            b'0' => online.store(false, Ordering::SeqCst),
            b'1' => online.store(true, Ordering::SeqCst),
            _ => (),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parent_pipe_applies_electrons_online_state() {
        let online = AtomicBool::new(false);
        read_parent_online(&b"1"[..], &online);
        assert!(online.load(Ordering::SeqCst));
        read_parent_online(&b"0"[..], &online);
        assert!(!online.load(Ordering::SeqCst));
    }
}
