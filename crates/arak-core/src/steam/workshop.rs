//! Workshop mods: what the account subscribed to, kept in the folders and the
//! record that Steam's own client uses, so that games find them.

use std::collections::{BTreeMap, HashSet};
use std::path::{Path, PathBuf};
use std::time::Duration;

use anyhow::{Context as _, ensure};
use futures_util::StreamExt as _;
use serde::{Deserialize, Serialize};
use stearmh_library::{InstalledApp, LibraryFolder};
use stearmh_steam::client::SteamClient;
use stearmh_steam::content::{self, CancelToken, Manifest, Progress};
use stearmh_steam::workshop::{Item, depot};
use stearmh_vdf::{KeyValues, Value};

use super::Steam;
use crate::bottle::Bottle;
use crate::paths::{read_json, write_json};
use crate::system;
use crate::task::{Task, human_bytes};

/// Mods are many and small, so most of the wait is for Steam's answers.
const AT_ONCE: usize = 4;

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Mod {
    pub id: u64,
    pub title: String,
    pub size: u64,
    updated: u64,
    /// Which files, or 0 when only Steam's client can get them.
    manifest: u64,
    /// Not taken down.
    available: bool,
    #[serde(skip)]
    pub installed: bool,
}

impl Mod {
    pub fn page(&self) -> String {
        format!(
            "https://steamcommunity.com/sharedfiles/filedetails/?id={}",
            self.id
        )
    }

    /// Whether Arak can download it.
    fn is_ours(&self) -> bool {
        self.available && self.manifest != 0
    }

    fn item(&self) -> Item {
        Item {
            id: self.id,
            title: self.title.clone(),
            size: self.size,
            updated: self.updated,
            manifest: self.manifest,
            available: self.available,
        }
    }
}

impl From<Item> for Mod {
    fn from(i: Item) -> Self {
        let title = match i.title.as_str() {
            "" => i.id.to_string(),
            title => title.to_owned(),
        };
        Self {
            id: i.id,
            title,
            size: i.size,
            updated: i.updated,
            manifest: i.manifest,
            available: i.available,
            installed: false,
        }
    }
}

/// The Workshop page of a game.
pub fn page(app_id: u32) -> String {
    format!("https://steamcommunity.com/app/{app_id}/workshop/")
}

/// The id in a link to a mod, or in plain digits.
pub fn id_in(text: &str) -> Option<u64> {
    let text = text.trim();
    let digits = text.split_once("id=").map_or(text, |(_, rest)| {
        rest.split(|c: char| !c.is_ascii_digit())
            .next()
            .unwrap_or("")
    });
    digits.parse().ok().filter(|id| *id != 0)
}

/// What Steam last said about a game's Workshop.
#[derive(Debug, Default, Serialize, Deserialize)]
#[serde(default)]
struct Kept {
    /// `None` when the game has no Workshop.
    depot: Option<u32>,
    mods: Vec<Mod>,
}

/// What has to change on disk.
pub struct Work {
    client: SteamClient,
    app: InstalledApp,
    depot: u32,
    get: Vec<Mod>,
    remove: Vec<u64>,
}

/// Steam's record of a game's mods.
struct Record {
    path: PathBuf,
    root: KeyValues,
}

const INSTALLED: &str = "WorkshopItemsInstalled";
const DETAILS: &str = "WorkshopItemDetails";

fn text(value: impl ToString) -> Value {
    Value::String(value.to_string())
}

fn object<const N: usize>(entries: [(&str, Value); N]) -> KeyValues {
    let mut out = KeyValues::new();
    for (key, value) in entries {
        out.push(key, value);
    }
    out
}

impl Record {
    fn read(library: &LibraryFolder, app_id: u32) -> Self {
        let path = library
            .steamapps()
            .join(format!("workshop/appworkshop_{app_id}.acf"));
        let root = std::fs::read_to_string(&path)
            .ok()
            .and_then(|text| stearmh_vdf::parse_text(&text).ok())
            .and_then(|kv| kv.obj("AppWorkshop").cloned())
            .unwrap_or_default();
        Self { path, root }
    }

    /// Each mod on disk, and which files it has.
    fn installed(&self) -> BTreeMap<u64, u64> {
        let items = self.root.obj(INSTALLED).into_iter();
        items
            .flat_map(KeyValues::iter)
            .filter_map(|(id, v)| Some((id.parse().ok()?, v.as_object()?.u64("manifest")?)))
            .collect()
    }

