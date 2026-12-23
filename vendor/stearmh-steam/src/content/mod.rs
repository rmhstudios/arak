//! SteamPipe content delivery: installing and updating games from Steam's CDN.
//!
//! Pipeline per depot:
//!
//! 1. Read the app's depots from PICS ([`plan_install`]).
//! 2. Get the depot key and a manifest request code from Steam.
//! 3. Download and decode the manifest from a content server.
//! 4. Download every chunk in parallel, decrypt (AES-256), decompress
//!    (LZMA / Zstd / zip), verify its SHA-1 and write it into place.
//!
//! Files that already match the manifest are skipped, which makes the same
//! code path serve fresh installs, updates, resumes and "verify integrity".

pub mod chunk;
pub mod crypto;
pub mod manifest;

use std::collections::HashSet;
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::Duration;

use futures_util::StreamExt;
use sha1::{Digest, Sha1};
use stearmh_proto as pb;
use stearmh_vdf::KeyValues;
use tokio::sync::watch;
use tracing::{debug, warn};

pub use manifest::{Manifest, ManifestFile};

use crate::{Error, SteamClient, net};

/// Number of chunks fetched concurrently.
pub const PARALLEL_CHUNKS: usize = 16;

/// Operating system to install content for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TargetOs {
    Windows,
    MacOs,
    Linux,
}

impl TargetOs {
    pub const fn current() -> Self {
        if cfg!(target_os = "windows") {
            Self::Windows
        } else if cfg!(target_os = "macos") {
            Self::MacOs
        } else {
            Self::Linux
        }
    }

    pub const fn steam_name(self) -> &'static str {
        match self {
            Self::Windows => "windows",
            Self::MacOs => "macos",
            Self::Linux => "linux",
        }
    }
}

/// One depot to download.
#[derive(Debug, Clone)]
pub struct DepotJob {
    pub depot_id: u32,
    /// App that owns the depot key (differs for shared depots).
    pub key_app_id: u32,
    pub manifest_id: u64,
    pub size: u64,
    /// The DLC this belongs to. Skipped when the account does not own it.
    pub dlc: Option<u32>,
    /// Steam leaves this DLC out until someone asks for it.
    pub on_request: bool,
}

/// What to install for an app.
#[derive(Debug, Clone)]
pub struct InstallPlan {
    pub app_id: u32,
    pub name: String,
    pub install_dir: String,
    pub build_id: u64,
    pub branch: String,
    pub depots: Vec<DepotJob>,
    pub launch: Vec<LaunchOption>,
}

impl InstallPlan {
    pub fn total_size(&self) -> u64 {
        self.depots.iter().map(|d| d.size).sum()
    }
}

/// A launch entry from the app's configuration.
#[derive(Debug, Clone, PartialEq)]
pub struct LaunchOption {
    pub executable: String,
    pub arguments: String,
    pub working_dir: String,
    pub description: String,
    pub os: Option<String>,
    pub kind: String,
}

/// Download progress snapshot.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Progress {
    pub phase: Phase,
    pub total_bytes: u64,
    pub done_bytes: u64,
    pub total_files: usize,
    pub done_files: usize,
    pub current_depot: u32,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Phase {
    #[default]
    Preparing,
    Verifying,
    Downloading,
    Finished,
}

/// Lets the UI pause/cancel a running install.
#[derive(Debug, Clone, Default)]
pub struct CancelToken(Arc<AtomicBool>);

impl CancelToken {
    pub fn cancel(&self) {
        self.0.store(true, Ordering::Release);
    }
    pub fn is_cancelled(&self) -> bool {
        self.0.load(Ordering::Acquire)
    }
}

