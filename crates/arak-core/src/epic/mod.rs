//! Epic Games: signing in, the library, installing and starting.

pub mod api;
pub mod install;
pub mod manifest;

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use anyhow::{Context as _, bail, ensure};
use futures_util::StreamExt as _;
use serde::{Deserialize, Serialize};

use crate::bottle::{Bottle, split_arguments};
use crate::paths::{Paths, read_json, write_atomic, write_json};
use crate::secrets;
use crate::system;
use crate::task::Task;
use api::{Api, Game, Grant, Token};
use manifest::Manifest;

/// An installed Epic game.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Installed {
    pub bottle: String,
    pub dir: PathBuf,
    pub version: String,
    pub executable: String,
    pub launch_arguments: String,
    pub size: u64,
}

struct Session {
    token: Token,
    expires: Instant,
}

pub struct Epic {
    api: Api,
    paths: Paths,
    session: tokio::sync::Mutex<Option<Session>>,
    /// Guards `installed.json` between concurrent installs.
    records: Mutex<()>,
}

/// The signed-in account.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Account {
    pub id: String,
    pub name: String,
}

const SECRET: &str = "epic:refresh";

impl Epic {
    pub fn new(paths: &Paths) -> anyhow::Result<Self> {
        Ok(Self {
            api: Api::new()?,
            paths: paths.clone(),
            session: tokio::sync::Mutex::default(),
            records: Mutex::default(),
        })
    }

    fn keep(&self, slot: &mut Option<Session>, token: Token) -> Account {
        let account = Account {
            id: token.account_id.clone(),
            name: token.display_name.clone(),
        };
        // Each refresh token works once; the newest must be kept.
        if !token.refresh_token.is_empty() {
            secrets::save(SECRET, &token.refresh_token);
        }
        let lifetime = Duration::from_secs(token.expires_in.max(600) - 300);
        *slot = Some(Session {
            token,
            expires: Instant::now() + lifetime,
        });
        account
    }

    /// Finishes signing in with the code from Epic's page.
    pub async fn sign_in(&self, pasted: &str) -> anyhow::Result<Account> {
        let code = api::find_code(pasted)
            .context("no sign-in code in that. Copy the whole page Epic shows after signing in")?;
        let mut session = self.session.lock().await;
        let token = self
            .api
            .token(Grant::Code(&code))
            .await
            .context("Epic refused the code. Codes last a few minutes and work once")?;
        Ok(self.keep(&mut session, token))
    }

    /// A valid access token, renewing the session as needed.
    async fn token(&self) -> anyhow::Result<Token> {
        let mut session = self.session.lock().await;
        if let Some(s) = session.as_ref().filter(|s| s.expires > Instant::now()) {
            return Ok(s.token.clone());
        }
        let refresh = secrets::load(SECRET).context("not signed in to Epic")?;
        match self.api.token(Grant::Refresh(&refresh)).await {
            Ok(token) => {
                self.keep(&mut session, token.clone());
                Ok(token)
            }
            Err(e) => {
                // A 4xx answer means the session is over; anything else, such
                // as no network, says nothing about it.
                if format!("{e:#}").contains("Epic answered 4") {
                    secrets::delete(SECRET);
                    *session = None;
                    bail!("your Epic sign-in has expired. Sign in again");
                }
                Err(e)
            }
        }
    }

    /// Signs in again with the kept session, if there is one.
    pub async fn resume(&self) -> anyhow::Result<Account> {
        let token = self.token().await?;
        Ok(Account {
            id: token.account_id,
            name: token.display_name,
        })
    }

    pub async fn sign_out(&self) {
        if let Some(s) = self.session.lock().await.take() {
            let _ = self.api.sign_out(&s.token.access_token).await;
        }
        secrets::delete(SECRET);
        let _ = std::fs::remove_file(self.library_file());
    }

    fn library_file(&self) -> PathBuf {
        self.paths.epic().join("library.json")
    }
    fn installed_file(&self) -> PathBuf {
        self.paths.epic().join("installed.json")
    }
    fn manifest_file(&self, app: &str) -> anyhow::Result<PathBuf> {
        crate::paths::join_inside(
            &self.paths.epic().join("manifests"),
            &format!("{app}.manifest"),
        )
    }

    /// The library as last seen, for a start without network.
    pub fn cached(&self) -> Vec<Game> {
        read_json(&self.library_file()).unwrap_or_default()
    }

    pub fn installed(&self) -> BTreeMap<String, Installed> {
        let mut all: BTreeMap<String, Installed> =
            read_json(&self.installed_file()).unwrap_or_default();
        all.retain(|_, i| i.dir.exists());
        all
    }

