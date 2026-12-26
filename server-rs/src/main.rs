mod agent_provider;
mod agents;
mod app;
mod attachments;
mod attention_triage;
mod auto_labels;
mod calendar;
mod compose_markup;
mod contacts;
mod drafts;
mod events;
mod google_calendar;
mod http;
mod ical;
mod history_import;
mod imap_folders;
mod invitations;
mod logos;
mod mail_actions;
mod mail_summary;
mod mcp;
mod message_content;
mod messages;
mod native_privacy;
mod native_reader;
mod notification_policy;
mod offers;
mod outbox;
mod provider_search;
mod providers;
mod reply_reminders;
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
    io::{BufRead, Read, Write},
    sync::{
        Arc, RwLock,
        atomic::{AtomicBool, AtomicU64, Ordering},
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
    let desktop_token = settings.desktop_token_handle();
    let token_generation = settings.token_generation();
    let store = store::Store::from_env()?;
    store.hold_outbox(true)?;
    let tray_mode = std::env::var("MAIL_DESKTOP_TRAY").as_deref() == Ok("1");
    let sidecar_mode = std::env::var("MAIL_DESKTOP_SIDECAR").as_deref() == Ok("1");
    let desktop_online = (!tray_mode && sidecar_mode).then(|| Arc::new(AtomicBool::new(false)));
    let drain_on_exit = std::env::var("MAIL_DESKTOP_DRAIN_ON_EXIT").as_deref() == Ok("1");
    let (app, store, dispatch) = app::configure(settings, store, port, desktop_online.clone());
    let service = app.serve(std::net::SocketAddr::from(([127, 0, 0, 1], port)));
    if tray_mode {
        let (parent_closed, closed) = tokio::sync::oneshot::channel();
        let tray_dispatch = dispatch.clone();
        let announcer = dispatch.clone();
        tokio::spawn(async move { announcer.events.announce(std::io::stdout()).await });
        std::thread::spawn(move || {
            read_tray_commands(
                std::io::stdin().lock(),
                std::io::stdout(),
                &desktop_token,
                Some(&token_generation),
                Some(&tray_dispatch),
            );
            let _ = parent_closed.send(());
        });
        tokio::select! {
            result = service => result?,
            _ = closed => {
                dispatch.shutdown_drain(store).await;
                std::process::exit(0);
            }
        }
    } else if let Some(online) = desktop_online {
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

fn valid_tray_token(value: &str) -> bool {
    value.len() == 64 && value.bytes().all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f'))
}

fn read_tray_commands(
    input: impl BufRead,
    mut output: impl Write,
    desktop_token: &RwLock<String>,
    token_generation: Option<&AtomicU64>,
    dispatch: Option<&outbox::Dispatch>,
) {
    for line in input.lines().map_while(|line| line.ok()) {
        let trimmed = line.trim_end_matches('\r');
        if let Some(token) = trimmed.strip_prefix("SESSION ") {
            if valid_tray_token(token) {
                *desktop_token
                    .write()
                    .unwrap_or_else(|poisoned| poisoned.into_inner()) = token.to_owned();
                if let Some(generation) = token_generation {
                    generation.fetch_add(1, Ordering::SeqCst);
                }
                if let Some(dispatch) = dispatch {
                    dispatch.events.changed();
                }
                let _ = writeln!(output, "PROFILE_SESSION");
                let _ = output.flush();
            }
        } else if let Some(token) = trimmed.strip_prefix("REVOKE ")
            && valid_tray_token(token)
        {
            *desktop_token
                .write()
                .unwrap_or_else(|poisoned| poisoned.into_inner()) = token.to_owned();
            if let Some(generation) = token_generation {
                generation.fetch_add(1, Ordering::SeqCst);
            }
            if let Some(dispatch) = dispatch {
                dispatch.events.changed();
            }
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

    #[test]
    fn tray_pipe_rotates_and_revokes_valid_session_tokens() {
        let initial = "0".repeat(64);
        let session = "a".repeat(64);
        let revoked = "b".repeat(64);
        let token = RwLock::new(initial.clone());
        let generation = AtomicU64::new(0);
        let input = format!("SESSION invalid\nSESSION {session}\nREVOKE {revoked}\n");
        let mut output = Vec::new();
        read_tray_commands(input.as_bytes(), &mut output, &token, Some(&generation), None);
        assert_eq!(String::from_utf8(output).unwrap(), "PROFILE_SESSION\n");
        assert_eq!(*token.read().unwrap(), revoked);
        assert_eq!(generation.load(Ordering::SeqCst), 2);
    }
}