/// Parses launch options from an app's PICS info.
pub fn launch_options(app: &KeyValues) -> Vec<LaunchOption> {
    let Some(launch) = app.obj("config/launch") else {
        return Vec::new();
    };
    launch
        .iter()
        .filter_map(|(_, v)| v.as_object())
        .map(|o| LaunchOption {
            executable: o.str("executable").unwrap_or_default().to_owned(),
            arguments: o.str("arguments").unwrap_or_default().to_owned(),
            working_dir: o.str("workingdir").unwrap_or_default().to_owned(),
            description: o.str("description").unwrap_or_default().to_owned(),
            os: o
                .str("config/oslist")
                .filter(|s| !s.is_empty())
                .map(str::to_owned),
            kind: o.str("type").unwrap_or("default").to_owned(),
        })
        .filter(|l| !l.executable.is_empty())
        .collect()
}

/// The depots of `owner` that this OS needs, in the order Steam mounts them.
fn depot_jobs(owner: u32, depots: &KeyValues, os: TargetOs, branch: &str) -> Vec<DepotJob> {
    let fits = |depot: &KeyValues| {
        depot
            .str("config/oslist")
            .filter(|s| !s.is_empty())
            .is_none_or(|list| {
                list.split(',')
                    .any(|o| o.trim().eq_ignore_ascii_case(os.steam_name()))
            })
    };
    // Another system's 64-bit build says nothing about this one's.
    let has_64 = depots
        .iter()
        .filter_map(|(_, d)| d.as_object())
        .any(|d| fits(d) && d.str("config/osarch") == Some("64"));
    let mut jobs = Vec::new();
    for (key, value) in depots.iter() {
        let Ok(depot_id) = key.parse::<u32>() else {
            continue;
        };
        let Some(depot) = value.as_object().filter(|d| fits(d)) else {
            continue;
        };
        if depot
            .str("config/language")
            .is_some_and(|l| !l.is_empty() && l != "english")
        {
            continue;
        }
        if depot.str("config/osarch") == Some("32") && has_64 {
            continue;
        }
        if depot.u64("sharedinstall") == Some(1) {
            continue;
        }

        let manifest_id = depot
            .path(&format!("manifests/{branch}/gid"))
            .or_else(|| depot.path(&format!("manifests/{branch}")))
            .and_then(|v| v.as_u64());
        let Some(manifest_id) = manifest_id else {
            continue;
        };
        let size = depot
            .u64(&format!("manifests/{branch}/size"))
            .or_else(|| depot.u64("maxsize"))
            .unwrap_or_default();
        let key_app_id = depot.u64("depotfromapp").map(|a| a as u32).unwrap_or(owner);
        let on_request = depot.u64("config/optionaldlc");
        let dlc = depot.u64("dlcappid").or(on_request).map(|id| id as u32);
        jobs.push(DepotJob {
            depot_id,
            key_app_id,
            manifest_id,
            size,
            dlc,
            on_request: on_request.is_some(),
        });
    }
    jobs
}

/// Builds an install plan for `app_id` from its PICS product info.
pub fn plan_from_appinfo(
    app_id: u32,
    app: &KeyValues,
    os: TargetOs,
    branch: &str,
) -> Result<InstallPlan, Error> {
    let depots = app
        .obj("depots")
        .ok_or_else(|| Error::Content("app has no depots".into()))?;
    let jobs = depot_jobs(app_id, depots, os, branch);
    if jobs.is_empty() {
        return Err(Error::Content(format!(
            "no downloadable depots for {} on branch {branch}",
            os.steam_name()
        )));
    }
    let name = app.str("common/name").unwrap_or("Unknown App").to_owned();
    let install_dir = app
        .str("config/installdir")
        .filter(|d| !d.is_empty())
        .map(str::to_owned)
        .unwrap_or_else(|| app_id.to_string());
    // Refuse install dirs that would escape the library folder.
    manifest::sanitize_path(&install_dir)?;
    Ok(InstallPlan {
        app_id,
        name,
        install_dir,
        build_id: depots
            .u64(&format!("branches/{branch}/buildid"))
            .unwrap_or_default(),
        branch: branch.to_owned(),
        depots: jobs,
        launch: launch_options(app),
    })
}

