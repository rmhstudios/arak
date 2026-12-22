//! Steam: signing in, the library, and installing Windows builds straight
//! from Steam's servers into a bottle.
//!
//! Playing goes through Valve's own Windows client in the bottle, which most
//! games check for. It keeps its own sign-in, separate from Arak's.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::Duration;

use anyhow::{Context as _, bail, ensure};
use serde::{Deserialize, Serialize};
use stearmh_library::{InstalledApp, LibraryFolder, state};
use stearmh_steam::auth::{AuthSession, Confirmation, Tokens};
use stearmh_steam::client::{LogonCredentials, SteamClient};
use stearmh_steam::content::{self, CancelToken, Phase, Progress, TargetOs};

use crate::bottle::Bottle;
use crate::paths::{Paths, read_json, write_json};
use crate::secrets;
use crate::system;
use crate::task::Task;

/// A game the account owns, as kept in the cache.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Owned {
    pub app_id: u32,
    pub name: String,
    pub minutes_played: u32,
    pub last_played: u64,
}

/// What Steam wants before it lets someone in.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Guard {
    /// A code to type, and where it was sent.
    Code { from: String },
    /// A tap in the Steam app, or on a link in an email.
    Approve { from: String },
}

/// Steps of a sign-in, for whoever shows them.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SignIn {
    /// A new QR code to scan with the Steam app. It changes every so often.
    Qr(String),
    Guard(Guard),
    WrongCode,
    Finishing,
}

pub struct Steam {
    paths: Paths,
    session: tokio::sync::Mutex<Option<(SteamClient, String)>>,
    /// The library folder list is read and written around installs.
    files: Mutex<()>,
}

fn refresh_name(account: &str) -> String {
    format!("steam:refresh:{account}")
}

impl Steam {
    pub fn new(paths: &Paths) -> Self {
        Self {
            paths: paths.clone(),
            session: tokio::sync::Mutex::default(),
            files: Mutex::default(),
        }
    }

    fn library_file(&self) -> PathBuf {
        self.paths.home.join("steam-library.json")
    }

    /// Shows QR codes until one is scanned and approved.
    pub async fn sign_in_qr(&self, show: impl Fn(SignIn)) -> anyhow::Result<String> {
        let client = SteamClient::connect().await?;
        let mut auth = AuthSession::with_qr(&client).await?;
        let mut shown = None;
        let deadline = tokio::time::Instant::now() + Duration::from_secs(600);
        loop {
            if auth.challenge_url != shown {
                shown.clone_from(&auth.challenge_url);
                if let Some(url) = &shown {
                    show(SignIn::Qr(url.clone()));
                }
            }
            if let Some(tokens) = auth.poll().await? {
                show(SignIn::Finishing);
                return self.finish(client, tokens).await;
            }
            ensure!(
                tokio::time::Instant::now() < deadline,
                "the QR code expired. Try again"
            );
            tokio::time::sleep(auth.interval()).await;
        }
    }

    /// Signs in with a password. `codes` brings what the person types when
    /// Steam asks for a code.
    pub async fn sign_in_password(
        &self,
        account: &str,
        password: &str,
        mut codes: tokio::sync::mpsc::Receiver<String>,
        show: impl Fn(SignIn),
    ) -> anyhow::Result<String> {
        let client = SteamClient::connect().await?;
        let remembered = secrets::load(&format!("steam:guard:{account}"));
        let mut auth =
            AuthSession::with_credentials(&client, account, password, remembered).await?;
        let code_kind = auth.confirmations.iter().find(|c| c.needs_code()).cloned();
        if let Some(guard) = guard_for(&auth.confirmations) {
            show(SignIn::Guard(guard));
        }
        let deadline = tokio::time::Instant::now() + Duration::from_secs(600);
        loop {
            if let Some(tokens) = auth.poll().await? {
                show(SignIn::Finishing);
                return self.finish(client, tokens).await;
            }
            ensure!(
                tokio::time::Instant::now() < deadline,
                "the sign-in expired. Try again"
            );
            tokio::select! {
                () = tokio::time::sleep(auth.interval()) => {}
                Some(code) = codes.recv() => {
                    if let Some(kind) = &code_kind
                        && let Err(e) = auth.submit_code(kind, code.trim()).await
                    {
                        tracing::info!(error = %e, "code refused");
                        show(SignIn::WrongCode);
                    }
                }
            }
        }
    }

