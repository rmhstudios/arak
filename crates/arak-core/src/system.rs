//! Facts about this Mac.

use std::process::Command;
use std::sync::OnceLock;

/// macOS version as `(major, minor)`. Elsewhere (development on Linux) a
/// recent macOS is assumed so the rest of the code behaves the same.
pub fn macos_version() -> (u32, u32) {
    static VERSION: OnceLock<(u32, u32)> = OnceLock::new();
    *VERSION.get_or_init(|| {
        if !cfg!(target_os = "macos") {
            return (26, 0);
        }
        let out = Command::new("/usr/bin/sw_vers")
            .arg("-productVersion")
            .output()
            .map(|o| String::from_utf8_lossy(&o.stdout).into_owned())
            .unwrap_or_default();
        parse_version(&out).unwrap_or((14, 0))
    })
}

/// `"14"`, `"26.5.1"` → `(major, minor)`.
pub fn parse_version(text: &str) -> Option<(u32, u32)> {
    let mut parts = text.trim().split('.');
    let major = parts.next()?.parse().ok()?;
    let minor = parts.next().and_then(|m| m.parse().ok()).unwrap_or(0);
    Some((major, minor))
}

/// `Apple M4 Pro`, for reports.
pub fn chip() -> String {
    let read = |args: &[&str]| {
        Command::new("/usr/sbin/sysctl")
            .args(args)
            .output()
            .ok()
            .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_owned())
            .filter(|s| !s.is_empty())
    };
    read(&["-n", "machdep.cpu.brand_string"]).unwrap_or_else(|| std::env::consts::ARCH.to_owned())
}

/// Whether Intel programs run here. Wine's Windows side is x86.
pub fn rosetta_ready() -> bool {
    if !cfg!(all(target_os = "macos", target_arch = "aarch64")) {
        return true;
    }
    Command::new("/usr/bin/arch")
        .args(["-x86_64", "/usr/bin/true"])
        .status()
        .is_ok_and(|s| s.success())
}

/// Installs Rosetta 2 with Apple's own tool. No administrator needed.
pub async fn install_rosetta() -> anyhow::Result<()> {
    let out = tokio::process::Command::new("/usr/sbin/softwareupdate")
        .args(["--install-rosetta", "--agree-to-license"])
        .output()
        .await?;
    anyhow::ensure!(
        rosetta_ready(),
        "Rosetta did not install: {}",
        String::from_utf8_lossy(&out.stderr).trim()
    );
    Ok(())
}

/// Free space on the volume holding `path`.
#[allow(unsafe_code)]
pub fn free_space(path: &std::path::Path) -> Option<u64> {
    use std::os::unix::ffi::OsStrExt as _;
    let mut existing = path;
    while !existing.exists() {
        existing = existing.parent()?;
    }
    let c = std::ffi::CString::new(existing.as_os_str().as_bytes()).ok()?;
    let mut stat = std::mem::MaybeUninit::<libc::statvfs>::uninit();
    // SAFETY: `c` is a valid C string and `stat` is written on success.
    let stat = unsafe {
        if libc::statvfs(c.as_ptr(), stat.as_mut_ptr()) != 0 {
            return None;
        }
        stat.assume_init()
    };
    #[allow(clippy::unnecessary_cast)]
    Some(stat.f_bavail as u64 * stat.f_frsize as u64)
}

/// Opens a URL or a file with the system's handler.
pub fn open(target: &str) -> std::io::Result<()> {
    let program = if cfg!(target_os = "macos") {
        "/usr/bin/open"
    } else {
        "xdg-open"
    };
    Command::new(program).arg(target).spawn().map(drop)
}

/// Seconds since the Unix epoch.
pub fn now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn versions() {
        assert_eq!(parse_version("26.5.1\n"), Some((26, 5)));
        assert_eq!(parse_version("14"), Some((14, 0)));
        assert_eq!(parse_version("x"), None);
        assert!(free_space(std::path::Path::new("/nonexistent/a")).unwrap() > 0);
    }
}
