//! Arak in the terminal.

use std::io::{IsTerminal as _, Write as _};
use std::path::PathBuf;
use std::process::ExitCode;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use anyhow::{Context as _, bail, ensure};
use arak_core::bottle::{Bottle, Sync};
use arak_core::core::{Core, Game, Source};
use arak_core::dlc::Choice;
use arak_core::engine::Manifest;
use arak_core::recipe::{self, Kind};
use arak_core::renderer::{APPLE_LICENCE_TEXT, Renderer};
use arak_core::steam::workshop;
use arak_core::steam::{Guard, SignIn};
use arak_core::system;
use arak_core::task::{Task, human_bytes};
use clap::{Parser, Subcommand, ValueEnum};

/// Windows games on Apple silicon.
///
/// Without a command, Arak opens its window.
#[derive(Debug, Parser)]
#[command(name = "arak", version = arak_core::update::VERSION)]
pub struct Cli {
    #[command(subcommand)]
    pub command: Option<Command>,
    /// Open the window on this page: library, stores, activity, bottles,
    /// settings, or a game such as steam:620.
    #[arg(long, value_name = "PAGE")]
    pub page: Option<String>,
}

#[derive(Debug, Subcommand)]
pub enum Command {
    /// Install Rosetta, the engine and the first bottle
    Setup,
    /// What is installed, and what this Mac can do
    Status,
    /// Sign in to a store
    Login {
        store: Store,
        /// Steam: use this account name and a password instead of a QR code
        #[arg(long)]
        account: Option<String>,
    },
    /// Sign out of a store
    Logout { store: Store },
    /// List your games
    Library {
        /// Only games whose title contains this
        filter: Option<String>,
        /// Only installed games
        #[arg(long)]
        installed: bool,
        /// Ask the stores first
        #[arg(long)]
        refresh: bool,
        #[arg(long)]
        json: bool,
    },
    /// Download and install a game, or update it
    Install {
        /// A key from `arak library`, a Steam app id, or a title. The app id of
        /// a free Steam game also adds it to your account
        game: String,
        #[arg(long)]
        bottle: Option<String>,
    },
    /// List a game's DLC, or add and remove it
    Dlc {
        game: String,
        /// Install this one, by id or title
        #[arg(long, value_name = "DLC")]
        add: Vec<String>,
        /// Delete this one's files and leave it out from now on
        #[arg(long, value_name = "DLC")]
        remove: Vec<String>,
    },
    /// List a game's Workshop mods, find more, and add or remove them
    Mods {
        game: String,
        /// Look for mods
        #[arg(long, value_name = "TEXT")]
        search: Option<String>,
        /// Subscribe to this one, by its id or link
        #[arg(long, value_name = "MOD")]
        add: Vec<String>,
        /// Unsubscribe from this one, by its id or link
        #[arg(long, value_name = "MOD")]
        remove: Vec<String>,
    },
    /// Check a game's files and download what is damaged
    Verify { game: String },
    /// Delete a game's files
    Uninstall { game: String },
    /// Play a game
    Play {
        game: String,
        #[arg(long, value_parser = renderer)]
        renderer: Option<Renderer>,
    },
    /// Run any Windows program
    Run {
        #[arg(long)]
        bottle: Option<String>,
        #[arg(long, value_parser = renderer)]
        renderer: Option<Renderer>,
        #[arg(required = true, trailing_var_arg = true, allow_hyphen_values = true)]
        command: Vec<String>,
    },
    /// Put a Windows program in the library
    Add {
        file: PathBuf,
        #[arg(long)]
        name: Option<String>,
        #[arg(long)]
        bottle: Option<String>,
    },
    /// Open the Windows version of Steam
    Steam {
        #[arg(long)]
        bottle: Option<String>,
    },
    /// Manage engines
    #[command(subcommand)]
    Engine(EngineCommand),
    /// Manage bottles
    #[command(subcommand)]
    Bottle(BottleCommand),
    /// Install launchers and Windows components
    #[command(subcommand)]
    Component(ComponentCommand),
    /// Read or accept Apple's licence for D3DMetal
    Licence {
        /// Accept it
        #[arg(long)]
        accept: bool,
    },
    /// Install the latest version of Arak
    Update,
    /// Ends what is left in the bottles once the last game has quit
    #[command(hide = true)]
    Finish,
}

