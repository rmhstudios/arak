//! Where Arak keeps its files.
//!
//! Everything lives under one folder so uninstalling is deleting it:
//! `~/Library/Application Support/Arak` on macOS, or `$ARAK_HOME`.

use std::path::{Path, PathBuf};

#[derive(Clone, Debug)]
pub struct Paths {
    pub home: PathBuf,
}

impl Paths {
    pub fn new(home: impl Into<PathBuf>) -> Self {
        Self { home: home.into() }
    }

    /// `$ARAK_HOME`, else the platform's application-support folder.
    pub fn discover() -> anyhow::Result<Self> {
        if let Some(home) = std::env::var_os("ARAK_HOME").filter(|h| !h.is_empty()) {
            return Ok(Self::new(home));
        }
        let base = directories::BaseDirs::new()
            .ok_or_else(|| anyhow::anyhow!("no home folder for this user"))?;
        Ok(Self::new(base.data_dir().join("Arak")))
    }

    pub fn engines(&self) -> PathBuf {
        self.home.join("engines")
    }
    pub fn bottles(&self) -> PathBuf {
        self.home.join("bottles")
    }
    pub fn downloads(&self) -> PathBuf {
        self.home.join("downloads")
    }
    pub fn images(&self) -> PathBuf {
        self.home.join("images")
    }
    pub fn logs(&self) -> PathBuf {
        self.home.join("logs")
    }
    pub fn epic(&self) -> PathBuf {
        self.home.join("epic")
    }
    pub fn tools(&self) -> PathBuf {
        self.home.join("tools")
    }
    pub fn settings(&self) -> PathBuf {
        self.home.join("settings.json")
    }

    pub fn ensure(&self) -> std::io::Result<()> {
        for dir in [
            self.engines(),
            self.bottles(),
            self.downloads(),
            self.images(),
            self.logs(),
            self.epic(),
        ] {
            std::fs::create_dir_all(dir)?;
        }
        Ok(())
    }
}

/// Writes `bytes` next to `path` and renames over it, so a crash or a full
/// disk never leaves half a file. `private` limits it to the current user.
pub fn write_atomic(path: &Path, bytes: &[u8], private: bool) -> std::io::Result<()> {
    use std::io::Write as _;
    use std::os::unix::fs::OpenOptionsExt as _;
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let tmp = path.with_extension(format!("tmp{}", std::process::id()));
    let mut file = std::fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .mode(if private { 0o600 } else { 0o644 })
        .open(&tmp)?;
    file.write_all(bytes)?;
    file.sync_all()?;
    drop(file);
    std::fs::rename(&tmp, path)
}

pub fn write_json<T: serde::Serialize>(path: &Path, value: &T) -> anyhow::Result<()> {
    let bytes = serde_json::to_vec_pretty(value)?;
    write_atomic(path, &bytes, false)?;
    Ok(())
}

/// Reads JSON, or `None` when the file is missing or unreadable.
pub fn read_json<T: serde::de::DeserializeOwned>(path: &Path) -> Option<T> {
    let bytes = std::fs::read(path).ok()?;
    match serde_json::from_slice(&bytes) {
        Ok(value) => Some(value),
        Err(e) => {
            tracing::warn!(path = %path.display(), error = %e, "ignoring unreadable file");
            None
        }
    }
}

/// Joins a relative path from outside (an archive, a manifest, a recipe) onto
/// `root`, refusing anything that could leave it.
pub fn join_inside(root: &Path, relative: &str) -> anyhow::Result<PathBuf> {
    let mut out = root.to_owned();
    let mut parts = 0;
    for part in relative.split(['/', '\\']) {
        match part {
            "" | "." => continue,
            ".." => anyhow::bail!("path leaves its folder: {relative}"),
            p if p.contains('\0') || p.contains(':') => anyhow::bail!("bad path: {relative}"),
            p => {
                out.push(p);
                parts += 1;
            }
        }
    }
    anyhow::ensure!(parts > 0, "empty path");
    Ok(out)
}

/// Like [`join_inside`], but matches existing names without case, as Windows
/// does: a manifest can say `Steam` where the disk has `steam`.
pub fn join_windows(root: &Path, relative: &str) -> anyhow::Result<PathBuf> {
    let exact = join_inside(root, relative)?;
    if exact.exists() {
        return Ok(exact);
    }
    let mut out = root.to_owned();
    for part in exact.strip_prefix(root)?.iter() {
        let direct = out.join(part);
        if direct.exists() {
            out = direct;
            continue;
        }
        let wanted = part.to_string_lossy().to_lowercase();
        let found = std::fs::read_dir(&out).ok().and_then(|dir| {
            dir.flatten()
                .find(|e| e.file_name().to_string_lossy().to_lowercase() == wanted)
        });
        out = found.map(|e| e.path()).unwrap_or(direct);
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn join_refuses_escapes() {
        let root = Path::new("/r");
        assert_eq!(join_inside(root, "a\\b/c").unwrap(), Path::new("/r/a/b/c"));
        assert_eq!(join_inside(root, "/etc/x").unwrap(), Path::new("/r/etc/x"));
        for bad in ["../x", "a/../../b", "C:\\x", "", "/", "a\0b"] {
            assert!(join_inside(root, bad).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn windows_join_ignores_case() {
        use std::os::unix::fs::MetadataExt as _;
        // The same file, however it is spelled: a Mac's disk usually ignores
        // case itself, and then the path comes back as it was asked for.
        let id = |p: &Path| {
            let m = std::fs::metadata(p).unwrap();
            (m.dev(), m.ino())
        };
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(dir.path().join("Game/Bin")).unwrap();
        std::fs::write(dir.path().join("Game/Bin/Play.exe"), b"").unwrap();
        let found = join_windows(dir.path(), "game\\bin\\PLAY.EXE").unwrap();
        assert_eq!(id(&found), id(&dir.path().join("Game/Bin/Play.exe")));

        let new = join_windows(dir.path(), "game/new.txt").unwrap();
        assert_eq!(new.file_name().unwrap(), "new.txt");
        assert_eq!(id(new.parent().unwrap()), id(&dir.path().join("Game")));
    }

    #[test]
    fn atomic_write_replaces() {
        use std::os::unix::fs::PermissionsExt as _;
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("a/b.json");
        write_atomic(&file, b"1", true).unwrap();
        write_atomic(&file, b"2", true).unwrap();
        assert_eq!(std::fs::read(&file).unwrap(), b"2");
        assert_eq!(
            std::fs::metadata(&file).unwrap().permissions().mode() & 0o777,
            0o600
        );
    }
}
