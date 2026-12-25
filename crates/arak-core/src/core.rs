//! Everything together: one library over every store, and one way to start
//! anything in it.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use anyhow::{Context as _, bail, ensure};

use crate::bottle::{Bottle, Env, Program, split_arguments};
use crate::compat::{Database, Report, Run, Verdict};
use crate::dlc::{self, Choice, Extras, MacBuild};
use crate::engine::{self, Engine, Manifest};
use crate::epic::Epic;
use crate::paths::Paths;
use crate::pe;
use crate::recipe;
use crate::renderer::{APPLE_LICENCE, Availability, Renderer};
use crate::settings::Settings;
use crate::steam::mac::MacSteam;
use crate::steam::workshop::Mod;
use crate::steam::{self, Steam};
use crate::system;
use crate::task::Task;
use crate::wine::{self, Launch, Processes, Runner};

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Source {
    Steam,
    Epic,
    /// A program added to a bottle by hand.
    Program,
    /// A Mac game from the Mac's own Steam. Needs no bottle.
    MacSteam,
}

impl Source {
    pub fn label(self) -> &'static str {
        match self {
            Source::Steam => "Steam",
            Source::Epic => "Epic",
            Source::Program => "Added",
            Source::MacSteam => "Mac",
        }
    }
}

/// One entry of the library.
#[derive(Clone, Debug)]
pub struct Game {
    /// `steam:620`, `epic:Fortnite`, `mac:620` or `program:<bottle>:<path>`.
    pub key: String,
    pub source: Source,
    pub title: String,
    pub steam_id: Option<u32>,
    pub epic_app: Option<String>,
    /// Where it is installed, or empty.
    pub bottle: String,
    pub installed: bool,
    pub dir: Option<PathBuf>,
    pub size: u64,
    pub minutes_played: u64,
    pub last_played: u64,
    pub update: bool,
    pub hidden: bool,
    /// Another launcher that has to install it.
    pub managed_by: Option<String>,
    pub description: String,
    pub cover: Option<String>,
    pub hero: Option<String>,
    pub report: Report,
}

pub struct Core {
    pub paths: Paths,
    pub http: reqwest::Client,
    pub steam: Steam,
    pub epic: Epic,
    settings: Mutex<Settings>,
    compat: Database,
    steam_updates: Mutex<Vec<u32>>,
}

/// Why a game cannot start yet, when it takes a person to change that.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum Blocker {
    #[error("this game needs Apple's D3DMetal. Accept its licence first")]
    AppleLicence,
}

/// What `play` found out by the time the game ended.
#[derive(Clone, Debug, Default)]
pub struct Session {
    pub seconds: u64,
    pub log: Option<PathBuf>,
    /// Set when it ended right away with an error: what to try next.
    pub suggestion: Option<Renderer>,
    pub failed: bool,
}

impl Core {
    pub fn open(paths: Paths) -> anyhow::Result<Self> {
        paths.ensure()?;
        Ok(Self {
            http: crate::download::http_client()?,
            steam: Steam::new(&paths),
            epic: Epic::new(&paths)?,
            settings: Mutex::new(Settings::load(&paths)),
            compat: Database::default(),
            steam_updates: Mutex::default(),
            paths,
        })
    }

    pub fn settings(&self) -> Settings {
        self.settings.lock().expect("settings lock").clone()
    }

    /// Changes the settings and saves them.
    pub fn update_settings(&self, change: impl FnOnce(&mut Settings)) {
        let mut settings = self.settings.lock().expect("settings lock");
        change(&mut settings);
        if let Err(e) = settings.save(&self.paths) {
            tracing::warn!("could not save settings: {e:#}");
        }
    }

    // Engines and bottles

    pub fn engines(&self) -> Vec<Engine> {
        Engine::list(&self.paths, &self.settings().accepted_licences)
    }

    pub fn apple_licence_accepted(&self) -> bool {
        self.settings().accepted_licences.contains(APPLE_LICENCE)
    }

    pub fn accept_apple_licence(&self) {
        self.update_settings(|s| {
            s.accepted_licences.insert(APPLE_LICENCE.to_owned());
        });
    }

    /// Downloads a renderer the engine offers but does not have yet.
    async fn add_renderer(
        &self,
        engine: &Engine,
        renderer: Renderer,
        task: &Task,
    ) -> anyhow::Result<()> {
        engine::add_renderer(&self.paths, &self.http, engine, renderer.id(), task)
            .await
            .with_context(|| format!("adding {}", renderer.label()))
    }

    /// Bytes D3DMetal still takes to download for the engine in use.
    pub fn d3dmetal_to_download(&self) -> Option<u64> {
        let engine = self.default_engine()?;
        engine.offers(Renderer::D3dmetal.id()).map(|c| c.size)
    }

    /// Adds D3DMetal to the engine in use, once its licence is accepted.
    pub async fn add_d3dmetal(&self, task: &Task) -> anyhow::Result<()> {
        match self.default_engine() {
            Some(engine) => self.add_renderer(&engine, Renderer::D3dmetal, task).await,
            None => Ok(()),
        }
    }

    /// The engine new bottles get: the chosen one, else the recommended.
    pub fn default_engine(&self) -> Option<Engine> {
        self.default_engine_of(&self.engines())
    }

    /// The same from a list at hand, without reading the disk.
    pub fn default_engine_of(&self, engines: &[Engine]) -> Option<Engine> {
        let chosen = self.settings().engine;
        engines
            .iter()
            .find(|e| e.id() == chosen)
            .or_else(|| {
                Manifest::catalogue(system::macos_version())
                    .iter()
                    .find_map(|m| engines.iter().find(|e| e.id() == m.id))
            })
            .or_else(|| engines.first())
            .cloned()
    }

    /// Whether the first-run steps are done.
    pub fn is_set_up(&self) -> bool {
        system::rosetta_ready()
            && self.default_engine().is_some()
            && Bottle::list(&self.paths).iter().any(|b| b.config.ready)
    }

    pub async fn install_engine(&self, manifest: &Manifest, task: &Task) -> anyhow::Result<Engine> {
        if manifest.needs_rosetta() && !system::rosetta_ready() {
            task.set_phase("Installing Rosetta 2");
            system::install_rosetta().await?;
        }
        engine::install(
            &self.paths,
            &self.http,
            manifest,
            &self.settings().accepted_licences,
            task,
        )
        .await
    }

    /// Removes an engine no bottle uses.
    pub fn remove_engine(&self, id: &str) -> anyhow::Result<()> {
        if let Some(b) = Bottle::list(&self.paths)
            .iter()
            .find(|b| b.config.engine == id)
        {
            bail!("{} uses this engine", b.name);
        }
        let engine = self
            .engines()
            .into_iter()
            .find(|e| e.id() == id)
            .context("no such engine")?;
        Ok(engine::remove_dir(&engine.root)?)
    }

    /// First run: Rosetta, the recommended engine and a bottle.
    pub async fn set_up(&self, task: &Task) -> anyhow::Result<()> {
        if self.default_engine().is_none() {
            let manifest = Manifest::catalogue(system::macos_version())
                .into_iter()
                .next()
                .context("Arak needs macOS 14 or later")?;
            self.install_engine(&manifest, task).await?;
        } else if !system::rosetta_ready() {
            task.set_phase("Installing Rosetta 2");
            system::install_rosetta().await?;
        }
        self.ensure_bottle(&self.settings().default_bottle, task)
            .await?;
        Ok(())
    }

