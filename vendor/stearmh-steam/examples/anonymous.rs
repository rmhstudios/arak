//! Connects anonymously and prints public product info.
//!
//! ```sh
//! cargo run -p stearmh-steam --example anonymous -- 440
//! ```

use stearmh_steam::{LogonCredentials, SteamClient};

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    tracing_subscriber::fmt()
        .with_env_filter(tracing_subscriber::EnvFilter::from_default_env())
        .init();
    let app_id: u32 = std::env::args()
        .nth(1)
        .and_then(|a| a.parse().ok())
        .unwrap_or(440);

    let client = SteamClient::connect().await?;
    println!("connected to {}", client.endpoint());
    let session = client.logon(&LogonCredentials::Anonymous).await?;
    println!(
        "logged on as {:?} (cell {})",
        session.steam_id, session.cell_id
    );

    let info = client.app_info(&[app_id]).await?;
    let app = info.get(&app_id).ok_or("app not returned")?;
    println!("{app_id}: {}", app.str("common/name").unwrap_or("?"));
    if let Some(depots) = app.obj("depots") {
        let n = depots
            .iter()
            .filter(|(k, _)| k.parse::<u32>().is_ok())
            .count();
        println!("{n} depots");
    }
    client.logoff()?;
    Ok(())
}