#[derive(Clone, Copy, Debug, ValueEnum)]
pub enum Store {
    Steam,
    Epic,
}

#[derive(Debug, Subcommand)]
pub enum EngineCommand {
    /// Engines for this Mac
    List,
    /// Download an engine, by name or from a manifest file
    Install { id: String },
    /// Delete an engine
    Remove { id: String },
    /// Switch to an engine, along with the bottles on the current one
    Use { id: String },
}

#[derive(Debug, Subcommand)]
pub enum BottleCommand {
    List,
    Create {
        name: String,
    },
    Delete {
        name: String,
        /// Do not ask
        #[arg(long)]
        yes: bool,
    },
    /// Change how a bottle runs games
    Set {
        name: String,
        /// `auto`, or a renderer
        #[arg(long)]
        renderer: Option<String>,
        #[arg(long, value_parser = sync)]
        sync: Option<Sync>,
        #[arg(long)]
        engine: Option<String>,
        /// Frames per second, 0 for no limit
        #[arg(long)]
        fps: Option<u32>,
        #[arg(long)]
        hud: Option<bool>,
        #[arg(long)]
        metalfx: Option<bool>,
        #[arg(long)]
        steam_overlay: Option<bool>,
        #[arg(long)]
        avx: Option<bool>,
        #[arg(long)]
        retina: Option<bool>,
    },
    /// End every program in a bottle
    Stop {
        name: Option<String>,
    },
}

#[derive(Debug, Subcommand)]
pub enum ComponentCommand {
    List,
    Install {
        id: String,
        #[arg(long)]
        bottle: Option<String>,
    },
}

fn renderer(text: &str) -> Result<Renderer, String> {
    Renderer::from_id(text).ok_or_else(|| {
        let all = Renderer::ALL.map(Renderer::id).join(", ");
        format!("choose one of {all}")
    })
}

fn sync(text: &str) -> Result<Sync, String> {
    Sync::from_id(text).ok_or_else(|| "choose one of msync, esync, none".into())
}

impl Cli {
    pub fn log_level(&self) -> &'static str {
        if self.command.is_some() {
            "error"
        } else {
            "warn,arak=info,arak_core=info"
        }
    }
}

/// A task that reports to the terminal.
fn terminal_task(title: &str) -> Task {
    struct Shown {
        phase: String,
        at: Instant,
    }
    let live = std::io::stderr().is_terminal();
    let slot: Arc<Mutex<Option<Task>>> = Arc::default();
    let shown = Mutex::new(Shown {
        phase: String::new(),
        at: Instant::now(),
    });
    let task = {
        let slot = slot.clone();
        Task::new(
            title,
            "cli",
            Arc::new(move || {
                let Some(task) = slot.lock().expect("task slot").clone() else {
                    return;
                };
                let mut shown = shown.lock().expect("progress");
                let phase = task.phase();
                let mut err = std::io::stderr().lock();
                if phase != shown.phase {
                    let start = if live { "\r\x1b[K" } else { "" };
                    let _ = writeln!(err, "{start}{phase}");
                    shown.phase = phase;
                }
                let (done, total) = task.progress();
                if live && total > 0 && shown.at.elapsed() > Duration::from_millis(100) {
                    shown.at = Instant::now();
                    let speed = task
                        .speed()
                        .map_or_else(String::new, |s| format!("  {}/s", human_bytes(s as u64)));
                    let _ = write!(
                        err,
                        "\r\x1b[K  {:>3} %  {} of {}{speed}",
                        done * 100 / total,
                        human_bytes(done),
                        human_bytes(total),
                    );
                    if done >= total {
                        let _ = writeln!(err);
                    }
                    let _ = err.flush();
                }
            }),
        )
    };
    *slot.lock().expect("task slot") = Some(task.clone());
    // Control-C stops cleanly: downloads resume, and a game is asked to quit.
    let stop = task.clone();
    tokio::spawn(async move {
        if tokio::signal::ctrl_c().await.is_ok() {
            stop.cancel();
            if tokio::signal::ctrl_c().await.is_ok() {
                std::process::exit(130);
            }
        }
    });
    task
}

