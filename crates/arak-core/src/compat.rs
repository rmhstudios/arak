//! What is known about how games run on a Mac.
//!
//! A snapshot of highball-db (CC0) and AreWeAntiCheatYet (MIT) is built in,
//! so lookups work offline; a newer copy is fetched weekly when allowed.

use std::collections::HashMap;
use std::io::Read as _;

use serde::Deserialize;

use crate::paths::{Paths, write_atomic};
use crate::renderer::Renderer;

const BUNDLED: &[u8] = include_bytes!("../data/compat.json.gz");
const SOURCE: &str = "https://gethighball.com/data/games.json";
const MAX_AGE: u64 = 7 * 24 * 3600;

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
pub struct Entry {
    pub id: String,
    pub title: String,
    pub status: String,
    pub steam_appid: Option<u32>,
    pub epic_app_name: Option<String>,
    pub renderer: Option<String>,
    #[serde(rename = "launchArgs")]
    pub launch_args: Vec<String>,
    #[serde(rename = "nativeVulkan")]
    pub native_vulkan: bool,
    pub notes: String,
    pub anticheat: Option<AntiCheat>,
    #[serde(rename = "nativeMac")]
    native_mac: Option<NativeMac>,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
struct NativeMac {
    available: bool,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
pub struct AntiCheat {
    pub title: String,
    pub steam_appid: Option<u32>,
    pub names: Vec<String>,
    #[serde(rename = "macVerdict")]
    pub verdict: String,
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct File {
    games: Vec<Entry>,
    anticheat: Vec<AntiCheat>,
}

/// The one-word answer on a game's row.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Verdict {
    /// Tested on real hardware by the database's maintainers.
    Verified,
    /// Players report it working.
    Reported,
    /// Anti-cheat may keep it, or its online part, from running.
    AntiCheat,
    /// Its anti-cheat or publisher blocks it. Nothing to be done.
    Blocked,
    Unknown,
}

impl Verdict {
    pub fn label(self) -> &'static str {
        match self {
            Verdict::Verified => "Verified",
            Verdict::Reported => "Reported working",
            Verdict::AntiCheat => "Anti-cheat",
            Verdict::Blocked => "Blocked",
            Verdict::Unknown => "Untested",
        }
    }
}

/// Everything known about one game.
#[derive(Clone, Debug)]
pub struct Report {
    pub verdict: Verdict,
    pub text: String,
    pub renderer: Option<Renderer>,
    pub launch_args: Vec<String>,
    pub native_vulkan: bool,
    pub native_mac: bool,
    /// Also the id of the game's recipe, when it has one.
    pub id: String,
}

impl Default for Report {
    fn default() -> Self {
        Self {
            verdict: Verdict::Unknown,
            text: String::new(),
            renderer: None,
            launch_args: Vec::new(),
            native_vulkan: false,
            native_mac: false,
            id: String::new(),
        }
    }
}

pub struct Database {
    file: File,
    by_steam: HashMap<u32, usize>,
    by_epic: HashMap<String, usize>,
    by_title: HashMap<String, usize>,
    cheat_by_steam: HashMap<u32, usize>,
    cheat_by_title: HashMap<String, usize>,
}

/// Letters and digits only, so `Portal™ 2` finds `Portal 2`.
fn normal(title: &str) -> String {
    title
        .chars()
        .filter(|c| c.is_alphanumeric())
        .flat_map(char::to_lowercase)
        .collect()
}

impl Database {
    fn index(file: File) -> Self {
        let mut db = Self {
            by_steam: HashMap::new(),
            by_epic: HashMap::new(),
            by_title: HashMap::new(),
            cheat_by_steam: HashMap::new(),
            cheat_by_title: HashMap::new(),
            file,
        };
        for (i, g) in db.file.games.iter().enumerate() {
            if let Some(id) = g.steam_appid {
                db.by_steam.insert(id, i);
            }
            if let Some(name) = &g.epic_app_name {
                db.by_epic.insert(name.clone(), i);
            }
            db.by_title.entry(normal(&g.title)).or_insert(i);
        }
        for (i, a) in db.file.anticheat.iter().enumerate() {
            if let Some(id) = a.steam_appid {
                db.cheat_by_steam.insert(id, i);
            }
            db.cheat_by_title.entry(normal(&a.title)).or_insert(i);
        }
        db
    }

    fn bundled() -> File {
        let mut json = Vec::new();
        flate2::read::GzDecoder::new(BUNDLED)
            .read_to_end(&mut json)
            .expect("bundled data is checked by tests");
        serde_json::from_slice(&json).expect("bundled data is checked by tests")
    }

