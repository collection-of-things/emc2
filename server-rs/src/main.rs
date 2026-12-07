mod app;
mod drafts;
mod http;
mod mail_summary;
mod native_privacy;
mod native_reader;
mod routes;
mod store;
mod wire_json;

use anyhow::{Context, Result};

#[tokio::main(flavor = "current_thread")]
async fn main() -> Result<()> {
    let port = std::env::var("SERVER_PORT")
        .unwrap_or_else(|_| "32145".into())
        .parse::<u16>()
        .context("Invalid SERVER_PORT")?;
    let settings = app::Settings::from_env()?;
    let store = store::Store::from_env()?;
    app::configure(settings, store)
        .serve(std::net::SocketAddr::from(([127, 0, 0, 1], port)))
        .await?;
    Ok(())
}
