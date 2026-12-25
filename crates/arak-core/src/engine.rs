//! Engines: a Wine build with its graphics layers, assembled from pinned
//! archives.
//!
//! An engine is described by a JSON manifest listing components, each with a
//! URL, a SHA-256 and where it goes. The format is Highball's engine manifest
//! v0, so any manifest written for it installs here too.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::LazyLock;

use anyhow::{Context as _, bail, ensure};
use serde::{Deserialize, Serialize};

use crate::download;
use crate::paths::{Paths, join_inside, read_json, write_json};
use crate::system;
use crate::task::Task;

/// Manifests built into the app, best first.
const BUNDLED: [&str; 5] = [
    include_str!("../data/engines/x64-crossover26.3-r34.json"),
    include_str!("../data/engines/x64-crossover26.3-r35.json"),
    // Ours, see engine/. Not first until it has run more games.
    include_str!("../data/engines/x64-arak-2.json"),
    include_str!("../data/engines/x64-sikarugir10.0_6-r31.json"),
    include_str!("../data/engines/x64-sikarugir10.0_6-r30.json"),
];

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Manifest {
    pub id: String,
    pub display_name: String,
    pub arch: String,
    #[serde(rename = "minMacOS")]
    pub min_macos: String,
    #[serde(default)]
    pub requires: Vec<String>,
    #[serde(default)]
    pub base_env: BTreeMap<String, String>,
    /// Program → registry value name → data, set under Wine's AppDefaults.
    #[serde(default)]
    pub app_defaults: BTreeMap<String, BTreeMap<String, String>>,
    /// The same per renderer; wins over `app_defaults`.
    #[serde(default)]
    pub renderer_app_defaults: BTreeMap<String, BTreeMap<String, BTreeMap<String, String>>>,
    /// `wined3d` keeps Direct3D 9 on Wine's own layer in automatic modes.
    #[serde(default, rename = "direct3D9", skip_serializing_if = "Option::is_none")]
    pub direct3d9: Option<String>,
    pub components: BTreeMap<String, Component>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Component {
    pub kind: String,
    pub url: String,
    /// Other places the same bytes can be had, tried in order.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub mirrors: Vec<String>,
    pub sha256: String,
    #[serde(default)]
    pub size: u64,
    #[serde(default)]
    pub order: i32,
    #[serde(default)]
    pub optional: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub license: Option<String>,
    /// A licence the user has to accept before this is even downloaded.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub needs_licence: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub version: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub extract: Option<Extract>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Extract {
    pub into: String,
    #[serde(default, alias = "strip", skip_serializing_if = "Option::is_none")]
    pub subpath: Option<String>,
    /// The only files and folders of `subpath` to keep, for an archive that is
    /// mostly something else.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub only: Vec<String>,
}

impl Extract {
    /// Whether a path in the archive is among what is kept.
    fn keeps(&self, path: &Path) -> bool {
        let path = path.strip_prefix(".").unwrap_or(path);
        let top = Path::new(self.subpath.as_deref().unwrap_or_default());
        self.only.is_empty() || self.only.iter().any(|o| path.starts_with(top.join(o)))
    }
}

impl Component {
    fn allowed(&self, licences: &BTreeSet<String>) -> bool {
        self.needs_licence
            .as_ref()
            .is_none_or(|l| licences.contains(l))
    }
}

impl Manifest {
    /// Parses and checks a manifest before anything touches the disk.
    pub fn parse(json: &str) -> anyhow::Result<Self> {
        let manifest: Self = serde_json::from_str(json)?;
        manifest.validate()?;
        Ok(manifest)
    }

    fn validate(&self) -> anyhow::Result<()> {
        ensure!(is_safe_name(&self.id), "bad engine id: {:?}", self.id);
        ensure!(
            matches!(self.arch.as_str(), "x86_64" | "arm64"),
            "unknown architecture {:?}",
            self.arch
        );
        ensure!(
            system::parse_version(&self.min_macos).is_some(),
            "bad minMacOS {:?}",
            self.min_macos
        );
        let wine = self.components.get("wine").context("no wine component")?;
        ensure!(
            wine.kind == "engine" && wine.extract.as_ref().is_some_and(|e| e.into == "engine"),
            "the wine component must unpack into engine"
        );
        let probe = Path::new("/");
        for (name, c) in &self.components {
            ensure!(is_safe_name(name), "bad component name {name:?}");
            ensure!(
                c.sha256.len() == 64 && c.sha256.bytes().all(|b| b.is_ascii_hexdigit()),
                "{name}: bad checksum"
            );
            for url in std::iter::once(&c.url).chain(&c.mirrors) {
                ensure!(
                    url.starts_with("https://") || url.starts_with("file:///"),
                    "{name}: only https and local files are allowed"
                );
            }
            if let Some(e) = &c.extract {
                join_inside(probe, &e.into).with_context(|| format!("{name}: into"))?;
                if let Some(s) = &e.subpath {
                    join_inside(probe, s).with_context(|| format!("{name}: subpath"))?;
                }
                for o in &e.only {
                    join_inside(probe, o).with_context(|| format!("{name}: only"))?;
                }
            }
        }
        Ok(())
    }

    /// The engines this app ships manifests for that can run on this Mac,
    /// recommended first: the newest Wine line, with the build made for this
    /// macOS ahead of the general one.
    pub fn catalogue(macos: (u32, u32)) -> Vec<Manifest> {
        static ALL: LazyLock<Vec<Manifest>> = LazyLock::new(|| {
            BUNDLED
                .iter()
                .map(|json| Manifest::parse(json).expect("bundled manifests are checked by tests"))
                .collect()
        });
        ALL.iter()
            .filter(|m| system::parse_version(&m.min_macos).is_some_and(|min| min <= macos))
            .cloned()
            .collect()
    }

    pub fn needs_rosetta(&self) -> bool {
        self.requires.iter().any(|r| r == "rosetta2")
    }

    /// Bytes to download, without what needs a licence accepted first.
    pub fn download_size(&self) -> u64 {
        let mut seen = BTreeSet::new();
        self.components
            .values()
            .filter(|c| c.needs_licence.is_none())
            .filter(|c| seen.insert(&c.sha256))
            .map(|c| c.size)
            .sum()
    }

    /// Per-program Wine settings for a renderer.
    pub fn defaults_for(&self, renderer: &str) -> BTreeMap<String, BTreeMap<String, String>> {
        let mut out = self.app_defaults.clone();
        if let Some(extra) = self.renderer_app_defaults.get(renderer) {
            for (program, values) in extra {
                out.entry(program.clone())
                    .or_default()
                    .extend(values.clone());
            }
        }
        out
    }

    fn ordered(&self) -> Vec<(&String, &Component)> {
        let mut list: Vec<_> = self.components.iter().collect();
        list.sort_by_key(|(name, c)| (c.optional, c.order, (*name).clone()));
        list
    }
}

fn is_safe_name(name: &str) -> bool {
    name.starts_with(|c: char| c.is_ascii_alphanumeric())
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-'))
}

/// An installed engine.
#[derive(Clone, Debug)]
pub struct Engine {
    pub root: PathBuf,
    pub manifest: Manifest,
    /// Licences the user accepted, which unlock gated renderers.
    pub licences: BTreeSet<String>,
}

const D3D12_REAL: &str = "apd12";

impl Engine {
    pub fn load(root: PathBuf, licences: &BTreeSet<String>) -> Option<Self> {
        let manifest: Manifest = read_json(&root.join("manifest.json"))?;
        Some(Self {
            root,
            manifest,
            licences: licences.clone(),
        })
    }

    pub fn list(paths: &Paths, licences: &BTreeSet<String>) -> Vec<Engine> {
        let mut engines: Vec<_> = std::fs::read_dir(paths.engines())
            .into_iter()
            .flatten()
            .flatten()
            .filter(|e| !e.file_name().to_string_lossy().starts_with('.'))
            .filter_map(|e| Self::load(e.path(), licences))
            .collect();
        engines.sort_by(|a, b| a.manifest.id.cmp(&b.manifest.id));
        engines
    }

    pub fn id(&self) -> &str {
        &self.manifest.id
    }
    pub fn wine(&self) -> PathBuf {
        self.root.join("engine/bin/wine")
    }
    pub fn wineserver(&self) -> PathBuf {
        self.root.join("engine/bin/wineserver")
    }
    pub fn frameworks(&self) -> PathBuf {
        self.root.join("frameworks")
    }
    pub fn renderers(&self) -> PathBuf {
        self.root.join("renderers")
    }
    pub fn winetricks(&self) -> PathBuf {
        self.root.join("tools/winetricks")
    }

    /// Wine's folder of 64-bit Windows DLLs.
    pub fn windows_dir(&self) -> &'static str {
        if self.manifest.arch == "arm64" {
            "aarch64-windows"
        } else {
            "x86_64-windows"
        }
    }
    /// Wine's folder of Mac-side libraries.
    pub fn unix_dir(&self) -> &'static str {
        if self.manifest.arch == "arm64" {
            "aarch64-unix"
        } else {
            "x86_64-unix"
        }
    }

    /// The overlay folder of a renderer: a component of its own, else the one
    /// inside the runtime archive.
    pub fn renderer_dir(&self, name: &str) -> Option<PathBuf> {
        [
            self.renderers().join(name),
            self.frameworks().join("renderer").join(name),
        ]
        .into_iter()
        .find(|d| d.join("wine").exists())
    }

    pub fn ships(&self, renderer: &str) -> bool {
        self.renderer_dir(renderer).is_some()
    }

    /// The part that adds a renderer once its licence is accepted, when the
    /// engine has one and it is not there yet.
    pub fn offers(&self, renderer: &str) -> Option<&Component> {
        self.manifest
            .components
            .get(renderer)
            .filter(|c| c.needs_licence.is_some() && !self.ships(renderer))
    }

    /// Whether the licences accepted so far cover a part.
    pub fn allows(&self, component: &Component) -> bool {
        component.allowed(&self.licences)
    }

    pub fn audio_library(&self) -> Option<PathBuf> {
        Some(self.frameworks().join("libhbaudiobuf.dylib")).filter(|p| p.exists())
    }

    /// The folder with what games find in the place of Steam when they use the
    /// Mac's. Only Arak's own engine has it, from version 3 on.
    pub fn steam_bridge(&self) -> Option<PathBuf> {
        Some(self.root.join("engine/lib/arak")).filter(|p| p.join("steam.exe").exists())
    }

    pub fn x87_sidecar(&self) -> Option<PathBuf> {
        Some(self.root.join("x87sidecar/x87sidecar")).filter(|p| p.exists())
    }

    /// The shim that gives D3DMetal DirectX 12 timestamp queries, laid out for
    /// use: `(overlay, path of the real d3d12.dll)`. Wine identifies a builtin
    /// by its internal name, so Apple's DLL goes beside the shim under another
    /// one, with its Mac half linked to match.
    pub fn d3d12_shim(&self) -> Option<(PathBuf, PathBuf)> {
        let d3dmetal = self.renderer_dir("d3dmetal")?.join("wine");
        let shim = self.renderer_dir("d3dmetal-tsshim")?.join("wine");
        let (windows, unix) = (self.windows_dir(), self.unix_dir());
        let real = shim.join(windows).join(format!("{D3D12_REAL}.dll"));
        let lay_out = || -> anyhow::Result<()> {
            let original = std::fs::read(d3dmetal.join(windows).join("d3d12.dll"))?;
            let renamed = crate::pe::rename_export(&original, &format!("{D3D12_REAL}.dll"))
                .context("d3d12.dll has no export name")?;
            if std::fs::read(&real).ok().as_deref() != Some(&renamed) {
                crate::paths::write_atomic(&real, &renamed, false)?;
            }
            let link = shim.join(unix).join(format!("{D3D12_REAL}.so"));
            symlink(&d3dmetal.join(unix).join("d3d12.so"), &link)?;
            Ok(())
        };
        match lay_out() {
            Ok(()) => Some((shim, real)),
            Err(e) => {
                tracing::warn!("no timestamp shim: {e:#}");
                None
            }
        }
    }

    /// Files no engine runs without. Returns the ones that are gone, which
    /// usually means an antivirus emptied the folder.
    pub fn missing_files(&self) -> Vec<String> {
        let lib = "engine/lib/wine";
        [
            "engine/bin/wine".to_owned(),
            "engine/bin/wineserver".to_owned(),
            format!("{lib}/{}/kernel32.dll", self.windows_dir()),
            format!("{lib}/{}/ntdll.dll", self.windows_dir()),
            format!("{lib}/i386-windows/kernel32.dll"),
            format!("{lib}/{}/ntdll.so", self.unix_dir()),
        ]
        .into_iter()
        .filter(|f| !self.root.join(f).exists())
        .collect()
    }
}

