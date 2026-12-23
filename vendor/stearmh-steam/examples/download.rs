//! Downloads an app anonymously (works for free tools such as the Steamworks SDK Redist, 1007).
//!
//! ```sh
//! cargo run -p stearmh-steam --example download -- 1007 ./out
//! ```

use stearmh_steam::content::{self, CancelToken, Progress, TargetOs};
use stearmh_steam::{LogonCredentials, SteamClient};

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    tracing_subscriber::fmt()
        .with_env_filter(tracing_subscriber::EnvFilter::from_default_env())
        .init();
    let mut args = std::env::args().skip(1);
    let app_id: u32 = args.next().and_then(|a| a.parse().ok()).unwrap_or(1007);
    let dest = std::path::PathBuf::from(args.next().unwrap_or_else(|| "stearmh-download".into()));

    let client = SteamClient::connect().await?;
    client.logon(&LogonCredentials::Anonymous).await?;
    let plan = content::plan_install(&client, app_id, TargetOs::current(), "public").await?;
    println!(
        "{} ({} depots, ~{} bytes) -> {}",
        plan.name,
        plan.depots.len(),
        plan.total_size(),
        dest.display()
    );

    let (tx, mut rx) = tokio::sync::watch::channel(Progress::default());
    let printer = tokio::spawn(async move {
        while rx.changed().await.is_ok() {
            let p = rx.borrow().clone();
            eprint!(
                "\r{:?} {}/{} files, {}/{} bytes   ",
                p.phase, p.done_files, p.total_files, p.done_bytes, p.total_bytes
            );
        }
    });
    let manifests = content::install(
        &client,
        &plan,
        &dest.join(&plan.install_dir),
        tx,
        CancelToken::default(),
    )
    .await?;
    printer.await?;
    eprintln!();
    for m in manifests {
        println!(
            "depot {} manifest {}: {} files",
            m.depot_id,
            m.manifest_id,
            m.files.len()
        );
    }
    Ok(())
}