    fn record(&self, app: &str, entry: Option<Installed>) -> anyhow::Result<()> {
        let _guard = self.records.lock().expect("records lock");
        let mut all = self.installed();
        match entry {
            Some(entry) => all.insert(app.to_owned(), entry),
            None => all.remove(app),
        };
        write_json(&self.installed_file(), &all)
    }

    /// Fetches the library. Details come from the cache where the item is
    /// known, so only new games cost a request.
    pub async fn refresh(&self) -> anyhow::Result<Vec<Game>> {
        let token = self.token().await?;
        let known: BTreeMap<String, Game> = self
            .cached()
            .into_iter()
            .map(|g| (g.app_name.clone(), g))
            .collect();
        let assets = self.api.assets(&token.access_token).await?;
        let (api, access) = (&self.api, token.access_token.as_str());
        let mut games: Vec<Game> = futures_util::stream::iter(
            assets
                .into_iter()
                // Unreal Engine's marketplace shares the account.
                .filter(|a| a.namespace != "ue")
                .map(|asset| {
                    let known = known.get(&asset.app_name).cloned();
                    async move {
                        if let Some(mut game) = known {
                            game.version = asset.build_version;
                            return Some(game);
                        }
                        api.game(access, &asset)
                            .await
                            .inspect_err(|e| tracing::warn!(app = asset.app_name, "{e:#}"))
                            .ok()
                            .flatten()
                    }
                }),
        )
        .buffer_unordered(12)
        .filter_map(|g| async { g })
        .collect()
        .await;
        games.sort_by_key(|g| g.title.to_lowercase());
        write_json(&self.library_file(), &games)?;
        Ok(games)
    }

    /// Installs, updates or repairs a game in a bottle.
    pub async fn install(
        &self,
        game: &Game,
        bottle: &Bottle,
        repair: bool,
        task: &Task,
    ) -> anyhow::Result<Installed> {
        if let Some(launcher) = &game.managed_by {
            bail!(
                "{} is installed through {launcher}, which Arak cannot do",
                game.title
            );
        }
        task.set_phase("Asking Epic for the build");
        let token = self.token().await?;
        let source = self.api.manifest_source(&token.access_token, game).await?;
        let raw = self.api.manifest(&source).await?;
        let manifest = Manifest::parse(&raw)?;
        ensure!(!manifest.files.is_empty(), "Epic's build is empty");

        let before = self.installed().remove(&game.app_name);
        let kept = self.manifest_file(&game.app_name)?;
        let old = before
            .as_ref()
            .and_then(|_| std::fs::read(&kept).ok())
            .and_then(|b| Manifest::parse(&b).ok());
        let dir = match &before {
            Some(i) => i.dir.clone(),
            None => bottle
                .drive_c()
                .join("Games")
                .join(folder_name(&game.title, &game.app_name)),
        };
        let entry = Installed {
            bottle: before.map_or_else(|| bottle.name.clone(), |i| i.bottle),
            dir: dir.clone(),
            version: manifest.version.clone(),
            executable: manifest.executable.replace('\\', "/"),
            launch_arguments: manifest.launch_arguments.clone(),
            size: manifest.install_size(),
        };
        let servers: Vec<String> = source.servers.into_iter().map(|(_, base)| base).collect();
        install::install(&self.api.http, &servers, manifest, old, &dir, repair, task).await?;
        write_atomic(&kept, &raw, false)?;
        self.record(&game.app_name, Some(entry.clone()))?;
        Ok(entry)
    }

    pub fn uninstall(&self, app: &str) -> anyhow::Result<()> {
        let entry = self
            .installed()
            .remove(app)
            .context("this game is not installed")?;
        // Only ever delete inside a bottle's games folder.
        ensure!(
            entry.dir.starts_with(self.paths.bottles())
                && entry
                    .dir
                    .parent()
                    .is_some_and(|p| p.ends_with("drive_c/Games")),
            "{} is not a folder Arak made",
            entry.dir.display()
        );
        crate::engine::remove_dir(&entry.dir)?;
        let _ = std::fs::remove_file(self.manifest_file(app)?);
        self.record(app, None)
    }