    pub fn runner(&self, bottle: &str) -> anyhow::Result<Runner> {
        let bottle = Bottle::load(&self.paths, bottle)?;
        let engine = Engine::load(
            self.paths.engines().join(&bottle.config.engine),
            &self.settings().accepted_licences,
        )
        .or_else(|| self.default_engine())
        .context("no engine is installed. Finish the setup first")?;
        Ok(Runner::new(&self.paths, engine, bottle))
    }

    /// The bottle, created and brought up to its engine first when needed.
    pub async fn ensure_bottle(&self, name: &str, task: &Task) -> anyhow::Result<Runner> {
        if Bottle::load(&self.paths, name).is_err() {
            let engine = self
                .default_engine()
                .context("no engine is installed. Finish the setup first")?;
            Bottle::new(&self.paths, name, engine.id())?.save()?;
        }
        let mut runner = self.runner(name)?;
        if !runner.bottle.config.ready || runner.bottle.config.engine != runner.engine.id() {
            runner.initialise(task).await?;
        }
        Ok(runner)
    }

    /// Moves a bottle to another installed engine.
    pub async fn switch_engine(
        &self,
        bottle: &str,
        engine: &str,
        task: &Task,
    ) -> anyhow::Result<()> {
        let mut runner = self.runner(bottle)?;
        idle(&runner.bottle)?;
        runner.stop().await?;
        runner.engine = self
            .engines()
            .into_iter()
            .find(|e| e.id() == engine)
            .context("that engine is not installed")?;
        let before = runner.bottle.config.clone();
        let result = runner.initialise(task).await;
        if result.is_err() {
            // Back to the engine that worked, which updates the prefix again
            // by itself if the new one got as far as changing it.
            let _ = runner.stop().await;
            runner.bottle.config = before;
            runner.bottle.config.registry_synced.clear();
            runner.bottle.save()?;
        }
        result
    }

    /// Makes an engine the one in use: new bottles get it, and the bottles that
    /// were on the last one move over. A bottle given another engine keeps it.
    pub async fn use_engine(&self, id: &str, task: &Task) -> anyhow::Result<()> {
        ensure!(
            self.engines().iter().any(|e| e.id() == id),
            "{id} is not installed"
        );
        let last = self.default_engine().map(|e| e.id().to_owned());
        let following: Vec<Bottle> = Bottle::list(&self.paths)
            .into_iter()
            .filter(|b| b.config.engine != id && Some(&b.config.engine) == last.as_ref())
            .collect();
        // Before any of them moves, so that a refusal changes nothing.
        for b in &following {
            idle(b)?;
        }
        for b in &following {
            task.check()?;
            self.switch_engine(&b.name, id, task).await?;
        }
        self.update_settings(|s| s.engine = id.to_owned());
        Ok(())
    }

    pub async fn delete_bottle(&self, name: &str) -> anyhow::Result<()> {
        if let Ok(runner) = self.runner(name) {
            runner.stop().await?;
        }
        let bottle = Bottle::load(&self.paths, name)?;
        ensure!(bottle.dir.starts_with(self.paths.bottles()), "not a bottle");
        let dir = bottle.dir;
        tokio::task::spawn_blocking(move || engine::remove_dir(&dir)).await??;
        Ok(())
    }

    // The library

    /// Every game from every store, installed or not. Reads the disk, so
    /// call it off the interface thread.
    pub fn games(&self) -> Vec<Game> {
        let settings = self.settings();
        let products = self.steam.products();
        let updates = self.steam_updates.lock().expect("updates lock").clone();
        let bottles = Bottle::list(&self.paths);
        let mut games: Vec<Game> = Vec::new();
        let base = |key: String, source: Source, title: String| Game {
            source,
            title,
            steam_id: None,
            epic_app: None,
            bottle: String::new(),
            installed: false,
            dir: None,
            size: 0,
            minutes_played: 0,
            last_played: 0,
            update: false,
            hidden: false,
            managed_by: None,
            description: String::new(),
            cover: None,
            hero: None,
            report: Report::default(),
            key,
        };

        // Steam: what the account owns, then what is installed.
        for g in self.steam.cached() {
            let mut game = base(format!("steam:{}", g.app_id), Source::Steam, g.name);
            game.steam_id = Some(g.app_id);
            game.minutes_played = g.minutes_played.into();
            game.last_played = g.last_played;
            games.push(game);
        }
        for bottle in &bottles {
            for (id, app) in steam::installed(bottle) {
                let key = format!("steam:{id}");
                let i = games.iter().position(|g| g.key == key).unwrap_or_else(|| {
                    let mut game = base(key, Source::Steam, app.name.clone());
                    game.steam_id = Some(id);
                    games.push(game);
                    games.len() - 1
                });
                let game = &mut games[i];
                if game.installed || !app.is_fully_installed() {
                    continue;
                }
                game.installed = true;
                game.bottle.clone_from(&bottle.name);
                game.size = app.size_on_disk;
                game.update = updates.contains(&id) || app.needs_update();
                game.dir = Some(app.path());
            }
        }
        for (id, app) in steam::mac_installed() {
            if !app.is_fully_installed() {
                continue;
            }
            let mut game = base(format!("mac:{id}"), Source::MacSteam, app.name.clone());
            game.steam_id = Some(id);
            game.installed = true;
            game.size = app.size_on_disk;
            game.dir = Some(app.path());
            games.push(game);
        }

        let mut installed = self.epic.installed();
        let library = self.epic.cached();
        for g in library.iter().filter(|g| g.dlc_of.is_none()).cloned() {
            let mut game = base(
                format!("epic:{}", g.app_name),
                Source::Epic,
                g.title.clone(),
            );
            if let Some(i) = installed.remove(&g.app_name) {
                game.installed = true;
                game.update = Epic::is_behind(&i, &g, &library);
                game.bottle = i.bottle;
                game.size = i.size;
                game.dir = Some(i.dir);
            }
            game.epic_app = Some(g.app_name);
            game.managed_by = g.managed_by;
            game.description = g.description;
            game.cover = g.cover;
            game.hero = g.hero;
            games.push(game);
        }
        // Installed, but signed out since.
        for (app, i) in installed {
            let title = i
                .dir
                .file_name()
                .unwrap_or_default()
                .to_string_lossy()
                .into_owned();
            let mut game = base(format!("epic:{app}"), Source::Epic, title);
            game.epic_app = Some(app);
            game.installed = true;
            game.bottle = i.bottle;
            game.size = i.size;
            game.dir = Some(i.dir);
            games.push(game);
        }

        for bottle in &bottles {
            for p in &bottle.config.programs {
                if p.path.ends_with("Steam/steam.exe") {
                    continue;
                }
                let key = format!("program:{}:{}", bottle.name, p.path);
                let mut game = base(key, Source::Program, p.name.clone());
                game.installed = true;
                game.bottle.clone_from(&bottle.name);
                game.dir = bottle.program_path(&p.path).parent().map(Path::to_path_buf);
                games.push(game);
            }
        }

        for game in &mut games {
            if let Some(id) = game.steam_id {
                game.cover = Some(steam::art::capsule_portrait(id));
                game.hero = Some(steam::art::hero(id));
            }
            let own = settings.games.get(&game.key);
            if let Some(own) = own {
                game.minutes_played = game.minutes_played.max(own.seconds_played / 60);
                game.last_played = game.last_played.max(own.last_played);
                game.hidden = own.hidden;
            }
            let product = game.steam_id.and_then(|id| products.get(&id));
            game.report = if game.source == Source::MacSteam {
                mac_report(game.dir.as_deref())
            } else {
                self.compat.look_up(
                    game.steam_id,
                    game.epic_app.as_deref(),
                    &game.title,
                    product.and_then(|p| p.tested),
                    own.and_then(|o| o.best_run.as_ref()),
                )
            };
        }
        games.sort_by_cached_key(|g| g.title.to_lowercase());
        games
    }