/// Points `link` at `target`, replacing whatever was there.
pub fn symlink(target: &Path, link: &Path) -> std::io::Result<()> {
    if std::fs::read_link(link).is_ok_and(|t| t == target) {
        return Ok(());
    }
    if let Some(parent) = link.parent() {
        std::fs::create_dir_all(parent)?;
    }
    if link.symlink_metadata().is_ok() {
        std::fs::remove_file(link)?;
    }
    std::os::unix::fs::symlink(target, link)
}

/// Downloads, verifies and assembles an engine. The finished folder appears
/// in one rename; a failed or cancelled install leaves nothing behind but the
/// downloads, which the next try reuses.
pub async fn install(
    paths: &Paths,
    http: &reqwest::Client,
    manifest: &Manifest,
    licences: &BTreeSet<String>,
    task: &Task,
) -> anyhow::Result<Engine> {
    manifest.validate()?;
    ensure!(
        manifest.arch == "x86_64",
        "{} runs without Rosetta, which takes a loader signed with an entitlement only Apple grants. Arak cannot start it",
        manifest.display_name
    );
    let macos = system::macos_version();
    ensure!(
        system::parse_version(&manifest.min_macos).is_some_and(|min| min <= macos),
        "{} needs macOS {}",
        manifest.display_name,
        manifest.min_macos
    );
    paths.ensure()?;
    let needed = manifest.download_size() * 5;
    if let Some(free) = system::free_space(&paths.home) {
        ensure!(
            free > needed,
            "not enough space: the engine needs about {}, and {} is free",
            crate::task::human_bytes(needed),
            crate::task::human_bytes(free)
        );
    }

    let staging = paths.engines().join(format!(".staging-{}", manifest.id));
    remove_dir(&staging)?;
    std::fs::create_dir_all(&staging)?;
    let parts: Vec<_> = manifest
        .ordered()
        .into_iter()
        .filter(|(_, c)| c.allowed(licences))
        .collect();
    let result = assemble(paths, http, &parts, &staging, task).await;
    if let Err(e) = result {
        let _ = remove_dir(&staging);
        return Err(e);
    }
    write_json(&staging.join("manifest.json"), manifest)?;
    let staged = Engine {
        root: staging.clone(),
        manifest: manifest.clone(),
        licences: licences.clone(),
    };
    let missing = staged.missing_files();
    if !missing.is_empty() {
        remove_dir(&staging)?;
        bail!("the engine is incomplete: {} missing", missing.join(", "));
    }

    let root = paths.engines().join(&manifest.id);
    remove_dir(&root)?;
    std::fs::rename(&staging, &root)?;
    // Everything verified and unpacked: the archives are no longer needed.
    for component in manifest.components.values() {
        let _ = std::fs::remove_file(archive_path(paths, component));
    }
    Ok(Engine { root, ..staged })
}

