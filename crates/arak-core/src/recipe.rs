//! Recipes: known fixes for a game, launchers to install, and Windows
//! components, as data.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::time::Duration;

use anyhow::{Context as _, bail, ensure};
use serde::Deserialize;

use crate::bottle::{Env, Program, Sync};
use crate::download;
use crate::paths::join_windows;
use crate::renderer::Renderer;
use crate::system;
use crate::task::Task;
use crate::wine::{Launch, Processes, RegValue, Runner};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    Game,
    Launcher,
    Tweak,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Recipe {
    pub id: String,
    pub kind: Kind,
    pub title: String,
    #[serde(default)]
    requires: Option<Vec<String>>,
    #[serde(default)]
    pub renderer: Option<Renderer>,
    /// The engine it was tested on.
    #[serde(default)]
    pub engine: Option<String>,
    /// Changes something a player should choose, so never applied unasked.
    #[serde(default)]
    pub opt_in: bool,
    pub steps: Vec<Step>,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(tag = "type", rename_all = "lowercase")]
pub enum Step {
    Note {
        text: String,
    },
    Environment {
        name: String,
        value: String,
    },
    #[serde(rename_all = "camelCase")]
    Registry {
        key: String,
        name: String,
        value_type: String,
        data: String,
    },
    Installer {
        url: String,
        sha256: Option<String>,
        #[serde(default)]
        arguments: Vec<String>,
        label: String,
        #[serde(default)]
        msi: bool,
    },
    Sync {
        sync: Sync,
    },
    Winetricks {
        verbs: Vec<String>,
        #[serde(default)]
        slow: Option<String>,
    },
    Pin {
        pin: Program,
    },
    Renderer {
        renderer: Renderer,
    },
    File {
        path: String,
        contents: String,
    },
    DllOverride {
        value: String,
    },
    #[serde(rename_all = "camelCase")]
    Copy {
        from: String,
        to: String,
        #[serde(default)]
        as_native: bool,
    },
    Winver {
        winver: String,
    },
    DxvkConfig {
        exe: String,
        options: BTreeMap<String, String>,
    },
}

/// Every recipe built into the app.
pub fn all() -> &'static [Recipe] {
    static ALL: OnceLock<Vec<Recipe>> = OnceLock::new();
    ALL.get_or_init(|| {
        serde_json::from_str(include_str!("../data/recipes.json"))
            .expect("bundled recipes are checked by tests")
    })
}

pub fn find(id: &str) -> Option<&'static Recipe> {
    all().iter().find(|r| r.id == id)
}

impl Recipe {
    pub fn notes(&self) -> impl Iterator<Item = &str> {
        self.steps.iter().filter_map(|s| match s {
            Step::Note { text } => Some(text.as_str()),
            _ => None,
        })
    }

    /// One line on what a launcher or component is for.
    pub fn summary(&self) -> &'static str {
        match self.id.as_str() {
            "steam" => "Games you own on Steam start through it.",
            "battle-net" => "For Blizzard's games. Its installer asks where to go.",
            "ea-app" => {
                "For EA's games, including those bought on Steam and Epic. The least reliable of these."
            }
            "rockstar" => "For Grand Theft Auto and Red Dead Redemption. It can stop on its logo.",
            "ubisoft-connect" => "For Ubisoft's games. Turn its overlay off in its settings.",
            "vcrun2022" => "Fixes “Visual C++ runtime” errors when a game starts.",
            "dotnet48" => "For launchers and tools built on .NET. Takes 20 to 40 minutes.",
            "corefonts" => "Fixes menus that show no text.",
            "fakejapanese" => "Fixes Japanese text that shows as boxes.",
            "d3dx9" => "Fixes black or missing parts in Direct3D 9 games.",
            "xact" => "Fixes silence in some older games.",
            "physx" => "For games from 2007 to 2011 that stop without it.",
            "concrt140-native" => "Fixes crashes in a few recent games, such as Forza Horizon 6.",
            "controller-sdl" => "Fixes a controller that shows up twice, or does not rumble.",
            "flight-controls-raw-hid" => {
                "Reads Honeycomb yokes, throttles and pedals as Windows does."
            }
            _ => "",
        }
    }

    /// Components the game does not work without. Launchers it lists only say
    /// where the game comes from.
    fn components(&self) -> impl Iterator<Item = &'static Recipe> {
        self.requires
            .iter()
            .flatten()
            .filter_map(|id| find(id))
            .filter(|r| r.kind == Kind::Tweak)
    }

    /// The renderer a game's recipe asks for.
    pub fn wanted_renderer(&self) -> Option<Renderer> {
        self.steps
            .iter()
            .find_map(|s| match s {
                Step::Renderer { renderer } => Some(*renderer),
                _ => None,
            })
            .or(self.renderer.filter(|_| self.kind == Kind::Game))
    }

    /// Whether this engine is from another line than the recipe was made on.
    pub fn prefers_other_engine(&self, engine: &str) -> bool {
        let line = |id: &str| id.rsplit_once("-r").map(|(l, _)| l.to_owned());
        self.engine
            .as_deref()
            .is_some_and(|wanted| !wanted.starts_with("arm64") && line(wanted) != line(engine))
    }
}