    /// A game's add-ons and Mac version, as last looked up.
    pub fn extras(&self, game: &Game) -> Extras {
        match (game.steam_id, &game.epic_app) {
            (Some(id), _) => {
                let bottle = Bottle::load(&self.paths, &game.bottle).ok();
                self.steam.extras(id, &game.title, bottle.as_ref())
            }
            (_, Some(app)) => self.epic.extras(app),
            _ => Extras::default(),
        }
    }

    /// Asks the store about a game's add-ons and mods.
    pub async fn look_up_dlc(&self, game: &Game) -> anyhow::Result<()> {
        // Epic's come with the library.
        if let (Some(id), Some(account)) = (game.steam_id, self.settings().steam_account) {
            let (dlc, mods) = tokio::join!(
                self.steam.look_up_dlc(&account, id),
                self.steam.look_up_mods(&account, id)
            );
            dlc.and(mods)?;
        }
        Ok(())
    }

    pub fn game(&self, key: &str) -> anyhow::Result<Game> {
        self.games()
            .into_iter()
            .find(|g| g.key == key)
            .with_context(|| format!("{key} is not in the library"))
    }

    /// Fetches both stores' libraries and update state. Each store's problem
    /// is reported on its own, so one being down leaves the other working.
    pub async fn refresh_library(&self) -> Vec<(Source, anyhow::Error)> {
        let settings = self.settings();
        let steam = async {
            let Some(account) = &settings.steam_account else {
                return Ok(());
            };
            self.steam.refresh(account).await?;
            let installed: Vec<_> = Bottle::list(&self.paths)
                .iter()
                .flat_map(|b| steam::installed(b).into_values())
                .collect();
            let updates = self.steam.updates(account, &installed).await?;
            *self.steam_updates.lock().expect("updates lock") = updates;
            anyhow::Ok(())
        };
        let epic = async {
            if settings.epic_account.is_some() {
                self.epic.refresh().await?;
            }
            anyhow::Ok(())
        };
        let (steam, epic) = tokio::join!(steam, epic);
        [(Source::Steam, steam), (Source::Epic, epic)]
            .into_iter()
            .filter_map(|(source, r)| Some((source, r.err()?)))
            .collect()
    }

    // Installing

    /// Installs or updates a game; `repair` checks every file. `dlc` says
    /// which add-ons to change.
    pub async fn install(
        &self,
        game: &Game,
        bottle: &str,
        repair: bool,
        dlc: &Choice,
        task: &Task,
    ) -> anyhow::Result<()> {
        let bottle = if game.installed { &game.bottle } else { bottle };
        let runner = self.ensure_bottle(bottle, task).await?;
        ensure!(
            !game
                .dir
                .as_ref()
                .is_some_and(|dir| is_running(&runner.bottle, dir)),
            "{} is running. Quit it first",
            game.title
        );
        match (game.source, game.steam_id, &game.epic_app) {
            (Source::Steam, Some(id), _) => {
                let account = self
                    .settings()
                    .steam_account
                    .context("sign in to Steam first")?;
                // An open client would write its old record over the new one.
                self.quit_idle_steam(&runner, task).await?;
                self.steam
                    .install(&account, &runner.bottle, id, dlc, task)
                    .await?;
                self.steam_updates
                    .lock()
                    .expect("updates lock")
                    .retain(|u| *u != id);
                if let Err(e) = self.sync_mods(&runner, &account, id, task).await {
                    task.check()?;
                    // The game itself is fine. Play tries again.
                    task.log(format!("Mods: {e:#}"));
                }
                Ok(())
            }
            (Source::Epic, _, Some(app)) => {
                let entry = self
                    .epic
                    .cached()
                    .into_iter()
                    .find(|g| g.app_name == *app)
                    .context("sign in to Epic first")?;
                self.epic
                    .install(&entry, &runner.bottle, repair, dlc, task)
                    .await?;
                Ok(())
            }
            _ => bail!("{} cannot be installed from here", game.title),
        }
    }

    /// Brings a game's Workshop mods in line with the subscriptions.
    async fn sync_mods(
        &self,
        runner: &Runner,
        account: &str,
        id: u32,
        task: &Task,
    ) -> anyhow::Result<()> {
        let plan = self.steam.plan_mods(account, &runner.bottle, id);
        let plan = tokio::time::timeout(Duration::from_secs(10), plan).await;
        let Some(work) = plan.context("Steam does not answer")?? else {
            return Ok(());
        };
        self.quit_idle_steam(runner, task).await?;
        // Busy with another game. It sees to the mods itself.
        if Processes::scan(&runner.bottle.prefix()).has_program("steam.exe") {
            return Ok(());
        }
        self.steam.sync_mods(work, task).await
    }

    /// Finds mods for a Steam game.
    pub async fn search_mods(&self, game: &Game, text: &str) -> anyhow::Result<Vec<Mod>> {
        let id = game.steam_id.context("not a Steam game")?;
        let account = self.settings().steam_account;
        let account = account.context("sign in to Steam first")?;
        self.steam.search_mods(&account, id, text).await
    }

    /// Subscribes to a Workshop mod, or ends that, and brings the game's
    /// files up to date.
    pub async fn set_mod(
        &self,
        game: &Game,
        item: u64,
        on: bool,
        task: &Task,
    ) -> anyhow::Result<()> {
        let id = game.steam_id.context("not a Steam game")?;
        let account = self.settings().steam_account;
        let account = account.context("sign in to Steam first")?;
        task.set_phase("Asking Steam");
        self.steam.subscribe(&account, id, item, on).await?;
        if !game.installed {
            return Ok(());
        }
        let runner = self.runner(&game.bottle)?;
        self.sync_mods(&runner, &account, id, task).await
    }

    /// Adds a game that is free on Steam to the library.
    pub async fn claim_steam_game(&self, app_id: u32) -> anyhow::Result<Game> {
        let account = self
            .settings()
            .steam_account
            .context("sign in to Steam first")?;
        self.steam.claim(&account, app_id).await?;
        self.games()
            .into_iter()
            .find(|g| g.source == Source::Steam && g.steam_id == Some(app_id))
            .context("the game did not appear in the library")
    }

