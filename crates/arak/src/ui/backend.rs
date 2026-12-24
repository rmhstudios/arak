//! Work off the interface thread, and what the interface knows about it.
//!
//! Views read [`State`] and call methods here; nothing in a view blocks.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, MutexGuard};

use arak_core::bottle::{Bottle, Config};
use arak_core::core::{Blocker, Core, Game, Source};
use arak_core::dlc::{Choice, Extras};
use arak_core::engine::{Engine, Manifest};
use arak_core::renderer::Renderer;
use arak_core::steam::workshop::Mod;
use arak_core::steam::{Guard, SignIn};
use arak_core::system;
use arak_core::task::{State as TaskState, Task};
use arak_core::update::Release;
use eframe::egui;
use tokio::sync::mpsc;

#[derive(Clone, Debug, Default, PartialEq)]
pub enum SteamLogin {
    #[default]
    Idle,
    Connecting,
    Qr(String),
    Guard(Guard, bool),
    Finishing,
}

#[derive(Clone, Debug)]
pub struct Notice {
    pub id: u64,
    pub text: String,
    pub error: bool,
}

/// A game that ended right after starting.
#[derive(Clone, Debug)]
pub struct Crash {
    pub key: String,
    pub title: String,
    pub suggestion: Option<Renderer>,
    pub log: Option<PathBuf>,
}

#[derive(Default)]
pub struct State {
    /// `None` until the first look at the disk is done.
    pub ready: Option<bool>,
    pub games: Arc<Vec<Game>>,
    /// Add-ons and Mac versions of the games that were looked at.
    pub extras: HashMap<String, Arc<Extras>>,
    /// The Workshop search that was asked for last.
    pub mod_search: ModSearch,
    pub bottles: Arc<Vec<Bottle>>,
    pub engines: Arc<Vec<Engine>>,
    /// What keeps each renderer from running with the engine in use.
    pub renderers: Arc<Vec<(Renderer, Option<String>)>>,
    pub busy: Arc<Vec<String>>,
    pub tasks: Vec<Task>,
    pub notices: Vec<Notice>,
    pub steam: SteamLogin,
    pub epic_busy: bool,
    pub refreshing: bool,
    pub update: Option<Release>,
    /// Restart into the new version from here.
    pub updated: Option<PathBuf>,
    /// The game waiting for Apple's licence to be read.
    pub licence_for: Option<String>,
    pub crash: Option<Crash>,
    next_notice: u64,
}

#[derive(Clone)]
pub struct Backend {
    pub core: Arc<Core>,
    pub runtime: tokio::runtime::Handle,
    ctx: egui::Context,
    state: Arc<Mutex<State>>,
    codes: Arc<Mutex<Option<mpsc::Sender<String>>>>,
    login: Arc<Mutex<Option<tokio::task::AbortHandle>>>,
}

#[derive(Clone, Default)]
pub struct ModSearch {
    pub key: String,
    pub text: String,
    /// `None` until Steam answers.
    pub found: Option<Result<Arc<Vec<Mod>>, String>>,
}

impl Backend {
    pub fn new(core: Arc<Core>, runtime: tokio::runtime::Handle, ctx: egui::Context) -> Self {
        let this = Self {
            core,
            runtime,
            ctx,
            state: Arc::default(),
            codes: Arc::default(),
            login: Arc::default(),
        };
        this.reload();
        this.refresh();
        let b = this.clone();
        this.runtime.spawn(async move {
            if b.core.settings().check_updates {
                b.check_update(false).await;
            }
        });
        this
    }