    /// The account a mod is there for.
    fn subscriber(&self, id: u64) -> Option<u64> {
        self.root.u64(&format!("{DETAILS}/{id}/subscribedby"))
    }

    /// Takes note of what was downloaded and removed. Everything else stays.
    fn change(&mut self, app_id: u32, account: u32, got: &[(Mod, u64)], gone: &HashSet<u64>) {
        let changed = |id: &str| {
            id.parse()
                .is_ok_and(|id| gone.contains(&id) || got.iter().any(|(m, _)| m.id == id))
        };
        let others = |section: &str| {
            let mut out = KeyValues::new();
            for (id, value) in self.root.obj(section).into_iter().flat_map(KeyValues::iter) {
                if !changed(id) {
                    out.push(id, value.clone());
                }
            }
            out
        };
        let (mut installed, mut details) = (others(INSTALLED), others(DETAILS));
        for (m, size) in got {
            let id = m.id.to_string();
            installed.push(
                id.as_str(),
                Value::Object(object([
                    ("size", text(size)),
                    ("timeupdated", text(m.updated)),
                    ("manifest", text(m.manifest)),
                ])),
            );
            details.push(
                id,
                Value::Object(object([
                    ("manifest", text(m.manifest)),
                    ("timeupdated", text(m.updated)),
                    ("timetouched", text(system::now())),
                    ("subscribedby", text(account)),
                    ("latest_timeupdated", text(m.updated)),
                    ("latest_manifest", text(m.manifest)),
                ])),
            );
        }
        let sizes = installed.iter().filter_map(|(_, v)| v.as_object());
        let total: u64 = sizes.filter_map(|v| v.u64("size")).sum();
        let mut root = object([
            ("appid", text(app_id)),
            ("SizeOnDisk", text(total)),
            ("NeedsUpdate", text(0)),
            ("NeedsDownload", text(0)),
            ("TimeLastUpdated", text(system::now())),
        ]);
        for (key, value) in self.root.iter() {
            if root.get(key).is_none() && ![INSTALLED, DETAILS].contains(&key) {
                root.push(key, value.clone());
            }
        }
        root.push(INSTALLED, Value::Object(installed));
        root.push(DETAILS, Value::Object(details));
        self.root = root;
    }

    fn write(&self) -> anyhow::Result<()> {
        let mut out = KeyValues::new();
        out.push("AppWorkshop", Value::Object(self.root.clone()));
        crate::paths::write_atomic(&self.path, out.to_text().as_bytes(), false)?;
        Ok(())
    }
}

fn folder(library: &LibraryFolder, app_id: u32) -> PathBuf {
    library
        .steamapps()
        .join(format!("workshop/content/{app_id}"))
}

/// What to download and what to delete. Only mods that are there for this
/// account go: someone else may be signed in to the client in the bottle.
fn compare(record: &Record, folder: &Path, mods: &[Mod], account: u32) -> (Vec<Mod>, Vec<u64>) {
    let here = record.installed();
    let there =
        |m: &Mod| here.get(&m.id) == Some(&m.manifest) && folder.join(m.id.to_string()).is_dir();
    let get = mods.iter().filter(|m| m.is_ours() && !there(m));
    let remove = here.keys().copied().filter(|id| {
        !mods.iter().any(|m| m.id == *id) && record.subscriber(*id) == Some(account.into())
    });
    (get.cloned().collect(), remove.collect())
}

/// Deletes files an older version of a mod had.
fn prune(dir: &Path, manifest: &Manifest) {
    let name = |p: &Path| p.to_string_lossy().to_lowercase();
    let wanted: HashSet<String> = manifest.files.iter().map(|f| name(&f.path)).collect();
    let mut folders = vec![dir.to_owned()];
    while let Some(folder) = folders.pop() {
        for entry in std::fs::read_dir(folder).into_iter().flatten().flatten() {
            let path = entry.path();
            if entry.file_type().is_ok_and(|t| t.is_dir()) {
                folders.push(path);
            } else if path
                .strip_prefix(dir)
                .is_ok_and(|p| !wanted.contains(&name(p)))
            {
                let _ = std::fs::remove_file(&path);
            }
        }
    }
}

impl Steam {
    fn workshop_file(&self, app_id: u32) -> PathBuf {
        self.paths
            .home
            .join(format!("steam/{app_id}.workshop.json"))
    }