    pub async fn uninstall(&self, game: &Game) -> anyhow::Result<()> {
        ensure!(game.installed, "{} is not installed", game.title);
        if let Some(dir) = &game.dir
            && let Ok(runner) = self.runner(&game.bottle)
        {
            ensure!(
                !is_running(&runner.bottle, dir),
                "{} is running. Quit it first",
                game.title
            );
        }
        match game.source {
            Source::Steam => {
                let runner = self.runner(&game.bottle)?;
                let id = game.steam_id.context("not a Steam game")?;
                let app = steam::installed(&runner.bottle)
                    .remove(&id)
                    .context("not installed")?;
                tokio::task::spawn_blocking(move || {
                    steam::workshop::remove_all(&app)?;
                    anyhow::Ok(stearmh_library::uninstall(&app)?)
                })
                .await??;
                self.steam.forget(id);
                Ok(())
            }
            Source::Epic => self
                .epic
                .uninstall(game.epic_app.as_deref().context("not an Epic game")?),
            // Only the entry: the files were never Arak's to delete.
            Source::Program => {
                let mut runner = self.runner(&game.bottle)?;
                let path = program_path_of(&game.key);
                runner.bottle.config.programs.retain(|p| p.path != path);
                runner.bottle.save()
            }
            Source::MacSteam => bail!("uninstall Mac games in Steam"),
        }
    }

    /// Adds a program to a bottle's part of the library.
    pub fn add_program(&self, bottle: &str, file: &Path, name: &str) -> anyhow::Result<String> {
        ensure!(
            pe::is_windows_program(file),
            "{} is not a Windows program",
            file.display()
        );
        let mut runner = self.runner(bottle)?;
        let path = runner.bottle.storage_path(file);
        let name = if name.is_empty() {
            file.file_stem()
                .unwrap_or_default()
                .to_string_lossy()
                .into_owned()
        } else {
            name.to_owned()
        };
        runner.bottle.config.programs.retain(|p| p.path != path);
        let key = format!("program:{bottle}:{path}");
        runner.bottle.config.programs.push(Program {
            name,
            path,
            ..Program::default()
        });
        runner.bottle.save()?;
        Ok(key)
    }

    /// Runs an installer in a bottle, then adds what it put in the Start menu.
    pub async fn run_installer(
        &self,
        bottle: &str,
        file: &Path,
        task: &Task,
    ) -> anyhow::Result<Vec<String>> {
        let runner = self.ensure_bottle(bottle, task).await?;
        let before = crate::shortcut::scan(&runner.bottle.drive_c());
        task.set_phase("Waiting for the installer");
        runner.install_program(file, &[], task).await?;
        let mut added = Vec::new();
        for (name, target) in crate::shortcut::scan(&runner.bottle.drive_c()) {
            if before.iter().any(|(n, _)| *n == name) {
                continue;
            }
            let Some(rest) = target.get(..3).filter(|d| d.eq_ignore_ascii_case("c:\\")) else {
                continue;
            };
            let path = target[rest.len()..].replace('\\', "/");
            let file = runner.bottle.program_path(&path);
            if pe::is_windows_program(&file) && !is_helper(&file) {
                self.add_program(bottle, &file, &name)?;
                added.push(name);
            }
        }
        Ok(added)
    }

    pub async fn apply_recipe(&self, bottle: &str, id: &str, task: &Task) -> anyhow::Result<()> {
        let recipe = recipe::find(id).context("no such recipe")?;
        let mut runner = self.ensure_bottle(bottle, task).await?;
        runner.apply(recipe, &self.http, task).await
    }

    // Playing

    /// Which renderer a game gets, and why when that takes a choice.
    pub fn choose_renderer(
        &self,
        game: &Game,
        runner: &Runner,
        program: Option<&Path>,
    ) -> anyhow::Result<Renderer> {
        let macos = system::macos_version().0;
        let engine = &runner.engine;
        let own = self.settings().game(&game.key).renderer;
        let pinned = runner
            .bottle
            .config
            .programs
            .iter()
            .find(|p| p.path == program_path_of(&game.key))
            .and_then(|p| p.renderer);
        // Someone's explicit choice either works or says why not.
        if let Some(renderer) = own.or(runner.bottle.config.renderer) {
            match renderer.availability(engine, macos) {
                Availability::Available | Availability::NeedsDownload => return Ok(renderer),
                Availability::NeedsLicence => bail!(Blocker::AppleLicence),
                _ => tracing::warn!("{}", renderer.problem(engine, macos).unwrap_or_default()),
            }
        }
        let known = recipe::find(&game.report.id)
            .and_then(recipe::Recipe::wanted_renderer)
            .or(game.report.renderer)
            .or(pinned);
        let needs_12 = || {
            program
                .and_then(pe::inspect)
                .is_some_and(|p| p.needs_d3d12())
        };
        let wanted = match known {
            Some(r) => r,
            None if !game.report.native_vulkan && needs_12() => Renderer::D3dmetal,
            None => return Ok(Renderer::fallback(engine, macos)),
        };
        match wanted.availability(engine, macos) {
            Availability::Available | Availability::NeedsDownload => Ok(wanted),
            // Without it a DirectX 12 game cannot draw at all, so ask.
            Availability::NeedsLicence => bail!(Blocker::AppleLicence),
            _ => Ok(Renderer::fallback(engine, macos)),
        }
    }

    /// The program a game starts, for looking at what it needs.
    pub fn program_of(&self, game: &Game, bottle: &Bottle) -> Option<PathBuf> {
        match game.source {
            Source::Steam => {
                let dir = game.dir.as_ref()?;
                self.steam
                    .programs(game.steam_id?)
                    .iter()
                    .filter_map(|p| crate::paths::join_windows(dir, p).ok())
                    .find(|p| p.exists())
                    .or_else(|| guess_program(dir))
            }
            Source::Epic => {
                let i = self.epic.installed().remove(game.epic_app.as_ref()?)?;
                crate::paths::join_windows(&i.dir, &i.executable).ok()
            }
            Source::Program => Some(bottle.program_path(program_path_of(&game.key))),
            Source::MacSteam => None,
        }
    }