/// The components people install by hand, for old games.
pub fn components() -> impl Iterator<Item = &'static Recipe> {
    all().iter().filter(|r| r.kind == Kind::Tweak)
}

/// Other stores' launchers.
pub fn launchers() -> impl Iterator<Item = &'static Recipe> {
    all()
        .iter()
        .filter(|r| r.kind == Kind::Launcher && r.id != "steam")
}

/// `n`, `b`, `native,builtin`, `d` or nothing, for each named DLL.
fn is_dll_override(value: &str) -> bool {
    value.split_once('=').is_some_and(|(names, order)| {
        !names.is_empty()
            && names
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || "_.,-+ *".contains(c))
            && order.split(',').all(|o| {
                matches!(
                    o.trim(),
                    "" | "n" | "b" | "d" | "native" | "builtin" | "disabled"
                )
            })
    })
}

impl Runner {
    /// Applies a recipe and what it needs. Doing it twice changes nothing.
    pub async fn apply(
        &mut self,
        recipe: &Recipe,
        http: &reqwest::Client,
        task: &Task,
    ) -> anyhow::Result<()> {
        for component in recipe.components() {
            if !self.bottle.config.recipes.contains(&component.id) {
                Box::pin(self.apply(component, http, task)).await?;
            }
        }
        task.set_phase(format!("Setting up {}", recipe.title));
        task.set_total(0);
        let mut registry = Vec::new();
        let game = recipe.kind == Kind::Game;
        for step in &recipe.steps {
            task.check()?;
            match step {
                Step::Note { .. } | Step::Renderer { .. } => {}
                Step::Environment { name, value } => {
                    // A game's variable is only the game's.
                    let env = if game {
                        self.bottle
                            .config
                            .game_environment
                            .entry(recipe.id.clone())
                            .or_default()
                    } else {
                        &mut self.bottle.config.environment
                    };
                    env.insert(name.clone(), value.clone());
                }
                Step::Registry {
                    key,
                    name,
                    value_type,
                    data,
                } => registry.push(RegValue::parse(key, name, value_type, data)?),
                Step::Installer {
                    url,
                    sha256,
                    arguments,
                    label,
                    msi,
                } => {
                    self.recipe_installer(
                        url,
                        sha256.as_deref(),
                        arguments,
                        label,
                        *msi,
                        http,
                        task,
                    )
                    .await?;
                }
                Step::Sync { sync } => self.bottle.config.sync = *sync,
                Step::Winetricks { verbs, slow } => {
                    if let Some(slow) = slow {
                        task.log(slow.clone());
                    }
                    self.winetricks(verbs, task).await?;
                }
                Step::Pin { pin } => {
                    if !self
                        .bottle
                        .config
                        .programs
                        .iter()
                        .any(|p| p.path == pin.path)
                    {
                        self.bottle.config.programs.push(pin.clone());
                    }
                }
                Step::File { path, contents } => {
                    let file = join_windows(&self.bottle.drive_c(), path)?;
                    crate::paths::write_atomic(&file, contents.as_bytes(), false)?;
                }
                Step::DllOverride { value } => {
                    ensure!(is_dll_override(value), "bad DLL override {value:?}");
                    if !self.bottle.config.dll_overrides.contains(value) {
                        self.bottle.config.dll_overrides.push(value.clone());
                    }
                }
                Step::Copy {
                    from,
                    to,
                    as_native,
                } => {
                    let source = crate::paths::join_inside(&self.engine.root, from)?;
                    let dest = join_windows(&self.bottle.drive_c(), to)?;
                    let mut data = std::fs::read(&source)
                        .with_context(|| format!("the engine has no {from}"))?;
                    if *as_native {
                        clear_builtin_mark(&mut data);
                    }
                    crate::paths::write_atomic(&dest, &data, false)?;
                }
                Step::Winver { winver } => self.set_windows_version(winver, task).await?,
                Step::DxvkConfig { exe, options } => {
                    self.bottle
                        .config
                        .dxvk_config
                        .insert(exe.clone(), options.clone());
                }
            }
        }
        self.write_registry(&registry, task).await?;
        if recipe.kind == Kind::Launcher {
            let program = recipe.steps.iter().find_map(|s| match s {
                Step::Pin { pin } => Some(pin),
                _ => None,
            });
            if let Some(program) = program {
                ensure!(
                    self.bottle.program_path(&program.path).exists(),
                    "{} was not installed: its installer ended without {}",
                    recipe.title,
                    program.path
                );
            }
        }
        self.bottle.config.recipes.insert(recipe.id.clone());
        self.bottle.save()
    }

