//! Steam: signing in, the library, and installing Windows builds straight
//! from Steam's servers into a bottle.
//!
//! Playing goes through Valve's own Windows client in the bottle, which most
//! games check for. It keeps its own sign-in, separate from Arak's.

pub mod mac;
mod product;
pub mod workshop;

use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use anyhow::{Context as _, bail, ensure};
use serde::{Deserialize, Serialize};
use stearmh_library::{InstalledApp, LibraryFolder, state};
use stearmh_steam::auth::{AuthSession, Confirmation, Tokens};
use stearmh_steam::client::{LogonCredentials, SteamClient};
use stearmh_steam::content::{self, CancelToken, DepotJob, InstallPlan, Phase, Progress};
use stearmh_vdf::KeyValues;

use crate::bottle::Bottle;
use crate::dlc::{Choice, Extras};
use crate::paths::{Paths, read_json, write_json};
use crate::secrets;
use crate::system;
use crate::task::Task;
pub use product::Product;
use product::{Addon, Kept};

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
    /// Packages the account has, and the apps and add-ons in them.
    owned: tokio::sync::Mutex<Option<Licences>>,
}

type Licences = (Vec<u32>, Arc<HashSet<u32>>);

/// Product info of every game in the library, as kept in the cache.
#[derive(Default, Serialize, Deserialize)]
#[serde(default)]
struct Products {
    fetched: u64,
    games: BTreeMap<u32, Product>,
}

/// Steam retests games and studios port them, but not by the hour.
const PRODUCTS_LAST: u64 = 24 * 3600;

fn refresh_name(account: &str) -> String {
    format!("steam:refresh:{account}")
}