    async fn finish(&self, client: SteamClient, tokens: Tokens) -> anyhow::Result<String> {
        let account = tokens.account_name.clone();
        client
            .logon(&LogonCredentials::RefreshToken {
                account_name: account.clone(),
                refresh_token: tokens.refresh_token.clone(),
            })
            .await?;
        secrets::save(&refresh_name(&account), &tokens.refresh_token);
        if let Some(guard) = &tokens.guard_data {
            secrets::save(&format!("steam:guard:{account}"), guard);
        }
        *self.session.lock().await = Some((client, account.clone()));
        Ok(account)
    }

    /// A signed-in connection, made again when it was lost.
    async fn client(&self, account: &str) -> anyhow::Result<SteamClient> {
        let mut session = self.session.lock().await;
        if let Some((client, _)) = session
            .as_ref()
            .filter(|(c, a)| c.is_connected() && a == account)
        {
            return Ok(client.clone());
        }
        let token = secrets::load(&refresh_name(account)).context("sign in to Steam first")?;
        if stearmh_steam::auth::jwt_expiry(&token).is_some_and(|t| t <= system::now()) {
            secrets::delete(&refresh_name(account));
            bail!("your Steam sign-in has expired. Sign in again");
        }
        let client = SteamClient::connect().await?;
        if let Err(e) = client
            .logon(&LogonCredentials::RefreshToken {
                account_name: account.to_owned(),
                refresh_token: token,
            })
            .await
        {
            use stearmh_steam::EResult as R;
            if matches!(
                e,
                stearmh_steam::Error::Logon(
                    R::InvalidPassword | R::AccessDenied | R::Expired | R::Revoked
                )
            ) {
                secrets::delete(&refresh_name(account));
                bail!("Steam ended your sign-in. Sign in again");
            }
            return Err(e.into());
        }
        *session = Some((client.clone(), account.to_owned()));
        Ok(client)
    }

    pub async fn sign_out(&self, account: &str) {
        if let Some((client, _)) = self.session.lock().await.take() {
            let _ = client.logoff();
        }
        secrets::delete(&refresh_name(account));
        let _ = std::fs::remove_file(self.library_file());
    }

    /// The library as last seen, for a start without network.
    pub fn cached(&self) -> Vec<Owned> {
        read_json(&self.library_file()).unwrap_or_default()
    }

    pub async fn refresh(&self, account: &str) -> anyhow::Result<Vec<Owned>> {
        let client = self.client(account).await?;
        let games: Vec<Owned> = client
            .owned_games(client.steam_id())
            .await?
            .into_iter()
            .map(|g| Owned {
                app_id: g.app_id,
                name: g.name,
                minutes_played: g.playtime_forever,
                last_played: g.last_played.into(),
            })
            .collect();
        write_json(&self.library_file(), &games)?;
        Ok(games)
    }

    /// Adds a game that costs nothing to the account, as Play does in Steam's
    /// store.
    pub async fn claim(&self, account: &str, app_id: u32) -> anyhow::Result<()> {
        let client = self.client(account).await?;
        let granted = client.request_free_license(&[app_id]).await?;
        let mut games = self.refresh(account).await?;
        if games.iter().any(|g| g.app_id == app_id) {
            return Ok(());
        }
        ensure!(
            granted.contains(&app_id),
            "Steam has no free game {app_id} for this account"
        );
        // Steam lists some free games only once they have been played.
        let info = client.app_info(&[app_id]).await?;
        let name = info.get(&app_id).and_then(|kv| kv.str("common/name"));
        games.push(Owned {
            app_id,
            name: name.map_or_else(|| app_id.to_string(), str::to_owned),
            ..Owned::default()
        });
        write_json(&self.library_file(), &games)
    }

    /// Which of these installs have a newer public build.
    pub async fn updates(
        &self,
        account: &str,
        installed: &[InstalledApp],
    ) -> anyhow::Result<Vec<u32>> {
        if installed.is_empty() {
            return Ok(Vec::new());
        }
        let client = self.client(account).await?;
        let ids: Vec<u32> = installed.iter().map(|a| a.app_id).collect();
        let mut out = Vec::new();
        for ids in ids.chunks(50) {
            let info = client.app_info(ids).await?;
            out.extend(
                installed
                    .iter()
                    .filter(|a| {
                        info.get(&a.app_id)
                            .and_then(|kv| kv.u64("depots/branches/public/buildid"))
                            .is_some_and(|build| build != a.build_id)
                    })
                    .map(|a| a.app_id),
            );
        }
        Ok(out)
    }

