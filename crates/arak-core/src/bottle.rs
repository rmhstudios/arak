//! Bottles: one Windows environment each, with its settings.
//!
//! On disk: `bottles/<name>/bottle.json` beside `bottles/<name>/prefix`, the
//! Wine prefix. Keeping the prefix one level down means its path always ends
//! in `/prefix`, which makes a bottle's processes unambiguous to find.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use anyhow::{Context as _, ensure};
use serde::{Deserialize, Serialize};

use crate::engine::Engine;
use crate::paths::{Paths, read_json, write_json};
use crate::renderer::Renderer;

/// How Windows threads wait on each other. Fixed when a bottle's server
/// starts, so everything in a running bottle shares one mode.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Sync {
    /// Mach semaphores. The fastest on a Mac.
    #[default]
    Msync,
    Esync,
    None,
}

impl Sync {
    pub const ALL: [Sync; 3] = [Sync::Msync, Sync::Esync, Sync::None];

    pub fn id(self) -> &'static str {
        match self {
            Sync::Msync => "msync",
            Sync::Esync => "esync",
            Sync::None => "none",
        }
    }

    pub fn from_id(id: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|s| s.id() == id)
    }

    /// Both variables, always, so nothing inherited can switch the other on.
    pub fn apply(self, env: &mut Env) {
        let flag = |on: bool| if on { "1" } else { "0" }.to_owned();
        env.insert("WINEMSYNC".into(), flag(self == Sync::Msync));
        env.insert("WINEESYNC".into(), flag(self == Sync::Esync));
    }

    pub fn of(env: &Env) -> Self {
        let on = |k: &str| env.get(k).is_some_and(|v| v == "1");
        if on("WINEMSYNC") {
            Sync::Msync
        } else if on("WINEESYNC") {
            Sync::Esync
        } else {
            Sync::None
        }
    }
}

pub type Env = BTreeMap<String, String>;

/// A program someone or a recipe added to a bottle.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Program {
    pub name: String,
    /// Inside `drive_c` with forward slashes, or a full Mac path.
    pub path: String,
    pub arguments: Vec<String>,
    pub environment: Env,
    pub renderer: Option<Renderer>,
}

/// The `WINEDLLOVERRIDES` entry that keeps Steam's overlay out of games.
pub const NO_STEAM_OVERLAY: &str = "gameoverlayrenderer,gameoverlayrenderer64=";

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Config {
    pub engine: String,
    /// `None` picks per game.
    pub renderer: Option<Renderer>,
    pub sync: Sync,
    pub environment: Env,
    /// `WINEDLLOVERRIDES` entries, such as `amd_ags_x64=`.
    pub dll_overrides: Vec<String>,
    /// Game recipe id → variables for that game only.
    pub game_environment: BTreeMap<String, Env>,
    /// Program file name → DXVK options.
    pub dxvk_config: BTreeMap<String, BTreeMap<String, String>>,
    pub hud: bool,
    pub avx: bool,
    /// Upscaling: games that offer DLSS get MetalFX instead.
    pub metalfx: bool,
    /// Steam's overlay. It hooks into how a game draws, which can leave the
    /// screen black, so Wine does not load it unless asked.
    pub steam_overlay: bool,
    /// 0 for no limit.
    pub fps_cap: u32,
    pub retina: bool,
    pub command_is_control: bool,
    pub recipes: BTreeSet<String>,
    pub programs: Vec<Program>,
    /// The registry values last written, to skip writing them again.
    pub registry_synced: String,
    pub ready: bool,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            engine: String::new(),
            renderer: None,
            sync: Sync::Msync,
            environment: Env::new(),
            dll_overrides: Vec::new(),
            game_environment: BTreeMap::new(),
            dxvk_config: BTreeMap::new(),
            hud: false,
            avx: true,
            metalfx: false,
            steam_overlay: false,
            fps_cap: 0,
            retina: false,
            command_is_control: true,
            recipes: BTreeSet::new(),
            programs: Vec::new(),
            registry_synced: String::new(),
            ready: false,
        }
    }
}

#[derive(Clone, Debug)]
pub struct Bottle {
    pub name: String,
    pub dir: PathBuf,
    pub config: Config,
}

