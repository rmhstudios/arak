//! Arak: Windows games on Apple silicon.
//!
//! Without arguments this opens the window. With a command it does that one
//! thing in the terminal, using the same data.

mod cli;
mod ui;

use std::path::Path;
use std::process::ExitCode;

use clap::Parser as _;

fn main() -> ExitCode {
    // winetricks unpacks cabinets with `cabextract`, which the Mac does not
    // have. Arak stands in for it, through a link with that name.
    let mut args = std::env::args();
    let name = args.next().unwrap_or_default();
    if Path::new(&name)
        .file_name()
        .is_some_and(|n| n == "cabextract")
    {
        let args: Vec<String> = args.collect();
        let code = arak_core::shim::cabextract(&args);
        return ExitCode::from(u8::try_from(code).unwrap_or(1));
    }

    let cli = cli::Cli::parse();
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_env("ARAK_LOG")
                .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new(cli.log_level())),
        )
        .with_writer(std::io::stderr)
        .without_time()
        .init();

    match run(cli) {
        Ok(code) => code,
        Err(e) => {
            eprintln!("arak: {e:#}");
            ExitCode::FAILURE
        }
    }
}

fn run(cli: cli::Cli) -> anyhow::Result<ExitCode> {
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()?;
    let core = arak_core::core::Core::open(arak_core::paths::Paths::discover()?)?;
    // Kept to the end of this process.
    let _hold = (!matches!(cli.command, Some(cli::Command::Finish))).then(|| core.hold());
    let result = match cli.command {
        Some(command) => runtime.block_on(cli::run(core, command)),
        None => {
            let page = cli.page.as_deref().and_then(ui::Page::named);
            ui::run(core, runtime.handle().clone(), page).map(|()| ExitCode::SUCCESS)
        }
    };
    runtime.shutdown_timeout(std::time::Duration::from_secs(2));
    result
}