fn ask(question: &str) -> anyhow::Result<String> {
    eprint!("{question} ");
    std::io::stderr().flush()?;
    let mut line = String::new();
    ensure!(
        std::io::stdin().read_line(&mut line)? > 0,
        "nobody is there to answer"
    );
    Ok(line.trim().to_owned())
}

fn ask_secret(question: &str) -> anyhow::Result<String> {
    let echo = |on: bool| {
        let _ = std::process::Command::new("stty")
            .arg(if on { "echo" } else { "-echo" })
            .status();
    };
    let hidden = std::io::stdin().is_terminal();
    if hidden {
        echo(false);
    }
    let answer = ask(question);
    if hidden {
        echo(true);
        eprintln!();
    }
    answer
}

/// A game by key, Steam id or title.
fn find(core: &Core, wanted: &str) -> anyhow::Result<Game> {
    let games = core.games();
    let lower = wanted.to_lowercase();
    let steam = format!("steam:{wanted}");
    if let Some(g) = games
        .iter()
        .find(|g| g.key == wanted || g.key == steam)
        .or_else(|| games.iter().find(|g| g.title.to_lowercase() == lower))
    {
        return Ok(g.clone());
    }
    let near: Vec<&Game> = games
        .iter()
        .filter(|g| g.title.to_lowercase().contains(&lower))
        .collect();
    match near.as_slice() {
        [] => bail!("no game called {wanted}. See `arak library --refresh`"),
        [one] => Ok((*one).clone()),
        many => {
            let list: Vec<String> = many
                .iter()
                .take(12)
                .map(|g| format!("  {}  {}", g.key, g.title))
                .collect();
            bail!("{wanted} could be any of these:\n{}", list.join("\n"))
        }
    }
}