/// Downloads the part of an installed engine that adds a renderer, now that
/// its licence is accepted. Nothing to do when it is there or not on offer.
pub async fn add_renderer(
    paths: &Paths,
    http: &reqwest::Client,
    engine: &Engine,
    renderer: &str,
    task: &Task,
) -> anyhow::Result<()> {
    let Some(component) = engine.offers(renderer) else {
        return Ok(());
    };
    ensure!(engine.allows(component), "its licence is not accepted");
    let extract = component.extract.as_ref().context("nothing to unpack")?;
    let staging = engine.root.join(format!(".staging-{renderer}"));
    remove_dir(&staging)?;
    std::fs::create_dir_all(&staging)?;
    let name = renderer.to_owned();
    let result = assemble(paths, http, &[(&name, component)], &staging, task)
        .await
        .and_then(|()| {
            let from = join_inside(&staging, &extract.into)?;
            Ok(move_over(
                &from,
                &join_inside(&engine.root, &extract.into)?,
            )?)
        });
    let _ = remove_dir(&staging);
    result?;
    let _ = std::fs::remove_file(archive_path(paths, component));
    Ok(())
}

fn archive_path(paths: &Paths, component: &Component) -> PathBuf {
    let name = component.url.rsplit('/').next().unwrap_or("archive");
    let name: String = name
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_'))
        .collect();
    paths
        .downloads()
        .join(format!("{}-{name}", &component.sha256[..12]))
}