impl InstallPlan {
    /// Adds what only the DLC's own product info lists. Large expansions keep
    /// their depots there instead of with the game.
    pub fn add_dlc(&mut self, dlc_id: u32, dlc: &KeyValues, os: TargetOs) {
        let Some(depots) = dlc.obj("depots") else {
            return;
        };
        for mut job in depot_jobs(dlc_id, depots, os, &self.branch) {
            if self.depots.iter().all(|d| d.depot_id != job.depot_id) {
                job.dlc.get_or_insert(dlc_id);
                self.depots.push(job);
            }
        }
    }
}

/// The DLC Steam lists for an app.
pub fn listed_dlc(app: &KeyValues) -> Vec<u32> {
    let list = app.str("extended/listofdlc").unwrap_or_default();
    list.split(',')
        .filter_map(|id| id.trim().parse().ok())
        .collect()
}

/// Fetches PICS info and builds an install plan.
pub async fn plan_install(
    client: &SteamClient,
    app_id: u32,
    os: TargetOs,
    branch: &str,
) -> Result<InstallPlan, Error> {
    let info = client.app_info(&[app_id]).await?;
    let app = info
        .get(&app_id)
        .ok_or_else(|| Error::Content(format!("app {app_id} not found")))?;
    plan_from_appinfo(app_id, app, os, branch)
}

/// A content server to download from.
#[derive(Debug, Clone)]
pub struct ContentServer {
    pub host: String,
}

