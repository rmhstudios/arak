//! Windows shortcuts, for finding what an installer installed.

use std::path::Path;

/// The Start menu and desktop entries in a bottle: `(name, target)`.
pub fn scan(drive_c: &Path) -> Vec<(String, String)> {
    let mut out = Vec::new();
    let mut folders = vec![drive_c.join("ProgramData/Microsoft/Windows/Start Menu")];
    for user in std::fs::read_dir(drive_c.join("users"))
        .into_iter()
        .flatten()
        .flatten()
    {
        // The desktop is a link to the Mac's own, so only the menu counts.
        folders.push(
            user.path()
                .join("AppData/Roaming/Microsoft/Windows/Start Menu"),
        );
    }
    for folder in folders {
        walk(&folder, 0, &mut out);
    }
    out.sort();
    out.dedup();
    out
}

fn walk(dir: &Path, depth: u32, out: &mut Vec<(String, String)>) {
    for entry in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        let path = entry.path();
        if path.is_dir() && depth < 6 {
            walk(&path, depth + 1, out);
        } else if path
            .extension()
            .is_some_and(|e| e.eq_ignore_ascii_case("lnk"))
            && let Some(target) = std::fs::read(&path).ok().and_then(|d| target(&d))
        {
            let name = path.file_stem().unwrap_or_default().to_string_lossy();
            out.push((name.into_owned(), target));
        }
    }
}

/// The path a `.lnk` file points at.
fn target(data: &[u8]) -> Option<String> {
    let u32_at = |at: usize| -> Option<usize> {
        Some(u32::from_le_bytes(data.get(at..at + 4)?.try_into().ok()?) as usize)
    };
    if u32_at(0)? != 0x4c {
        return None;
    }
    let flags = u32_at(0x14)?;
    let mut at = 0x4c;
    if flags & 1 != 0 {
        at += 2 + usize::from(u16::from_le_bytes(data.get(at..at + 2)?.try_into().ok()?));
    }
    if flags & 2 == 0 {
        return None;
    }
    let info = at;
    let header = u32_at(info + 4)?;
    if u32_at(info + 8)? & 1 == 0 {
        return None;
    }
    // Newer files repeat the path in UTF-16, which keeps other alphabets.
    if header >= 0x24
        && let Some(start) = u32_at(info + 0x1c).filter(|o| *o > 0)
    {
        let units: Vec<u16> = data
            .get(info + start..)?
            .as_chunks::<2>()
            .0
            .iter()
            .map(|c| u16::from_le_bytes(*c))
            .take_while(|u| *u != 0)
            .collect();
        return String::from_utf16(&units).ok().filter(|s| !s.is_empty());
    }
    let start = info + u32_at(info + 0x10)?;
    let bytes: Vec<u8> = data
        .get(start..)?
        .iter()
        .copied()
        .take_while(|b| *b != 0)
        .collect();
    Some(String::from_utf8_lossy(&bytes).into_owned()).filter(|s| !s.is_empty())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_targets() {
        let mut lnk = vec![0u8; 0x4c];
        lnk[0] = 0x4c;
        lnk[0x14] = 3;
        lnk.extend([4, 0, 9, 9, 9, 9]);
        let mut info = vec![0u8; 0x1c];
        info[4] = 0x1c;
        info[8] = 1;
        info[0x10] = 0x1c;
        info.extend(b"C:\\Games\\G\\g.exe\0");
        lnk.extend(info);
        assert_eq!(target(&lnk).as_deref(), Some("C:\\Games\\G\\g.exe"));
        assert_eq!(target(&lnk[..0x50]), None);

        let dir = tempfile::tempdir().unwrap();
        let menu = dir
            .path()
            .join("ProgramData/Microsoft/Windows/Start Menu/Programs/G");
        std::fs::create_dir_all(&menu).unwrap();
        std::fs::write(menu.join("My Game.lnk"), lnk).unwrap();
        assert_eq!(
            scan(dir.path()),
            [("My Game".to_owned(), "C:\\Games\\G\\g.exe".to_owned())]
        );
    }
}