async fn assemble(
    paths: &Paths,
    http: &reqwest::Client,
    components: &[(&String, &Component)],
    staging: &Path,
    task: &Task,
) -> anyhow::Result<()> {
    for (i, (name, component)) in components.iter().enumerate() {
        task.check()?;
        let step = format!("{name} ({} of {})", i + 1, components.len());
        task.set_phase(format!("Downloading {step}"));
        let archive = archive_path(paths, component);
        let mut result = Err(anyhow::anyhow!("no URL"));
        for url in std::iter::once(&component.url).chain(&component.mirrors) {
            result = download::fetch(http, url, &archive, Some(&component.sha256), task).await;
            if result.is_ok() || task.is_cancelled() {
                break;
            }
        }
        result.with_context(|| format!("getting {name}"))?;

        task.set_phase(format!("Unpacking {step}"));
        task.set_total(0);
        let (staging, component, name) =
            (staging.to_owned(), (*component).clone(), (*name).clone());
        let task = task.clone();
        tokio::task::spawn_blocking(move || {
            place(&archive, &component, &name, &staging, &task)
                .with_context(|| format!("unpacking {name}"))
        })
        .await??;
    }
    Ok(())
}

/// Puts one verified archive where its manifest says.
fn place(
    archive: &Path,
    component: &Component,
    name: &str,
    root: &Path,
    task: &Task,
) -> anyhow::Result<()> {
    use std::os::unix::fs::PermissionsExt as _;
    let Some(extract) = &component.extract else {
        // A plain file, such as winetricks.
        let dest = join_inside(&root.join("tools"), name)?;
        std::fs::create_dir_all(root.join("tools"))?;
        std::fs::copy(archive, &dest)?;
        std::fs::set_permissions(&dest, std::fs::Permissions::from_mode(0o755))?;
        return Ok(());
    };
    let unpacked = root.join(format!(".unpack-{name}"));
    remove_dir(&unpacked)?;
    std::fs::create_dir_all(&unpacked)?;
    unpack(archive, &unpacked, extract, task)?;
    let source = match &extract.subpath {
        Some(sub) => join_inside(&unpacked, sub)?,
        None => unpacked.clone(),
    };
    ensure!(
        source.symlink_metadata().is_ok(),
        "the archive has no {}",
        extract.subpath.as_deref().unwrap_or("content")
    );
    move_over(&source, &join_inside(root, &extract.into)?)?;
    remove_dir(&unpacked)?;
    Ok(())
}