impl SteamClient {
    /// Lists HTTPS content servers, best first.
    pub async fn content_servers(&self) -> Result<Vec<ContentServer>, Error> {
        let cell = self.session().cell_id;
        let req = pb::CContentServerDirectoryGetServersForSteamPipeRequest {
            cell_id: Some(cell),
            max_servers: Some(20),
            ..Default::default()
        };
        let resp: pb::CContentServerDirectoryGetServersForSteamPipeResponse = self
            .call("ContentServerDirectory.GetServersForSteamPipe#1", &req)
            .await?;
        let mut servers: Vec<_> = resp
            .servers
            .into_iter()
            .filter(|s| matches!(s.r#type.as_deref(), Some("SteamCache" | "CDN")))
            .filter(|s| {
                s.https_support
                    .as_deref()
                    .is_some_and(|h| h == "mandatory" || h == "optional")
            })
            .filter(|s| s.allowed_app_ids.is_empty())
            .collect();
        servers.sort_by(|a, b| {
            a.weighted_load
                .unwrap_or(f32::MAX)
                .total_cmp(&b.weighted_load.unwrap_or(f32::MAX))
        });
        let out: Vec<_> = servers
            .into_iter()
            .filter_map(|s| s.vhost.or(s.host).map(|host| ContentServer { host }))
            .collect();
        if out.is_empty() {
            return Err(Error::Content("no HTTPS content servers available".into()));
        }
        Ok(out)
    }

    /// Gets the request code needed to download a manifest.
    pub async fn manifest_request_code(
        &self,
        app_id: u32,
        depot_id: u32,
        manifest_id: u64,
        branch: &str,
    ) -> Result<u64, Error> {
        let req = pb::CContentServerDirectoryGetManifestRequestCodeRequest {
            app_id: Some(app_id),
            depot_id: Some(depot_id),
            manifest_id: Some(manifest_id),
            app_branch: Some(branch.to_owned()),
            branch_password_hash: None,
        };
        let resp: pb::CContentServerDirectoryGetManifestRequestCodeResponse = self
            .call("ContentServerDirectory.GetManifestRequestCode#1", &req)
            .await?;
        Ok(resp.manifest_request_code.unwrap_or_default())
    }
}

struct Cdn {
    servers: Vec<ContentServer>,
    next: AtomicUsize,
    http: reqwest::Client,
}

impl Cdn {
    async fn get(&self, path: &str) -> Result<bytes::Bytes, Error> {
        let mut last = Error::Content("no content servers".into());
        for attempt in 0..6 {
            let idx = self
                .next
                .fetch_add(usize::from(attempt > 0), Ordering::Relaxed)
                % self.servers.len();
            let url = format!("https://{}/{path}", self.servers[idx].host);
            match self
                .http
                .get(&url)
                .send()
                .await
                .and_then(|r| r.error_for_status())
            {
                Ok(resp) => match resp.bytes().await {
                    Ok(b) => return Ok(b),
                    Err(e) => last = e.into(),
                },
                Err(e) => {
                    debug!(%url, error = %e, "CDN request failed");
                    last = e.into();
                }
            }
            tokio::time::sleep(Duration::from_millis(250 * (1 << attempt.min(4)))).await;
        }
        Err(last)
    }
}

/// Fetches the manifests of a plan, leaving out DLC the account has no key for.
async fn manifests(
    client: &SteamClient,
    cdn: &Cdn,
    plan: &InstallPlan,
) -> Result<Vec<([u8; 32], Manifest)>, Error> {
    let mut out = Vec::new();
    for job in &plan.depots {
        let key = match client.depot_key(job.key_app_id, job.depot_id).await {
            Ok(k) => k,
            Err(e) if job.dlc.is_some() => {
                debug!(depot = job.depot_id, error = %e, "skipping unowned DLC depot");
                continue;
            }
            Err(e) => return Err(e),
        };
        let code = client
            .manifest_request_code(job.key_app_id, job.depot_id, job.manifest_id, &plan.branch)
            .await?;
        let path = if code == 0 {
            format!("depot/{}/manifest/{}/5", job.depot_id, job.manifest_id)
        } else {
            format!(
                "depot/{}/manifest/{}/5/{code}",
                job.depot_id, job.manifest_id
            )
        };
        let mut manifest = Manifest::from_cdn(&cdn.get(&path).await?, Some(&key))?;
        manifest.depot_id = job.depot_id;
        manifest.manifest_id = job.manifest_id;
        out.push((key, manifest));
    }
    Ok(out)
}

async fn cdn(client: &SteamClient) -> Result<Arc<Cdn>, Error> {
    Ok(Arc::new(Cdn {
        servers: client.content_servers().await?,
        next: AtomicUsize::new(0),
        http: net::http_client()?,
    }))
}

/// The files of a plan's depots, without downloading them.
pub async fn list_files(client: &SteamClient, plan: &InstallPlan) -> Result<Vec<Manifest>, Error> {
    let found = manifests(client, &*cdn(client).await?, plan).await?;
    Ok(found.into_iter().map(|(_, m)| m).collect())
}

/// Leaves each file with the last depot that has it. DLC replaces the game's
/// own files this way. Windows does not tell `A` from `a`, so neither does this.
fn layer<'a>(manifests: impl DoubleEndedIterator<Item = &'a mut Manifest>) {
    let mut taken = HashSet::new();
    for manifest in manifests.rev() {
        manifest
            .files
            .retain(|f| f.is_dir() || taken.insert(f.path.to_string_lossy().to_lowercase()));
    }
}

/// Downloads `plan` into `dest` (the app's own install folder). Returns what
/// each depot put there.
pub async fn install(
    client: &SteamClient,
    plan: &InstallPlan,
    dest: &Path,
    progress: watch::Sender<Progress>,
    cancel: CancelToken,
) -> Result<Vec<Manifest>, Error> {
    let cdn = cdn(client).await?;
    tokio::fs::create_dir_all(dest).await?;

    // Resolve manifests first so totals are known before downloading.
    let mut depots = manifests(client, &cdn, plan).await?;
    layer(depots.iter_mut().map(|(_, m)| m));

    let total_bytes: u64 = depots
        .iter()
        .flat_map(|(_, m)| &m.files)
        .map(|f| f.size)
        .sum();
    let total_files: usize = depots.iter().map(|(_, m)| m.files.len()).sum();
    progress.send_modify(|p| {
        p.phase = Phase::Verifying;
        p.total_bytes = total_bytes;
        p.total_files = total_files;
    });

    for (key, manifest) in &depots {
        let depot_id = manifest.depot_id;
        progress.send_modify(|p| p.current_depot = depot_id);
        install_depot(depot_id, key, manifest, dest, &cdn, &progress, &cancel).await?;
    }
    progress.send_modify(|p| {
        p.phase = Phase::Finished;
        p.done_bytes = p.total_bytes;
        p.done_files = p.total_files;
    });
    Ok(depots.into_iter().map(|(_, m)| m).collect())
}

/// Checks whether a file on disk already matches the manifest entry.
fn file_matches(path: &Path, file: &ManifestFile) -> bool {
    let Ok(meta) = std::fs::metadata(path) else {
        return false;
    };
    if meta.len() != file.size {
        return false;
    }
    if file.sha.is_empty() || file.size == 0 {
        return file.size == 0;
    }
    let Ok(mut f) = std::fs::File::open(path) else {
        return false;
    };
    let mut hasher = Sha1::new();
    let mut buf = vec![0u8; 1 << 20];
    loop {
        match f.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => hasher.update(&buf[..n]),
            Err(_) => return false,
        }
    }
    hasher.finalize().as_slice() == file.sha.as_slice()
}