    /// The fetched copy when there is a usable one, else the built-in one.
    pub fn load(paths: &Paths) -> Self {
        let mut file = Self::bundled();
        let newer = std::fs::read(paths.home.join("compat.json"))
            .ok()
            .and_then(|b| serde_json::from_slice::<File>(&b).ok())
            .filter(|f| f.games.len() >= file.games.len() / 2);
        if let Some(newer) = newer {
            file.games = newer.games;
        }
        Self::index(file)
    }

    pub fn len(&self) -> usize {
        self.file.games.len()
    }
    pub fn is_empty(&self) -> bool {
        self.file.games.is_empty()
    }

    pub fn look_up(&self, steam: Option<u32>, epic: Option<&str>, title: &str) -> Report {
        let key = normal(title);
        let game = steam
            .and_then(|id| self.by_steam.get(&id))
            .or_else(|| epic.and_then(|n| self.by_epic.get(n)))
            .or_else(|| self.by_title.get(&key).filter(|_| !key.is_empty()))
            .map(|i| &self.file.games[*i]);
        let cheat = steam
            .and_then(|id| self.cheat_by_steam.get(&id))
            .or_else(|| self.cheat_by_title.get(&key).filter(|_| !key.is_empty()))
            .map(|i| &self.file.anticheat[*i])
            .or_else(|| game.and_then(|g| g.anticheat.as_ref()));

        let mut report = Report::default();
        if let Some(g) = game {
            report.verdict = match g.status.as_str() {
                "verified-local" => Verdict::Verified,
                "reported-upstream" | "community" => Verdict::Reported,
                s if s.starts_with("blocked") => Verdict::Blocked,
                _ => Verdict::Unknown,
            };
            report.text = whole_words(&g.notes);
            report.renderer = g.renderer.as_deref().and_then(Renderer::from_id);
            report.launch_args = g.launch_args.clone();
            report.native_vulkan = g.native_vulkan;
            report.native_mac = g.native_mac.as_ref().is_some_and(|n| n.available);
            report.id = g.id.clone();
        }
        // A game someone has played beats what its anti-cheat usually does.
        if let Some(c) = cheat
            && report.verdict == Verdict::Unknown
        {
            let names = c.names.join(" and ");
            let (verdict, text) = if c.verdict == "blocked" {
                (
                    Verdict::Blocked,
                    format!("Uses {names}, which does not allow playing outside Windows."),
                )
            } else {
                (
                    Verdict::AntiCheat,
                    format!("Uses {names}. Online play may be refused, or the game may not start."),
                )
            };
            report.verdict = verdict;
            if report.text.is_empty() {
                report.text = text;
            }
        }
        report
    }
}

/// Long notes were cut to a length in the database. Ends them on a word.
fn whole_words(text: &str) -> String {
    let text = text.trim();
    if text.chars().count() < 390 || text.ends_with(['.', '!', ')', '…']) {
        return text.to_owned();
    }
    let end = text.rfind(char::is_whitespace).unwrap_or(text.len());
    format!(
        "{}…",
        text[..end].trim_end_matches([' ', ',', ';', ':', '('])
    )
}

/// Fetches a newer database when the copy here is a week old.
pub async fn refresh(paths: &Paths, http: &reqwest::Client) -> anyhow::Result<bool> {
    let file = paths.home.join("compat.json");
    let age = std::fs::metadata(&file)
        .and_then(|m| m.modified())
        .ok()
        .and_then(|t| t.elapsed().ok());
    if age.is_some_and(|a| a.as_secs() < MAX_AGE) {
        return Ok(false);
    }
    let bytes = http
        .get(SOURCE)
        .send()
        .await?
        .error_for_status()?
        .bytes()
        .await?;
    let parsed: File = serde_json::from_slice(&bytes)?;
    anyhow::ensure!(parsed.games.len() > 100, "the database came back short");
    write_atomic(&file, &bytes, false)?;
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn long_notes_end_on_a_word() {
        assert_eq!(whole_words("Runs fine"), "Runs fine");
        let cut = whole_words(&format!("{}launcher); Ste", "word ".repeat(90)));
        assert!(cut.ends_with("word launcher)…"), "{cut}");
    }

    #[test]
    fn looks_games_up() {
        let dir = tempfile::tempdir().unwrap();
        let db = Database::load(&Paths::new(dir.path()));
        assert!(db.len() > 1000);
        let portal = db.look_up(Some(620), None, "");
        assert_eq!(portal.id, "portal-2");
        assert_eq!(db.look_up(None, None, "PORTAL™ 2").id, "portal-2");
        assert_eq!(db.look_up(Some(1), None, "").verdict, Verdict::Unknown);
        let halo = db.look_up(Some(976730), None, "Halo: The Master Chief Collection");
        assert_ne!(halo.verdict, Verdict::Unknown);
        assert!(
            db.file
                .games
                .iter()
                .filter_map(|g| g.renderer.as_deref())
                .all(|r| Renderer::from_id(r).is_some())
        );
    }
}