    /// Starts a game and stays until it ends. `started` is called once its
    /// window can be expected.
    pub async fn play(
        &self,
        game: &Game,
        task: &Task,
        started: impl Fn(),
    ) -> anyhow::Result<Session> {
        if game.source == Source::MacSteam {
            let id = game.steam_id.context("not a Steam game")?;
            system::open(&format!("steam://rungameid/{id}"))?;
            return Ok(Session::default());
        }
        ensure!(game.installed, "{} is not installed", game.title);
        task.set_phase("Getting ready");
        let mut runner = self.ensure_bottle(&game.bottle, task).await?;
        let own = self.settings().game(&game.key);
        let program = self.program_of(game, &runner.bottle);
        let renderer = {
            let (this, game, runner, program) = (self, game, &runner, program.as_deref());
            this.choose_renderer(game, runner, program)?
        };
        self.add_renderer(&runner.engine, renderer, task).await?;

        // Known fixes, once.
        if let Some(recipe) = recipe::find(&game.report.id).filter(|r| !r.opt_in)
            && !runner.bottle.config.recipes.contains(&recipe.id)
        {
            runner.apply(recipe, &self.http, task).await?;
        }
        let uses_steam = game.source == Source::Steam && !own.without_steam;
        let mac_steam = (uses_steam && self.settings().mac_steam)
            .then(MacSteam::find)
            .transpose()?;
        let through_steam = uses_steam && mac_steam.is_none();
        if through_steam {
            self.prepare_steam(&mut runner, task).await?;
        }
        if let (Source::Steam, Some(id), Some(account)) =
            (game.source, game.steam_id, self.settings().steam_account)
            && let Err(e) = self.sync_mods(&runner, &account, id, task).await
        {
            task.check()?;
            task.log(format!("Playing with the mods that are here. {e:#}"));
        }
        task.set_phase("Starting");
        task.set_total(0);
        runner.sync_registry(renderer, task).await?;

        let mut environment = runner
            .bottle
            .config
            .game_environment
            .get(&game.report.id)
            .cloned()
            .unwrap_or_default();
        let mut arguments: Vec<String> = game.report.launch_args.clone();
        if game.source == Source::Program
            && let Some(p) = runner
                .bottle
                .config
                .programs
                .iter()
                .find(|p| p.path == program_path_of(&game.key))
        {
            arguments = p.arguments.clone();
            environment.extend(p.environment.clone());
        }
        environment.extend(own.environment.clone());
        arguments.extend(split_arguments(&own.arguments));

        let command = if through_steam {
            let id = game.steam_id.context("not a Steam game")?;
            let mut c = vec![
                runner
                    .bottle
                    .steam_dir()
                    .join("steam.exe")
                    .to_string_lossy()
                    .into_owned(),
                "-silent".into(),
                "-applaunch".into(),
                id.to_string(),
            ];
            c.extend(arguments);
            c
        } else {
            let file = program
                .as_ref()
                .context("could not find the game's program")?;
            ensure!(file.exists(), "{} is not there any more", file.display());
            let mut c = vec![file.to_string_lossy().into_owned()];
            if let (Some(steam), Some(id)) = (&mac_steam, game.steam_id) {
                // Two clients in one bottle would answer the same questions.
                self.quit_idle_steam(&runner, task).await?;
                let bridge = steam::mac::prepare(&runner.bottle, &runner.engine)?;
                c = vec![
                    bridge.to_string_lossy().into_owned(),
                    runner.bottle.windows_path(file),
                ];
                environment.extend(steam.environment(id));
            } else if let Some(id) = game.steam_id {
                // Keeps games that ask for Steam from starting it themselves.
                environment.insert("SteamAppId".into(), id.to_string());
                environment.insert("SteamGameId".into(), id.to_string());
            }
            if let Some(app) = &game.epic_app {
                let installed = self.epic.installed().remove(app).context("not installed")?;
                let entry = self
                    .epic
                    .cached()
                    .into_iter()
                    .find(|g| g.app_name == *app)
                    .context("sign in to Epic to play this")?;
                c.extend(
                    self.epic
                        .launch_arguments(&entry, &installed, &runner.bottle)
                        .await?,
                );
            }
            c.extend(arguments);
            c
        };

        let wanted = runner
            .bottle
            .environment(&runner.engine, renderer, &environment)?;
        if through_steam {
            self.quit_mismatched_steam(&runner, &wanted, task).await?;
        }
        if let Some(note) = runner.prepare_for(&wanted).await? {
            task.log(note);
        }
        let launch = Launch {
            command,
            renderer: Some(renderer),
            environment,
            working_dir: if through_steam {
                Some(runner.bottle.steam_dir())
            } else {
                program
                    .as_ref()
                    .and_then(|p| p.parent().map(Path::to_owned))
            },
            label: game.title.clone(),
        };
        let steam_is_ours = match &mac_steam {
            Some(steam) => {
                // One that Arak left open is still its own to close.
                let ours = steam.start().await? || self.opened_steam().exists();
                if ours {
                    std::fs::write(self.opened_steam(), "")?;
                }
                ours
            }
            None => false,
        };
        let begun = Instant::now();
        let mut running = runner.spawn(&launch).await?;
        let log = running.log.clone();
        // Keep the screen on: a controller does not count as activity.
        let _awake = keep_awake();
        let watch = game.dir.clone().context("no install folder")?;
        let mut session = Session {
            log: Some(log),
            ..Session::default()
        };
        let mut seen: Option<Instant> = None;
        let mut announced = false;
        let mut exited: Option<crate::wine::Outcome> = None;
        let mut gone = 0;
        loop {
            tokio::select! {
                outcome = running.wait(), if exited.is_none() => {
                    exited = Some(outcome?);
                }
                () = tokio::time::sleep(Duration::from_secs(2)) => {}
                () = task.token().cancelled() => {
                    runner.stop().await?;
                    break;
                }
            }
            let alive = {
                let (bottle, dir) = (runner.bottle.clone(), watch.clone());
                tokio::task::spawn_blocking(move || is_running(&bottle, &dir)).await?
            };
            if alive {
                seen.get_or_insert_with(Instant::now);
                gone = 0;
                if !announced {
                    announced = true;
                    task.set_phase("Playing");
                    started();
                }
                continue;
            }
            if seen.is_some() {
                // Launchers hand over to the game: give that a moment.
                gone += 1;
                if gone >= 4 {
                    break;
                }
                continue;
            }
            if let (Some(steam), Some(outcome)) = (&mac_steam, &exited)
                && outcome.status == steam::mac::NOT_SIGNED_IN
            {
                steam.show();
                bail!("sign in to Steam on this Mac, then play again");
            }
            if !through_steam && let Some(outcome) = &exited {
                session.failed = outcome.crashed_early();
                break;
            }
            // Steam may be updating itself or the game first.
            if begun.elapsed() > Duration::from_secs(if through_steam { 1800 } else { 300 }) {
                task.log("The game has not shown up. Look at Steam's window for a question");
                break;
            }
        }
        if steam_is_ours {
            task.set_phase("Closing Steam");
            self.quit_mac_steam().await;
        }
        if let Some(seen) = seen {
            session.seconds = seen.elapsed().as_secs();
            // Gone within seconds of appearing reads as a crash, too.
            session.failed = session.seconds < 15 && !task.is_cancelled();
        }
        if session.failed && !game.report.native_vulkan {
            session.suggestion = renderer.next_to_try(&runner.engine, system::macos_version().0);
        }
        self.update_settings(|s| {
            let g = s.games.entry(game.key.clone()).or_default();
            g.seconds_played += session.seconds;
            g.last_played = system::now();
            let best = g.best_run.as_ref().map_or(0, |r| r.seconds);
            if !session.failed && session.seconds > best {
                g.best_run = Some(Run {
                    seconds: session.seconds,
                    renderer,
                });
            }
        });
        Ok(session)
    }

    // The Windows Steam client

    /// Installs the client in the bottle and has it signed in once.
    async fn prepare_steam(&self, runner: &mut Runner, task: &Task) -> anyhow::Result<()> {
        let recipe = recipe::find("steam").context("no Steam recipe")?;
        if !runner.bottle.steam_dir().join("steam.exe").exists() {
            runner.apply(recipe, &self.http, task).await?;
        }
        if steam::client_signed_in(&runner.bottle.steam_dir()) {
            return Ok(());
        }
        task.set_phase("Sign in to Steam in the window that opens");
        task.log(
            "Steam's Windows client keeps its own sign-in. The first start also updates it, which can take 15 minutes or more",
        );
        self.open_steam_until(runner, task, || {
            steam::client_signed_in(&runner.bottle.steam_dir())
        })
        .await?;
        ensure!(
            steam::client_signed_in(&runner.bottle.steam_dir()),
            "Steam was closed before signing in. Tick “Remember me” when you do"
        );
        // Let it finish writing before it is asked to start a game.
        tokio::time::sleep(Duration::from_secs(5)).await;
        self.quit_steam(runner, task).await
    }