/// Moves `source` to `dest`, merging folders and replacing files.
fn move_over(source: &Path, dest: &Path) -> std::io::Result<()> {
    if let Some(parent) = dest.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let is_dir = |p: &Path| p.symlink_metadata().is_ok_and(|m| m.is_dir());
    if is_dir(source) && is_dir(dest) {
        for entry in std::fs::read_dir(source)? {
            let entry = entry?;
            move_over(&entry.path(), &dest.join(entry.file_name()))?;
        }
        return Ok(());
    }
    if is_dir(dest) {
        std::fs::remove_dir_all(dest)?;
    } else if dest.symlink_metadata().is_ok() {
        std::fs::remove_file(dest)?;
    }
    std::fs::rename(source, dest)
}

/// Unpacks a `.tar.xz` or `.tar.gz`. The tar crate refuses entries that
/// would land outside `dest`, through `..` or through a link.
fn unpack(archive: &Path, dest: &Path, extract: &Extract, task: &Task) -> anyhow::Result<()> {
    use std::io::{BufReader, Read as _, Seek as _};
    let mut file = std::fs::File::open(archive)?;
    let mut magic = [0u8; 6];
    file.read_exact(&mut magic)?;
    file.rewind()?;
    let file = BufReader::with_capacity(1 << 20, file);
    let reader: Box<dyn std::io::Read> = if magic == *b"\xfd7zXZ\0" {
        Box::new(lzma_rust2::XzReader::new(file, true))
    } else if magic[..2] == [0x1f, 0x8b] {
        Box::new(flate2::read::MultiGzDecoder::new(file))
    } else {
        bail!("not a .tar.xz or .tar.gz archive");
    };
    let mut tar = tar::Archive::new(BufReader::with_capacity(1 << 20, reader));
    tar.set_preserve_permissions(true);
    tar.set_overwrite(true);
    for entry in tar.entries()? {
        task.check()?;
        let mut entry = entry?;
        if extract.keeps(&entry.path()?) {
            entry.unpack_in(dest)?;
        }
    }
    Ok(())
}