    pub fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().expect("state lock")
    }

    pub fn notify(&self, text: impl Into<String>, error: bool) {
        let text = text.into();
        let mut s = self.state();
        s.next_notice += 1;
        let id = s.next_notice;
        s.notices.push(Notice { id, text, error });
        if s.notices.len() > 4 {
            s.notices.remove(0);
        }
        drop(s);
        self.ctx.request_repaint();
        let this = self.clone();
        let seconds = if error { 12 } else { 5 };
        self.runtime.spawn(async move {
            tokio::time::sleep(std::time::Duration::from_secs(seconds)).await;
            this.state().notices.retain(|n| n.id != id);
            this.ctx.request_repaint();
        });
    }

    /// Reads games, bottles and engines from disk.
    pub fn reload(&self) {
        let this = self.clone();
        self.runtime.spawn_blocking(move || {
            let ready = this.core.is_set_up();
            let games = Arc::new(this.core.games());
            let bottles = Arc::new(Bottle::list(&this.core.paths));
            let engines = Arc::new(this.core.engines());
            let engine = this.core.default_engine_of(&engines);
            let macos = system::macos_version().0;
            let renderers = Renderer::ALL
                .map(|r| (r, engine.as_ref().and_then(|e| r.problem(e, macos))))
                .to_vec();
            let busy = Arc::new(this.core.busy_bottles());
            let seen: Vec<String> = this.state().extras.keys().cloned().collect();
            let extras: Vec<_> = games
                .iter()
                .filter(|g| seen.contains(&g.key))
                .map(|g| (g.key.clone(), Arc::new(this.core.extras(g))))
                .collect();
            let mut s = this.state();
            s.extras.extend(extras);
            s.ready = Some(ready);
            s.games = games;
            s.bottles = bottles;
            s.engines = engines;
            s.renderers = Arc::new(renderers);
            s.busy = busy;
            drop(s);
            this.ctx.request_repaint();
        });
    }

    /// Asks the stores for the library.
    pub fn refresh(&self) {
        if std::mem::replace(&mut self.state().refreshing, true) {
            return;
        }
        let this = self.clone();
        self.runtime.spawn(async move {
            for (source, e) in this.core.refresh_library().await {
                this.notify(format!("{}: {e:#}", source.label()), true);
            }
            this.state().refreshing = false;
            this.reload();
        });
    }

    /// Runs `work` as a task people can watch and stop.
    fn run<F, Fut>(&self, title: impl Into<String>, subject: impl Into<String>, work: F)
    where
        F: FnOnce(Self, Task) -> Fut + Send + 'static,
        Fut: std::future::Future<Output = anyhow::Result<()>> + Send,
    {
        let ctx = self.ctx.clone();
        let task = Task::new(title, subject, Arc::new(move || ctx.request_repaint()));
        {
            let mut s = self.state();
            // One at a time per subject: a second click is a mistake.
            if s.tasks
                .iter()
                .any(|t| t.is_running() && t.subject() == task.subject())
            {
                return;
            }
            s.tasks.insert(0, task.clone());
            s.tasks.truncate(40);
        }
        let this = self.clone();
        self.runtime.spawn(async move {
            let result = work(this.clone(), task.clone()).await;
            let blocked = result
                .as_ref()
                .err()
                .and_then(|e| e.downcast_ref::<Blocker>())
                .is_some();
            if blocked {
                task.cancel();
                this.state().licence_for = Some(task.subject().to_owned());
            }
            task.finish(&result);
            if let TaskState::Failed(e) = task.state() {
                this.notify(format!("{}: {e}", task.title()), true);
            }
            this.reload();
        });
    }

    pub fn task_for(&self, subject: &str) -> Option<Task> {
        self.state()
            .tasks
            .iter()
            .find(|t| t.is_running() && t.subject() == subject)
            .cloned()
    }

    // Setup and engines

    pub fn set_up(&self) {
        self.run("Setting up Arak", "setup", |b, task| async move {
            b.core.set_up(&task).await
        });
    }

    pub fn install_engine(&self, manifest: Manifest) {
        let subject = format!("engine:{}", manifest.id);
        self.run(
            manifest.display_name.clone(),
            subject,
            |b, task| async move { b.core.install_engine(&manifest, &task).await.map(drop) },
        );
    }

    pub fn use_engine(&self, manifest: &Manifest) {
        let id = manifest.id.clone();
        self.run(
            manifest.display_name.clone(),
            format!("engine:{id}"),
            |b, task| async move { b.core.use_engine(&id, &task).await },
        );
    }

    pub fn remove_engine(&self, id: &str) {
        match self.core.remove_engine(id) {
            Ok(()) => self.notify("Engine removed", false),
            Err(e) => self.notify(format!("{e:#}"), true),
        }
        self.reload();
    }

    pub fn accept_licence(&self) {
        self.core.accept_apple_licence();
        let waiting = self.state().licence_for.take();
        self.reload();
        if let Some(key) = waiting.filter(|k| !k.is_empty()) {
            self.play(&key);
        } else if self.core.d3dmetal_to_download().is_some() {
            self.add_d3dmetal();
        }
    }

    pub fn add_d3dmetal(&self) {
        self.run("D3DMetal", "d3dmetal", |b, task| async move {
            b.core.add_d3dmetal(&task).await
        });
    }

    // Games

    pub fn find(&self, key: &str) -> Option<Game> {
        self.state().games.iter().find(|g| g.key == key).cloned()
    }

    /// A game's page was opened: shows what is known of its add-ons, then
    /// asks the store for more.
    pub fn look_at(&self, game: &Game) {
        let (this, game) = (self.clone(), game.clone());
        let show = move |b: &Self, game: &Game| {
            let extras = Arc::new(b.core.extras(game));
            b.state().extras.insert(game.key.clone(), extras);
            b.ctx.request_repaint();
        };
        self.runtime.spawn(async move {
            show(&this, &game);
            match this.core.look_up_dlc(&game).await {
                Ok(()) => show(&this, &game),
                Err(e) => tracing::info!("add-ons not looked up: {e:#}"),
            }
        });
    }

    /// Searches a game's Workshop once the typing stops.
    pub fn search_mods(&self, game: &Game, text: &str) {
        let (this, game, text) = (self.clone(), game.clone(), text.trim().to_owned());
        this.state().mod_search = ModSearch {
            key: game.key.clone(),
            text: text.clone(),
            found: None,
        };
        if text.is_empty() {
            return;
        }
        let runtime = self.runtime.clone();
        runtime.spawn(async move {
            let wanted = || {
                let s = this.state();
                s.mod_search.key == game.key && s.mod_search.text == text
            };
            tokio::time::sleep(std::time::Duration::from_millis(400)).await;
            if !wanted() {
                return;
            }
            let found = this.core.search_mods(&game, &text).await;
            if wanted() {
                let found = found.map(Arc::new).map_err(|e| format!("{e:#}"));
                this.state().mod_search.found = Some(found);
                this.ctx.request_repaint();
            }
        });
    }

    /// Subscribes to a Workshop mod or ends that.
    pub fn set_mod(&self, key: &str, item: &Mod, on: bool) {
        let Some(game) = self.find(key) else { return };
        let id = item.id;
        self.run(item.title.clone(), key, move |b, task| async move {
            b.core.set_mod(&game, id, on, &task).await
        });
    }

    pub fn play(&self, key: &str) {
        let Some(game) = self.find(key) else { return };
        if game.source == Source::MacSteam {
            let id = game.steam_id.unwrap_or_default();
            if let Err(e) = arak_core::system::open(&format!("steam://rungameid/{id}")) {
                self.notify(format!("Could not open Steam: {e}"), true);
            }
            return;
        }
        self.state().crash = None;
        self.run(game.title.clone(), key, |b, task| async move {
            let session = b.core.play(&game, &task, || b.reload()).await?;
            if session.failed {
                b.state().crash = Some(Crash {
                    key: game.key,
                    title: game.title,
                    suggestion: session.suggestion,
                    log: session.log,
                });
            }
            Ok(())
        });
    }

    pub fn install(&self, key: &str, bottle: &str, repair: bool, dlc: Choice) {
        let Some(game) = self.find(key) else { return };
        let bottle = bottle.to_owned();
        self.run(game.title.clone(), key, move |b, task| async move {
            b.core.install(&game, &bottle, repair, &dlc, &task).await?;
            let done = match (repair, game.installed) {
                (true, _) => "is repaired",
                (false, true) => "is up to date",
                (false, false) => "is ready to play",
            };
            b.notify(format!("{} {done}", game.title), false);
            Ok(())
        });
    }

    pub fn uninstall(&self, key: &str) {
        let Some(game) = self.find(key) else { return };
        self.run(
            format!("Removing {}", game.title),
            format!("remove:{key}"),
            |b, _| async move { b.core.uninstall(&game).await },
        );
    }

    // Bottles

    pub fn create_bottle(&self, name: String) {
        self.run(
            name.clone(),
            format!("bottle:{name}"),
            |b, task| async move { b.core.ensure_bottle(&name, &task).await.map(drop) },
        );
    }

    pub fn delete_bottle(&self, name: &str) {
        let name = name.to_owned();
        self.run(
            format!("Deleting {name}"),
            format!("bottle:{name}"),
            |b, _| async move { b.core.delete_bottle(&name).await },
        );
    }

    pub fn switch_engine(&self, bottle: &str, engine: &str) {
        let (bottle, engine) = (bottle.to_owned(), engine.to_owned());
        self.run(
            bottle.clone(),
            format!("bottle:{bottle}"),
            |b, task| async move { b.core.switch_engine(&bottle, &engine, &task).await },
        );
    }

    /// Changes a bottle's settings on disk and in view.
    pub fn configure(&self, name: &str, change: impl FnOnce(&mut Config)) {
        let result = Bottle::load(&self.core.paths, name).and_then(|mut b| {
            change(&mut b.config);
            b.save()?;
            Ok(b)
        });
        match result {
            Ok(changed) => {
                let mut s = self.state();
                let mut all = (*s.bottles).clone();
                if let Some(b) = all.iter_mut().find(|b| b.name == name) {
                    *b = changed;
                }
                s.bottles = Arc::new(all);
            }
            Err(e) => self.notify(format!("{e:#}"), true),
        }
    }

    pub fn stop(&self, bottle: &str) {
        let (this, bottle) = (self.clone(), bottle.to_owned());
        self.runtime.spawn(async move {
            match this.core.stop(&bottle).await {
                Ok(()) => this.notify(format!("Everything in {bottle} is stopped"), false),
                Err(e) => this.notify(format!("{e:#}"), true),
            }
            this.reload();
        });
    }

    pub fn open_steam(&self, bottle: &str) {
        let bottle = bottle.to_owned();
        self.run(
            format!("Steam in {bottle}"),
            format!("steam:{bottle}"),
            |b, task| async move { b.core.open_steam(&bottle, &task).await },
        );
    }

    /// One of Wine's own programs, such as `winecfg`.
    pub fn run_program(&self, bottle: &str, program: &str) {
        let (bottle, program) = (bottle.to_owned(), program.to_owned());
        self.run(
            format!("{program} in {bottle}"),
            format!("run:{bottle}:{program}"),
            |b, task| async move {
                b.core
                    .run_program(&bottle, vec![program], Some(Renderer::Wined3d), &task)
                    .await
                    .map(drop)
            },
        );
    }

    pub fn apply_recipe(&self, bottle: &str, id: &str, title: &str) {
        let (bottle, id) = (bottle.to_owned(), id.to_owned());
        self.run(
            title,
            format!("recipe:{bottle}:{id}"),
            |b, task| async move { b.core.apply_recipe(&bottle, &id, &task).await },
        );
    }

    /// A dropped or chosen file: an installer runs, a program is added.
    pub fn open_file(&self, bottle: &str, file: PathBuf, installer: bool) {
        let bottle = bottle.to_owned();
        let name = file
            .file_stem()
            .unwrap_or_default()
            .to_string_lossy()
            .into_owned();
        if !installer {
            match self.core.add_program(&bottle, &file, "") {
                Ok(_) => self.notify(format!("{name} is in your library"), false),
                Err(e) => self.notify(format!("{e:#}"), true),
            }
            self.reload();
            return;
        }
        self.run(
            name,
            format!("install:{}", file.display()),
            |b, task| async move {
                let added = b.core.run_installer(&bottle, &file, &task).await?;
                if added.is_empty() {
                    b.notify(
                    "Installed. Add the program itself with “Add a program” if it is missing here",
                    false,
                );
                } else {
                    b.notify(format!("Added {}", added.join(", ")), false);
                }
                Ok(())
            },
        );
    }

    // Accounts

    fn log_in(
        &self,
        work: impl std::future::Future<Output = anyhow::Result<String>> + Send + 'static,
    ) {
        let this = self.clone();
        self.state().steam = SteamLogin::Connecting;
        let handle = self.runtime.spawn(async move {
            let result = work.await;
            this.state().steam = SteamLogin::Idle;
            *this.codes.lock().expect("codes lock") = None;
            match result {
                Ok(account) => {
                    this.core
                        .update_settings(|s| s.steam_account = Some(account));
                    this.notify("Signed in to Steam", false);
                    this.refresh();
                }
                Err(e) => this.notify(format!("Steam: {e:#}"), true),
            }
        });
        if let Some(old) = self
            .login
            .lock()
            .expect("login lock")
            .replace(handle.abort_handle())
        {
            old.abort();
        }
    }

    fn show_step(&self) -> impl Fn(SignIn) + Send + use<> {
        let this = self.clone();
        move |step| {
            let mut s = this.state();
            s.steam = match step {
                SignIn::Qr(url) => SteamLogin::Qr(url),
                SignIn::Guard(g) => SteamLogin::Guard(g, false),
                SignIn::Finishing => SteamLogin::Finishing,
                SignIn::WrongCode => match std::mem::take(&mut s.steam) {
                    SteamLogin::Guard(g, _) => SteamLogin::Guard(g, true),
                    other => other,
                },
            };
            drop(s);
            this.ctx.request_repaint();
        }
    }

    pub fn steam_qr(&self) {
        let (core, show) = (self.core.clone(), self.show_step());
        self.log_in(async move { core.steam.sign_in_qr(show).await });
    }

    pub fn steam_password(&self, account: String, password: String) {
        let (sender, receiver) = mpsc::channel(4);
        *self.codes.lock().expect("codes lock") = Some(sender);
        let (core, show) = (self.core.clone(), self.show_step());
        self.log_in(async move {
            core.steam
                .sign_in_password(&account, &password, receiver, show)
                .await
        });
    }

    pub fn steam_code(&self, code: String) {
        if let Some(sender) = &*self.codes.lock().expect("codes lock") {
            let _ = sender.try_send(code);
        }
    }

    pub fn steam_cancel(&self) {
        if let Some(login) = self.login.lock().expect("login lock").take() {
            login.abort();
        }
        self.state().steam = SteamLogin::Idle;
    }

    pub fn steam_sign_out(&self) {
        let this = self.clone();
        self.runtime.spawn(async move {
            if let Some(account) = this.core.settings().steam_account {
                this.core.steam.sign_out(&account).await;
            }
            this.core.update_settings(|s| s.steam_account = None);
            this.reload();
        });
    }

    pub fn epic_sign_in(&self, pasted: String) {
        if std::mem::replace(&mut self.state().epic_busy, true) {
            return;
        }
        let this = self.clone();
        self.runtime.spawn(async move {
            let result = this.core.epic.sign_in(&pasted).await;
            this.state().epic_busy = false;
            match result {
                Ok(account) => {
                    this.core
                        .update_settings(|s| s.epic_account = Some(account.name));
                    this.notify("Signed in to Epic Games", false);
                    this.refresh();
                }
                Err(e) => this.notify(format!("Epic: {e:#}"), true),
            }
            this.ctx.request_repaint();
        });
    }

    pub fn epic_sign_out(&self) {
        let this = self.clone();
        self.runtime.spawn(async move {
            this.core.epic.sign_out().await;
            this.core.update_settings(|s| s.epic_account = None);
            this.reload();
        });
    }

    // Arak itself

    pub async fn check_update(&self, asked: bool) {
        match arak_core::update::check(&self.core.http).await {
            Ok(None) if asked => self.notify("This is the latest version", false),
            Ok(release) => self.state().update = release,
            Err(e) if asked => self.notify(format!("Could not check: {e:#}"), true),
            Err(e) => tracing::info!("no update check: {e:#}"),
        }
        self.ctx.request_repaint();
    }

    pub fn install_update(&self, release: Release) {
        self.run(
            format!("Arak {}", release.version),
            "update",
            |b, task| async move {
                let app = arak_core::update::install(&b.core.paths, &b.core.http, &release, &task)
                    .await?;
                let mut s = b.state();
                s.update = None;
                s.updated = Some(app);
                Ok(())
            },
        );
    }
}