    /// Installs, updates or repairs the Windows build of a game. Writes the
    /// same records Steam does, so the client in the bottle knows about it.
    pub async fn install(
        &self,
        account: &str,
        bottle: &Bottle,
        app_id: u32,
        task: &Task,
    ) -> anyhow::Result<()> {
        task.set_phase("Asking Steam for the build");
        let client = self.client(account).await?;
        self.install_with(&client, bottle, app_id, task).await
    }

    async fn install_with(
        &self,
        client: &SteamClient,
        bottle: &Bottle,
        app_id: u32,
        task: &Task,
    ) -> anyhow::Result<()> {
        let plan = content::plan_install(client, app_id, TargetOs::Windows, "public").await?;
        ensure!(
            !plan.depots.is_empty(),
            "Steam has no Windows build of this for your account"
        );
        let before = installed(bottle).remove(&app_id);
        let have = before.as_ref().map_or(0, |a| a.size_on_disk);
        let need = plan.total_size().saturating_sub(have);
        let library = before.as_ref().map_or_else(
            || LibraryFolder::new(bottle.steam_dir()),
            |a| a.library.clone(),
        );
        if let Some(free) = system::free_space(&library.path) {
            ensure!(
                free > need,
                "not enough space: {} needed, {} free",
                crate::task::human_bytes(need),
                crate::task::human_bytes(free)
            );
        }
        // The folder name comes from Steam's data, not from us.
        ensure!(
            !plan.install_dir.contains(['/', '\\', '\0']) && plan.install_dir != "..",
            "Steam named an odd folder: {:?}",
            plan.install_dir
        );
        let mut record = before.unwrap_or_else(|| InstalledApp {
            app_id,
            name: plan.name.clone(),
            install_dir: plan.install_dir.clone(),
            library,
            size_on_disk: 0,
            build_id: 0,
            state_flags: 0,
            last_updated: 0,
            installed_depots: BTreeMap::new(),
        });
        record.state_flags = state::UPDATE_REQUIRED | state::UPDATE_RUNNING;
        self.write_record(&record)?;

        let (sender, mut progress) = tokio::sync::watch::channel(Progress::default());
        let cancel = CancelToken::default();
        let dest = record.path();
        let work = content::install(client, &plan, &dest, sender, cancel.clone());
        tokio::pin!(work);
        let mut phase = Phase::Preparing;
        let result = loop {
            tokio::select! {
                result = &mut work => break result,
                Ok(()) = progress.changed() => {
                    let p = progress.borrow_and_update().clone();
                    if p.phase != phase {
                        phase = p.phase;
                        task.set_phase(match phase {
                            Phase::Preparing => "Preparing",
                            Phase::Verifying => "Checking files",
                            Phase::Downloading => "Downloading",
                            Phase::Finished => "Finishing",
                        });
                    }
                    let (_, total) = task.progress();
                    if total != p.total_bytes {
                        task.set_total(p.total_bytes);
                    }
                    task.set_done(p.done_bytes);
                }
                // The installer stops on its own token, finishing what is in
                // flight so the next run can use it.
                () = task.token().cancelled(), if !cancel.is_cancelled() => cancel.cancel(),
            }
        };
        let manifests = match result {
            Ok(m) => m,
            Err(e) => {
                record.state_flags = state::UPDATE_REQUIRED | state::UPDATE_PAUSED;
                self.write_record(&record)?;
                task.check()?;
                return Err(e.into());
            }
        };
        record.installed_depots = manifests
            .iter()
            .map(|m| (m.depot_id, m.manifest_id))
            .collect();
        record.build_id = plan.build_id;
        record.state_flags = state::FULLY_INSTALLED;
        record.last_updated = system::now();
        record.size_on_disk = {
            let dest = record.path();
            tokio::task::spawn_blocking(move || stearmh_library::dir_size(&dest)).await?
        };
        self.write_record(&record)?;
        let programs: Vec<String> = plan
            .launch
            .iter()
            .filter(|l| l.os.as_deref().is_none_or(|os| os.contains("windows")))
            .map(|l| l.executable.replace('\\', "/"))
            .collect();
        write_json(&self.programs_file(app_id), &programs)
    }

    fn programs_file(&self, app_id: u32) -> PathBuf {
        self.paths.home.join("steam").join(format!("{app_id}.json"))
    }

    /// The programs Steam would start for a game, best first.
    pub fn programs(&self, app_id: u32) -> Vec<String> {
        read_json(&self.programs_file(app_id)).unwrap_or_default()
    }

