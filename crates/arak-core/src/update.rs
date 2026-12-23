//! Keeping Arak itself current, from its GitHub releases.

use std::path::{Path, PathBuf};

use anyhow::{Context as _, ensure};
use serde::Deserialize;

use crate::download;
use crate::paths::Paths;
use crate::task::Task;

/// Releases are numbered by the workflow that builds them.
pub const VERSION: &str = match option_env!("ARAK_VERSION") {
    Some(version) => version,
    None => env!("CARGO_PKG_VERSION"),
};
const LATEST: &str = "https://api.github.com/repos/rmhstudios/arak/releases/latest";
const ARCHIVE: &str = "Arak-macos-arm64.zip";
const SUMS: &str = "SHA256SUMS";

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Release {
    pub version: String,
    pub notes: String,
    pub page: String,
    archive: String,
    sums: String,
}

#[derive(Deserialize)]
struct Reply {
    tag_name: String,
    #[serde(default)]
    body: Option<String>,
    html_url: String,
    assets: Vec<Asset>,
}

#[derive(Deserialize)]
struct Asset {
    name: String,
    browser_download_url: String,
}

/// `1.2.10` as numbers, so it sorts after `1.2.9`.
fn parts(version: &str) -> Option<(u32, u32, u32)> {
    let mut it = version
        .trim_start_matches('v')
        .split('.')
        .map(|p| p.parse::<u32>());
    let out = (it.next()?.ok()?, it.next()?.ok()?, it.next()?.ok()?);
    it.next().is_none().then_some(out)
}

fn newer(reply: Reply, current: &str) -> Option<Release> {
    if parts(&reply.tag_name)? <= parts(current)? {
        return None;
    }
    let url = |name: &str| {
        reply
            .assets
            .iter()
            .find(|a| a.name == name)
            .map(|a| a.browser_download_url.clone())
            .filter(|u| u.starts_with("https://github.com/rmhstudios/arak/"))
    };
    Some(Release {
        archive: url(ARCHIVE)?,
        sums: url(SUMS)?,
        version: reply.tag_name.trim_start_matches('v').to_owned(),
        notes: reply.body.unwrap_or_default(),
        page: reply.html_url,
    })
}

/// The latest release, when it is newer than this build.
pub async fn check(http: &reqwest::Client) -> anyhow::Result<Option<Release>> {
    let response = http
        .get(LATEST)
        .header("accept", "application/vnd.github+json")
        .send()
        .await?;
    if response.status() == reqwest::StatusCode::NOT_FOUND {
        return Ok(None);
    }
    let reply: Reply = response.error_for_status()?.json().await?;
    Ok(newer(reply, VERSION))
}

/// The `.app` this program runs from, if it runs from one.
pub fn bundle() -> Option<PathBuf> {
    let exe = std::env::current_exe().ok()?.canonicalize().ok()?;
    exe.ancestors()
        .find(|p| p.extension().is_some_and(|e| e == "app"))
        .map(Path::to_owned)
}

fn sum_for<'a>(sums: &'a str, name: &str) -> Option<&'a str> {
    sums.lines().find_map(|line| {
        let (sum, file) = line.split_once(char::is_whitespace)?;
        (file.trim_start_matches([' ', '*']) == name).then_some(sum)
    })
}

/// Downloads, verifies and swaps in a release. The running copy keeps going;
/// [`relaunch`] starts the new one.
pub async fn install(
    paths: &Paths,
    http: &reqwest::Client,
    release: &Release,
    task: &Task,
) -> anyhow::Result<PathBuf> {
    let app = bundle().context(
        "this copy was not installed as an app. Download the new one from the release page",
    )?;
    let parent = app.parent().context("no folder around the app")?.to_owned();
    ensure!(
        !app.to_string_lossy().contains("/AppTranslocation/"),
        "macOS runs this copy from a temporary place. Move Arak to Applications first"
    );
    task.set_phase(format!("Downloading Arak {}", release.version));
    let sums = http
        .get(&release.sums)
        .send()
        .await?
        .error_for_status()?
        .text()
        .await?;
    let sum = sum_for(&sums, ARCHIVE).context("the release has no checksum")?;
    let archive = paths
        .downloads()
        .join(format!("Arak-{}.zip", release.version));
    download::fetch(http, &release.archive, &archive, Some(sum), task).await?;

    task.set_phase("Installing");
    // Beside the app, so the swap is two renames on one volume.
    let staging = parent.join(format!(".arak-update-{}", std::process::id()));
    crate::engine::remove_dir(&staging)?;
    let swap = async {
        // ditto keeps the signature's extended attributes and symlinks.
        let status = tokio::process::Command::new("/usr/bin/ditto")
            .args(["-x", "-k"])
            .arg(&archive)
            .arg(&staging)
            .status()
            .await?;
        let fresh = staging.join("Arak.app");
        ensure!(
            status.success() && fresh.join("Contents/MacOS/arak").exists(),
            "the update did not unpack"
        );
        let verified = tokio::process::Command::new("/usr/bin/codesign")
            .args(["--verify", "--deep"])
            .arg(&fresh)
            .status()
            .await?;
        ensure!(verified.success(), "the update's signature is broken");
        let old = staging.join("Old.app");
        std::fs::rename(&app, &old).context("replacing the app")?;
        if let Err(e) = std::fs::rename(&fresh, &app) {
            std::fs::rename(&old, &app)?;
            return Err(e.into());
        }
        anyhow::Ok(())
    }
    .await;
    let _ = crate::engine::remove_dir(&staging);
    let _ = std::fs::remove_file(&archive);
    swap?;
    Ok(app)
}

/// Starts the app again once this process is gone.
pub fn relaunch(app: &Path) -> std::io::Result<()> {
    std::process::Command::new("/bin/sh")
        .args([
            "-c",
            "while kill -0 \"$1\" 2>/dev/null; do sleep 0.2; done; exec /usr/bin/open \"$2\"",
            "arak",
            &std::process::id().to_string(),
        ])
        .arg(app)
        .spawn()
        .map(drop)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn reply(tag: &str, base: &str) -> Reply {
        let asset = |name: &str| Asset {
            name: name.into(),
            browser_download_url: format!("{base}/{name}"),
        };
        Reply {
            tag_name: tag.into(),
            body: None,
            html_url: "p".into(),
            assets: vec![asset(ARCHIVE), asset(SUMS)],
        }
    }

    #[test]
    fn only_newer_releases_from_here() {
        let good = "https://github.com/rmhstudios/arak/releases/download/x";
        assert_eq!(
            newer(reply("v0.1.10", good), "0.1.9").unwrap().version,
            "0.1.10"
        );
        assert_eq!(newer(reply("v0.1.9", good), "0.1.9"), None);
        assert_eq!(newer(reply("v0.1.8", good), "0.1.9"), None);
        assert_eq!(newer(reply("nightly", good), "0.1.9"), None);
        assert_eq!(
            newer(reply("v1.0.0", "https://evil.example"), "0.1.9"),
            None
        );
    }

    #[test]
    fn sums() {
        let text = "aa  other.zip\nbb *Arak-macos-arm64.zip\n";
        assert_eq!(sum_for(text, ARCHIVE), Some("bb"));
        assert_eq!(sum_for(text, "x"), None);
    }
}