    /// Opens Steam's window and returns when `done`, or when it was closed.
    async fn open_steam_until(
        &self,
        runner: &Runner,
        task: &Task,
        done: impl Fn() -> bool,
    ) -> anyhow::Result<()> {
        let launch = steam_window(runner);
        let wanted = runner.bottle.environment(
            &runner.engine,
            launch.renderer.unwrap_or(Renderer::Wined3d),
            &launch.environment,
        )?;
        if let Some(note) = runner.prepare_for(&wanted).await? {
            task.log(note);
        }
        // The updater trips over a crash in Wine that our own engine has fixed
        // (patch 1002). It then stops or hangs, and resumes when started again.
        // The client also restarts itself after updating.
        for _ in 0..4 {
            let mut running = runner.spawn(&launch).await?;
            let mut quiet = 0;
            let mut ended = None;
            let mut looked = Instant::now();
            loop {
                tokio::select! {
                    outcome = running.wait(), if ended.is_none() => ended = Some(outcome?),
                    () = tokio::time::sleep(Duration::from_secs(2)) => {}
                    () = task.token().cancelled() => {
                        runner.stop().await?;
                        bail!(crate::task::Cancelled);
                    }
                }
                if done() {
                    return Ok(());
                }
                if ended.is_some() {
                    let steam = Processes::scan(&runner.bottle.prefix()).has_program("steam.exe");
                    quiet = if steam { 0 } else { quiet + 1 };
                    if quiet > 5 {
                        break;
                    }
                } else if looked.elapsed() > Duration::from_secs(20) {
                    looked = Instant::now();
                    // Once this one is there, the updater is done.
                    if !Processes::scan(&runner.bottle.prefix()).has_program("steamwebhelper.exe") {
                        running.end_if_stuck();
                    }
                }
            }
            if !ended.is_some_and(|o| o.log_contains(wine::DEAD_THREAD)) {
                break;
            }
            task.log("Steam's updater stopped on a known problem. Starting it again");
        }
        Ok(())
    }

    /// Opens Steam's window in a bottle and stays until it is closed.
    pub async fn open_steam(&self, bottle: &str, task: &Task) -> anyhow::Result<()> {
        let mut runner = self.ensure_bottle(bottle, task).await?;
        if !runner.bottle.steam_dir().join("steam.exe").exists() {
            let recipe = recipe::find("steam").context("no Steam recipe")?;
            runner.apply(recipe, &self.http, task).await?;
        }
        task.set_phase("Steam is open");
        if Processes::scan(&runner.bottle.prefix()).has_program("steam.exe") {
            let mut launch = steam_window(&runner);
            launch.command.push("steam://open/main".into());
            runner.spawn(&launch).await?;
            return Ok(());
        }
        self.open_steam_until(&runner, task, || false).await
    }

    /// Asks Steam to quit, then makes sure.
    async fn quit_steam(&self, runner: &Runner, task: &Task) -> anyhow::Result<()> {
        let prefix = runner.bottle.prefix();
        if !Processes::scan(&prefix).has_program("steam.exe") {
            return Ok(());
        }
        let mut launch = steam_window(runner);
        launch.command.push("-shutdown".into());
        launch.label = "Steam shutdown".into();
        runner.spawn(&launch).await?;
        for _ in 0..30 {
            tokio::time::sleep(Duration::from_millis(500)).await;
            task.check()?;
            if !Processes::scan(&prefix).has_program("steam.exe") {
                return Ok(());
            }
        }
        runner.stop().await
    }

    async fn quit_idle_steam(&self, runner: &Runner, task: &Task) -> anyhow::Result<()> {
        if is_steam_idle(&runner.bottle) {
            task.set_phase("Closing Steam");
            self.quit_steam(runner, task).await?;
        }
        Ok(())
    }

    /// Steam's window runs without fast sync, which its interface hangs on,
    /// and games it starts inherit that. When nothing else is running, Play
    /// restarts it with the game's settings.
    async fn quit_mismatched_steam(
        &self,
        runner: &Runner,
        wanted: &Env,
        task: &Task,
    ) -> anyhow::Result<()> {
        if is_steam_idle(&runner.bottle)
            && Processes::scan(&runner.bottle.prefix()).differs_from(wanted)
        {
            task.log("Restarting Steam with the game's settings");
            self.quit_steam(runner, task).await?;
        }
        Ok(())
    }

    /// Runs any Windows program in a bottle, for the command line.
    pub async fn run_program(
        &self,
        bottle: &str,
        command: Vec<String>,
        renderer: Option<Renderer>,
        task: &Task,
    ) -> anyhow::Result<crate::wine::Outcome> {
        let mut runner = self.ensure_bottle(bottle, task).await?;
        let macos = system::macos_version().0;
        let renderer = renderer
            .or(runner.bottle.config.renderer)
            .unwrap_or_else(|| Renderer::fallback(&runner.engine, macos));
        if let Some(problem) = renderer.problem(&runner.engine, macos) {
            bail!(problem);
        }
        self.add_renderer(&runner.engine, renderer, task).await?;
        runner.sync_registry(renderer, task).await?;
        let file = PathBuf::from(command.first().context("nothing to run")?);
        let launch = Launch {
            working_dir: file
                .parent()
                .filter(|p| p.is_absolute())
                .map(Path::to_owned),
            label: file
                .file_stem()
                .unwrap_or_default()
                .to_string_lossy()
                .into_owned(),
            command,
            renderer: Some(renderer),
            environment: Env::new(),
        };
        runner.run(&launch, task).await
    }

    pub async fn stop(&self, bottle: &str) -> anyhow::Result<()> {
        self.runner(bottle)?.stop().await
    }

    /// Marks this process as using the bottles for as long as the file is
    /// open, so that [`Core::finish`] in another one keeps its hands off.
    pub fn hold(&self) -> Option<std::fs::File> {
        let file = std::fs::File::create(self.paths.home.join("in-use.lock")).ok()?;
        file.lock_shared().ok()?;
        Some(file)
    }

    fn is_held(&self) -> bool {
        std::fs::File::create(self.paths.home.join("in-use.lock"))
            .is_ok_and(|f| f.try_lock().is_err())
    }

    /// There while the Mac's Steam runs because Arak opened it.
    fn opened_steam(&self) -> PathBuf {
        self.paths.home.join("opened-steam")
    }

    async fn quit_mac_steam(&self) {
        steam::mac::quit().await;
        let _ = std::fs::remove_file(self.opened_steam());
    }

    /// Whether anything still runs in a bottle, Wine's own programs included,
    /// or the Mac's Steam because of one.
    pub fn has_leftovers(&self) -> bool {
        if self.opened_steam().exists() {
            return true;
        }
        let bottles = Bottle::list(&self.paths);
        let mut all = bottles.iter().map(|b| Processes::scan(&b.prefix()));
        all.any(|p| p.is_running())
    }

    /// Ends the Windows Steam and what Wine leaves running, once no game needs
    /// them. For after Arak is closed: gives up when it is opened again.
    pub async fn finish(&self) -> anyhow::Result<()> {
        self.finish_every(Duration::from_secs(3)).await
    }

