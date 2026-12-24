//! Add-ons of a game, from either store, and what its Mac version is.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::steam::workshop::Mod;

/// What to do about each add-on, by its id: have it, or leave it out. Those
/// not named stay as they are.
pub type Choice = BTreeMap<String, bool>;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Dlc {
    /// A Steam app id, or Epic's app name.
    pub id: String,
    pub title: String,
    pub owned: bool,
    pub installed: bool,
    /// Whether the next install or update brings it, or keeps it.
    pub wanted: bool,
    /// Its own files, or 0 when they are part of the game.
    pub size: u64,
    /// The game has a Mac version and this add-on does not.
    pub windows_only: bool,
    pub store_page: Option<String>,
}

/// The processors a game's Mac version was built for.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum MacBuild {
    AppleSilicon,
    /// Runs through Rosetta 2.
    Intel,
    /// 32-bit, which macOS has not run since 10.15.
    Old,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Extras {
    pub dlc: Vec<Dlc>,
    pub mac: Option<MacBuild>,
    /// Workshop mods subscribed to, if the game has a Workshop.
    pub mods: Option<Vec<Mod>>,
}

impl Extras {
    /// What someone who owns it would miss in the Mac version.
    pub fn missing_on_mac(&self) -> Vec<&str> {
        self.dlc
            .iter()
            .filter(|d| d.owned && d.wanted && d.windows_only)
            .map(|d| d.title.as_str())
            .collect()
    }

    /// One plain sentence on the Mac version, when there is one.
    pub fn mac_note(&self) -> Option<String> {
        let made_for = match self.mac? {
            MacBuild::AppleSilicon => "Apple silicon",
            MacBuild::Intel => "Intel",
            MacBuild::Old => return Some("The Mac version is too old for this macOS.".into()),
        };
        let lacks = match self.missing_on_mac().as_slice() {
            [] => return Some(format!("There is a Mac version for {made_for}.")),
            [one] => format!(" and lacks {one}"),
            [one, two] => format!(" and lacks {one} and {two}"),
            more => format!(" and lacks {} of your add-ons", more.len()),
        };
        Some(format!("The Mac version is for {made_for}{lacks}."))
    }
}

/// `The Binding of Isaac: Repentance` is `Repentance` on the game's own page.
pub fn short_title(title: &str, game: &str) -> String {
    let base = game.split([':', '–']).next().unwrap_or(game).trim();
    for prefix in [game, base] {
        if !prefix.is_empty()
            && let Some(rest) = title.get(prefix.len()..)
            && title[..prefix.len()].eq_ignore_ascii_case(prefix)
        {
            let short = rest.trim_start_matches([' ', ':', '-', '–', '—', '®', '™']);
            // `Portal 2` is no add-on called `2` of `Portal`.
            if short.len() > 3 && rest.starts_with([' ', ':', '®', '™']) {
                return short.to_owned();
            }
        }
    }
    title.to_owned()
}

/// Which processors the Mac programs in a folder were built for, the best one.
pub fn mac_build_on_disk(dir: &std::path::Path) -> Option<MacBuild> {
    let apps = std::fs::read_dir(dir).ok()?.flatten().map(|e| e.path());
    let programs = apps
        .filter(|p| p.extension().is_some_and(|e| e == "app"))
        .filter_map(|app| std::fs::read_dir(app.join("Contents/MacOS")).ok())
        .flat_map(|entries| entries.flatten().map(|e| e.path()));
    programs
        .filter_map(|p| {
            use std::io::Read as _;
            let mut head = Vec::new();
            let file = std::fs::File::open(p).ok()?;
            file.take(1024).read_to_end(&mut head).ok()?;
            mach_o(&head)
        })
        .min_by_key(|b| *b as u8)
}

/// The best processor a Mach-O file, thin or universal, has code for.
fn mach_o(head: &[u8]) -> Option<MacBuild> {
    let word = |at: usize| Some(<[u8; 4]>::try_from(head.get(at..at + 4)?).unwrap_or_default());
    let build = |cpu: u32| match cpu {
        0x0100_000c => Some(MacBuild::AppleSilicon),
        0x0100_0007 => Some(MacBuild::Intel),
        7 | 18 => Some(MacBuild::Old),
        _ => None,
    };
    match u32::from_be_bytes(word(0)?) {
        0xcffa_edfe | 0xcefa_edfe => build(u32::from_le_bytes(word(4)?)),
        magic @ (0xcafe_babe | 0xcafe_babf) => {
            // Java classes start the same way, with a far larger number here.
            let count = u32::from_be_bytes(word(4)?).min(20) as usize;
            let entry = if magic & 1 == 0 { 20 } else { 32 };
            (0..count)
                .filter_map(|i| build(u32::from_be_bytes(word(8 + i * entry)?)))
                .min_by_key(|b| *b as u8)
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn titles() {
        let game = "The Binding of Isaac: Rebirth";
        for (title, short) in [
            ("The Binding of Isaac: Repentance+", "Repentance+"),
            ("Something Else", "Something Else"),
            ("The Binding of Isaacs", "The Binding of Isaacs"),
        ] {
            assert_eq!(short_title(title, game), short);
        }
        assert_eq!(
            short_title("ELDEN RING Shadow of the Erdtree", "ELDEN RING"),
            "Shadow of the Erdtree"
        );
        assert_eq!(short_title("Portal 2", "Portal"), "Portal 2");
        assert_eq!(short_title("Größe", "Gr"), "Größe");
    }

    #[test]
    fn mac_versions() {
        let dlc = |title: &str, owned| Dlc {
            title: title.into(),
            owned,
            wanted: true,
            windows_only: true,
            ..Dlc::default()
        };
        let mut e = Extras {
            mac: Some(MacBuild::Intel),
            dlc: vec![dlc("Repentance", true), dlc("Repentance+", false)],
            ..Extras::default()
        };
        assert_eq!(
            e.mac_note().unwrap(),
            "The Mac version is for Intel and lacks Repentance."
        );
        e.dlc[0].wanted = false;
        assert_eq!(e.mac_note().unwrap(), "There is a Mac version for Intel.");
        e.mac = None;
        assert_eq!(e.mac_note(), None);
    }

    #[test]
    fn processors() {
        let thin = |cpu: u32| [&[0xcf, 0xfa, 0xed, 0xfe][..], &cpu.to_le_bytes()].concat();
        assert_eq!(mach_o(&thin(0x0100_000c)), Some(MacBuild::AppleSilicon));
        assert_eq!(mach_o(&thin(0x0100_0007)), Some(MacBuild::Intel));
        let mut fat = vec![0xca, 0xfe, 0xba, 0xbe, 0, 0, 0, 2];
        for cpu in [0x0100_0007u32, 0x0100_000c] {
            fat.extend(cpu.to_be_bytes());
            fat.extend([0; 16]);
        }
        assert_eq!(mach_o(&fat), Some(MacBuild::AppleSilicon));
        assert_eq!(mach_o(b"\xca\xfe\xba\xbe\0\0\0\x34"), None);
        assert_eq!(mach_o(b"#!/bin/sh"), None);

        let dir = tempfile::tempdir().unwrap();
        let bin = dir.path().join("Game.app/Contents/MacOS");
        std::fs::create_dir_all(&bin).unwrap();
        std::fs::write(bin.join("Game"), thin(7)).unwrap();
        assert_eq!(mac_build_on_disk(dir.path()), Some(MacBuild::Old));
    }
}