    #[expect(clippy::too_many_arguments)]
    async fn recipe_installer(
        &self,
        url: &str,
        sha256: Option<&str>,
        arguments: &[String],
        label: &str,
        msi: bool,
        http: &reqwest::Client,
        task: &Task,
    ) -> anyhow::Result<()> {
        ensure!(
            url.starts_with("https://"),
            "installers must come over https"
        );
        let extension = if msi { "msi" } else { "exe" };
        let file = self.paths.downloads().join(format!("{label}.{extension}"));
        task.set_phase(format!("Downloading {label}"));
        if sha256.is_none() {
            // Vendors replace these in place, so a kept copy may be stale.
            let _ = std::fs::remove_file(&file);
        }
        download::fetch(http, url, &file, sha256, task).await?;
        task.set_phase(format!("Running {label}"));
        task.set_total(0);
        self.install_program(&file, arguments, task).await?;
        let _ = std::fs::remove_file(file);
        Ok(())
    }

    /// Runs an installer, then ends what it left running, so the next start
    /// is a clean one with the bottle's real settings.
    pub async fn install_program(
        &self,
        file: &Path,
        arguments: &[String],
        task: &Task,
    ) -> anyhow::Result<()> {
        let is_msi = file
            .extension()
            .is_some_and(|e| e.eq_ignore_ascii_case("msi"));
        let path = file.to_string_lossy().into_owned();
        let mut command = if is_msi {
            let mut c = vec![
                "msiexec".to_owned(),
                "/i".into(),
                self.bottle.windows_path(file),
            ];
            if arguments.is_empty() {
                c.push("/qb".into());
            }
            c
        } else {
            vec![path]
        };
        command.extend(arguments.iter().cloned());
        let prefix = self.bottle.prefix();
        let was_idle = Processes::scan(&prefix).programs().is_empty();
        let launch = Launch {
            command,
            label: file
                .file_stem()
                .unwrap_or_default()
                .to_string_lossy()
                .into_owned(),
            working_dir: file.parent().map(Path::to_owned),
            ..Launch::default()
        };
        let outcome = self.run(&launch, task).await?;
        if was_idle {
            // Helpers may still be finishing the job.
            for _ in 0..60 {
                if Processes::scan(&prefix).programs().is_empty() {
                    break;
                }
                task.check()?;
                tokio::time::sleep(Duration::from_secs(1)).await;
            }
            self.stop().await?;
        }
        ensure!(
            outcome.installer_succeeded(),
            "the installer ended with code {}. Its log is {}",
            outcome.status,
            outcome.log.display()
        );
        Ok(())
    }