    async fn finish_every(&self, pause: Duration) -> anyhow::Result<()> {
        let mut quiet: BTreeMap<String, u32> = BTreeMap::new();
        let mut held = 0;
        loop {
            // The one that is closing takes a moment, too.
            held = if self.is_held() { held + 1 } else { 0 };
            if held > 3 {
                return Ok(());
            }
            let mut busy = held > 0;
            for bottle in Bottle::list(&self.paths) {
                if !Processes::scan(&bottle.prefix()).is_running() {
                    continue;
                }
                busy = true;
                let looks = quiet.entry(bottle.name.clone()).or_default();
                let game = !only_steam(&bottle);
                *looks = if game || held > 0 { 0 } else { *looks + 1 };
                // Launchers hand over to games, and Steam uploads saves.
                if *looks < 3 {
                    continue;
                }
                let runner = self.runner(&bottle.name)?;
                self.quit_steam(&runner, &Task::detached()).await?;
                runner.stop().await?;
            }
            if !busy {
                if self.opened_steam().exists() {
                    self.quit_mac_steam().await;
                }
                return Ok(());
            }
            tokio::time::sleep(pause).await;
        }
    }

    /// Bottles with a program running in them.
    pub fn busy_bottles(&self) -> Vec<String> {
        Bottle::list(&self.paths)
            .into_iter()
            .filter(|b| !Processes::scan(&b.prefix()).programs().is_empty())
            .map(|b| b.name)
            .collect()
    }
}

fn steam_window(runner: &Runner) -> Launch {
    let macos = system::macos_version().0;
    Launch {
        command: vec![
            runner
                .bottle
                .steam_dir()
                .join("steam.exe")
                .to_string_lossy()
                .into_owned(),
        ],
        renderer: Some(Renderer::fallback(&runner.engine, macos)),
        environment: Env::from([
            ("WINEMSYNC".into(), "0".into()),
            ("WINEESYNC".into(), "0".into()),
        ]),
        working_dir: Some(runner.bottle.steam_dir()),
        label: "Steam".into(),
    }
}

/// `program:<bottle>:<path>` → the path.
fn program_path_of(key: &str) -> &str {
    key.strip_prefix("program:")
        .and_then(|k| k.split_once(':'))
        .map_or("", |(_, path)| path)
}

/// Whether a program from `dir` is running in the bottle.
/// Whether Steam's client is open in a bottle with nothing else going on.
fn is_steam_idle(bottle: &Bottle) -> bool {
    Processes::scan(&bottle.prefix()).has_program("steam.exe") && only_steam(bottle)
}

/// Whether nothing but Steam and Wine's own programs run in a bottle.
fn only_steam(bottle: &Bottle) -> bool {
    Processes::scan(&bottle.prefix())
        .programs()
        .iter()
        .all(|p| p.name().starts_with("steam") || p.name().starts_with("gameoverlay"))
}

/// What to expect of a Mac game that is on this disk.
fn mac_report(dir: Option<&Path>) -> Report {
    let (verdict, text) = match dir.and_then(dlc::mac_build_on_disk) {
        Some(MacBuild::Old) => (Verdict::Blocked, "32-bit, which macOS no longer runs."),
        Some(MacBuild::Intel) => (Verdict::Works, "Made for Intel. Runs through Rosetta."),
        Some(MacBuild::AppleSilicon) => (Verdict::Works, "Made for Apple silicon."),
        None => (Verdict::Works, ""),
    };
    Report {
        verdict,
        text: text.into(),
        ..Report::default()
    }
}

fn is_running(bottle: &Bottle, dir: &Path) -> bool {
    let windows = bottle.windows_path(dir).to_lowercase();
    let mac = dir.to_string_lossy().to_lowercase();
    Processes::scan(&bottle.prefix())
        .programs()
        .iter()
        .any(|p| p.is_from(&windows) || p.is_from(&mac))
}

fn is_helper(file: &Path) -> bool {
    let name = file
        .file_name()
        .unwrap_or_default()
        .to_string_lossy()
        .to_lowercase();
    [
        "unins",
        "setup",
        "install",
        "redist",
        "crash",
        "report",
        "dxwebsetup",
        "vc_",
        "vcredist",
        "helper",
        "touchup",
        "cleanup",
        "ue4prereq",
        "dotnet",
    ]
    .iter()
    .any(|h| name.contains(h))
}

/// The likeliest main program in a game's folder: the largest that is not a
/// helper, preferring ones near the top.
fn guess_program(dir: &Path) -> Option<PathBuf> {
    fn walk(dir: &Path, depth: u32, out: &mut Vec<(u64, PathBuf)>) {
        for entry in std::fs::read_dir(dir).into_iter().flatten().flatten() {
            let path = entry.path();
            let Ok(meta) = entry.metadata() else { continue };
            if meta.is_dir() && depth < 4 {
                walk(&path, depth + 1, out);
            } else if path
                .extension()
                .is_some_and(|e| e.eq_ignore_ascii_case("exe"))
                && !is_helper(&path)
            {
                out.push((meta.len() >> depth, path));
            }
        }
    }
    let mut found = Vec::new();
    walk(dir, 0, &mut found);
    found.into_iter().max().map(|(_, p)| p)
}

/// Holds off display sleep until dropped.
fn keep_awake() -> Option<Awake> {
    if !cfg!(target_os = "macos") {
        return None;
    }
    std::process::Command::new("/usr/bin/caffeinate")
        .args(["-d", "-w", &std::process::id().to_string()])
        .spawn()
        .ok()
        .map(Awake)
}

struct Awake(std::process::Child);