pub async fn run(core: Core, command: Command) -> anyhow::Result<ExitCode> {
    let default_bottle = core.settings().default_bottle;
    let bottle_or = |b: Option<String>| b.unwrap_or_else(|| default_bottle.clone());
    match command {
        Command::Setup => {
            core.set_up(&terminal_task("Setup")).await?;
            println!("Arak is ready.");
        }
        Command::Status => status(&core),
        Command::Login { store, account } => login(&core, store, account).await?,
        Command::Logout { store } => match store {
            Store::Steam => {
                if let Some(account) = core.settings().steam_account {
                    core.steam.sign_out(&account).await;
                }
                core.update_settings(|s| s.steam_account = None);
            }
            Store::Epic => {
                core.epic.sign_out().await;
                core.update_settings(|s| s.epic_account = None);
            }
        },
        Command::Library {
            filter,
            installed,
            refresh,
            json,
        } => {
            if refresh {
                for (source, e) in core.refresh_library().await {
                    eprintln!("{}: {e:#}", source.label());
                }
            }
            library(&core, filter.as_deref(), installed, json)?;
        }
        Command::Install { game, bottle } => {
            let game = match (find(&core, &game), game.parse()) {
                (Ok(game), _) => game,
                // Not in the library, but it may be free.
                (Err(_), Ok(id)) => core.claim_steam_game(id).await?,
                (Err(e), Err(_)) => return Err(e),
            };
            let bottle = bottle_or(bottle);
            let task = terminal_task(&game.title);
            core.install(&game, &bottle, false, &Choice::new(), &task)
                .await?;
            println!("{} is installed.", game.title);
        }
        Command::Dlc { game, add, remove } => {
            let game = find(&core, &game)?;
            dlc(&core, &game, &add, &remove).await?;
        }
        Command::Mods {
            game,
            search,
            add,
            remove,
        } => {
            let game = find(&core, &game)?;
            let ids = |list: Vec<String>| -> anyhow::Result<Vec<u64>> {
                let id = |m: &String| {
                    workshop::id_in(m).with_context(|| format!("{m} is not a mod's id or link"))
                };
                list.iter().map(id).collect()
            };
            let (add, remove) = (ids(add)?, ids(remove)?);
            for (id, on) in add
                .into_iter()
                .map(|id| (id, true))
                .chain(remove.into_iter().map(|id| (id, false)))
            {
                let task = terminal_task(&game.title);
                core.set_mod(&game, id, on, &task).await?;
            }
            let list = if let Some(text) = search {
                core.search_mods(&game, &text).await?
            } else {
                if let Err(e) = core.look_up_dlc(&game).await {
                    eprintln!("Showing what was known before: {e:#}");
                }
                let mods = core.extras(&game).mods;
                mods.with_context(|| format!("{} has no Workshop", game.title))?
            };
            for m in list {
                let mark = if m.installed { "●" } else { "○" };
                println!("{mark} {:11} {:>9}  {}", m.id, human_bytes(m.size), m.title);
            }
        }
        Command::Verify { game } => {
            let game = find(&core, &game)?;
            ensure!(game.installed, "{} is not installed", game.title);
            let task = terminal_task(&game.title);
            core.install(&game, &game.bottle, true, &Choice::new(), &task)
                .await?;
            println!("{} is in order.", game.title);
        }
        Command::Uninstall { game } => {
            let game = find(&core, &game)?;
            core.uninstall(&game).await?;
            println!("{} is gone.", game.title);
        }
        Command::Play { game, renderer } => {
            let game = find(&core, &game)?;
            if let Some(renderer) = renderer {
                core.update_settings(|s| {
                    s.games.entry(game.key.clone()).or_default().renderer = Some(renderer);
                });
            }
            let session = core.play(&game, &terminal_task(&game.title), || {}).await?;
            if session.failed {
                eprintln!("{} closed right away.", game.title);
                if let Some(r) = session.suggestion {
                    eprintln!("Try: arak play {} --renderer {}", game.key, r.id());
                }
                if let Some(log) = session.log {
                    eprintln!("Log: {}", log.display());
                }
                return Ok(ExitCode::FAILURE);
            }
        }
        Command::Run {
            bottle,
            renderer,
            mut command,
        } => {
            // A path from this folder means nothing inside the bottle.
            if let Ok(full) = std::fs::canonicalize(&command[0]) {
                command[0] = full.to_string_lossy().into_owned();
            }
            let outcome = core
                .run_program(&bottle_or(bottle), command, renderer, &terminal_task("Run"))
                .await?;
            print!("{}", outcome.log_tail(40));
            return Ok(ExitCode::from(outcome.status.try_into().unwrap_or(1)));
        }
        Command::Add { file, name, bottle } => {
            let file = std::fs::canonicalize(&file)
                .with_context(|| format!("no file at {}", file.display()))?;
            let key = core.add_program(&bottle_or(bottle), &file, &name.unwrap_or_default())?;
            println!("Added. Play it with: arak play \"{key}\"");
        }
        Command::Steam { bottle } => {
            core.open_steam(&bottle_or(bottle), &terminal_task("Steam"))
                .await?;
        }
        Command::Engine(command) => engine(&core, command).await?,
        Command::Bottle(command) => bottle(&core, command, &default_bottle).await?,
        Command::Component(ComponentCommand::List) => {
            for r in recipe::all().iter().filter(|r| r.kind != Kind::Game) {
                println!("{:26} {}", r.id, r.title);
            }
        }
        Command::Component(ComponentCommand::Install { id, bottle }) => {
            core.apply_recipe(&bottle_or(bottle), &id, &terminal_task(&id))
                .await?;
            println!("{id} is installed.");
        }
        Command::Licence { accept } => {
            if accept {
                core.accept_apple_licence();
                core.add_d3dmetal(&terminal_task("D3DMetal")).await?;
                println!("Accepted. D3DMetal is available to your games.");
            } else {
                println!("{APPLE_LICENCE_TEXT}");
                if core.apple_licence_accepted() {
                    println!("You have accepted this licence.");
                } else {
                    println!("To accept it: arak licence --accept");
                }
            }
        }
        Command::Finish => core.finish().await?,
        Command::Update => match arak_core::update::check(&core.http).await? {
            None => println!("Arak {} is the latest version.", arak_core::update::VERSION),
            Some(release) => {
                let task = terminal_task("Update");
                arak_core::update::install(&core.paths, &core.http, &release, &task).await?;
                println!("Arak {} is installed.", release.version);
            }
        },
    }
    Ok(ExitCode::SUCCESS)
}