    /// Runs winetricks for components that need more than files.
    pub async fn winetricks(&self, verbs: &[String], task: &Task) -> anyhow::Result<()> {
        ensure!(
            verbs.iter().all(|v| v
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || "_=-.".contains(c))),
            "bad winetricks verb"
        );
        let winetricks = self.engine.winetricks();
        ensure!(winetricks.exists(), "this engine has no winetricks");
        // It waits for every program in the bottle to end before finishing.
        let processes = Processes::scan(&self.bottle.prefix());
        if processes.is_running() {
            let others: Vec<_> = processes
                .programs()
                .iter()
                .map(|p| p.name())
                .filter(|n| !n.starts_with("steam"))
                .collect();
            if let Some(first) = others.first() {
                bail!(
                    "{first} is running in {}. Quit it first, then try again",
                    self.bottle.name
                );
            }
            self.stop().await?;
        }
        let tools = self.tool_shims()?;
        let mut env = self.bottle.environment(
            &self.engine,
            Renderer::Wined3d,
            &Env::from([("HB_AUDIOBUF".into(), "0".into())]),
        )?;
        // macOS drops DYLD_* when a system program such as bash starts, so
        // the wrapper below puts them back in front of Wine.
        for key in ["DYLD_FALLBACK_LIBRARY_PATH", "DYLD_FALLBACK_FRAMEWORK_PATH"] {
            if let Some(value) = env.get(key).cloned() {
                env.insert(format!("ARAK_{key}"), value);
            }
        }
        let path = |p: PathBuf| p.to_string_lossy().into_owned();
        env.insert("ARAK_WINE".into(), path(self.engine.wine()));
        env.insert("ARAK_WINESERVER".into(), path(self.engine.wineserver()));
        // Everything runs through the wrappers. The `_BIN` ones are only looked
        // at, to learn what kind of Wine this is, so they name the programs.
        for (key, file) in [
            ("WINE", tools.join("wine")),
            ("WINE64", tools.join("wine")),
            ("WINESERVER", tools.join("wineserver")),
            ("WINE_BIN", self.engine.wine()),
            ("WINESERVER_BIN", self.engine.wineserver()),
        ] {
            env.insert(key.into(), path(file));
        }
        env.insert(
            "PATH".into(),
            format!(
                "{}:/opt/homebrew/bin:/usr/bin:/bin:/usr/sbin:/sbin",
                tools.display()
            ),
        );
        env.insert(
            "W_CACHE".into(),
            path(self.paths.downloads().join("winetricks")),
        );

        task.set_phase(format!("Installing {}", verbs.join(", ")));
        let log = self
            .paths
            .logs()
            .join(format!("{}-winetricks-{}.log", system::now(), verbs[0]));
        std::fs::create_dir_all(self.paths.logs())?;
        let file = std::fs::File::create(&log)?;
        let mut child = tokio::process::Command::new("/bin/bash")
            .arg(&winetricks)
            .arg("--unattended")
            .args(verbs)
            .envs(&env)
            .process_group(0)
            .stdin(std::process::Stdio::null())
            .stdout(file.try_clone()?)
            .stderr(file)
            .spawn()?;
        let status = tokio::select! {
            status = child.wait() => status?,
            () = task.token().cancelled() => {
                let _ = child.kill().await;
                self.stop().await?;
                bail!(crate::task::Cancelled)
            }
        };
        self.stop().await?;
        ensure!(
            status.success(),
            "installing {} failed. Its log is {}",
            verbs.join(", "),
            log.display()
        );
        Ok(())
    }

    /// A folder of small tools for winetricks: Wine with its library paths,
    /// `cabextract`, which macOS does not have and Arak does itself, and
    /// `lipo`, which on a Mac without developer tools asks to install them.
    /// winetricks only uses it to learn what Wine was built for.
    fn tool_shims(&self) -> anyhow::Result<PathBuf> {
        use std::os::unix::fs::PermissionsExt as _;
        let dir = self.paths.tools();
        std::fs::create_dir_all(&dir)?;
        let restore = "export DYLD_FALLBACK_LIBRARY_PATH=\"$ARAK_DYLD_FALLBACK_LIBRARY_PATH\"\n\
                       export DYLD_FALLBACK_FRAMEWORK_PATH=\"$ARAK_DYLD_FALLBACK_FRAMEWORK_PATH\"\n";
        let wrap = |variable| format!("{restore}exec \"${variable}\" \"$@\"");
        for (name, script) in [
            ("wine", wrap("ARAK_WINE")),
            ("wineserver", wrap("ARAK_WINESERVER")),
            ("lipo", "echo x86_64".to_owned()),
        ] {
            let file = dir.join(name);
            crate::paths::write_atomic(&file, format!("#!/bin/sh\n{script}\n").as_bytes(), false)?;
            std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o755))?;
        }
        crate::engine::symlink(&std::env::current_exe()?, &dir.join("cabextract"))?;
        Ok(dir)
    }
}

