//! Local game libraries: discovery, install records, launching and uninstalling.
//!
//! STEArMh stores games in the same on-disk layout as Steam
//! (`steamapps/common/<installdir>` plus `steamapps/appmanifest_<appid>.acf`),
//! so libraries can be shared with an existing Steam installation in both directions.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::process::{Child, Command};

use serde::{Deserialize, Serialize};
use stearmh_vdf::{KeyValues, Value};

/// Errors from library operations.
#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),
    #[error("could not parse {path}: {source}")]
    Vdf {
        path: PathBuf,
        source: stearmh_vdf::Error,
    },
    #[error("{0}")]
    Invalid(String),
}

/// `StateFlags` bits used in app manifests.
pub mod state {
    pub const INVALID: u32 = 0;
    pub const UNINSTALLED: u32 = 1;
    pub const UPDATE_REQUIRED: u32 = 2;
    pub const FULLY_INSTALLED: u32 = 4;
    pub const UPDATE_QUEUED: u32 = 256;
    pub const UPDATE_RUNNING: u32 = 1024;
    pub const UPDATE_PAUSED: u32 = 2048;
}

/// A folder holding a `steamapps` directory.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct LibraryFolder {
    pub path: PathBuf,
}

impl LibraryFolder {
    pub fn new(path: impl Into<PathBuf>) -> Self {
        Self { path: path.into() }
    }
    pub fn steamapps(&self) -> PathBuf {
        self.path.join("steamapps")
    }
    pub fn common(&self) -> PathBuf {
        self.steamapps().join("common")
    }
    pub fn manifest_path(&self, app_id: u32) -> PathBuf {
        self.steamapps().join(format!("appmanifest_{app_id}.acf"))
    }
}

/// An installed app, read from an app manifest.
#[derive(Debug, Clone, PartialEq)]
pub struct InstalledApp {
    pub app_id: u32,
    pub name: String,
    pub install_dir: String,
    pub library: LibraryFolder,
    pub size_on_disk: u64,
    pub build_id: u64,
    pub state_flags: u32,
    pub last_updated: u64,
    /// depot id -> manifest id
    pub installed_depots: BTreeMap<u32, u64>,
    /// depot id -> the DLC it belongs to
    pub dlc_depots: BTreeMap<u32, u32>,
    /// DLC the account owns and does not want here.
    pub disabled_dlc: BTreeSet<u32>,
}

impl InstalledApp {
    pub fn path(&self) -> PathBuf {
        self.library.common().join(&self.install_dir)
    }
    pub fn is_fully_installed(&self) -> bool {
        self.state_flags & state::FULLY_INSTALLED != 0
    }
    pub fn needs_update(&self) -> bool {
        self.state_flags & state::UPDATE_REQUIRED != 0
    }

    /// Serializes to Steam's `appmanifest_<id>.acf` format.
    pub fn to_manifest(&self) -> String {
        let mut depots = KeyValues::new();
        for (depot, manifest) in &self.installed_depots {
            let mut d = KeyValues::new();
            d.push("manifest", Value::String(manifest.to_string()));
            if let Some(dlc) = self.dlc_depots.get(depot) {
                d.push("dlcappid", Value::String(dlc.to_string()));
            }
            depots.push(depot.to_string(), Value::Object(d));
        }
        let mut app = KeyValues::new();
        let s = |v: &dyn ToString| Value::String(v.to_string());
        app.push("appid", s(&self.app_id));
        app.push("universe", s(&1));
        app.push("name", Value::String(self.name.clone()));
        app.push("StateFlags", s(&self.state_flags));
        app.push("installdir", Value::String(self.install_dir.clone()));
        app.push("LastUpdated", s(&self.last_updated));
        app.push("SizeOnDisk", s(&self.size_on_disk));
        app.push("buildid", s(&self.build_id));
        app.push("InstalledDepots", Value::Object(depots));
        if !self.disabled_dlc.is_empty() {
            let ids: Vec<String> = self.disabled_dlc.iter().map(u32::to_string).collect();
            // What is wanted, and what is on disk.
            for section in ["UserConfig", "MountedConfig"] {
                let mut config = KeyValues::new();
                config.push("DisabledDLC", Value::String(ids.join(",")));
                app.push(section, Value::Object(config));
            }
        }
        let mut root = KeyValues::new();
        root.push("AppState", Value::Object(app));
        root.to_text()
    }