fn status(core: &Core) {
    let (major, minor) = system::macos_version();
    let yes = |b: bool| if b { "yes" } else { "no" };
    println!("Arak {}", arak_core::update::VERSION);
    println!("Mac              {}, macOS {major}.{minor}", system::chip());
    println!("Rosetta 2        {}", yes(system::rosetta_ready()));
    println!("Data             {}", core.paths.home.display());
    let settings = core.settings();
    let who = |a: &Option<String>| a.clone().unwrap_or_else(|| "not signed in".into());
    println!("Steam            {}", who(&settings.steam_account));
    println!("Epic Games       {}", who(&settings.epic_account));
    match core.default_engine() {
        None => println!("Engine           none. Run: arak setup"),
        Some(engine) => {
            println!("Engine           {}", engine.manifest.display_name);
            for r in Renderer::ALL {
                let state = r.problem(&engine, major).unwrap_or_else(|| "ready".into());
                println!("  {:14} {state}", r.label());
            }
        }
    }
}

async fn login(core: &Core, store: Store, account: Option<String>) -> anyhow::Result<()> {
    let show = |step: SignIn| match step {
        SignIn::Qr(url) => match qrcode::QrCode::new(url.as_bytes()) {
            Ok(code) => {
                let picture = code
                    .render::<qrcode::render::unicode::Dense1x2>()
                    .quiet_zone(true)
                    .build();
                eprintln!("{picture}\nScan this with the Steam app on your phone.");
            }
            Err(_) => eprintln!("Open this on your phone: {url}"),
        },
        SignIn::Guard(Guard::Code { from }) => eprintln!("Enter the code from {from}:"),
        SignIn::Guard(Guard::Approve { from }) => eprintln!("Approve this sign-in in {from}."),
        SignIn::WrongCode => eprintln!("That code was not right. Try again:"),
        SignIn::Finishing => eprintln!("Finishing up."),
    };
    match store {
        Store::Steam => {
            let name = match account {
                None => core.steam.sign_in_qr(show).await?,
                Some(account) => {
                    let password = ask_secret("Password:")?;
                    let (sender, codes) = tokio::sync::mpsc::channel(4);
                    // Reading the terminal cannot be interrupted, so it gets
                    // a thread the program does not wait for.
                    std::thread::spawn(move || {
                        for line in std::io::stdin().lines().map_while(Result::ok) {
                            if sender.blocking_send(line.trim().to_uppercase()).is_err() {
                                break;
                            }
                        }
                    });
                    core.steam
                        .sign_in_password(&account, &password, codes, show)
                        .await?
                }
            };
            println!("Signed in to Steam as {name}.");
            core.update_settings(|s| s.steam_account = Some(name));
        }
        Store::Epic => {
            let url = arak_core::epic::api::login_url();
            eprintln!("Sign in here, then copy everything the page shows:\n\n  {url}\n");
            let _ = system::open(&url);
            let pasted = ask("Paste it here:")?;
            let account = core.epic.sign_in(&pasted).await?;
            println!("Signed in to Epic Games as {}.", account.name);
            core.update_settings(|s| s.epic_account = Some(account.name));
        }
    }
    for (source, e) in core.refresh_library().await {
        eprintln!("{}: {e:#}", source.label());
    }
    println!("{} games in your library.", core.games().len());
    Ok(())
}