impl Drop for Awake {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

/// Refuses while a program runs in the bottle.
fn idle(bottle: &Bottle) -> anyhow::Result<()> {
    ensure!(
        Processes::scan(&bottle.prefix()).programs().is_empty(),
        "A program is running in {}. Quit it first",
        bottle.name
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::wine::tests::scripted;

    /// A core whose engine's `wine` is a shell script.
    fn core(dir: &Path, script: &str) -> Core {
        let mut runner = scripted(dir, script);
        crate::paths::write_json(
            &runner.engine.root.join("manifest.json"),
            &runner.engine.manifest,
        )
        .unwrap();
        // Engines are found by folder name.
        let id = runner.engine.id().to_owned();
        std::fs::rename(&runner.engine.root, runner.paths.engines().join(&id)).unwrap();
        runner.bottle.config.engine = id;
        runner.bottle.config.ready = true;
        runner.bottle.save().unwrap();
        Core::open(Paths::new(dir)).unwrap()
    }

    fn add_game(core: &Core, imports: &[&str]) -> Game {
        let bottle = Bottle::load(&core.paths, "Main").unwrap();
        let file = bottle.drive_c().join("Games/My Game/Play.exe");
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(&file, crate::pe::tests::sample(imports, "x")).unwrap();
        let key = core.add_program("Main", &file, "").unwrap();
        assert_eq!(key, "program:Main:Games/My Game/Play.exe");
        core.game(&key).unwrap()
    }

    /// Steam stays while a game runs and goes after it.
    #[tokio::test]
    async fn finishes_after_the_game() {
        let dir = tempfile::tempdir().unwrap();
        let asked = dir.path().join("asked");
        // `steam.exe -shutdown` ends the Steam that runs.
        let script = r#"case "$*" in *-shutdown) touch "$ASKED"; kill $(cat "$ASKED.pid");; esac"#
            .replace("$ASKED", &asked.to_string_lossy());
        let core = core(dir.path(), &script);
        let bottle = Bottle::load(&core.paths, "Main").unwrap();
        std::fs::create_dir_all(bottle.steam_dir()).unwrap();
        let start = |name: &str, seconds: &str| {
            std::process::Command::new("bash")
                .args(["-c", "exec -a \"$0\" sleep \"$1\"", name, seconds])
                .env("WINEPREFIX", bottle.prefix())
                .spawn()
                .unwrap()
        };
        assert!(!core.has_leftovers());
        let mut steam = start(r"C:\Program Files (x86)\Steam\steam.exe", "60");
        std::fs::write(dir.path().join("asked.pid"), steam.id().to_string()).unwrap();
        let mut game = start(r"C:\Games\Play.exe", "60");
        // Reaped as they end, or they would still count as running.
        let steam = std::thread::spawn(move || steam.wait());
        let pause = Duration::from_millis(50);

        // Arak is open again: nothing is touched.
        let open = core.hold().unwrap();
        core.finish_every(pause).await.unwrap();
        assert!(!asked.exists() && core.has_leftovers());
        drop(open);

        let finish = core.finish_every(pause);
        tokio::pin!(finish);
        let wait = tokio::time::timeout(Duration::from_secs(1), &mut finish);
        assert!(wait.await.is_err(), "it waits for the game");
        assert!(!asked.exists());
        game.kill().unwrap();
        game.wait().unwrap();
        finish.await.unwrap();
        assert!(asked.exists() && !core.has_leftovers());
        steam.join().unwrap().unwrap();
    }

    #[tokio::test]
    async fn plays_an_added_program() {
        let dir = tempfile::tempdir().unwrap();
        // Runs under the program's own path so it is found by it.
        let core = core(
            dir.path(),
            r#"case "$1" in *.exe) exec -a "$1" sleep 3;; *) exit 0;; esac"#
                .replace("exec -a", "exec bash -c 'exec -a \"$0\" sleep 3'")
                .replace(" sleep 3;;", ";;")
                .as_str(),
        );
        let game = add_game(&core, &["d3d11.dll"]);
        assert_eq!(game.title, "Play");
        core.update_settings(|s| {
            s.games.entry(game.key.clone()).or_default().arguments = "-w".into();
        });
        let started = std::sync::atomic::AtomicBool::new(false);
        let session = core
            .play(&game, &Task::detached(), || {
                started.store(true, std::sync::atomic::Ordering::SeqCst);
            })
            .await
            .unwrap();
        assert!(started.load(std::sync::atomic::Ordering::SeqCst));
        assert!(session.seconds >= 1);
        let log = std::fs::read_to_string(session.log.unwrap()).unwrap();
        assert!(
            log.contains("renderer=dxmt") && log.contains("Play.exe -w"),
            "{log}"
        );
        assert!(core.settings().game(&game.key).last_played > 0);
    }

    #[tokio::test]
    async fn early_crash_suggests_another_renderer() {
        let dir = tempfile::tempdir().unwrap();
        let core = core(dir.path(), "case \"$1\" in *.exe) exit 5;; esac");
        let game = add_game(&core, &["d3d11.dll"]);
        let session = core.play(&game, &Task::detached(), || {}).await.unwrap();
        assert!(session.failed);
        // The fake engine ships DXMT alone.
        assert_eq!(session.suggestion, None);
    }

    #[test]
    fn direct3d_12_asks_for_the_licence() {
        let dir = tempfile::tempdir().unwrap();
        let core = core(dir.path(), "exit 0");
        let game = add_game(&core, &["d3d12.dll"]);
        let engine = core.engines().remove(0);
        std::fs::create_dir_all(engine.root.join("renderers/d3dmetal/wine")).unwrap();
        let choose = || {
            let runner = core.runner("Main").unwrap();
            let program = core.program_of(&game, &runner.bottle);
            core.choose_renderer(&game, &runner, program.as_deref())
        };
        let err = choose().unwrap_err();
        assert_eq!(err.downcast_ref::<Blocker>(), Some(&Blocker::AppleLicence));
        core.accept_apple_licence();
        assert_eq!(choose().unwrap(), Renderer::D3dmetal);
        core.update_settings(|s| {
            s.games.entry(game.key.clone()).or_default().renderer = Some(Renderer::Dxmt);
        });
        assert_eq!(choose().unwrap(), Renderer::Dxmt);
    }

    #[tokio::test]
    async fn bottles_follow_the_engine_in_use() {
        let dir = tempfile::tempdir().unwrap();
        let core = core(
            dir.path(),
            r#"d="$WINEPREFIX/drive_c/windows/system32"; mkdir -p "$d"; : > "$d/kernel32.dll""#,
        );
        let first = core.engines().remove(0);
        let add = |id: &str| {
            let root = core.paths.engines().join(id);
            let copy = std::process::Command::new("cp")
                .arg("-R")
                .args([&first.root, &root])
                .status();
            assert!(copy.unwrap().success());
            let mut manifest = first.manifest.clone();
            manifest.id = id.to_owned();
            crate::paths::write_json(&root.join("manifest.json"), &manifest).unwrap();
        };
        add("second");
        add("third");
        core.update_settings(|s| s.engine = first.id().to_owned());
        Bottle::new(&core.paths, "Apart", "third")
            .unwrap()
            .save()
            .unwrap();

        let task = Task::detached();
        assert!(core.use_engine("missing", &task).await.is_err());
        core.use_engine("second", &task).await.unwrap();
        let engine_of = |name| Bottle::load(&core.paths, name).unwrap().config.engine;
        assert_eq!(core.default_engine().unwrap().id(), "second");
        assert_eq!(engine_of("Main"), "second");
        assert_eq!(engine_of("Apart"), "third");

        // One that cannot start leaves everything as it was.
        std::fs::remove_file(core.paths.engines().join("third/engine/bin/wine")).unwrap();
        assert!(core.use_engine("third", &task).await.is_err());
        assert_eq!(core.default_engine().unwrap().id(), "second");
        assert_eq!(engine_of("Main"), "second");
        assert!(Bottle::load(&core.paths, "Main").unwrap().config.ready);
    }

    #[tokio::test]
    async fn removing_a_program_keeps_its_files() {
        let dir = tempfile::tempdir().unwrap();
        let core = core(dir.path(), "exit 0");
        let game = add_game(&core, &[]);
        core.uninstall(&game).await.unwrap();
        assert!(core.game(&game.key).is_err());
        assert!(game.dir.unwrap().join("Play.exe").exists());
    }

    #[test]
    fn guesses_the_main_program() {
        let dir = tempfile::tempdir().unwrap();
        for (name, size) in [
            ("UnityCrashHandler64.exe", 9000),
            ("Bin/Win64/Game-Shipping.exe", 8000),
            ("Launcher.exe", 100),
            ("unins000.exe", 9999),
        ] {
            let file = dir.path().join(name);
            std::fs::create_dir_all(file.parent().unwrap()).unwrap();
            std::fs::write(file, vec![0; size]).unwrap();
        }
        assert!(
            guess_program(dir.path())
                .unwrap()
                .ends_with("Game-Shipping.exe")
        );
    }
}