    fn from_manifest(kv: &KeyValues, library: &LibraryFolder) -> Option<Self> {
        let app = kv.obj("AppState")?;
        let installed_depots = app
            .obj("InstalledDepots")
            .map(|d| {
                d.iter()
                    .filter_map(|(k, v)| Some((k.parse().ok()?, v.as_object()?.u64("manifest")?)))
                    .collect()
            })
            .unwrap_or_default();
        let dlc_depots = app
            .obj("InstalledDepots")
            .into_iter()
            .flat_map(KeyValues::iter)
            .filter_map(|(k, v)| Some((k.parse().ok()?, v.as_object()?.u64("dlcappid")? as u32)))
            .collect();
        let disabled_dlc = app
            .str("UserConfig/DisabledDLC")
            .unwrap_or_default()
            .split(',')
            .filter_map(|id| id.trim().parse().ok())
            .collect();
        Some(Self {
            app_id: app.u64("appid")? as u32,
            name: app.str("name").unwrap_or_default().to_owned(),
            install_dir: app.str("installdir")?.to_owned(),
            library: library.clone(),
            size_on_disk: app.u64("SizeOnDisk").unwrap_or_default(),
            build_id: app.u64("buildid").unwrap_or_default(),
            state_flags: app.u64("StateFlags").unwrap_or_default() as u32,
            last_updated: app.u64("LastUpdated").unwrap_or_default(),
            installed_depots,
            dlc_depots,
            disabled_dlc,
        })
    }
}

/// Puts what Steam keeps in `old` and Arak does not know into `new`, such as
/// the language chosen in its client.
fn keep_unknown(new: &KeyValues, old: &KeyValues) -> KeyValues {
    let mut out = KeyValues::new();
    for (key, value) in new.iter() {
        let value = match (value, old.obj(key)) {
            (Value::Object(new), Some(old)) if key != "InstalledDepots" => {
                Value::Object(keep_unknown(new, old))
            }
            _ => value.clone(),
        };
        out.push(key, value);
    }
    for (key, value) in old.iter().filter(|(key, _)| new.get(key).is_none()) {
        // Left out of `new` because nothing is disabled any more.
        let value = match value {
            Value::Object(o) if key.ends_with("Config") => {
                let mut kept = KeyValues::new();
                for (k, v) in o.iter() {
                    if !k.eq_ignore_ascii_case("DisabledDLC") {
                        kept.push(k, v.clone());
                    }
                }
                Value::Object(kept)
            }
            _ => value.clone(),
        };
        out.push(key, value);
    }
    out
}

/// Per-user directories used by STEArMh.
#[derive(Debug, Clone)]
pub struct Dirs {
    pub config: PathBuf,
    pub data: PathBuf,
    pub cache: PathBuf,
}

impl Dirs {
    pub fn new() -> Option<Self> {
        let p = directories::ProjectDirs::from("io.github", "rmhstudios", "STEArMh")?;
        Some(Self {
            config: p.config_dir().to_owned(),
            data: p.data_dir().to_owned(),
            cache: p.cache_dir().to_owned(),
        })
    }

    /// The default library STEArMh installs into.
    pub fn default_library(&self) -> LibraryFolder {
        LibraryFolder::new(self.data.join("library"))
    }
}