fn library(core: &Core, filter: Option<&str>, installed: bool, json: bool) -> anyhow::Result<()> {
    let filter = filter.unwrap_or_default().to_lowercase();
    let games: Vec<Game> = core
        .games()
        .into_iter()
        .filter(|g| !installed || g.installed)
        .filter(|g| g.title.to_lowercase().contains(&filter))
        .collect();
    let mut out = std::io::stdout().lock();
    if json {
        let list: Vec<_> = games
            .iter()
            .map(|g| {
                serde_json::json!({
                    "key": g.key,
                    "title": g.title,
                    "source": g.source.label(),
                    "installed": g.installed,
                    "bottle": g.bottle,
                    "updateAvailable": g.update,
                    "minutesPlayed": g.minutes_played,
                    "verdict": g.report.verdict.label(),
                })
            })
            .collect();
        writeln!(out, "{}", serde_json::to_string_pretty(&list)?)?;
        return Ok(());
    }
    if games.is_empty() {
        eprintln!("No games. Sign in with `arak login steam` or `arak login epic`.");
    }
    for g in games {
        let mark = match (g.installed, g.update) {
            (true, true) => "↑",
            (true, false) => "●",
            _ => " ",
        };
        let verdict = if g.source == Source::MacSteam {
            "Native"
        } else {
            g.report.verdict.label()
        };
        // A closed pipe, as with `head`, ends the list quietly.
        if writeln!(out, "{mark} {:34} {:18} {}", g.key, verdict, g.title).is_err() {
            break;
        }
    }
    Ok(())
}

async fn dlc(core: &Core, game: &Game, add: &[String], remove: &[String]) -> anyhow::Result<()> {
    if let Err(e) = core.look_up_dlc(game).await {
        eprintln!("Showing what was known before: {e:#}");
    }
    let extras = core.extras(game);
    let mut choice = Choice::new();
    for (wanted, on) in add
        .iter()
        .map(|w| (w, true))
        .chain(remove.iter().map(|w| (w, false)))
    {
        let d = extras
            .dlc
            .iter()
            .find(|d| d.id == *wanted || d.title.eq_ignore_ascii_case(wanted))
            .with_context(|| format!("{} has no DLC called {wanted}", game.title))?;
        ensure!(d.owned || !on, "your account does not own {}", d.title);
        choice.insert(d.id.clone(), on);
    }
    if !choice.is_empty() {
        ensure!(game.installed, "{} is not installed", game.title);
        let task = terminal_task(&game.title);
        core.install(game, &game.bottle, false, &choice, &task)
            .await?;
    }
    for d in core.extras(game).dlc {
        let mark = match (d.installed, d.owned) {
            (true, _) => "●",
            (false, true) => "○",
            (false, false) => " ",
        };
        let size = if d.size > 0 {
            human_bytes(d.size)
        } else {
            String::new()
        };
        let note = match (d.owned, d.windows_only) {
            (false, _) => "  (not owned)",
            (true, true) => "  (Windows only)",
            _ => "",
        };
        println!("{mark} {:10} {size:>9}  {}{note}", d.id, d.title);
    }
    if let Some(note) = extras.mac_note() {
        println!("{note}");
    }
    Ok(())
}