    fn write_record(&self, record: &InstalledApp) -> anyhow::Result<()> {
        let _guard = self.files.lock().expect("steam files lock");
        std::fs::create_dir_all(record.library.steamapps())?;
        Ok(stearmh_library::write_manifest(record)?)
    }
}

fn guard_for(confirmations: &[Confirmation]) -> Option<Guard> {
    let mut approve = None;
    for c in confirmations {
        match c {
            Confirmation::None | Confirmation::MachineToken => return None,
            Confirmation::DeviceCode => {
                return Some(Guard::Code {
                    from: "the Steam app on your phone".into(),
                });
            }
            Confirmation::EmailCode { domain } => {
                return Some(Guard::Code {
                    from: format!("the email Steam sent to your {domain} address"),
                });
            }
            Confirmation::DeviceConfirmation => approve = Some("the Steam app on your phone"),
            Confirmation::EmailConfirmation => approve = Some("the link in Steam's email"),
            Confirmation::Unknown(_) => {}
        }
    }
    approve.map(|from| Guard::Approve { from: from.into() })
}

/// Steam games in a bottle, wherever its client or Arak put them.
pub fn installed(bottle: &Bottle) -> BTreeMap<u32, InstalledApp> {
    let mut folders = vec![LibraryFolder::new(bottle.steam_dir())];
    // More libraries, whose paths are Windows ones.
    if let Ok(more) = stearmh_library::read_library_folders(&bottle.steam_dir()) {
        for folder in more {
            let text = folder.path.to_string_lossy().replace("\\\\", "\\");
            if let Some(path) = mac_path(bottle, &text)
                && path != bottle.steam_dir()
                && path.join("steamapps").exists()
            {
                folders.push(LibraryFolder::new(path));
            }
        }
    }
    let mut games = stearmh_library::scan(&folders);
    // Redistributables Steam lists as if they were a game.
    games.remove(&228_980);
    games
}

/// `C:\Games` or `Z:\Volumes\Disk` as a Mac path.
fn mac_path(bottle: &Bottle, windows: &str) -> Option<PathBuf> {
    let (drive, rest) = windows.split_once(':')?;
    let root = match drive.to_ascii_lowercase().as_str() {
        "c" => bottle.drive_c(),
        "z" => PathBuf::from("/"),
        d if d.len() == 1 && d.is_ascii() => bottle.prefix().join(format!("dosdevices/{d}:")),
        _ => return None,
    };
    crate::paths::join_windows(&root, rest).ok()
}

/// Games the Mac's own Steam has installed. They need no bottle.
pub fn mac_installed() -> BTreeMap<u32, InstalledApp> {
    if !cfg!(target_os = "macos") {
        return BTreeMap::new();
    }
    let Some(base) = directories::BaseDirs::new() else {
        return BTreeMap::new();
    };
    let root = base.data_dir().join("Steam");
    let mut folders = vec![LibraryFolder::new(&root)];
    if let Ok(more) = stearmh_library::read_library_folders(&root) {
        folders.extend(more.into_iter().filter(|f| f.path != root));
    }
    stearmh_library::scan(&folders)
}

/// Whether the client in a bottle has an account that signs in by itself.
pub fn client_signed_in(steam_dir: &Path) -> bool {
    let Ok(text) = std::fs::read_to_string(steam_dir.join("config/loginusers.vdf")) else {
        return false;
    };
    let Ok(root) = stearmh_vdf::parse_text(&text) else {
        return false;
    };
    root.obj("users").is_some_and(|users| {
        users
            .iter()
            .filter_map(|(_, u)| u.as_object())
            .any(|u| u.str("RememberPassword") == Some("1"))
    })
}

/// Pictures by app id, from Steam's public servers.
pub mod art {
    pub use stearmh_steam::apps::art::{capsule_portrait, header, hero};
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bottle(dir: &Path) -> Bottle {
        Bottle::new(&Paths::new(dir), "Main", "e").unwrap()
    }