/// Locations where an existing Steam installation is usually found.
pub fn steam_install_candidates() -> Vec<PathBuf> {
    let mut out = Vec::new();
    let home = directories::BaseDirs::new().map(|b| b.home_dir().to_owned());
    if cfg!(target_os = "windows") {
        for var in ["ProgramFiles(x86)", "ProgramFiles"] {
            if let Ok(pf) = std::env::var(var) {
                out.push(PathBuf::from(pf).join("Steam"));
            }
        }
    } else if cfg!(target_os = "macos") {
        if let Some(h) = &home {
            out.push(h.join("Library/Application Support/Steam"));
        }
    } else if let Some(h) = &home {
        out.push(h.join(".local/share/Steam"));
        out.push(h.join(".steam/steam"));
        out.push(h.join(".var/app/com.valvesoftware.Steam/.local/share/Steam"));
        out.push(h.join("snap/steam/common/.local/share/Steam"));
    }
    out
}

/// Reads `steamapps/libraryfolders.vdf` from a Steam install.
pub fn read_library_folders(steam_root: &Path) -> Result<Vec<LibraryFolder>, Error> {
    let path = steam_root.join("steamapps").join("libraryfolders.vdf");
    let text = std::fs::read_to_string(&path)?;
    let kv = stearmh_vdf::parse_text(&text).map_err(|source| Error::Vdf {
        path: path.clone(),
        source,
    })?;
    let root = kv
        .obj("libraryfolders")
        .or_else(|| kv.obj("LibraryFolders"))
        .cloned()
        .unwrap_or_default();
    let mut out = Vec::new();
    for (key, value) in root.iter() {
        if key.parse::<u32>().is_err() {
            continue;
        }
        let p = match value {
            Value::Object(o) => o.str("path").map(PathBuf::from),
            Value::String(s) => Some(PathBuf::from(s)),
            _ => None,
        };
        if let Some(p) = p {
            out.push(LibraryFolder::new(p));
        }
    }
    Ok(out)
}

/// Every library folder STEArMh should look at: its own plus any Steam libraries found.
pub fn discover_libraries(dirs: &Dirs, extra: &[PathBuf]) -> Vec<LibraryFolder> {
    let mut libs = vec![dirs.default_library()];
    libs.extend(extra.iter().cloned().map(LibraryFolder::new));
    for root in steam_install_candidates() {
        if root.join("steamapps").is_dir() {
            libs.push(LibraryFolder::new(&root));
            if let Ok(more) = read_library_folders(&root) {
                libs.extend(more);
            }
        }
    }
    // De-duplicate by canonical path.
    let mut seen = std::collections::HashSet::new();
    libs.retain(|l| seen.insert(std::fs::canonicalize(&l.path).unwrap_or_else(|_| l.path.clone())));
    libs
}

/// Scans libraries for installed apps. The first library that has an app wins.
pub fn scan(libraries: &[LibraryFolder]) -> BTreeMap<u32, InstalledApp> {
    let mut apps = BTreeMap::new();
    for lib in libraries {
        let Ok(entries) = std::fs::read_dir(lib.steamapps()) else {
            continue;
        };
        for entry in entries.flatten() {
            let name = entry.file_name();
            let name = name.to_string_lossy();
            if !(name.starts_with("appmanifest_") && name.ends_with(".acf")) {
                continue;
            }
            let Ok(text) = std::fs::read_to_string(entry.path()) else {
                continue;
            };
            let Ok(kv) = stearmh_vdf::parse_text(&text) else {
                tracing::warn!(path = %entry.path().display(), "unreadable app manifest");
                continue;
            };
            if let Some(app) = InstalledApp::from_manifest(&kv, lib) {
                apps.entry(app.app_id).or_insert(app);
            }
        }
    }
    apps
}

/// Writes (atomically) the app manifest for an installed app.
pub fn write_manifest(app: &InstalledApp) -> Result<(), Error> {
    let dir = app.library.steamapps();
    std::fs::create_dir_all(&dir)?;
    let path = app.library.manifest_path(app.app_id);
    let tmp = path.with_extension("acf.tmp");
    let mut text = app.to_manifest();
    let old = std::fs::read_to_string(&path)
        .ok()
        .and_then(|old| stearmh_vdf::parse_text(&old).ok());
    if let (Ok(new), Some(old)) = (stearmh_vdf::parse_text(&text), old) {
        text = keep_unknown(&new, &old).to_text();
    }
    std::fs::write(&tmp, text)?;
    std::fs::rename(tmp, path)?;
    Ok(())
}