async fn install_depot(
    depot_id: u32,
    key: &[u8; 32],
    manifest: &Manifest,
    dest: &Path,
    cdn: &Arc<Cdn>,
    progress: &watch::Sender<Progress>,
    cancel: &CancelToken,
) -> Result<(), Error> {
    // Phase 1: create directories / links and find files that need work.
    let mut pending: Vec<(PathBuf, &ManifestFile)> = Vec::new();
    for file in &manifest.files {
        let path = dest.join(&file.path);
        if file.is_dir() {
            tokio::fs::create_dir_all(&path).await?;
            progress.send_modify(|p| p.done_files += 1);
            continue;
        }
        if let Some(target) = &file.link_target {
            create_symlink(dest, &path, target)?;
            progress.send_modify(|p| p.done_files += 1);
            continue;
        }
        let check_path = path.clone();
        let entry = file.clone();
        let ok = tokio::task::spawn_blocking(move || file_matches(&check_path, &entry))
            .await
            .map_err(|e| Error::Content(e.to_string()))?;
        if ok {
            progress.send_modify(|p| {
                p.done_files += 1;
                p.done_bytes += file.size;
            });
        } else {
            pending.push((path, file));
        }
    }

    progress.send_modify(|p| p.phase = Phase::Downloading);

    // Phase 2: pre-size files, then stream chunks.
    let files: Vec<(PathBuf, ManifestFile)> =
        pending.into_iter().map(|(p, f)| (p, f.clone())).collect();
    let mut remaining: Vec<usize> = Vec::with_capacity(files.len());
    for (path, file) in &files {
        if let Some(parent) = path.parent() {
            tokio::fs::create_dir_all(parent).await?;
        }
        let f = std::fs::OpenOptions::new()
            .create(true)
            .write(true)
            .truncate(false)
            .open(path)?;
        f.set_len(file.size)?;
        remaining.push(file.chunks.len());
        if file.chunks.is_empty() {
            finish_file(path, file)?;
            progress.send_modify(|p| p.done_files += 1);
        }
    }

    let jobs: Vec<(usize, manifest::Chunk)> = files
        .iter()
        .enumerate()
        .flat_map(|(i, (_, f))| f.chunks.iter().cloned().map(move |c| (i, c)))
        .collect();
    let key = *key;
    let mut stream = futures_util::stream::iter(jobs)
        .map(|(index, chunk)| {
            let cdn = cdn.clone();
            async move {
                let data = cdn
                    .get(&format!("depot/{depot_id}/chunk/{}", chunk.id_hex()))
                    .await?;
                let size = chunk.size as usize;
                let offset = chunk.offset;
                let plain = tokio::task::spawn_blocking(move || {
                    let decrypted = crypto::symmetric_decrypt(&data, &key)?;
                    chunk::decode_chunk(&decrypted, size, &chunk.sha)
                })
                .await
                .map_err(|e| Error::Content(e.to_string()))??;
                Ok::<_, Error>((index, offset, plain))
            }
        })
        .buffer_unordered(PARALLEL_CHUNKS);

    while let Some(result) = stream.next().await {
        if cancel.is_cancelled() {
            return Err(Error::Content("cancelled".into()));
        }
        let (index, offset, data) = result?;
        let (path, file) = &files[index];
        {
            let mut f = std::fs::OpenOptions::new().write(true).open(path)?;
            f.seek(SeekFrom::Start(offset))?;
            f.write_all(&data)?;
        }
        progress.send_modify(|p| p.done_bytes += data.len() as u64);
        remaining[index] -= 1;
        if remaining[index] == 0 {
            finish_file(path, file)?;
            progress.send_modify(|p| p.done_files += 1);
        }
    }
    Ok(())
}