impl Steam {
    pub fn new(paths: &Paths) -> Self {
        Self {
            paths: paths.clone(),
            session: tokio::sync::Mutex::default(),
            files: Mutex::default(),
            owned: tokio::sync::Mutex::default(),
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
        *self.owned.lock().await = None;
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
        let ids: Vec<u32> = games.iter().map(|g| g.app_id).collect();
        if let Err(e) = self.refresh_products(&client, &ids).await {
            tracing::warn!("product info not refreshed: {e:#}");
        }
        Ok(games)
    }

    fn products_file(&self) -> PathBuf {
        self.paths.home.join("steam-products.json")
    }

    /// What Steam says about each game in the library, as last fetched.
    pub fn products(&self) -> BTreeMap<u32, Product> {
        read_json::<Products>(&self.products_file())
            .unwrap_or_default()
            .games
    }

    async fn refresh_products(&self, client: &SteamClient, ids: &[u32]) -> anyhow::Result<()> {
        let mut kept: Products = read_json(&self.products_file()).unwrap_or_default();
        let fresh = system::now().saturating_sub(kept.fetched) < PRODUCTS_LAST;
        let wanted: Vec<u32> = ids
            .iter()
            .copied()
            .filter(|id| !fresh || !kept.games.contains_key(id))
            .collect();
        if wanted.is_empty() {
            return Ok(());
        }
        for part in wanted.chunks(100) {
            let mut info = client.app_info(part).await?;
            for id in part {
                // Kept even when Steam says nothing, so as not to ask each time.
                let product = info.remove(id).map(|app| Product::read(&app));
                kept.games.insert(*id, product.unwrap_or_default());
            }
        }
        if !fresh {
            kept.fetched = system::now();
        }
        write_json(&self.products_file(), &kept)
    }

    /// Everything the account owns, add-ons included. `None` when Steam does
    /// not say, as for an anonymous session.
    async fn owned(&self, client: &SteamClient) -> Option<Arc<HashSet<u32>>> {
        let mut kept = self.owned.lock().await;
        let licences = match client.licenses().await {
            Ok(licences) => licences,
            Err(e) => {
                tracing::warn!("Steam sent no licences: {e}");
                return None;
            }
        };
        let packages: Vec<u32> = licences.iter().map(|l| l.package_id).collect();
        // A purchase makes Steam send a new list.
        if let Some((_, owned)) = kept.as_ref().filter(|(p, _)| *p == packages) {
            return Some(owned.clone());
        }
        match client.apps_in(&licences).await {
            Ok(owned) => {
                let owned = Arc::new(owned);
                *kept = Some((packages, owned.clone()));
                Some(owned)
            }
            Err(e) => {
                tracing::warn!("could not read the licences: {e}");
                None
            }
        }
    }

    /// Product info of a game's add-ons, or of those in `only`.
    async fn addon_infos(
        client: &SteamClient,
        apps: &[&KeyValues],
        only: Option<&HashSet<u32>>,
    ) -> anyhow::Result<BTreeMap<u32, KeyValues>> {
        let mut ids: Vec<u32> = apps.iter().flat_map(|a| content::listed_dlc(a)).collect();
        ids.retain(|id| only.is_none_or(|o| o.contains(id)));
        let mut out = BTreeMap::new();
        for part in ids.chunks(100) {
            out.extend(client.app_info(part).await?);
        }
        Ok(out)
    }

    fn addons_file(&self, app_id: u32) -> PathBuf {
        self.paths.home.join(format!("steam/{app_id}.dlc.json"))
    }

    fn kept_file(&self, app_id: u32) -> PathBuf {
        self.paths.home.join(format!("steam/{app_id}.files.json"))
    }

    /// Asks Steam which add-ons a game has and which the account owns.
    pub async fn look_up_dlc(&self, account: &str, app_id: u32) -> anyhow::Result<()> {
        let client = self.client(account).await?;
        let owned = self.owned(&client).await;
        self.look_up_dlc_with(&client, app_id, owned.as_deref())
            .await
    }

    async fn look_up_dlc_with(
        &self,
        client: &SteamClient,
        app_id: u32,
        owned: Option<&HashSet<u32>>,
    ) -> anyhow::Result<()> {
        let app = client
            .app_info(&[app_id])
            .await?
            .remove(&app_id)
            .context("Steam does not know this game")?;
        let infos = Self::addon_infos(client, &[&app], None).await?;
        // A game with no Windows version has no add-ons to install.
        let addons = product::whole_plan(app_id, &app, &infos)
            .map(|plan| product::addons(&app, &infos, &plan, owned))
            .unwrap_or_default();
        write_json(&self.addons_file(app_id), &addons)
    }

    /// A game's add-ons and Mac version, from the last look-up.
    pub fn extras(&self, app_id: u32, title: &str, bottle: Option<&Bottle>) -> Extras {
        let addons: Vec<Addon> = read_json(&self.addons_file(app_id)).unwrap_or_default();
        let product = self.products().remove(&app_id).unwrap_or_default();
        let app = bottle.and_then(|b| installed(b).remove(&app_id));
        let kept = read_json(&self.kept_file(app_id)).unwrap_or_default();
        Extras {
            mods: self.mods(app_id, app.as_ref()),
            ..product::extras(title, product, &addons, app.as_ref(), &kept)
        }
    }

    /// Forgets what only mattered while the game was installed.
    pub fn forget(&self, app_id: u32) {
        let _ = std::fs::remove_file(self.kept_file(app_id));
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

    /// Which of these installs have a newer public build, or lack an add-on
    /// bought since.
    pub async fn updates(
        &self,
        account: &str,
        installed: &[InstalledApp],
    ) -> anyhow::Result<Vec<u32>> {
        if installed.is_empty() {
            return Ok(Vec::new());
        }
        let client = self.client(account).await?;
        let owned = self.owned(&client).await;
        let mut out = Vec::new();
        for part in installed.chunks(50) {
            let ids: Vec<u32> = part.iter().map(|a| a.app_id).collect();
            let info = client.app_info(&ids).await?;
            let apps: Vec<&KeyValues> = info.values().collect();
            let here = part.iter().flat_map(|a| a.dlc_depots.values());
            let only = owned.iter().flat_map(|o| o.iter()).chain(here);
            let only: HashSet<u32> = only.copied().collect();
            let addons = Self::addon_infos(&client, &apps, Some(&only)).await?;
            for a in part {
                let Some(app) = info.get(&a.app_id) else {
                    continue;
                };
                let kept: Kept = read_json(&self.kept_file(a.app_id)).unwrap_or_default();
                if product::whole_plan(a.app_id, app, &addons)
                    .is_ok_and(|plan| product::is_behind(a, &plan, &kept, owned.as_deref()))
                {
                    out.push(a.app_id);
                }
            }
        }
        Ok(out)
    }

    /// Installs, updates or repairs the Windows build of a game. Writes the
    /// same records Steam does, so the client in the bottle knows about it.
    /// Brings the add-ons the account owns, except as `choice` has it.
    pub async fn install(
        &self,
        account: &str,
        bottle: &Bottle,
        app_id: u32,
        choice: &Choice,
        task: &Task,
    ) -> anyhow::Result<()> {
        task.set_phase("Asking Steam for the build");
        let client = self.client(account).await?;
        let owned = self.owned(&client).await;
        self.install_with(&client, bottle, app_id, owned.as_deref(), choice, task)
            .await
    }

    async fn install_with(
        &self,
        client: &SteamClient,
        bottle: &Bottle,
        app_id: u32,
        owned: Option<&HashSet<u32>>,
        choice: &Choice,
        task: &Task,
    ) -> anyhow::Result<()> {
        let app = client
            .app_info(&[app_id])
            .await?
            .remove(&app_id)
            .context("Steam does not know this game")?;
        let before = installed(bottle).remove(&app_id);
        let only = owned.map(|o| {
            let here = before.iter().flat_map(|a| a.dlc_depots.values());
            o.iter().chain(here).copied().collect()
        });
        let addons = Self::addon_infos(client, &[&app], only.as_ref()).await?;
        let mut plan = product::whole_plan(app_id, &app, &addons)
            .context("Steam has no Windows build of this")?;
        let mut kept: Kept = read_json(&self.kept_file(app_id)).unwrap_or_default();
        let mut disabled = before
            .as_ref()
            .map(|a| a.disabled_dlc.clone())
            .unwrap_or_default();
        product::choose(choice, &plan, &mut disabled, &mut kept.asked);
        let (depots, left_out): (Vec<_>, Vec<_>) = plan
            .depots
            .drain(..)
            .partition(|d| product::wanted(d, &disabled, &kept.asked, owned, before.as_ref()));
        plan.depots = depots;
        ensure!(
            !plan.depots.is_empty(),
            "Steam has no Windows build of this for your account"
        );
        self.learn_files(client, &plan, left_out, before.as_ref(), &mut kept, task)
            .await?;
        write_json(&self.kept_file(app_id), &kept)?;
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
            dlc_depots: BTreeMap::new(),
            disabled_dlc: BTreeSet::new(),
        });
        record.disabled_dlc = disabled;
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
        record.dlc_depots = plan
            .depots
            .iter()
            .filter(|d| record.installed_depots.contains_key(&d.depot_id))
            .filter_map(|d| Some((d.depot_id, d.dlc?)))
            .collect();
        let files = product::file_lists(&manifests);
        let old = std::mem::replace(&mut kept.files, files);
        kept.refused = plan
            .depots
            .iter()
            .map(|d| d.depot_id)
            .filter(|id| !record.installed_depots.contains_key(id))
            .collect();
        record.build_id = plan.build_id;
        record.state_flags = state::FULLY_INSTALLED;
        record.last_updated = system::now();
        record.size_on_disk = {
            let (dest, new) = (record.path(), kept.files.clone());
            tokio::task::spawn_blocking(move || {
                product::remove_obsolete(&dest, &old, &new);
                stearmh_library::dir_size(&dest)
            })
            .await?
        };
        write_json(&self.kept_file(app_id), &kept)?;
        self.write_record(&record)?;
        let programs: Vec<String> = plan
            .launch
            .iter()
            .filter(|l| l.os.as_deref().is_none_or(|os| os.contains("windows")))
            .map(|l| l.executable.replace('\\', "/"))
            .collect();
        write_json(&self.programs_file(app_id), &programs)
    }