/// Sums file sizes under `path` (not following symlinks).
pub fn dir_size(path: &Path) -> u64 {
    let mut total = 0;
    let mut stack = vec![path.to_owned()];
    while let Some(p) = stack.pop() {
        let Ok(entries) = std::fs::read_dir(&p) else {
            continue;
        };
        for e in entries.flatten() {
            let Ok(ft) = e.file_type() else { continue };
            if ft.is_dir() {
                stack.push(e.path());
            } else if ft.is_file() {
                total += e.metadata().map(|m| m.len()).unwrap_or(0);
            }
        }
    }
    total
}

/// Removes an installed app's files and manifest.
///
/// Refuses to delete anything that is not a direct child of the library's
/// `steamapps/common` directory, so a corrupted manifest can never cause a
/// recursive delete elsewhere on disk.
pub fn uninstall(app: &InstalledApp) -> Result<(), Error> {
    let common =
        std::fs::canonicalize(app.library.common()).unwrap_or_else(|_| app.library.common());
    let target = app.path();
    if app.install_dir.is_empty()
        || app.install_dir.contains(['/', '\\'])
        || app.install_dir == ".."
        || app.install_dir == "."
    {
        return Err(Error::Invalid(format!(
            "refusing to uninstall suspicious directory {:?}",
            app.install_dir
        )));
    }
    if target.exists() {
        let canonical = std::fs::canonicalize(&target)?;
        if canonical.parent() != Some(common.as_path()) {
            return Err(Error::Invalid(
                "install directory is outside the library".into(),
            ));
        }
        std::fs::remove_dir_all(&canonical)?;
    }
    let manifest = app.library.manifest_path(app.app_id);
    if manifest.exists() {
        std::fs::remove_file(manifest)?;
    }
    Ok(())
}

/// A resolved way to start a game.
#[derive(Debug, Clone, PartialEq)]
pub struct LaunchSpec {
    pub program: PathBuf,
    pub args: Vec<String>,
    pub working_dir: PathBuf,
}

/// Splits a Steam launch argument string, honouring double quotes.
pub fn split_args(s: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut quoted = false;
    let mut has = false;
    for c in s.chars() {
        match c {
            '"' => {
                quoted = !quoted;
                has = true;
            }
            c if c.is_whitespace() && !quoted => {
                if has {
                    out.push(std::mem::take(&mut cur));
                    has = false;
                }
            }
            c => {
                cur.push(c);
                has = true;
            }
        }
    }
    if has {
        out.push(cur);
    }
    out
}

/// Builds a launch spec for an executable path relative to the install dir.
///
/// The executable must resolve inside the install directory.
pub fn launch_spec(
    install_path: &Path,
    executable: &str,
    arguments: &str,
    working_dir: &str,
    user_args: &str,
) -> Result<LaunchSpec, Error> {
    let rel = executable.replace('\\', "/");
    if rel.starts_with('/') || rel.split('/').any(|p| p == "..") {
        return Err(Error::Invalid(
            "launch executable escapes the install directory".into(),
        ));
    }
    let program = install_path.join(&rel);
    let wd_rel = working_dir.replace('\\', "/");
    let working_dir =
        if wd_rel.is_empty() || wd_rel.split('/').any(|p| p == "..") || wd_rel.starts_with('/') {
            program.parent().unwrap_or(install_path).to_owned()
        } else {
            install_path.join(wd_rel)
        };
    let mut args = split_args(arguments);
    args.extend(split_args(user_args));
    Ok(LaunchSpec {
        program,
        args,
        working_dir,
    })
}

