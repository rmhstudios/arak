//! What to expect of a game on this Mac.
//!
//! The answer comes from the best evidence there is: how it ran here, then
//! what its anti-cheat allows, then Steam's own tests of Windows games under
//! Wine. `games.json` adds what a game needs to run well, `anticheat.json`
//! which anti-cheat it uses. Both are built in.

use std::collections::HashMap;

use serde::{Deserialize, Serialize};

use crate::renderer::Renderer;

/// What a game needs that it does not say itself.
#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct Needs {
    /// Also the id of the game's recipe, when it has one.
    id: String,
    title: String,
    steam: Option<u32>,
    epic: Option<String>,
    renderer: Option<Renderer>,
    arguments: Vec<String>,
    /// Draws with Vulkan itself, so the renderer does not matter.
    vulkan: bool,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct AntiCheat {
    title: String,
    steam: Option<u32>,
    names: Vec<String>,
    /// Refuses to run outside Windows. Otherwise it may.
    blocked: bool,
}

/// How a Windows game did in Steam's tests for SteamOS, where it runs on
/// Proton, Valve's Wine.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Tested {
    Works,
    Fails,
    AntiCheat,
}

/// How a game last ran on this Mac.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Run {
    pub seconds: u64,
    pub renderer: Renderer,
}

/// A run this long is a game that works, not a menu that opened.
pub const LONG_ENOUGH: u64 = 600;

/// The short answer on a game's row.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord)]
pub enum Verdict {
    /// Played on this Mac.
    Played,
    /// Works under Wine in Steam's tests, or needs none.
    Works,
    /// Anti-cheat may keep it, or its online part, from running.
    AntiCheat,
    /// Did not run under Wine in Steam's tests.
    Doubtful,
    /// Its anti-cheat refuses. Nothing to be done.
    Blocked,
    #[default]
    Unknown,
}

impl Verdict {
    pub fn label(self) -> &'static str {
        match self {
            Verdict::Played => "Plays well",
            Verdict::Works => "Should work",
            Verdict::AntiCheat => "Anti-cheat",
            Verdict::Doubtful => "Doubtful",
            Verdict::Blocked => "Blocked",
            Verdict::Unknown => "Untested",
        }
    }
}

/// Everything known about one game.
#[derive(Clone, Debug, Default)]
pub struct Report {
    pub verdict: Verdict,
    pub text: String,
    pub renderer: Option<Renderer>,
    pub launch_args: Vec<String>,
    pub native_vulkan: bool,
    /// Also the id of the game's recipe, when it has one.
    pub id: String,
}