    /// Finds out which files belong to add-ons that are about to go, when
    /// Steam's own client put them there and Arak has no list.
    async fn learn_files(
        &self,
        client: &SteamClient,
        plan: &InstallPlan,
        left_out: Vec<DepotJob>,
        before: Option<&InstalledApp>,
        kept: &mut Kept,
        task: &Task,
    ) -> anyhow::Result<()> {
        let Some(before) = before else {
            // Left from an install that is gone.
            kept.files.clear();
            return Ok(());
        };
        let mut going = plan.clone();
        going.depots = left_out;
        going.depots.retain_mut(|d| {
            let Some(have) = before.installed_depots.get(&d.depot_id) else {
                return false;
            };
            d.manifest_id = *have;
            kept.files.get(&d.depot_id).is_none_or(|(m, _)| m != have)
        });
        if going.depots.is_empty() {
            return Ok(());
        }
        match content::list_files(client, &going).await {
            Ok(found) => kept.files.extend(product::file_lists(&found)),
            // The game works all the same: its own files replace these.
            Err(e) => task.log(format!("Some files of the add-on may stay behind: {e}")),
        }
        Ok(())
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
        // Public logs must not tell how much the account owns.
        let complete = steam.products().len() == games.len();
        assert!(complete, "product info is missing for some games");
        println!("came back without the password and read the library");

        // Add-ons go by the same list of what is owned as games do.
        let client = steam.client(&name).await.unwrap();
        let owned = steam.owned(&client).await.expect("no list of licences");
        let known = games.iter().filter(|g| owned.contains(&g.app_id)).count();
        assert!(known > 0, "the licences name none of the games");
        steam.look_up_dlc(&name, 250_900).await.unwrap();
        assert!(steam.extras(250_900, "", None).dlc.len() >= 4);
        println!("knows which add-ons it owns");

        let b = bottle(dir.path());
        let app_id = 1007;
        steam
            .install(&name, &b, app_id, &Choice::new(), &Task::detached())
            .await
            .unwrap();
        let app = installed(&b).remove(&app_id).unwrap();
        assert!(app.is_fully_installed());
        assert!(steam.updates(&name, &[app]).await.unwrap().is_empty());
        println!("downloaded a build");

        // Subscribes to a mod it does not have and undoes all of that again.
        let workshop = 250_900;
        let before = client.subscriptions(workshop).await.unwrap();
        let found = client.search_workshop(workshop, "", 20).await.unwrap();
        let new = |i: &&stearmh_steam::workshop::Item| before.iter().all(|b| b.id != i.id);
        let item = found.iter().find(new).expect("the Workshop is empty").id;
        let subscribed = steam.subscribe(&name, workshop, item, true).await;
        let after = client.subscriptions(workshop).await;
        let added: Vec<u64> = after.iter().flatten().filter(new).map(|i| i.id).collect();
        for id in added.iter().copied().chain([item]) {
            let _ = steam.subscribe(&name, workshop, id, false).await;
        }
        subscribed.expect("Steam did not take the subscription");
        assert!(added.contains(&item), "the subscription is not in the list");
        let left = client.subscriptions(workshop).await.unwrap();
        assert!(!left.iter().any(|i| i.id == item), "it did not go again");
        println!("subscribed to a mod and left it again");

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

    /// Reads what Steam says about games whose add-ons differ from the game.
    #[tokio::test]
    #[ignore = "uses the network"]
    async fn steam_dlc_live() {
        let dir = tempfile::tempdir().unwrap();
        let steam = Steam::new(&Paths::new(dir.path()));
        let client = SteamClient::connect().await.unwrap();
        client.logon(&LogonCredentials::Anonymous).await.unwrap();
        steam
            .refresh_products(&client, &[250_900, 1_091_500, 620])
            .await
            .unwrap();
        println!("{:?}", steam.products());
        // Repentance and Repentance+ have no Mac version, though the game does.
        let owned = HashSet::from([401_920, 1_426_300, 3_353_470]);
        steam
            .look_up_dlc_with(&client, 250_900, Some(&owned))
            .await
            .unwrap();
        let isaac = steam.extras(250_900, "The Binding of Isaac: Rebirth", None);
        println!("{isaac:#?}\n{:?}", isaac.mac_note());
        assert_eq!(isaac.missing_on_mac(), ["Repentance", "Repentance+"]);
        assert!(
            isaac
                .dlc
                .iter()
                .filter(|d| d.owned)
                .all(|d| d.size > 0 && d.wanted)
        );
        // Phantom Liberty's files are listed under its own id only.
        let owned = HashSet::from([2_138_330]);
        steam
            .look_up_dlc_with(&client, 1_091_500, Some(&owned))
            .await
            .unwrap();
        let cyberpunk = steam.extras(1_091_500, "Cyberpunk 2077", None);
        println!("{cyberpunk:#?}");
        let liberty = cyberpunk.dlc.iter().find(|d| d.owned).unwrap();
        assert!(liberty.title == "Phantom Liberty" && liberty.size > 10_000_000_000);
        let redmod = cyberpunk.dlc.iter().find(|d| d.id == "2060310").unwrap();
        assert!(!redmod.wanted, "Steam leaves it out until asked");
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
        let all = Choice::new();
        let (result, ()) = tokio::join!(
            steam.install_with(&client, &b, app_id, None, &all, &task),
            async {
                while task.progress().0 < 2_000_000 && task.is_running() {
                    tokio::time::sleep(Duration::from_millis(5)).await;
                }
                task.cancel();
            }
        );
        println!("stopped: {result:?} at {:?}", task.progress());
        assert!(result.is_err());
        assert!(!installed(&b)[&app_id].is_fully_installed());

        let started = std::time::Instant::now();
        steam
            .install_with(&client, &b, app_id, None, &Choice::new(), &Task::detached())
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
            .install_with(&client, &b, app_id, None, &Choice::new(), &Task::detached())
            .await
            .unwrap();
        assert_eq!(std::fs::read(program).unwrap(), good);
    }
}