    /// The arguments that sign a starting game in, as Epic's launcher passes
    /// them. Without network, games that allow it start signed out.
    pub async fn launch_arguments(
        &self,
        game: &Game,
        installed: &Installed,
        bottle: &Bottle,
    ) -> anyhow::Result<Vec<String>> {
        let mut args = split_arguments(&installed.launch_arguments);
        let session = async {
            let token = self.token().await?;
            let code = self.api.exchange_code(&token.access_token).await?;
            anyhow::Ok((token, code))
        }
        .await;
        let (token, code) = match session {
            Ok((token, code)) => (Some(token), code),
            Err(e) if game.offline => {
                tracing::warn!("starting offline: {e:#}");
                (None, String::new())
            }
            Err(e) => return Err(e.context("this game needs Epic to start")),
        };
        args.extend([
            "-AUTH_LOGIN=unused".into(),
            format!("-AUTH_PASSWORD={code}"),
            "-AUTH_TYPE=exchangecode".into(),
            format!("-epicapp={}", game.app_name),
            "-epicenv=Prod".into(),
        ]);
        if let Some(token) = &token {
            if game.ownership_token {
                let proof = self
                    .api
                    .ownership_token(&token.access_token, &token.account_id, game)
                    .await?;
                let file = crate::paths::join_inside(
                    &bottle.drive_c().join("arak"),
                    &format!("{}{}.ovt", game.namespace, game.catalog_id),
                )?;
                write_atomic(&file, &proof, true)?;
                args.push(format!("-epicovt={}", bottle.windows_path(&file)));
            }
            args.push(format!("-epicusername={}", token.display_name));
            args.push(format!("-epicuserid={}", token.account_id));
        }
        args.extend([
            "-EpicPortal".into(),
            "-epiclocale=en".into(),
            format!("-epicsandboxid={}", game.namespace),
        ]);
        args.extend(split_arguments(&game.extra_arguments));
        Ok(args)
    }
}

/// A folder name Windows and the Mac both accept.
fn folder_name(title: &str, fallback: &str) -> String {
    let clean = |s: &str| {
        s.chars()
            .filter(|c| c.is_ascii_alphanumeric() || " -_.'&()".contains(*c))
            .collect::<String>()
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ")
            .trim_matches(['.', ' '])
            .to_owned()
    };
    let name = clean(title);
    if name.is_empty() {
        let name = clean(fallback);
        if name.is_empty() {
            format!("game-{}", system::now())
        } else {
            name
        }
    } else {
        name
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn folders() {
        assert_eq!(
            folder_name("Sam & Max: Hit™ the Road", "x"),
            "Sam & Max Hit the Road"
        );
        assert_eq!(folder_name("原神", "Genshin"), "Genshin");
        assert_eq!(folder_name("..", "app"), "app");
    }

    #[tokio::test]
    async fn uninstall_stays_inside_bottles() {
        let dir = tempfile::tempdir().unwrap();
        let paths = Paths::new(dir.path());
        let epic = Epic::new(&paths).unwrap();
        let entry = |dir: PathBuf| Installed {
            bottle: "Main".into(),
            dir,
            version: "1".into(),
            executable: "a.exe".into(),
            launch_arguments: String::new(),
            size: 1,
        };
        let elsewhere = dir.path().join("precious");
        std::fs::create_dir_all(&elsewhere).unwrap();
        epic.record("a", Some(entry(elsewhere.clone()))).unwrap();
        assert!(epic.uninstall("a").is_err() && elsewhere.exists());
        let game = paths.bottles().join("Main/prefix/drive_c/Games/G");
        std::fs::create_dir_all(&game).unwrap();
        epic.record("b", Some(entry(game.clone()))).unwrap();
        epic.uninstall("b").unwrap();
        assert!(!game.exists() && !epic.installed().contains_key("b"));
        assert!(epic.token().await.is_err());
    }

    /// Talks to Epic: the launcher's own build needs no account.
    /// `cargo test -p arak-core -- --ignored epic_live`
    #[tokio::test]
    #[ignore = "uses the network"]
    async fn epic_live() {
        let api = Api::new().unwrap();
        let token = api.token(Grant::Anonymous).await.unwrap();
        let source = api.launcher_source(&token.access_token).await.unwrap();
        let mut m = Manifest::parse(&api.manifest(&source).await.unwrap()).unwrap();
        println!("{} files, {} bytes", m.files.len(), m.install_size());
        assert!(m.files.len() > 100);
        // A slice of it is enough to exercise the real servers.
        m.files.retain(|f| f.size() < 3_000_000);
        m.files.truncate(120);
        let dir = tempfile::tempdir().unwrap();
        let servers: Vec<_> = source.servers.into_iter().map(|(_, b)| b).collect();
        let count = m.files.len();
        install::install(
            &api.http,
            &servers,
            m,
            None,
            dir.path(),
            false,
            &Task::detached(),
        )
        .await
        .unwrap();
        println!("installed {count} files");
    }
}
