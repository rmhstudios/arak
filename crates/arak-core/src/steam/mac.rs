//! The Mac's own Steam, for Windows games that use it in place of the Windows
//! client. It is not changed in any way: the engine's bridge loads the library
//! it brings for Mac games.

use std::path::{Path, PathBuf};
use std::time::Duration;

use anyhow::{Context, ensure};

use crate::bottle::Bottle;
use crate::engine::Engine;

/// What the engine's `steam.exe` ends with when it waited in vain.
pub const NOT_SIGNED_IN: i32 = 75;

pub struct MacSteam {
    app: PathBuf,
    /// Where its `steamclient.dylib` is.
    library: PathBuf,
}

impl MacSteam {
    pub fn find() -> anyhow::Result<Self> {
        let home = directories::BaseDirs::new().context("no home folder")?;
        let applications = [
            PathBuf::from("/Applications"),
            home.home_dir().join("Applications"),
        ];
        Self::find_in(&applications, &home.data_dir().join("Steam"))
    }

    fn find_in(applications: &[PathBuf], data: &Path) -> anyhow::Result<Self> {
        let app = applications
            .iter()
            .map(|a| a.join("Steam.app"))
            .find(|a| a.is_dir())
            .context("install Steam for Mac from store.steampowered.com first")?;
        // The app in Applications only fetches and starts this one.
        let library = data.join("Steam.AppBundle/Steam/Contents/MacOS");
        ensure!(
            library.join("steamclient.dylib").exists(),
            "open Steam on this Mac once and sign in"
        );
        Ok(Self { app, library })
    }

    /// Starts it without a window. Whether it was not running yet.
    pub async fn start(&self) -> anyhow::Result<bool> {
        if is_running().await {
            return Ok(false);
        }
        let started = tokio::process::Command::new("/usr/bin/open")
            .args(["-g", "-j", "-a"])
            .arg(&self.app)
            .args(["--args", "-silent"])
            .status()
            .await?;
        ensure!(started.success(), "Steam does not open");
        Ok(true)
    }

    /// Shows its window, to sign in.
    pub fn show(&self) {
        let _ = crate::system::open(&self.app.to_string_lossy());
    }

    /// What the bridge reads.
    pub fn environment(&self, app_id: u32) -> [(String, String); 4] {
        [
            ("ARAK_MAC_STEAM".into(), "1".into()),
            (
                "STEAM_COMPAT_CLIENT_INSTALL_PATH".into(),
                self.library.to_string_lossy().into_owned(),
            ),
            ("SteamAppId".into(), app_id.to_string()),
            ("SteamGameId".into(), app_id.to_string()),
        ]
    }
}

async fn process() -> Option<i32> {
    let found = tokio::process::Command::new("/usr/bin/pgrep")
        .args(["-x", "steam_osx"])
        .output()
        .await
        .ok()?;
    String::from_utf8(found.stdout)
        .ok()?
        .lines()
        .next()?
        .parse()
        .ok()
}

async fn is_running() -> bool {
    process().await.is_some()
}

async fn ends_within(seconds: u64) -> bool {
    for _ in 0..seconds * 2 {
        if !is_running().await {
            return true;
        }
        tokio::time::sleep(Duration::from_millis(500)).await;
    }
    false
}

/// Asks it to end, the way its own menu does, and waits.
pub async fn quit() {
    // The address would open one that has gone.
    if !is_running().await {
        return;
    }
    let _ = tokio::process::Command::new("/usr/bin/open")
        .args(["-g", "steam://exit"])
        .status()
        .await;
    if ends_within(20).await {
        return;
    }
    // It does not listen to that everywhere, such as when it wants a sign-in.
    if let Some(process) = process().await {
        ask_to_quit(process);
        ends_within(20).await;
    }
}

/// What Quit in the Dock does.
#[cfg(target_os = "macos")]
fn ask_to_quit(process: i32) {
    use objc2_app_kit::NSRunningApplication;
    if let Some(app) = NSRunningApplication::runningApplicationWithProcessIdentifier(process) {
        app.terminate();
    }
}

#[cfg(not(target_os = "macos"))]
fn ask_to_quit(_: i32) {}

/// Puts the files games look for into a bottle. Those of a Windows client that
/// is there stay: the engine leads their functions to the bridge as well.
pub fn prepare(bottle: &Bottle, engine: &Engine) -> anyhow::Result<PathBuf> {
    let parts = engine
        .steam_bridge()
        .context("this engine cannot use the Mac's Steam. Choose Arak's own in Settings")?;
    let folder = bottle.steam_dir();
    std::fs::create_dir_all(&folder)?;
    for name in ["steamclient.dll", "steamclient64.dll"] {
        let file = folder.join(name);
        if !file.exists() {
            std::fs::copy(parts.join(name), file)?;
        }
    }
    Ok(parts.join("steam.exe"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn needs_an_app_that_was_opened_once() {
        let dir = tempfile::tempdir().unwrap();
        let (applications, data) = (dir.path().join("Applications"), dir.path().join("Steam"));
        let find = || MacSteam::find_in(std::slice::from_ref(&applications), &data);
        assert!(find().is_err_and(|e| e.to_string().contains("install Steam")));
        std::fs::create_dir_all(applications.join("Steam.app")).unwrap();
        assert!(find().is_err_and(|e| e.to_string().contains("sign in")));
        let library = data.join("Steam.AppBundle/Steam/Contents/MacOS");
        std::fs::create_dir_all(&library).unwrap();
        std::fs::write(library.join("steamclient.dylib"), "").unwrap();
        let environment = find().unwrap().environment(620);
        assert!(environment.contains(&("SteamAppId".into(), "620".into())));
        assert!(environment.iter().any(|(_, v)| Path::new(v) == library));
    }
}