    #[test]
    fn finds_games_across_libraries() {
        let dir = tempfile::tempdir().unwrap();
        let b = bottle(dir.path());
        let apps = b.steam_dir().join("steamapps");
        let second = b.drive_c().join("SteamLibrary/steamapps");
        for (folder, id) in [(&apps, 620), (&second, 400)] {
            std::fs::create_dir_all(folder).unwrap();
            std::fs::write(
                folder.join(format!("appmanifest_{id}.acf")),
                format!(
                    "\"AppState\"\n{{\n\"appid\" \"{id}\"\n\"name\" \"G\"\n\"installdir\" \"G\"\n\"StateFlags\" \"4\"\n}}\n"
                ),
            )
            .unwrap();
        }
        std::fs::write(
            apps.join("libraryfolders.vdf"),
            "\"libraryfolders\"\n{\n\"0\" { \"path\" \"C:\\\\Program Files (x86)\\\\Steam\" }\n\"1\" { \"path\" \"C:\\\\SteamLibrary\" }\n}\n",
        )
        .unwrap();
        let games = installed(&b);
        assert_eq!(games.keys().copied().collect::<Vec<_>>(), [400, 620]);
        assert!(
            games[&400]
                .path()
                .ends_with("SteamLibrary/steamapps/common/G")
        );
    }

    #[test]
    fn client_accounts() {
        let dir = tempfile::tempdir().unwrap();
        assert!(!client_signed_in(dir.path()));
        std::fs::create_dir_all(dir.path().join("config")).unwrap();
        let write = |remember: &str| {
            std::fs::write(
                dir.path().join("config/loginusers.vdf"),
                format!("\"users\"\n{{\n\"7656\"\n{{\n\"AccountName\" \"a\"\n\"RememberPassword\" \"{remember}\"\n}}\n}}\n"),
            )
            .unwrap();
        };
        write("0");
        assert!(!client_signed_in(dir.path()));
        write("1");
        assert!(client_signed_in(dir.path()));
    }

    #[test]
    fn guards() {
        assert_eq!(guard_for(&[Confirmation::None]), None);
        assert!(matches!(
            guard_for(&[Confirmation::DeviceConfirmation, Confirmation::DeviceCode]),
            Some(Guard::Code { .. })
        ));
        assert!(matches!(
            guard_for(&[Confirmation::DeviceConfirmation]),
            Some(Guard::Approve { .. })
        ));
    }

    /// The code Steam's phone app shows at a time, from the secret behind it.
    fn guard_code(shared_secret: &str, now: u64) -> String {
        use base64::Engine as _;
        use hmac::{KeyInit as _, Mac as _};
        let secret = base64::engine::general_purpose::STANDARD
            .decode(shared_secret.trim())
            .expect("the shared secret is base64");
        let mut mac = hmac::Hmac::<sha1::Sha1>::new_from_slice(&secret).unwrap();
        mac.update(&(now / 30).to_be_bytes());
        let hash = mac.finalize().into_bytes();
        let at = usize::from(hash[19] & 15);
        let mut n = u32::from_be_bytes(hash[at..at + 4].try_into().unwrap()) & 0x7fff_ffff;
        let letters = b"23456789BCDFGHJKMNPQRTVWXY";
        (0..5)
            .map(|_| {
                let letter = letters[n as usize % letters.len()];
                n /= 26;
                char::from(letter)
            })
            .collect()
    }

    #[test]
    fn guard_codes() {
        // The secret of RFC 6238's examples, with Steam's letters.
        let secret = "MTIzNDU2Nzg5MDEyMzQ1Njc4OTA=";
        assert_eq!(guard_code(secret, 59), "PV9M4");
        assert_eq!(guard_code(secret, 1_111_111_109), "PY4YB");
        assert_eq!(guard_code(secret, 1_111_111_111), "5PP3V");
    }