pub struct Database {
    games: Vec<Needs>,
    cheats: Vec<AntiCheat>,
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

impl Default for Database {
    fn default() -> Self {
        let read = "bundled data is checked by tests";
        let games: Vec<Needs> =
            serde_json::from_str(include_str!("../data/games.json")).expect(read);
        let cheats: Vec<AntiCheat> =
            serde_json::from_str(include_str!("../data/anticheat.json")).expect(read);
        let mut db = Self {
            by_steam: HashMap::new(),
            by_epic: HashMap::new(),
            by_title: HashMap::new(),
            cheat_by_steam: HashMap::new(),
            cheat_by_title: HashMap::new(),
            games: Vec::new(),
            cheats: Vec::new(),
        };
        for (i, g) in games.iter().enumerate() {
            if let Some(id) = g.steam {
                db.by_steam.insert(id, i);
            }
            if let Some(name) = &g.epic {
                db.by_epic.insert(name.clone(), i);
            }
            db.by_title.entry(normal(&g.title)).or_insert(i);
        }
        for (i, a) in cheats.iter().enumerate() {
            if let Some(id) = a.steam {
                db.cheat_by_steam.insert(id, i);
            }
            db.cheat_by_title.entry(normal(&a.title)).or_insert(i);
        }
        (db.games, db.cheats) = (games, cheats);
        db
    }
}

impl Database {
    pub fn look_up(
        &self,
        steam: Option<u32>,
        epic: Option<&str>,
        title: &str,
        tested: Option<Tested>,
        run: Option<&Run>,
    ) -> Report {
        let key = normal(title);
        let needs = steam
            .and_then(|id| self.by_steam.get(&id))
            .or_else(|| epic.and_then(|n| self.by_epic.get(n)))
            .or_else(|| self.by_title.get(&key).filter(|_| !key.is_empty()))
            .map(|i| &self.games[*i]);
        let cheat = steam
            .and_then(|id| self.cheat_by_steam.get(&id))
            .or_else(|| self.cheat_by_title.get(&key).filter(|_| !key.is_empty()))
            .map(|i| &self.cheats[*i]);

        let (verdict, text) = match (run, cheat, tested) {
            (Some(run), ..) if run.seconds >= LONG_ENOUGH => (
                Verdict::Played,
                format!(
                    "Ran here for {} with {}.",
                    minutes(run.seconds),
                    run.renderer.label()
                ),
            ),
            (_, Some(c), _) if c.blocked => (
                Verdict::Blocked,
                format!("{} does not allow playing outside Windows.", names(c)),
            ),
            (_, Some(c), _) => (
                Verdict::AntiCheat,
                format!("Uses {}. Online play may be refused.", names(c)),
            ),
            (.., Some(Tested::AntiCheat)) => (
                Verdict::Blocked,
                "Its anti-cheat does not allow playing outside Windows.".into(),
            ),
            (.., Some(Tested::Works)) => (
                Verdict::Works,
                "Steam’s tests found that it runs under Wine.".into(),
            ),
            (.., Some(Tested::Fails)) => (
                Verdict::Doubtful,
                "Steam’s tests found that it does not run under Wine.".into(),
            ),
            _ => (Verdict::Unknown, String::new()),
        };
        let needs = needs.cloned().unwrap_or_default();
        Report {
            verdict,
            text,
            renderer: needs.renderer,
            launch_args: needs.arguments,
            native_vulkan: needs.vulkan,
            id: needs.id,
        }
    }
}

fn names(c: &AntiCheat) -> String {
    match c.names.as_slice() {
        [] => "Its anti-cheat".into(),
        [one] => one.clone(),
        [rest @ .., last] => format!("{} and {last}", rest.join(", ")),
    }
}

fn minutes(seconds: u64) -> String {
    match seconds / 60 {
        m @ 0..120 => format!("{m} minutes"),
        m => format!("{} hours", m / 60),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn looks_games_up() {
        let db = Database::default();
        let look = |id, title: &str, tested, run: Option<&Run>| {
            db.look_up(Some(id), None, title, tested, run)
        };
        assert_eq!(look(620, "", None, None).id, "portal-2");
        assert_eq!(
            db.look_up(None, None, "PORTAL™ 2", None, None).id,
            "portal-2"
        );
        assert_eq!(look(1, "", None, None).verdict, Verdict::Unknown);
        assert_eq!(
            look(1, "", Some(Tested::Works), None).verdict,
            Verdict::Works
        );

        // On a Mac an anti-cheat that Linux may run is still in doubt.
        let halo = look(976_730, "", Some(Tested::Works), None);
        assert_eq!(halo.verdict, Verdict::AntiCheat);
        assert!(halo.text.contains("Easy Anti-Cheat"), "{}", halo.text);
        // Having played it settles the matter; opening its menu does not.
        let run = |seconds| Run {
            seconds,
            renderer: Renderer::Dxmt,
        };
        let played = look(976_730, "", None, Some(&run(7300)));
        assert_eq!(played.verdict, Verdict::Played);
        assert_eq!(played.text, "Ran here for 2 hours with DXMT.");
        assert_eq!(look(1, "", None, Some(&run(60))).verdict, Verdict::Unknown);
    }

    #[test]
    fn every_recipe_for_a_game_is_found() {
        let db = Database::default();
        for recipe in crate::recipe::all() {
            if recipe.kind == crate::recipe::Kind::Game {
                assert!(db.games.iter().any(|g| g.id == recipe.id), "{}", recipe.id);
            }
        }
    }
}