/// Starts a game. `app_id` is exported as `SteamAppId`/`SteamGameId` like Steam does.
///
/// Games built on Steamworks call `SteamAPI_RestartAppIfNecessary`, which
/// starts the official Steam client and relaunches the game through it unless
/// a `steam_appid.txt` file sits next to the game. That file is Valve's
/// documented way to run a game outside the Steam client, so it is written
/// (when missing) before every launch.
pub fn launch(spec: &LaunchSpec, app_id: u32) -> Result<Child, Error> {
    if !spec.program.is_file() {
        return Err(Error::Invalid(format!(
            "executable not found: {}",
            spec.program.display()
        )));
    }
    write_steam_appid(spec, app_id);
    let mut cmd = Command::new(&spec.program);
    cmd.args(&spec.args)
        .current_dir(&spec.working_dir)
        .env("SteamAppId", app_id.to_string())
        .env("SteamGameId", app_id.to_string())
        .env("SteamOverlayGameId", app_id.to_string());
    Ok(cmd.spawn()?)
}

/// Writes `steam_appid.txt` into the game's working directory and next to its
/// executable, where the Steamworks library looks for it. Existing files are
/// left alone; failures are logged, since the game may still start.
fn write_steam_appid(spec: &LaunchSpec, app_id: u32) {
    let mut dirs = vec![spec.working_dir.clone()];
    if let Some(parent) = spec.program.parent()
        && parent != spec.working_dir
    {
        dirs.push(parent.to_owned());
    }
    for dir in dirs {
        let path = dir.join("steam_appid.txt");
        if path.exists() {
            continue;
        }
        if let Err(e) = std::fs::write(&path, format!("{app_id}\n")) {
            tracing::warn!("could not write {}: {e}", path.display());
        }
    }
}

/// User-tunable settings persisted as JSON in the config directory.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub extra_libraries: Vec<PathBuf>,
    pub store_country: String,
    pub store_language: String,
    pub remember_account: bool,
    pub last_account: Option<String>,
    pub start_minimized: bool,
    pub ui_scale: f32,
    /// The interface skin: "steam", "rmh" or "aero".
    pub skin: String,
    pub show_offline_friends: bool,
    pub download_parallelism: usize,
    pub launch_options: BTreeMap<u32, String>,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            extra_libraries: Vec::new(),
            store_country: "US".into(),
            store_language: "english".into(),
            remember_account: true,
            last_account: None,
            start_minimized: false,
            ui_scale: 1.0,
            skin: "steam".into(),
            show_offline_friends: true,
            download_parallelism: 16,
            launch_options: BTreeMap::new(),
        }
    }
}

impl Settings {
    fn path(dirs: &Dirs) -> PathBuf {
        dirs.config.join("settings.json")
    }

    pub fn load(dirs: &Dirs) -> Self {
        std::fs::read(Self::path(dirs))
            .ok()
            .and_then(|b| serde_json::from_slice(&b).ok())
            .unwrap_or_default()
    }

