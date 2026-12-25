//! App-wide preferences, in `settings.json`.

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};

use crate::compat::Run;
use crate::paths::{Paths, read_json, write_json};
use crate::renderer::Renderer;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Appearance {
    #[default]
    System,
    Day,
    Night,
}

/// Choices made for one game. Everything is optional: unset means automatic.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct GameSettings {
    pub renderer: Option<Renderer>,
    /// Extra launch arguments, as typed.
    pub arguments: String,
    pub environment: BTreeMap<String, String>,
    pub hidden: bool,
    /// Start the program itself instead of going through the Steam client.
    pub without_steam: bool,
    pub seconds_played: u64,
    pub last_played: u64,
    /// The longest it ran without ending badly.
    pub best_run: Option<Run>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Settings {
    pub appearance: Appearance,
    /// Ids of the themes for light and dark; empty is the default.
    pub light_theme: String,
    pub dark_theme: String,
    /// The bottle new installs go to.
    pub default_bottle: String,
    /// Engine for new bottles; empty follows Arak's recommendation.
    pub engine: String,
    pub accepted_licences: BTreeSet<String>,
    pub steam_account: Option<String>,
    /// Windows games use the Mac's Steam in place of the Windows client.
    pub mac_steam: bool,
    pub epic_account: Option<String>,
    pub check_updates: bool,
    pub list_view: bool,
    pub games: BTreeMap<String, GameSettings>,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            appearance: Appearance::System,
            light_theme: String::new(),
            dark_theme: String::new(),
            default_bottle: "Main".into(),
            engine: String::new(),
            accepted_licences: BTreeSet::new(),
            steam_account: None,
            mac_steam: false,
            epic_account: None,
            check_updates: true,
            list_view: false,
            games: BTreeMap::new(),
        }
    }
}

impl Settings {
    pub fn load(paths: &Paths) -> Self {
        read_json(&paths.settings()).unwrap_or_default()
    }

    pub fn save(&self, paths: &Paths) -> anyhow::Result<()> {
        write_json(&paths.settings(), self)
    }

    pub fn game(&self, key: &str) -> GameSettings {
        self.games.get(key).cloned().unwrap_or_default()
    }
}