/// Checks a bottle name, which is also a folder name.
pub fn check_name(name: &str) -> anyhow::Result<()> {
    ensure!(!name.is_empty(), "a bottle needs a name");
    ensure!(name.chars().count() <= 64, "that name is too long");
    ensure!(
        !name
            .chars()
            .any(|c| c.is_control() || r#"\/:*?"<>|"#.contains(c)),
        r#"a bottle name cannot contain \ / : * ? " < > or |"#
    );
    ensure!(
        name.trim() == name && !name.starts_with('.') && !name.ends_with('.'),
        "a bottle name cannot start or end with a dot or a space"
    );
    Ok(())
}

impl Bottle {
    pub fn new(paths: &Paths, name: &str, engine: &str) -> anyhow::Result<Self> {
        check_name(name)?;
        Ok(Self {
            name: name.to_owned(),
            dir: paths.bottles().join(name),
            config: Config {
                engine: engine.to_owned(),
                ..Config::default()
            },
        })
    }

    pub fn load(paths: &Paths, name: &str) -> anyhow::Result<Self> {
        check_name(name)?;
        let dir = paths.bottles().join(name);
        let config = read_json(&dir.join("bottle.json"))
            .with_context(|| format!("no bottle named {name}"))?;
        Ok(Self {
            name: name.to_owned(),
            dir,
            config,
        })
    }

    pub fn list(paths: &Paths) -> Vec<Bottle> {
        let mut bottles: Vec<_> = std::fs::read_dir(paths.bottles())
            .into_iter()
            .flatten()
            .flatten()
            .filter_map(|e| Self::load(paths, e.file_name().to_str()?).ok())
            .collect();
        bottles.sort_by_key(|b| b.name.to_lowercase());
        bottles
    }

    pub fn save(&self) -> anyhow::Result<()> {
        write_json(&self.dir.join("bottle.json"), &self.config)
    }

    pub fn prefix(&self) -> PathBuf {
        self.dir.join("prefix")
    }
    pub fn drive_c(&self) -> PathBuf {
        self.prefix().join("drive_c")
    }
    pub fn steam_dir(&self) -> PathBuf {
        self.drive_c().join("Program Files (x86)/Steam")
    }

    /// Where a program's file is on the Mac.
    pub fn program_path(&self, path: &str) -> PathBuf {
        if path.starts_with('/') {
            PathBuf::from(path)
        } else {
            crate::paths::join_windows(&self.drive_c(), path)
                .unwrap_or_else(|_| self.drive_c().join(path))
        }
    }

    /// The path as it goes in [`Program::path`].
    pub fn storage_path(&self, file: &Path) -> String {
        file.strip_prefix(self.drive_c())
            .unwrap_or(file)
            .to_string_lossy()
            .into_owned()
    }

    /// The path as Windows programs see it: `C:\…`, or `Z:\…` outside.
    pub fn windows_path(&self, file: &Path) -> String {
        let (drive, rest) = match file.strip_prefix(self.drive_c()) {
            Ok(rest) => ("C:\\", rest.to_owned()),
            Err(_) => ("Z:\\", file.strip_prefix("/").unwrap_or(file).to_owned()),
        };
        format!("{drive}{}", rest.to_string_lossy().replace('/', "\\"))
    }

    /// Everything a process in this bottle is started with, on top of the
    /// user's own environment.
    pub fn environment(
        &self,
        engine: &Engine,
        renderer: Renderer,
        extra: &Env,
    ) -> anyhow::Result<Env> {
        let c = &self.config;
        let (frameworks, renderers) = (engine.frameworks(), engine.renderers());
        let mut env: Env = engine
            .manifest
            .base_env
            .iter()
            .map(|(k, v)| {
                let v = v
                    .replace("${frameworks}", &frameworks.to_string_lossy())
                    .replace("${renderers}", &renderers.to_string_lossy());
                (k.clone(), v)
            })
            .collect();
        let mut set = |k: &str, v: &str| {
            env.insert(k.to_owned(), v.to_owned());
        };
        set("WINEPREFIX", &self.prefix().to_string_lossy());
        set("CX_FWD_COMPAT_GL_CTX", "1");
        set("MVK_CONFIG_LOG_LEVEL", "1");
        if c.hud {
            set("MTL_HUD_ENABLED", "1");
        }
        if c.avx {
            set("ROSETTA_ADVERTISE_AVX", "1");
        }
        env.entry("WINEDEBUG".into())
            .or_insert_with(|| "fixme-all".into());
        c.sync.apply(&mut env);

        // Order matters: later entries win, and `NAME+` puts its value first.
        let mut layers: Vec<Env> = vec![Env::from([(
            "WINEDLLOVERRIDES".to_owned(),
            // Wine would otherwise put Windows shortcuts on the Mac's desktop.
            std::iter::once("winemenubuilder.exe=d")
                .chain((!c.steam_overlay).then_some(NO_STEAM_OVERLAY))
                .chain(c.dll_overrides.iter().map(String::as_str))
                .collect::<Vec<_>>()
                .join(";"),
        )])];
        layers.push(renderer_environment(renderer, engine, c)?);
        layers.push(c.environment.clone());
        layers.push(extra.clone());
        for layer in layers {
            for (key, value) in layer {
                if let Some(key) = key.strip_suffix('+') {
                    let separator = if key == "WINEDLLOVERRIDES" { ";" } else { ":" };
                    let current = env.get(key).filter(|v| !v.is_empty());
                    let joined = match current {
                        Some(current) => format!("{value}{separator}{current}"),
                        None => value,
                    };
                    env.insert(key.to_owned(), joined);
                } else {
                    env.insert(key, value);
                }
            }
        }

        // Smooths the crackle Rosetta's timing causes in some games' audio.
        if env.get("HB_AUDIOBUF").map(String::as_str) != Some("0")
            && let Some(library) = engine.audio_library()
        {
            env.insert(
                "DYLD_INSERT_LIBRARIES".into(),
                library.to_string_lossy().into_owned(),
            );
        }
        // Fast x87 maths for the old games whose recipe asks for it.
        if env.get("HB_X87SIDECAR").map(String::as_str) == Some("1")
            && let Some(sidecar) = engine.x87_sidecar()
        {
            env.insert(
                "ROSETTA_X87_PATH".into(),
                sidecar.to_string_lossy().into_owned(),
            );
        }
        Ok(env)
    }

    /// Writes `dxvk.conf`, which the environment points DXVK at.
    pub fn write_dxvk_config(&self) -> anyhow::Result<()> {
        // Every frame drawn in advance shows an input that is a frame older.
        let mut text = "dxgi.maxFrameLatency = 1\nd3d9.maxFrameLatency = 1\n".to_owned();
        for (program, options) in &self.config.dxvk_config {
            text.push_str(&format!("[{program}]\n"));
            for (key, value) in options {
                text.push_str(&format!("{key} = {value}\n"));
            }
        }
        let dir = self.drive_c().join("arak");
        std::fs::create_dir_all(dir.join("logs"))?;
        let file = dir.join("dxvk.conf");
        if std::fs::read_to_string(&file).ok().as_deref() != Some(&text) {
            std::fs::write(file, text)?;
        }
        Ok(())
    }
}

fn join_paths(parts: &[PathBuf]) -> String {
    parts
        .iter()
        .map(|p| p.to_string_lossy())
        .collect::<Vec<_>>()
        .join(":")
}

/// What selects and tunes a graphics layer.
fn renderer_environment(
    renderer: Renderer,
    engine: &Engine,
    config: &Config,
) -> anyhow::Result<Env> {
    let mut env = Env::new();
    if renderer == Renderer::Wined3d {
        return Ok(env);
    }
    let mut set = |k: &str, v: String| {
        env.insert(k.to_owned(), v);
    };
    let dir = |name: &str| engine.renderer_dir(name);
    let own = dir(renderer.id()).with_context(|| {
        format!(
            "{} is not part of {}",
            renderer.label(),
            engine.manifest.display_name
        )
    })?;
    let wined3d9 = engine.manifest.direct3d9.as_deref() == Some("wined3d");
    // Direct3D 9 through DXVK, from whichever build the engine carries.
    let d9vk = ["d9vk-modern", "d9vk"].into_iter().find_map(dir);
    let mut overlays: Vec<PathBuf> = Vec::new();

    set("DXVK_CONFIG_FILE", r"C:\arak\dxvk.conf".into());
    set("DXVK_LOG_PATH", r"C:\arak\logs".into());
    set("DXMT_LOG_PATH", r"C:\arak\logs".into());

    match renderer {
        Renderer::Wined3d => unreachable!("returned above"),
        Renderer::Dxmt => overlays.push(own.join("wine")),
        Renderer::D3dmetal => {
            if let Some((shim, real)) = engine.d3d12_shim() {
                overlays.push(shim);
                set(
                    "HB_D3D12_REAL",
                    format!("Z:{}", real.to_string_lossy().replace('/', "\\")),
                );
            }
            overlays.push(own.join("wine"));
            // D3DMetal is 64-bit only: 32-bit programs fall through to DXMT.
            overlays.extend(dir("dxmt").map(|d| d.join("wine")));
            let external = own.join("external").to_string_lossy().into_owned();
            set("CX_D3DMETALPATH", external.clone());
            set("DYLD_FALLBACK_LIBRARY_PATH+", external.clone());
            set("DYLD_FALLBACK_FRAMEWORK_PATH+", external);
        }
        Renderer::Dxvk => {
            overlays.extend(d9vk.as_ref().map(|d| d.join("wine")));
            overlays.push(own.join("wine"));
            let d3d9 = if d9vk.is_some() { "d3d9," } else { "" };
            set(
                "WINEDLLOVERRIDES+",
                format!("dxgi,{d3d9}d3d10core,d3d11=n,b"),
            );
        }
        Renderer::Vkd3d => {
            overlays.push(own.join("wine"));
            // MoltenVK lacks features both libraries insist on; these turn the
            // refusals into warnings.
            set("VKD3D_RELAX_DEVICE_CAPS", "1".into());
            set("DXVK_RELAX_FEATURES", "1".into());
            set("VKD3D_FEATURE_LEVEL", "12_0".into());
            set("VKD3D_SHADER_MODEL", "6_6".into());
            set("VKD3D_SHADER_CACHE_PATH", r"C:\arak\vkd3d".into());
            set(
                "WINEDLLOVERRIDES+",
                "dxgi,d3d11,d3d10core,d3d12,d3d12core=n,b".into(),
            );
        }
    }
    if renderer != Renderer::Dxvk && !wined3d9 {
        overlays.extend(d9vk.map(|d| d.join("wine")));
    }

    let cap = config.fps_cap;
    if cap > 0 {
        match renderer {
            Renderer::Dxvk | Renderer::Vkd3d => set("DXVK_FRAME_RATE", cap.to_string()),
            _ => set("DXMT_CONFIG", format!("d3d11.preferredMaxFrameRate={cap};")),
        }
        if renderer == Renderer::D3dmetal {
            set("D3DM_MAX_FPS", cap.to_string());
        }
    }

    if config.metalfx {
        match renderer {
            Renderer::Dxmt => {
                set("DXMT_ENABLE_NVEXT", "1".into());
                set("WINEDLLOVERRIDES+", "nvapi64,nvngx=n,b".into());
            }
            Renderer::D3dmetal => {
                set("D3DM_ENABLE_METALFX", "1".into());
                if let Some(alias) = metalfx_overlay(engine, &own) {
                    set(
                        "D3DM_NVNGX_PATH",
                        format!(
                            "Z:{}",
                            alias
                                .join(engine.windows_dir())
                                .to_string_lossy()
                                .replace('/', "\\")
                        ),
                    );
                    overlays.insert(0, alias);
                    set("WINEDLLOVERRIDES+", "nvapi64,nvngx=n,b".into());
                }
            }
            _ => {}
        }
    }
    set("WINEDLLPATH_PREPEND", join_paths(&overlays));
    Ok(env)
}

/// D3DMetal ships its DLSS stand-in under a descriptive name; games look for
/// NVIDIA's. This lays links under those names out in an overlay of its own.
fn metalfx_overlay(engine: &Engine, d3dmetal: &Path) -> Option<PathBuf> {
    let (windows, unix) = (engine.windows_dir(), engine.unix_dir());
    let source = d3dmetal.join("wine");
    let dll = source.join(windows).join("nvngx-on-metalfx.dll");
    if !dll.exists() {
        return None;
    }
    let overlay = engine.root.join("renderers/.metalfx");
    let mut links = vec![
        (dll.clone(), overlay.join(windows).join("nvngx.dll")),
        (dll, overlay.join(windows).join("_nvngx.dll")),
    ];
    let so = source.join(unix).join("nvngx-on-metalfx.so");
    if so.exists() {
        links.push((so.clone(), overlay.join(unix).join("nvngx.so")));
        links.push((so, overlay.join(unix).join("_nvngx.so")));
    }
    for (target, link) in links {
        crate::engine::symlink(&target, &link).ok()?;
    }
    Some(overlay)
}

/// Splits typed arguments the way Windows does: spaces separate, double
/// quotes group, `\"` is a quote.
pub fn split_arguments(line: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut current: Option<String> = None;
    let mut quoted = false;
    let mut chars = line.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '\\' if chars.peek() == Some(&'"') => {
                chars.next();
                current.get_or_insert_default().push('"');
            }
            '"' => {
                quoted = !quoted;
                current.get_or_insert_default();
            }
            ' ' | '\t' if !quoted => out.extend(current.take()),
            c => current.get_or_insert_default().push(c),
        }
    }
    out.extend(current);
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::engine::tests::fake;

    fn bottle(dir: &Path) -> Bottle {
        Bottle::new(&Paths::new(dir), "Main", "e").unwrap()
    }

    #[test]
    fn names() {
        for good in ["Main", "Älteres Spiel", "a.b"] {
            assert!(check_name(good).is_ok(), "{good}");
        }
        for bad in ["", "a/b", "..", ".x", "x.", " x", "a:b", "a\nb"] {
            assert!(check_name(bad).is_err(), "{bad:?}");
        }
        assert!(check_name(&"x".repeat(65)).is_err());
    }

    #[test]
    fn saves_and_lists() {
        let dir = tempfile::tempdir().unwrap();
        let mut b = bottle(dir.path());
        b.config.renderer = Some(Renderer::Dxvk);
        b.save().unwrap();
        let paths = Paths::new(dir.path());
        let all = Bottle::list(&paths);
        assert_eq!(all.len(), 1);
        assert_eq!(all[0].config.renderer, Some(Renderer::Dxvk));
    }

    #[test]
    fn windows_paths() {
        let b = bottle(Path::new("/home"));
        assert_eq!(
            b.windows_path(&b.drive_c().join("Games/x.exe")),
            r"C:\Games\x.exe"
        );
        assert_eq!(
            b.windows_path(Path::new("/Users/a/x.exe")),
            r"Z:\Users\a\x.exe"
        );
        assert_eq!(
            b.storage_path(&b.drive_c().join("Games/x.exe")),
            "Games/x.exe"
        );
    }

    #[test]
    fn dxmt_environment() {
        let dir = tempfile::tempdir().unwrap();
        let engine = fake(dir.path(), &["dxmt", "d9vk"]);
        let mut b = bottle(dir.path());
        b.config.fps_cap = 60;
        b.config.dll_overrides = vec!["amd_ags_x64=".into()];
        let env = b
            .environment(
                &engine,
                Renderer::Dxmt,
                &Env::from([("A".into(), "1".into())]),
            )
            .unwrap();
        // This engine keeps Direct3D 9 on Wine's own, so d9vk stays out.
        assert!(env["WINEDLLPATH_PREPEND"].ends_with("renderers/dxmt/wine"));
        assert_eq!(
            env["WINEDLLOVERRIDES"],
            "winemenubuilder.exe=d;gameoverlayrenderer,gameoverlayrenderer64=;amd_ags_x64="
        );
        b.config.steam_overlay = true;
        let with = b.environment(&engine, Renderer::Dxmt, &Env::new()).unwrap();
        assert!(!with["WINEDLLOVERRIDES"].contains("gameoverlay"));
        assert_eq!((&*env["WINEMSYNC"], &*env["WINEESYNC"]), ("1", "0"));
        assert_eq!(env["DXMT_CONFIG"], "d3d11.preferredMaxFrameRate=60;");
        assert!(env["DYLD_FALLBACK_LIBRARY_PATH"].starts_with(&*dir.path().to_string_lossy()));
        assert_eq!(env["A"], "1");
        assert!(!env.values().any(|v| v.contains("${")));
        assert!(!env.keys().any(|k| k.ends_with('+')));
    }

    #[test]
    fn d3dmetal_and_dxvk_environment() {
        let dir = tempfile::tempdir().unwrap();
        let engine = fake(dir.path(), &["dxmt", "d9vk", "dxvk", "d3dmetal"]);
        let b = bottle(dir.path());
        let env = b
            .environment(&engine, Renderer::D3dmetal, &Env::new())
            .unwrap();
        let overlays: Vec<_> = env["WINEDLLPATH_PREPEND"].split(':').collect();
        assert_eq!(overlays.len(), 2);
        assert!(overlays[0].ends_with("d3dmetal/wine") && overlays[1].ends_with("dxmt/wine"));
        assert!(env["DYLD_FALLBACK_LIBRARY_PATH"].starts_with(&env["CX_D3DMETALPATH"]));

        let env = b.environment(&engine, Renderer::Dxvk, &Env::new()).unwrap();
        assert!(env["WINEDLLPATH_PREPEND"].contains("d9vk/wine:"));
        assert_eq!(
            env["WINEDLLOVERRIDES"],
            "dxgi,d3d9,d3d10core,d3d11=n,b;winemenubuilder.exe=d;gameoverlayrenderer,gameoverlayrenderer64="
        );
        assert!(
            b.environment(&engine, Renderer::Vkd3d, &Env::new())
                .is_err()
        );
        let plain = b
            .environment(&engine, Renderer::Wined3d, &Env::new())
            .unwrap();
        assert!(!plain.contains_key("WINEDLLPATH_PREPEND"));
    }

    #[test]
    fn arguments() {
        assert_eq!(
            split_arguments(r#" -w  "C:\My Games" -n=\"q\" "" "#),
            ["-w", r"C:\My Games", r#"-n="q""#, ""]
        );
        assert!(split_arguments("  ").is_empty());
    }
}