    pub fn save(&self, dirs: &Dirs) -> Result<(), Error> {
        std::fs::create_dir_all(&dirs.config)?;
        let tmp = Self::path(dirs).with_extension("json.tmp");
        std::fs::write(
            &tmp,
            serde_json::to_vec_pretty(self).map_err(|e| Error::Invalid(e.to_string()))?,
        )?;
        std::fs::rename(tmp, Self::path(dirs))?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn writes_steam_appid_without_overwriting() {
        let root = std::env::temp_dir().join(format!("stearmh-appid-{}", std::process::id()));
        let bin = root.join("bin");
        std::fs::create_dir_all(&bin).unwrap();
        std::fs::write(root.join("steam_appid.txt"), "999").unwrap();
        let spec = LaunchSpec {
            program: bin.join("game"),
            args: Vec::new(),
            working_dir: root.clone(),
        };
        write_steam_appid(&spec, 440);
        assert_eq!(
            std::fs::read_to_string(root.join("steam_appid.txt")).unwrap(),
            "999"
        );
        assert_eq!(
            std::fs::read_to_string(bin.join("steam_appid.txt")).unwrap(),
            "440\n"
        );
        std::fs::remove_dir_all(&root).unwrap();
    }

    fn sample(lib: &LibraryFolder) -> InstalledApp {
        InstalledApp {
            app_id: 620,
            name: "Portal 2".into(),
            install_dir: "Portal 2".into(),
            library: lib.clone(),
            size_on_disk: 1234,
            build_id: 42,
            state_flags: state::FULLY_INSTALLED,
            last_updated: 1_700_000_000,
            installed_depots: [(621, 999), (622, 5)].into_iter().collect(),
            dlc_depots: [(622, 650)].into_iter().collect(),
            disabled_dlc: [651, 652].into_iter().collect(),
        }
    }

    #[test]
    fn manifest_roundtrip_and_scan() {
        let tmp = tempfile::tempdir().unwrap();
        let lib = LibraryFolder::new(tmp.path());
        let app = sample(&lib);
        write_manifest(&app).unwrap();
        let apps = scan(std::slice::from_ref(&lib));
        assert_eq!(apps.get(&620), Some(&app));

        // What Steam's client added stays; a DLC turned on again does not
        // stay disabled.
        let file = lib.manifest_path(620);
        let text = std::fs::read_to_string(&file).unwrap();
        let text = text
            .replacen(
                "\"DisabledDLC\"",
                "\"language\" \"german\" \"DisabledDLC\"",
                1,
            )
            .replacen("\"appid\"", "\"LastOwner\" \"7\" \"appid\"", 1);
        std::fs::write(&file, text).unwrap();
        let mut app = app;
        app.disabled_dlc.clear();
        app.installed_depots.remove(&622);
        app.dlc_depots.clear();
        write_manifest(&app).unwrap();
        assert_eq!(scan(std::slice::from_ref(&lib)).get(&620), Some(&app));
        let text = std::fs::read_to_string(&file).unwrap();
        assert!(
            text.contains("german") && text.contains("LastOwner"),
            "{text}"
        );
        assert!(!text.contains("DisabledDLC"), "{text}");
    }

    #[test]
    fn library_folders_vdf() {
        let tmp = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(tmp.path().join("steamapps")).unwrap();
        std::fs::write(
            tmp.path().join("steamapps/libraryfolders.vdf"),
            "\"libraryfolders\" { \"0\" { \"path\" \"/a\" } \"1\" { \"path\" \"/b\" } \"contentstatsid\" \"1\" }",
        )
        .unwrap();
        let libs = read_library_folders(tmp.path()).unwrap();
        assert_eq!(
            libs,
            vec![LibraryFolder::new("/a"), LibraryFolder::new("/b")]
        );
    }

    #[test]
    fn uninstall_is_contained() {
        let tmp = tempfile::tempdir().unwrap();
        let lib = LibraryFolder::new(tmp.path());
        let mut app = sample(&lib);
        std::fs::create_dir_all(app.path().join("bin")).unwrap();
        std::fs::write(app.path().join("bin/game"), b"x").unwrap();
        write_manifest(&app).unwrap();
        uninstall(&app).unwrap();
        assert!(!app.path().exists());
        assert!(!lib.manifest_path(620).exists());

        app.install_dir = "../outside".into();
        assert!(uninstall(&app).is_err());
    }

    #[test]
    fn args_and_launch_paths() {
        assert_eq!(
            split_args(r#"-novid "+map ctf 2fort" -w 1920"#),
            vec!["-novid", "+map ctf 2fort", "-w", "1920"]
        );
        let spec = launch_spec(Path::new("/games/x"), "bin\\game.exe", "-a", "", "-b").unwrap();
        assert_eq!(spec.program, Path::new("/games/x/bin/game.exe"));
        assert_eq!(spec.working_dir, Path::new("/games/x/bin"));
        assert_eq!(spec.args, vec!["-a", "-b"]);
        assert!(launch_spec(Path::new("/games/x"), "../../bin/sh", "", "", "").is_err());
    }
}