    /// The mods subscribed to, as last heard. `None` when the game has no
    /// Workshop, as far as Arak knows.
    pub(super) fn mods(&self, app_id: u32, app: Option<&InstalledApp>) -> Option<Vec<Mod>> {
        let mut kept: Kept = read_json(&self.workshop_file(app_id))?;
        kept.depot?;
        let here = app
            .map(|a| Record::read(&a.library, app_id).installed())
            .unwrap_or_default();
        for m in &mut kept.mods {
            m.installed = here.contains_key(&m.id);
        }
        kept.mods.sort_by_cached_key(|m| m.title.to_lowercase());
        Some(kept.mods)
    }

    /// Asks Steam whether a game has a Workshop, and for the subscriptions.
    async fn read_workshop(&self, client: &SteamClient, app_id: u32) -> anyhow::Result<Kept> {
        let known = read_json::<Kept>(&self.workshop_file(app_id)).and_then(|k| k.depot);
        let depot = match known {
            Some(depot) => Some(depot),
            None => {
                let app = client.app_info(&[app_id]).await?.remove(&app_id);
                depot(app_id, &app.context("Steam does not know this game")?)
            }
        };
        let mods = match depot {
            Some(_) => client.subscriptions(app_id).await?,
            None => Vec::new(),
        };
        let kept = Kept {
            depot,
            mods: mods.into_iter().map(Mod::from).collect(),
        };
        write_json(&self.workshop_file(app_id), &kept)?;
        Ok(kept)
    }

    pub async fn look_up_mods(&self, account: &str, app_id: u32) -> anyhow::Result<()> {
        let client = self.client(account).await?;
        self.read_workshop(&client, app_id).await.map(drop)
    }

    /// The best matches in a game's Workshop.
    pub async fn search_mods(
        &self,
        account: &str,
        app_id: u32,
        text: &str,
    ) -> anyhow::Result<Vec<Mod>> {
        let client = self.client(account).await?;
        let found = client.search_workshop(app_id, text, 8).await?;
        Ok(found.into_iter().map(Mod::from).collect())
    }

    /// Subscribes to a mod, or ends that. This counts everywhere the account
    /// is used.
    pub async fn subscribe(
        &self,
        account: &str,
        app_id: u32,
        id: u64,
        on: bool,
    ) -> anyhow::Result<()> {
        let client = self.client(account).await?;
        client.subscribe(app_id, id, on).await?;
        self.read_workshop(&client, app_id).await.map(drop)
    }

    /// Compares the mods on disk with the subscriptions. `None` when nothing
    /// has to change.
    pub async fn plan_mods(
        &self,
        account: &str,
        bottle: &Bottle,
        app_id: u32,
    ) -> anyhow::Result<Option<Work>> {
        let Some(app) = super::installed(bottle).remove(&app_id) else {
            return Ok(None);
        };
        // Do not hold up every start of a game that has no Workshop.
        let known = read_json::<Kept>(&self.workshop_file(app_id));
        if known.is_some_and(|k| k.depot.is_none()) {
            return Ok(None);
        }
        let client = self.client(account).await?;
        let kept = self.read_workshop(&client, app_id).await?;
        let Some(depot) = kept.depot else {
            return Ok(None);
        };
        let account = client.steam_id().account_id();
        let record = Record::read(&app.library, app_id);
        let folder = folder(&app.library, app_id);
        let (get, remove) = compare(&record, &folder, &kept.mods, account);
        Ok((!get.is_empty() || !remove.is_empty()).then_some(Work {
            client,
            app,
            depot,
            get,
            remove,
        }))
    }