/// Wine marks its own DLLs so an "n,b" order skips them. Blanking the mark
/// makes a copy count as native.
fn clear_builtin_mark(data: &mut [u8]) {
    const MARK: &[u8] = b"Wine builtin DLL\0";
    if let Some(slot) = data.get_mut(0x40..0x40 + MARK.len())
        && slot == MARK
    {
        slot.fill(0);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn everything_offered_says_what_it_is_for() {
        for r in components().chain(launchers()) {
            assert!(!r.summary().is_empty(), "{} has no summary", r.id);
        }
    }
    use crate::engine::Manifest;

    #[test]
    fn every_recipe_is_usable() {
        assert!(all().len() > 60);
        for r in all() {
            for id in r.requires.iter().flatten() {
                assert!(find(id).is_some(), "{} needs unknown {id}", r.id);
            }
            for step in &r.steps {
                match step {
                    Step::Registry {
                        key,
                        name,
                        value_type,
                        data,
                    } => {
                        let v = RegValue::parse(key, name, value_type, data).unwrap();
                        crate::wine::reg_file(&[v]).unwrap();
                    }
                    Step::DllOverride { value } => assert!(is_dll_override(value), "{value}"),
                    Step::Installer { url, .. } => assert!(url.starts_with("https://")),
                    Step::File { path, .. } | Step::Copy { to: path, .. } => {
                        crate::paths::join_inside(Path::new("/"), path).unwrap();
                    }
                    _ => {}
                }
            }
        }
        assert!(launchers().count() >= 4 && components().count() >= 8);
    }

    #[test]
    fn engine_lines() {
        let current = &Manifest::catalogue((26, 0))[0].id;
        let recipe = |engine: &str| Recipe {
            engine: Some(engine.into()),
            ..find("steam").unwrap().clone()
        };
        assert!(!recipe("x64-crossover26.3-r7").prefers_other_engine(current));
        assert!(recipe("x64-sikarugir10.0_6-r5").prefers_other_engine(current));
        assert!(!recipe("arm64-wine11.18-r6").prefers_other_engine(current));
    }

    #[tokio::test]
    async fn applies_game_steps_once() {
        let dir = tempfile::tempdir().unwrap();
        let mut runner = crate::wine::tests::scripted(dir.path(), "exit 0");
        let recipe: Recipe = serde_json::from_value(serde_json::json!({
            "id": "g", "kind": "game", "title": "G", "requires": ["steam"], "steps": [
                {"type": "environment", "name": "A", "value": "1"},
                {"type": "dlloverride", "value": "x=n,b"},
                {"type": "file", "path": "Games/a.txt", "contents": "hi"},
                {"type": "registry", "key": "HKCU\\S", "name": "n", "valueType": "REG_SZ", "data": "y"},
                {"type": "renderer", "renderer": "d3dmetal"}
            ]
        }))
        .unwrap();
        let http = download::http_client().unwrap();
        for _ in 0..2 {
            runner
                .apply(&recipe, &http, &Task::detached())
                .await
                .unwrap();
        }
        let c = &runner.bottle.config;
        assert_eq!(c.game_environment["g"]["A"], "1");
        assert!(c.environment.is_empty() && c.renderer.is_none());
        assert_eq!(c.dll_overrides, ["x=n,b"]);
        assert_eq!(
            std::fs::read(runner.bottle.drive_c().join("Games/a.txt")).unwrap(),
            b"hi"
        );
        assert_eq!(recipe.wanted_renderer(), Some(Renderer::D3dmetal));
    }

    #[tokio::test]
    async fn winetricks_finds_its_tools() {
        let dir = tempfile::tempdir().unwrap();
        let runner = crate::wine::tests::scripted(dir.path(), "echo \"wine $1\"");
        let script = r#"
            set -e
            test "$1 $2" = "--unattended corefonts"
            test "$("$WINE" a) $("$WINE64" b)" = "wine a wine b"
            "$WINESERVER" -w
            test "$WINE_BIN" = "$ARAK_WINE" && test "$WINESERVER_BIN" = "$ARAK_WINESERVER"
            test "$(lipo -archs "$WINE_BIN")" = x86_64
            command -v cabextract
        "#;
        std::fs::create_dir_all(runner.engine.winetricks().parent().unwrap()).unwrap();
        std::fs::write(runner.engine.winetricks(), script).unwrap();
        let verbs = |v: &str| vec![v.to_owned()];
        let task = Task::detached();
        runner.winetricks(&verbs("corefonts"), &task).await.unwrap();
        assert!(runner.winetricks(&verbs("other"), &task).await.is_err());
        assert!(runner.winetricks(&verbs("a b"), &task).await.is_err());
    }

    #[test]
    fn builtin_mark() {
        let mut dll = vec![1u8; 0x80];
        dll[0x40..0x51].copy_from_slice(b"Wine builtin DLL\0");
        clear_builtin_mark(&mut dll);
        assert!(dll[0x40..0x51].iter().all(|b| *b == 0) && dll[0x51] == 1);
    }
}