async fn engine(core: &Core, command: EngineCommand) -> anyhow::Result<()> {
    let catalogue = Manifest::catalogue(system::macos_version());
    let known = |id: &str| {
        if id.ends_with(".json") {
            let json = std::fs::read_to_string(id).with_context(|| format!("reading {id}"))?;
            return Manifest::parse(&json).with_context(|| format!("{id} is not an engine"));
        }
        catalogue
            .iter()
            .find(|m| m.id == id)
            .cloned()
            .with_context(|| format!("no engine called {id} for this Mac. See `arak engine list`"))
    };
    match command {
        EngineCommand::List => {
            let installed = core.engines();
            let current = core.default_engine().map(|e| e.id().to_owned());
            let own = installed.iter().map(|e| &e.manifest);
            let own = own.filter(|m| catalogue.iter().all(|c| c.id != m.id));
            for m in catalogue.iter().chain(own) {
                let state = if current.as_ref() == Some(&m.id) {
                    "in use".into()
                } else if installed.iter().any(|e| e.id() == m.id) {
                    "installed".into()
                } else {
                    human_bytes(m.download_size())
                };
                println!("{:34} {state:12} {}", m.id, m.display_name);
            }
        }
        EngineCommand::Install { id } => {
            let engine = core
                .install_engine(&known(&id)?, &terminal_task(&id))
                .await?;
            println!("{} is installed.", engine.manifest.display_name);
        }
        EngineCommand::Remove { id } => core.remove_engine(&id)?,
        EngineCommand::Use { id } => {
            core.use_engine(&id, &terminal_task(&id)).await?;
        }
    }
    Ok(())
}

async fn bottle(core: &Core, command: BottleCommand, default: &str) -> anyhow::Result<()> {
    match command {
        BottleCommand::List => {
            let busy = core.busy_bottles();
            for b in Bottle::list(&core.paths) {
                let state = if busy.contains(&b.name) {
                    "running"
                } else {
                    ""
                };
                println!("{:20} {:34} {state}", b.name, b.config.engine);
            }
        }
        BottleCommand::Create { name } => {
            core.ensure_bottle(&name, &terminal_task(&name)).await?;
            println!("{name} is ready.");
        }
        BottleCommand::Delete { name, yes } => {
            Bottle::load(&core.paths, &name)?;
            if !yes {
                let answer = ask(&format!(
                    "Delete {name} with every game and save in it? Type its name:"
                ))?;
                ensure!(answer == name, "kept {name}");
            }
            core.delete_bottle(&name).await?;
        }
        BottleCommand::Stop { name } => {
            core.stop(name.as_deref().unwrap_or(default)).await?;
        }
        BottleCommand::Set {
            name,
            renderer: wanted,
            sync,
            engine,
            fps,
            hud,
            metalfx,
            steam_overlay,
            avx,
            retina,
        } => {
            let mut b = Bottle::load(&core.paths, &name)?;
            let c = &mut b.config;
            match wanted.as_deref() {
                None => {}
                Some("auto") => c.renderer = None,
                Some(id) => c.renderer = Some(renderer(id).map_err(anyhow::Error::msg)?),
            }
            c.sync = sync.unwrap_or(c.sync);
            c.fps_cap = fps.unwrap_or(c.fps_cap);
            c.hud = hud.unwrap_or(c.hud);
            c.metalfx = metalfx.unwrap_or(c.metalfx);
            c.steam_overlay = steam_overlay.unwrap_or(c.steam_overlay);
            c.avx = avx.unwrap_or(c.avx);
            c.retina = retina.unwrap_or(c.retina);
            b.save()?;
            if let Some(engine) = engine {
                core.switch_engine(&name, &engine, &terminal_task(&name))
                    .await?;
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn arguments_are_well_formed() {
        use clap::CommandFactory as _;
        Cli::command().debug_assert();
        let cli = Cli::parse_from(["arak", "run", "--renderer", "dxmt", "game.exe", "-w", "1"]);
        let Some(Command::Run { command, .. }) = cli.command else {
            panic!("not run");
        };
        assert_eq!(command, ["game.exe", "-w", "1"]);
    }
}