    /// Downloads and deletes mods. Steam's client must not be running, since
    /// it keeps the same record.
    pub async fn sync_mods(&self, work: Work, task: &Task) -> anyhow::Result<()> {
        let Work {
            client,
            app,
            depot,
            get,
            remove,
        } = work;
        let app_id = app.app_id;
        let folder = folder(&app.library, app_id);
        let need: u64 = get.iter().map(|m| m.size).sum();
        if let Some(free) = system::free_space(&app.library.path) {
            ensure!(
                free > need,
                "not enough space for the mods: {} needed, {} free",
                human_bytes(need),
                human_bytes(free)
            );
        }
        for id in &remove {
            crate::engine::remove_dir(&folder.join(id.to_string()))?;
        }

        task.set_phase("Downloading mods");
        task.set_total(need);
        let cancel = CancelToken::default();
        let (senders, progress): (Vec<_>, Vec<_>) = get
            .iter()
            .map(|_| tokio::sync::watch::channel(Progress::default()))
            .unzip();
        let mut downloads = futures_util::stream::iter(get.into_iter().zip(senders))
            .map(|(m, sender)| {
                let (client, cancel) = (&client, cancel.clone());
                let dir = folder.join(m.id.to_string());
                async move {
                    let plan = m.item().plan(app_id, depot);
                    let result = content::install(client, &plan, &dir, sender, cancel).await;
                    let size = result.map(|manifests| {
                        for manifest in &manifests {
                            prune(&dir, manifest);
                        }
                        stearmh_library::dir_size(&dir)
                    });
                    (m, size)
                }
            })
            .buffer_unordered(AT_ONCE);
        let mut tick = tokio::time::interval(Duration::from_millis(200));
        let (mut got, mut failed) = (Vec::new(), Vec::new());
        loop {
            tokio::select! {
                next = downloads.next() => match next {
                    Some((m, Ok(size))) => got.push((m, size)),
                    Some((m, Err(e))) => failed.push(format!("{}: {e}", m.title)),
                    None => break,
                },
                _ = tick.tick() => {
                    task.set_done(progress.iter().map(|p| p.borrow().done_bytes).sum());
                }
                () = task.token().cancelled(), if !cancel.is_cancelled() => cancel.cancel(),
            }
        }
        drop(downloads);
        // What did arrive counts, even when the rest did not.
        let mut record = Record::read(&app.library, app_id);
        let account = client.steam_id().account_id();
        record.change(app_id, account, &got, &remove.into_iter().collect());
        record.write()?;
        task.check()?;
        ensure!(
            failed.is_empty(),
            "some mods did not download. {}",
            failed.join(". ")
        );
        Ok(())
    }
}