fn finish_file(path: &Path, file: &ManifestFile) -> Result<(), Error> {
    #[cfg(unix)]
    if file.is_executable() {
        use std::os::unix::fs::PermissionsExt;
        let mut perms = std::fs::metadata(path)?.permissions();
        perms.set_mode(perms.mode() | 0o111);
        std::fs::set_permissions(path, perms)?;
    }
    #[cfg(not(unix))]
    let _ = (path, file);
    Ok(())
}

/// Lexically resolves `..`/`.` without touching the filesystem.
fn normalize_lexically(path: &Path) -> Option<PathBuf> {
    use std::path::Component;
    let mut out = PathBuf::new();
    for c in path.components() {
        match c {
            Component::ParentDir => {
                if !out.pop() {
                    return None;
                }
            }
            Component::CurDir => {}
            other => out.push(other),
        }
    }
    Some(out)
}

fn create_symlink(root: &Path, link: &Path, target: &str) -> Result<(), Error> {
    let target = target.replace('\\', "/");
    let parent = link.parent().unwrap_or(root);
    // Links must resolve inside the install root.
    let inside = !target.starts_with('/')
        && normalize_lexically(&parent.join(&target)).is_some_and(|p| p.starts_with(root));
    if !inside {
        warn!(?link, %target, "skipping symlink that escapes the install directory");
        return Ok(());
    }
    std::fs::create_dir_all(parent)?;
    let _ = std::fs::remove_file(link);
    #[cfg(unix)]
    std::os::unix::fs::symlink(&target, link)?;
    #[cfg(not(unix))]
    warn!(
        ?link,
        "symlinks in depots are not supported on this platform"
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    const APPINFO: &str = r#"
"appinfo"
{
    "common" { "name" "Test Game" }
    "config"
    {
        "installdir" "Test Game"
        "launch"
        {
            "0" { "executable" "game.exe" "arguments" "-x" "config" { "oslist" "windows" } }
            "1" { "executable" "game.sh" "config" { "oslist" "linux" } }
        }
    }
    "depots"
    {
        "101" { "config" { "oslist" "windows" } "manifests" { "public" { "gid" "111" "size" "100" } } }
        "102" { "config" { "oslist" "linux" } "manifests" { "public" { "gid" "222" "size" "200" } } }
        "103" { "manifests" { "public" "333" } "depotfromapp" "7" }
        "104" { "config" { "language" "german" } "manifests" { "public" { "gid" "444" } } }
        "105" { "sharedinstall" "1" "manifests" { "public" { "gid" "555" } } }
        "branches" { "public" { "buildid" "987" } }
    }
}
"#;

    #[test]
    fn plans_by_os() {
        let kv = stearmh_vdf::parse_text(APPINFO).unwrap();
        let app = kv.obj("appinfo").unwrap();
        let plan = plan_from_appinfo(5, app, TargetOs::Linux, "public").unwrap();
        let ids: Vec<u32> = plan.depots.iter().map(|d| d.depot_id).collect();
        assert_eq!(ids, vec![102, 103]);
        assert_eq!(plan.depots[1].key_app_id, 7);
        assert_eq!(plan.depots[1].manifest_id, 333);
        assert_eq!(plan.build_id, 987);
        assert_eq!(plan.install_dir, "Test Game");
        assert_eq!(plan.launch.len(), 2);
        assert_eq!(plan.launch[0].os.as_deref(), Some("windows"));

        let win = plan_from_appinfo(5, app, TargetOs::Windows, "public").unwrap();
        assert_eq!(
            win.depots.iter().map(|d| d.depot_id).collect::<Vec<_>>(),
            vec![101, 103]
        );
    }

    #[test]
    fn plans_dlc() {
        let game = stearmh_vdf::parse_text(
            r#"
"extended" { "listofdlc" "10, 20,30" }
"depots"
{
    "1" { "config" { "oslist" "windows" "osarch" "32" } "manifests" { "public" { "gid" "1" } } }
    "2" { "config" { "oslist" "macos" "osarch" "64" } "manifests" { "public" { "gid" "2" } } }
    "3" { "dlcappid" "10" "manifests" { "public" { "gid" "3" } } }
    "4" { "dlcappid" "20" }
    "5" { "config" { "optionaldlc" "30" } "manifests" { "public" { "gid" "5" } } }
}
"#,
        )
        .unwrap();
        let expansion = stearmh_vdf::parse_text(
            r#"
"depots"
{
    "3" { "manifests" { "public" { "gid" "9" } } }
    "4" { "config" { "oslist" "windows" } "manifests" { "public" { "gid" "4" "size" "7" } } }
}
"#,
        )
        .unwrap();
        assert_eq!(listed_dlc(&game), [10, 20, 30]);
        let mut plan = plan_from_appinfo(5, &game, TargetOs::Windows, "public").unwrap();
        plan.add_dlc(20, &expansion, TargetOs::Windows);
        let jobs: Vec<_> = plan
            .depots
            .iter()
            .map(|d| (d.depot_id, d.key_app_id, d.manifest_id, d.dlc, d.on_request))
            .collect();
        assert_eq!(
            jobs,
            [
                (1, 5, 1, None, false),
                (3, 5, 3, Some(10), false),
                (5, 5, 5, Some(30), true),
                (4, 20, 4, Some(20), false),
            ]
        );
    }

    #[test]
    fn dlc_replaces_files() {
        let depot = |id, files: &[&str]| Manifest {
            depot_id: id,
            files: files
                .iter()
                .map(|f| ManifestFile {
                    path: f.into(),
                    ..ManifestFile::default()
                })
                .collect(),
            ..Manifest::default()
        };
        let mut all = [
            depot(1, &["Game.exe", "data/a"]),
            depot(2, &["game.exe", "data/b"]),
            depot(3, &["DATA/B"]),
        ];
        layer(all.iter_mut());
        let left: Vec<Vec<_>> = all
            .iter()
            .map(|m| m.files.iter().map(|f| f.path.to_str().unwrap()).collect())
            .collect();
        assert_eq!(left, [vec!["data/a"], vec!["game.exe"], vec!["DATA/B"]]);
    }

    #[test]
    fn lexical_normalize() {
        let root = Path::new("/lib/game");
        assert_eq!(
            normalize_lexically(&root.join("bin/../x")).unwrap(),
            Path::new("/lib/game/x")
        );
        assert!(
            !normalize_lexically(&root.join("../../etc"))
                .unwrap()
                .starts_with(root)
        );
    }

    #[test]
    fn rejects_escaping_install_dir() {
        let text = APPINFO.replace(
            "\"installdir\" \"Test Game\"",
            "\"installdir\" \"../../evil\"",
        );
        let kv = stearmh_vdf::parse_text(&text).unwrap();
        assert!(
            plan_from_appinfo(5, kv.obj("appinfo").unwrap(), TargetOs::Linux, "public").is_err()
        );
    }
}