    /// Signs in with a password and a Steam Guard code, then uses the account
    /// the way the app does. CI logs are public, so this never prints or
    /// compares by value anything about the account.
    #[tokio::test]
    #[ignore = "needs a Steam account in ARAK_TEST_STEAM_*"]
    async fn steam_account_live() {
        let var = |name: &str| {
            std::env::var(format!("ARAK_TEST_STEAM_{name}"))
                .ok()
                .filter(|v| !v.is_empty())
                .unwrap_or_else(|| panic!("set ARAK_TEST_STEAM_{name}"))
        };
        let (account, password, secret) = (var("USERNAME"), var("PASSWORD"), var("SHARED_SECRET"));
        let dir = tempfile::tempdir().unwrap();
        let steam = Steam::new(&Paths::new(dir.path()));

        let (sender, codes) = tokio::sync::mpsc::channel(4);
        let refused = std::sync::atomic::AtomicU32::new(0);
        let show = |step: SignIn| match step {
            SignIn::Guard(Guard::Code { .. }) => {
                sender.try_send(guard_code(&secret, system::now())).unwrap();
            }
            SignIn::WrongCode => {
                let times = refused.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                assert!(times < 2, "Steam refused three codes in a row");
                // Steam takes each code once, so wait for the next.
                let (sender, secret) = (sender.clone(), secret.clone());
                tokio::spawn(async move {
                    tokio::time::sleep(Duration::from_secs(31 - system::now() % 30)).await;
                    let _ = sender.send(guard_code(&secret, system::now())).await;
                });
            }
            SignIn::Guard(Guard::Approve { .. }) => {
                panic!("Steam offers no code for this account, only an approval")
            }
            SignIn::Qr(_) | SignIn::Finishing => {}
        };
        let sign_in = steam.sign_in_password(account.trim(), &password, codes, show);
        let name = tokio::time::timeout(Duration::from_secs(150), sign_in)
            .await
            .expect("Steam did not finish the sign-in in time")
            .unwrap();
        assert!(
            name.eq_ignore_ascii_case(account.trim()),
            "another account came back"
        );
        println!("signed in");

        // A new start has only the saved token.
        steam.session.lock().await.take();
        let games = steam.refresh(&name).await.unwrap();
        assert!(steam.cached() == games, "the library was not kept");
        assert!(games.iter().all(|g| g.app_id > 0 && !g.name.is_empty()));
        println!("came back without the password and read the library");

        let b = bottle(dir.path());
        let app_id = 1007;
        steam
            .install(&name, &b, app_id, &Task::detached())
            .await
            .unwrap();
        let app = installed(&b).remove(&app_id).unwrap();
        assert!(app.is_fully_installed());
        assert!(steam.updates(&name, &[app]).await.unwrap().is_empty());
        println!("downloaded a build");

        steam.sign_out(&name).await;
        assert!(steam.refresh(&name).await.is_err() && steam.cached().is_empty());
    }

    /// Reaches Steam and asks for a QR code; needs no account.
    #[tokio::test]
    #[ignore = "uses the network"]
    async fn steam_live() {
        let client = SteamClient::connect().await.unwrap();
        let auth = AuthSession::with_qr(&client).await.unwrap();
        println!("{:?}", auth.challenge_url);
        assert!(auth.challenge_url.unwrap().starts_with("https://s.team/"));
    }

    /// Downloads a real Windows build that Steam gives to anyone, stops it
    /// half way, resumes, then repairs a damaged file.
    #[tokio::test]
    #[ignore = "uses the network"]
    async fn steam_download_live() {
        let app_id: u32 = std::env::var("ARAK_TEST_APP")
            .ok()
            .and_then(|v| v.parse().ok())
            .unwrap_or(1007);
        let dir = tempfile::tempdir().unwrap();
        let b = bottle(dir.path());
        let steam = Steam::new(&Paths::new(dir.path()));
        let client = SteamClient::connect().await.unwrap();
        client.logon(&LogonCredentials::Anonymous).await.unwrap();

        let task = Task::detached();
        let (result, ()) = tokio::join!(steam.install_with(&client, &b, app_id, &task), async {
            while task.progress().0 < 2_000_000 && task.is_running() {
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
            task.cancel();
        });
        println!("stopped: {result:?} at {:?}", task.progress());
        assert!(result.is_err());
        assert!(!installed(&b)[&app_id].is_fully_installed());

        let started = std::time::Instant::now();
        steam
            .install_with(&client, &b, app_id, &Task::detached())
            .await
            .unwrap();
        let app = installed(&b).remove(&app_id).unwrap();
        println!(
            "{} build {}: {} in {:?}, programs {:?}",
            app.name,
            app.build_id,
            crate::task::human_bytes(app.size_on_disk),
            started.elapsed(),
            steam.programs(app_id)
        );
        assert!(app.is_fully_installed() && app.build_id > 0);

        let mut files = Vec::new();
        let mut folders = vec![app.path()];
        while let Some(folder) = folders.pop() {
            for e in std::fs::read_dir(folder).unwrap().flatten() {
                if e.path().is_dir() {
                    folders.push(e.path());
                } else if e.metadata().unwrap().len() > 1000 {
                    files.push(e.path());
                }
            }
        }
        let program = files
            .iter()
            .find(|f| crate::pe::is_windows_program(f))
            .expect("a Windows build has Windows programs");
        let good = std::fs::read(program).unwrap();
        let mut bad = good.clone();
        bad[500] ^= 0xff;
        std::fs::write(program, bad).unwrap();
        steam
            .install_with(&client, &b, app_id, &Task::detached())
            .await
            .unwrap();
        assert_eq!(std::fs::read(program).unwrap(), good);
    }
}