/// Deletes the mods of a game that is being uninstalled.
pub fn remove_all(app: &InstalledApp) -> anyhow::Result<()> {
    let record = Record::read(&app.library, app.app_id);
    crate::engine::remove_dir(&folder(&app.library, app.app_id))?;
    match std::fs::remove_file(&record.path) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e.into()),
        _ => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn a_mod(id: u64, manifest: u64) -> Mod {
        Mod {
            id,
            manifest,
            title: format!("Mod {id}"),
            updated: 5,
            available: true,
            ..Mod::default()
        }
    }

    #[test]
    fn ids() {
        assert_eq!(id_in(" 836319872 "), Some(836_319_872));
        let link = "https://steamcommunity.com/sharedfiles/filedetails/?id=836319872&searchtext=x";
        assert_eq!(id_in(link), Some(836_319_872));
        assert_eq!(id_in("a mod"), None);
        assert_eq!(id_in("0"), None);
    }

    #[test]
    fn follows_the_subscriptions() {
        let dir = tempfile::tempdir().unwrap();
        let library = LibraryFolder::new(dir.path());
        let folder = folder(&library, 7);
        let mut record = Record::read(&library, 7);
        let (one, two) = (a_mod(1, 10), a_mod(2, 20));
        let mods = [one.clone(), two.clone()];
        let ids = |(get, remove): (Vec<Mod>, Vec<u64>)| {
            (get.iter().map(|m| m.id).collect::<Vec<_>>(), remove)
        };
        assert_eq!(
            ids(compare(&record, &folder, &mods, 9)),
            (vec![1, 2], vec![])
        );

        for id in ["1", "2"] {
            std::fs::create_dir_all(folder.join(id)).unwrap();
        }
        record.change(7, 9, &[(one, 100), (two, 50)], &HashSet::new());
        record.write().unwrap();
        let mut record = Record::read(&library, 7);
        assert_eq!(record.root.u64("SizeOnDisk"), Some(150));
        assert_eq!(ids(compare(&record, &folder, &mods, 9)), (vec![], vec![]));

        // An update, one that was unsubscribed, one nobody can get any more.
        let mut lost = a_mod(3, 30);
        lost.available = false;
        let mods = [a_mod(1, 11), lost];
        assert_eq!(ids(compare(&record, &folder, &mods, 9)), (vec![1], vec![2]));
        // Someone else's mods stay.
        assert_eq!(ids(compare(&record, &folder, &mods, 8)), (vec![1], vec![]));

        record.change(7, 9, &[(a_mod(1, 11), 70)], &HashSet::from([2]));
        assert_eq!(record.installed(), BTreeMap::from([(1, 11)]));
        assert_eq!(record.root.u64("SizeOnDisk"), Some(70));
    }

    #[test]
    fn keeps_what_steam_wrote() {
        let dir = tempfile::tempdir().unwrap();
        let library = LibraryFolder::new(dir.path());
        std::fs::create_dir_all(library.steamapps().join("workshop")).unwrap();
        std::fs::write(
            library.steamapps().join("workshop/appworkshop_7.acf"),
            r#""AppWorkshop"
{
	"appid"		"7"
	"SizeOnDisk"		"3"
	"TimeLastAppRan"		"44"
	"WorkshopItemsInstalled" { "5" { "size" "3" "timeupdated" "1" "manifest" "50" } }
	"WorkshopItemDetails" { "5" { "manifest" "50" "subscribedby" "9" "new" "x" } }
}"#,
        )
        .unwrap();
        let mut record = Record::read(&library, 7);
        record.change(7, 9, &[(a_mod(1, 10), 4)], &HashSet::new());
        record.write().unwrap();
        let record = Record::read(&library, 7);
        assert_eq!(record.installed(), BTreeMap::from([(1, 10), (5, 50)]));
        assert_eq!(record.root.u64("TimeLastAppRan"), Some(44));
        assert_eq!(
            record.root.str("WorkshopItemDetails/5/new"),
            Some("x"),
            "nothing of Steam's gets lost"
        );
    }

    #[test]
    fn drops_old_files() {
        let dir = tempfile::tempdir().unwrap();
        for f in ["Main.lua", "gfx/a.png", "gfx/old.png"] {
            let path = dir.path().join(f);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, "x").unwrap();
        }
        let file = |path: &str| content::ManifestFile {
            path: path.into(),
            ..Default::default()
        };
        let manifest = Manifest {
            files: vec![file("main.lua"), file("gfx/a.png")],
            ..Default::default()
        };
        prune(dir.path(), &manifest);
        assert!(dir.path().join("Main.lua").exists() && dir.path().join("gfx/a.png").exists());
        assert!(!dir.path().join("gfx/old.png").exists());
    }

    /// Downloads mods into a bottle from a Workshop that Steam opens to
    /// anyone, updates one, and removes it again.
    #[tokio::test]
    #[ignore = "uses the network"]
    async fn mods_live() {
        use stearmh_steam::client::LogonCredentials;
        let dir = tempfile::tempdir().unwrap();
        let steam = Steam::new(&crate::paths::Paths::new(dir.path()));
        let client = SteamClient::connect().await.unwrap();
        client.logon(&LogonCredentials::Anonymous).await.unwrap();
        let mut found = client.search_workshop(4000, "", 30).await.unwrap();
        found.retain(|i| i.manifest != 0);
        found.sort_by_key(|i| i.size);
        let mods: Vec<Mod> = found.into_iter().take(3).map(Mod::from).collect();
        let app = InstalledApp {
            app_id: 4000,
            name: "G".into(),
            install_dir: "G".into(),
            library: LibraryFolder::new(dir.path()),
            size_on_disk: 0,
            build_id: 0,
            state_flags: 4,
            last_updated: 0,
            installed_depots: BTreeMap::new(),
            dlc_depots: BTreeMap::new(),
            disabled_dlc: Default::default(),
        };
        let work = |get: Vec<Mod>, remove| Work {
            client: client.clone(),
            app: app.clone(),
            depot: 4000,
            get,
            remove,
        };
        let task = Task::detached();
        steam
            .sync_mods(work(mods.clone(), vec![]), &task)
            .await
            .unwrap();
        let folder = folder(&app.library, 4000);
        let mine = client.steam_id().account_id();
        let left = |record: Record| compare(&record, &folder, &mods, mine);
        assert_eq!(left(Record::read(&app.library, 4000)), (vec![], vec![]));

        // A mod that cannot be had must not take the others with it.
        let old = folder.join(mods[0].id.to_string()).join("old.txt");
        std::fs::write(&old, "x").unwrap();
        let broken = a_mod(1, 1);
        let result = steam
            .sync_mods(work(vec![mods[0].clone(), broken], vec![mods[1].id]), &task)
            .await;
        assert!(result.unwrap_err().to_string().contains("Mod 1"));
        assert!(!old.exists());
        let here = Record::read(&app.library, 4000).installed();
        assert_eq!(here.keys().len(), 2);
        assert!(!folder.join(mods[1].id.to_string()).exists());
        remove_all(&app).unwrap();
        assert!(!folder.exists());
    }
}