/// Removes a folder, treating "not there" as success.
pub fn remove_dir(path: &Path) -> std::io::Result<()> {
    match std::fs::remove_dir_all(path) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e),
        _ => Ok(()),
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// An engine folder with the given renderer overlays and no Wine in it.
    pub fn fake(dir: &Path, renderers: &[&str]) -> Engine {
        for r in renderers {
            std::fs::create_dir_all(dir.join("renderers").join(r).join("wine")).unwrap();
        }
        Engine {
            root: dir.to_owned(),
            manifest: Manifest::catalogue((26, 0)).remove(0),
            licences: BTreeSet::new(),
        }
    }

    #[test]
    fn bundled_manifests_are_valid_and_ordered() {
        assert_eq!(Manifest::catalogue((13, 0)).len(), 0);
        let ids = |v| {
            Manifest::catalogue(v)
                .into_iter()
                .map(|m| m.id)
                .collect::<Vec<_>>()
        };
        assert_eq!(ids((26, 5))[0], "x64-crossover26.3-r35");
        assert_eq!(ids((27, 0))[0], "x64-crossover26.3-r34");
        assert_eq!(ids((27, 0)).len(), 5);
        // Ours can be chosen on every Mac, and is not chosen for anyone yet.
        for macos in [(14, 0), (26, 5), (27, 0)] {
            assert!(ids(macos)[1..].contains(&"x64-arak-2".to_owned()));
        }
        for m in Manifest::catalogue((27, 0)) {
            assert!(m.needs_rosetta() && m.download_size() > 200_000_000);
        }
    }

    #[test]
    fn manifests_cannot_escape() {
        let good = BUNDLED[0];
        for (from, to) in [
            ("\"into\": \"engine\"", "\"into\": \"../engine\""),
            ("https://github.com", "http://github.com"),
            ("x64-crossover26.3-r34\"", "../../x\""),
        ] {
            assert!(good.contains(from), "{from}");
            assert!(Manifest::parse(&good.replace(from, to)).is_err(), "{to}");
        }
    }

    fn tar_gz(files: &[(&str, &[u8])]) -> Vec<u8> {
        let gz = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
        let mut tar = tar::Builder::new(gz);
        for (path, data) in files {
            let mut header = tar::Header::new_gnu();
            header.set_size(data.len() as u64);
            header.set_mode(0o755);
            header.set_cksum();
            tar.append_data(&mut header, path, *data).unwrap();
        }
        tar.into_inner().unwrap().finish().unwrap()
    }

    #[tokio::test]
    async fn installs_from_local_archives() {
        use sha2::Digest as _;
        let dir = tempfile::tempdir().unwrap();
        let wine: Vec<(&str, &[u8])> = vec![
            ("top/bin/wine", b"w"),
            ("top/bin/wineserver", b"s"),
            ("top/lib/wine/x86_64-windows/kernel32.dll", b"k"),
            ("top/lib/wine/x86_64-windows/ntdll.dll", b"n"),
            ("top/lib/wine/i386-windows/kernel32.dll", b"k"),
            ("top/lib/wine/x86_64-unix/ntdll.so", b"old"),
        ];
        let component = |name: &str, data: Vec<u8>, extra: serde_json::Value| {
            let file = dir.path().join(name);
            std::fs::write(&file, &data).unwrap();
            let mut c = serde_json::json!({
                "url": format!("file://{}", file.display()),
                "sha256": hex::encode(sha2::Sha256::digest(&data)),
            });
            c.as_object_mut()
                .unwrap()
                .extend(extra.as_object().unwrap().clone());
            c
        };
        let json = serde_json::json!({
            "id": "test-r1", "displayName": "Test", "arch": "x86_64", "minMacOS": "14.0",
            "components": {
                "wine": component("wine.tar.gz", tar_gz(&wine), serde_json::json!({
                    "kind": "engine", "extract": {"into": "engine", "strip": "top"}})),
                "patch": component("patch.tar.gz", tar_gz(&[("ntdll.so", b"new")]), serde_json::json!({
                    "kind": "patch", "order": 1,
                    "extract": {"into": "engine/lib/wine/x86_64-unix/ntdll.so", "subpath": "ntdll.so"}})),
                "winetricks": component("wt", b"#!/bin/sh".to_vec(), serde_json::json!({"kind": "tool"})),
            }
        });
        let manifest = Manifest::parse(&json.to_string()).unwrap();
        let paths = Paths::new(dir.path().join("home"));
        let http = download::http_client().unwrap();
        let engine = install(
            &paths,
            &http,
            &manifest,
            &BTreeSet::new(),
            &Task::detached(),
        )
        .await
        .unwrap();
        assert_eq!(
            std::fs::read(engine.root.join("engine/lib/wine/x86_64-unix/ntdll.so")).unwrap(),
            b"new"
        );
        assert!(engine.winetricks().exists() && engine.missing_files().is_empty());
        assert_eq!(Engine::list(&paths, &BTreeSet::new()).len(), 1);

        // A changed byte must stop the install and leave the old engine alone.
        let mut bad = manifest.clone();
        bad.components.get_mut("patch").unwrap().sha256 = "0".repeat(64);
        let err = install(&paths, &http, &bad, &BTreeSet::new(), &Task::detached())
            .await
            .unwrap_err();
        assert!(format!("{err:#}").contains("checksum mismatch"), "{err:#}");
        assert!(engine.wine().exists());
    }

    /// D3DMetal comes inside a far larger archive, and only once Apple's
    /// licence is accepted.
    #[tokio::test]
    async fn a_licensed_part_waits_for_its_licence() {
        use crate::renderer::{APPLE_LICENCE, Availability, Renderer};
        use sha2::Digest as _;
        let dir = tempfile::tempdir().unwrap();
        let data = tar_gz(&[
            ("The Kit.app/lib/external/D3DMetal", b"apple"),
            ("The Kit.app/lib/wine/x86_64-windows/d3d12.dll", b"12"),
            ("The Kit.app/lib/wine/x86_64-windows/d3d12core.dll", b"no"),
            ("The Kit.app/lib/wine/x86_64-windows/ntdll.dll", b"no"),
            ("The Kit.app/bin/wine", b"no"),
        ]);
        let file = dir.path().join("kit.tar.gz");
        std::fs::write(&file, &data).unwrap();
        let mut engine = fake(&dir.path().join("engine"), &["dxmt"]);
        let part = serde_json::from_value(serde_json::json!({
            "kind": "renderer", "url": format!("file://{}", file.display()), "size": 7,
            "sha256": hex::encode(sha2::Sha256::digest(&data)),
            "needsLicence": APPLE_LICENCE,
            "extract": {"into": "renderers/d3dmetal", "subpath": "The Kit.app/lib",
                "only": ["external", "wine/x86_64-windows/d3d12.dll"]},
        }))
        .unwrap();
        let before = engine.manifest.download_size();
        engine.manifest.components.insert("d3dmetal".into(), part);
        engine.manifest.validate().unwrap();
        assert_eq!(engine.manifest.download_size(), before);

        let paths = Paths::new(dir.path().join("home"));
        paths.ensure().unwrap();
        let http = download::http_client().unwrap();
        let state = |e: &Engine| Renderer::D3dmetal.availability(e, 26);
        assert_eq!(state(&engine), Availability::NeedsLicence);
        let add =
            async |e: &Engine| add_renderer(&paths, &http, e, "d3dmetal", &Task::detached()).await;
        assert!(add(&engine).await.is_err());

        engine.licences.insert(APPLE_LICENCE.into());
        assert_eq!(state(&engine), Availability::NeedsDownload);
        add(&engine).await.unwrap();
        assert_eq!(state(&engine), Availability::Available);
        let root = engine.root.join("renderers/d3dmetal");
        assert!(root.join("external/D3DMetal").exists());
        let dlls: Vec<_> = std::fs::read_dir(root.join("wine/x86_64-windows"))
            .unwrap()
            .map(|e| e.unwrap().file_name())
            .collect();
        assert_eq!(dlls, ["d3d12.dll"]);
        assert!(!engine.root.join(".staging-d3dmetal").exists());
        // Nothing left to add.
        add(&engine).await.unwrap();
    }

    #[test]
    fn shim_lays_out_the_real_dll() {
        let dir = tempfile::tempdir().unwrap();
        let engine = fake(dir.path(), &["d3dmetal", "d3dmetal-tsshim"]);
        assert!(engine.d3d12_shim().is_none());
        let apple = dir.path().join("renderers/d3dmetal/wine/x86_64-windows");
        std::fs::create_dir_all(&apple).unwrap();
        std::fs::write(
            apple.join("d3d12.dll"),
            crate::pe::tests::sample(&[], "d3d12.dll"),
        )
        .unwrap();
        let (shim, real) = engine.d3d12_shim().unwrap();
        assert!(real.starts_with(&shim) && real.ends_with("x86_64-windows/apd12.dll"));
        assert!(shim.join("x86_64-unix/apd12.so").symlink_metadata().is_ok());
        assert!(engine.d3d12_shim().is_some());
    }
}
