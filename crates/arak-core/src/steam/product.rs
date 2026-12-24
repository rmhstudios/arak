//! What Steam's product info says about a game: its Mac version, how it did
//! under Wine, its add-ons, and which files belong to which.

use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::path::Path;

use serde::{Deserialize, Serialize};
use stearmh_library::InstalledApp;
use stearmh_steam::content::{self, DepotJob, InstallPlan, Manifest, TargetOs};
use stearmh_vdf::KeyValues;

use crate::compat::Tested;
use crate::dlc::{Choice, Dlc, Extras, MacBuild, short_title};

/// The part of a game's product info the library shows.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Product {
    pub mac: Option<MacBuild>,
    pub tested: Option<Tested>,
}

fn lists(app: &KeyValues, key: &str, what: &str) -> bool {
    app.str(key)
        .is_some_and(|list| list.split(',').any(|o| o.trim().eq_ignore_ascii_case(what)))
}

impl Product {
    pub fn read(app: &KeyValues) -> Self {
        let mac = lists(app, "common/oslist", "macos").then(|| {
            let extended = |what| lists(app, "common/osextended", what);
            if extended("macosapplesilicon") {
                MacBuild::AppleSilicon
            } else if extended("macos64") || app.str("common/osarch") == Some("64") {
                MacBuild::Intel
            } else {
                MacBuild::Old
            }
        });
        Self {
            mac,
            tested: tested(app),
        }
    }
}

/// Steam's verdict on SteamOS, unless it tested a Linux version instead.
fn tested(app: &KeyValues) -> Option<Tested> {
    let tests = app.obj("common/steam_deck_compatibility")?;
    let runtime = tests.str("configuration/recommended_runtime")?;
    if !runtime.starts_with("proton") {
        return None;
    }
    match tests.u64("steamos_compatibility")? {
        2 => Some(Tested::Works),
        1 => {
            let anti_cheat = tests
                .obj("steamos_tests")
                .into_iter()
                .flat_map(KeyValues::iter)
                .filter_map(|(_, t)| t.as_object()?.str("token"))
                .any(|t| t.contains("AntiCheat"));
            Some(if anti_cheat {
                Tested::AntiCheat
            } else {
                Tested::Fails
            })
        }
        _ => None,
    }
}

/// An add-on as Steam lists it.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub(super) struct Addon {
    pub app_id: u32,
    pub name: String,
    pub owned: bool,
    pub mac: bool,
    /// Left out until asked for.
    pub on_request: bool,
    pub size: u64,
    pub depots: BTreeSet<u32>,
}

/// The game's plan with everything its add-ons bring.
pub(super) fn whole_plan(
    app_id: u32,
    app: &KeyValues,
    addons: &BTreeMap<u32, KeyValues>,
) -> Result<InstallPlan, stearmh_steam::Error> {
    let mut plan = content::plan_from_appinfo(app_id, app, TargetOs::Windows, "public")?;
    for id in content::listed_dlc(app) {
        if let Some(info) = addons.get(&id) {
            plan.add_dlc(id, info, TargetOs::Windows);
        }
    }
    Ok(plan)
}

/// The add-ons worth showing. `owned` is `None` when Steam did not say.
pub(super) fn addons(
    app: &KeyValues,
    infos: &BTreeMap<u32, KeyValues>,
    plan: &InstallPlan,
    owned: Option<&HashSet<u32>>,
) -> Vec<Addon> {
    let mut out: Vec<Addon> = Vec::new();
    for id in content::listed_dlc(app) {
        let Some(info) = infos.get(&id) else { continue };
        let kind = info.str("common/type").unwrap_or_default();
        let Some(name) = info
            .str("common/name")
            .filter(|_| kind.eq_ignore_ascii_case("dlc"))
        else {
            continue;
        };
        let systems = info.str("common/oslist").unwrap_or_default();
        if !systems.is_empty() && !lists(info, "common/oslist", "windows") {
            continue;
        }
        let jobs = || plan.depots.iter().filter(|d| d.dlc == Some(id));
        out.push(Addon {
            app_id: id,
            name: name.to_owned(),
            owned: owned.is_some_and(|o| o.contains(&id)),
            mac: systems.is_empty() || lists(info, "common/oslist", "macos"),
            on_request: jobs().any(|d| d.on_request),
            size: jobs().map(|d| d.size).sum(),
            depots: jobs().map(|d| d.depot_id).collect(),
        });
    }
    out
}

/// What Arak remembers about an install that Steam's own record has no room
/// for.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub(super) struct Kept {
    /// Add-ons Steam leaves out unasked that were asked for.
    pub asked: BTreeSet<u32>,
    /// Depots the account turned out to have no key for.
    pub refused: BTreeSet<u32>,
    /// Depot → its build and files.
    pub files: BTreeMap<u32, (u64, Vec<String>)>,
}

/// Takes in what someone picked: `disabled` as in Steam's record.
pub(super) fn choose(
    choice: &Choice,
    plan: &InstallPlan,
    disabled: &mut BTreeSet<u32>,
    asked: &mut BTreeSet<u32>,
) {
    for (id, want) in choice {
        let Ok(id) = id.parse::<u32>() else { continue };
        let on_request = plan
            .depots
            .iter()
            .any(|d| d.dlc == Some(id) && d.on_request);
        // One set holds the exceptions to what Steam does by itself.
        let (set, exception) = if on_request {
            (&mut *asked, *want)
        } else {
            (&mut *disabled, !want)
        };
        if exception {
            set.insert(id);
        } else {
            set.remove(&id);
        }
    }
}

/// Whether a depot is part of the install. DLC that is there already counts as
/// owned: someone else in a Steam family may be sharing it.
pub(super) fn wanted(
    job: &DepotJob,
    disabled: &BTreeSet<u32>,
    asked: &BTreeSet<u32>,
    owned: Option<&HashSet<u32>>,
    before: Option<&InstalledApp>,
) -> bool {
    job.dlc.is_none_or(|id| {
        let on = if job.on_request {
            asked.contains(&id)
        } else {
            !disabled.contains(&id)
        };
        let here = before.is_some_and(|a| a.installed_depots.contains_key(&job.depot_id));
        on && (here || owned.is_none_or(|o| o.contains(&id)))
    })
}

/// Whether an install is behind: a new build, or an add-on bought since.
pub(super) fn is_behind(
    app: &InstalledApp,
    plan: &InstallPlan,
    kept: &Kept,
    owned: Option<&HashSet<u32>>,
) -> bool {
    if plan.build_id != app.build_id {
        return true;
    }
    plan.depots.iter().any(|d| {
        if let Some(have) = app.installed_depots.get(&d.depot_id) {
            return *have != d.manifest_id;
        }
        // Without the list of what is owned there is no telling.
        d.dlc
            .is_some_and(|id| owned.is_some_and(|o| o.contains(&id)))
            && wanted(d, &app.disabled_dlc, &kept.asked, owned, Some(app))
            && !kept.refused.contains(&d.depot_id)
    })
}

/// How the add-ons stand for one install, or before there is one.
pub(super) fn extras(
    game: &str,
    product: Product,
    addons: &[Addon],
    app: Option<&InstalledApp>,
    kept: &Kept,
) -> Extras {
    let ready = app.filter(|a| a.is_fully_installed());
    let mut dlc: Vec<Dlc> = addons
        .iter()
        .map(|a| {
            let wanted = if a.on_request {
                kept.asked.contains(&a.app_id)
            } else {
                app.is_none_or(|app| !app.disabled_dlc.contains(&a.app_id))
            };
            let here = ready.is_some_and(|app| {
                if a.depots.is_empty() {
                    wanted
                } else {
                    app.installed_depots.keys().any(|d| a.depots.contains(d))
                }
            });
            Dlc {
                id: a.app_id.to_string(),
                title: short_title(&a.name, game),
                owned: a.owned || here && !a.depots.is_empty(),
                installed: here && (a.owned || !a.depots.is_empty()),
                wanted,
                size: a.size,
                windows_only: product.mac.is_some() && !a.mac && a.size > 0,
                store_page: Some(format!("https://store.steampowered.com/app/{}", a.app_id)),
            }
        })
        .collect();
    dlc.sort_by_key(|d| !d.owned);
    Extras {
        dlc,
        mac: product.mac,
        mods: None,
    }
}

/// The files of each depot, to know later whose they are.
pub(super) fn file_lists(depots: &[Manifest]) -> BTreeMap<u32, (u64, Vec<String>)> {
    depots
        .iter()
        .map(|m| {
            let files = m.files.iter().filter(|f| !f.is_dir());
            let files = files.map(|f| f.path.to_string_lossy().into_owned());
            (m.depot_id, (m.manifest_id, files.collect()))
        })
        .collect()
}

/// Deletes what the last install put there and this one did not. Files the
/// game or the player made are in neither list and stay.
pub(super) fn remove_obsolete(
    dir: &Path,
    old: &BTreeMap<u32, (u64, Vec<String>)>,
    new: &BTreeMap<u32, (u64, Vec<String>)>,
) {
    let files = |lists: &BTreeMap<u32, (u64, Vec<String>)>| -> Vec<String> {
        lists
            .values()
            .flat_map(|(_, files)| files.clone())
            .collect()
    };
    let current: HashSet<String> = files(new).iter().map(|f| f.to_lowercase()).collect();
    let Ok(root) = std::fs::canonicalize(dir) else {
        return;
    };
    for file in files(old) {
        if current.contains(&file.to_lowercase()) {
            continue;
        }
        let Ok(path) = crate::paths::join_windows(&root, &file) else {
            continue;
        };
        // A linked folder may lead out of the game.
        let mut parent = path.parent().map(Path::to_owned);
        let inside = parent
            .as_ref()
            .and_then(|p| std::fs::canonicalize(p).ok())
            .is_some_and(|p| p.starts_with(&root));
        if !inside || std::fs::remove_file(&path).is_err() {
            continue;
        }
        while let Some(folder) = parent.filter(|p| *p != root) {
            if std::fs::remove_dir(&folder).is_err() {
                break;
            }
            parent = folder.parent().map(Path::to_owned);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use stearmh_library::{LibraryFolder, state};

    fn parse(text: &str) -> KeyValues {
        stearmh_vdf::parse_text(text).unwrap()
    }

    /// Cut down from what Steam answers for The Binding of Isaac.
    fn isaac() -> (KeyValues, BTreeMap<u32, KeyValues>) {
        let game = parse(
            r#"
"common"
{
    "name" "The Binding of Isaac: Rebirth" "oslist" "windows,macos,linux" "osextended" "macos64"
    "steam_deck_compatibility"
    {
        "category" "3" "steamos_compatibility" "2"
        "configuration" { "recommended_runtime" "proton-8.0RC" }
    }
}
"extended" { "listofdlc" "401920,1426300,3353470,9" }
"depots"
{
    "250902" { "config" { "oslist" "windows" } "manifests" { "public" { "gid" "1" "size" "300" } } }
    "250905" { "dlcappid" "401920" "config" { "oslist" "windows" } "manifests" { "public" { "gid" "2" "size" "100" } } }
    "250911" { "dlcappid" "1426300" "config" { "oslist" "windows" } "manifests" { "public" { "gid" "3" "size" "600" } } }
    "branches" { "public" { "buildid" "77" } }
}
"#,
        );
        let dlc = |name: &str, os: &str, more: &str| {
            parse(&format!(
                r#""common" {{ "name" "The Binding of Isaac: {name}" "type" "DLC" "oslist" "{os}" }} {more}"#
            ))
        };
        let own_depot =
            r#""depots" { "3353471" { "manifests" { "public" { "gid" "4" "size" "700" } } } }"#;
        let infos = [
            (401_920, dlc("Afterbirth", "windows,macos,linux", "")),
            (1_426_300, dlc("Repentance", "windows", "")),
            (3_353_470, dlc("Repentance+", "windows", own_depot)),
            (
                9,
                parse(r#""common" { "name" "Soundtrack" "type" "Music" }"#),
            ),
        ];
        (game, infos.into_iter().collect())
    }

    fn installed(depots: &[(u32, u64)]) -> InstalledApp {
        InstalledApp {
            app_id: 250_900,
            name: String::new(),
            install_dir: "Isaac".into(),
            library: LibraryFolder::new("/x"),
            size_on_disk: 0,
            build_id: 77,
            state_flags: state::FULLY_INSTALLED,
            last_updated: 0,
            installed_depots: depots.iter().copied().collect(),
            dlc_depots: BTreeMap::new(),
            disabled_dlc: BTreeSet::new(),
        }
    }

    #[test]
    fn knows_what_the_mac_version_lacks() {
        let (game, infos) = isaac();
        let product = Product::read(&game);
        assert_eq!(product.mac, Some(MacBuild::Intel));
        assert_eq!(product.tested, Some(Tested::Works));

        let plan = whole_plan(250_900, &game, &infos).unwrap();
        let owned = HashSet::from([401_920, 1_426_300]);
        let list = addons(&game, &infos, &plan, Some(&owned));
        assert_eq!(list.len(), 3, "a soundtrack is no add-on");
        assert_eq!(list[2].size, 700, "its files are listed under its own id");

        let app = installed(&[(250_902, 1), (250_905, 2)]);
        let e = extras(
            "The Binding of Isaac: Rebirth",
            product,
            &list,
            Some(&app),
            &Kept::default(),
        );
        let brief: Vec<_> = e
            .dlc
            .iter()
            .map(|d| (d.title.as_str(), d.owned, d.installed, d.windows_only))
            .collect();
        assert_eq!(
            brief,
            [
                ("Afterbirth", true, true, false),
                ("Repentance", true, false, true),
                ("Repentance+", false, false, true),
            ]
        );
        assert_eq!(
            e.mac_note().unwrap(),
            "The Mac version is for Intel and lacks Repentance."
        );
    }

    #[test]
    fn notices_add_ons_bought_later() {
        let (game, infos) = isaac();
        let plan = whole_plan(250_900, &game, &infos).unwrap();
        let mut app = installed(&[(250_902, 1), (250_905, 2)]);
        let kept = Kept::default();
        let behind = |app: &InstalledApp, owned: &[u32], kept: &Kept| {
            is_behind(app, &plan, kept, Some(&owned.iter().copied().collect()))
        };
        assert!(!behind(&app, &[401_920], &kept));
        assert!(!is_behind(&app, &plan, &kept, None));
        assert!(behind(&app, &[401_920, 1_426_300], &kept));
        let refused = Kept {
            refused: BTreeSet::from([250_911]),
            ..Kept::default()
        };
        assert!(!behind(&app, &[401_920, 1_426_300], &refused));
        app.disabled_dlc.insert(1_426_300);
        assert!(!behind(&app, &[401_920, 1_426_300], &kept));
        app.installed_depots.insert(250_905, 1);
        assert!(behind(&app, &[401_920], &kept), "a new build of an add-on");
    }

    #[test]
    fn picks_depots() {
        let job = |dlc, on_request| DepotJob {
            depot_id: 1,
            key_app_id: 1,
            manifest_id: 1,
            size: 1,
            dlc,
            on_request,
        };
        let plan = InstallPlan {
            app_id: 1,
            name: String::new(),
            install_dir: String::new(),
            build_id: 0,
            branch: String::new(),
            depots: vec![job(None, false), job(Some(5), false), job(Some(6), true)],
            launch: Vec::new(),
        };
        let (mut disabled, mut asked) = (BTreeSet::new(), BTreeSet::new());
        let owned = HashSet::from([5, 6]);
        let picks = |disabled: &_, asked: &_, owned: Option<&HashSet<u32>>| -> Vec<bool> {
            let jobs = plan.depots.iter();
            jobs.map(|d| wanted(d, disabled, asked, owned, None))
                .collect()
        };
        assert_eq!(picks(&disabled, &asked, Some(&owned)), [true, true, false]);
        assert_eq!(
            picks(&disabled, &asked, Some(&HashSet::new())),
            [true, false, false]
        );
        // Shared by family: not owned, yet here. It stays until switched off.
        let here = installed(&[(1, 1)]);
        let nothing = HashSet::new();
        let shared = |disabled: &_| {
            let job = &plan.depots[1];
            wanted(job, disabled, &BTreeSet::new(), Some(&nothing), Some(&here))
        };
        assert!(shared(&BTreeSet::new()) && !shared(&BTreeSet::from([5])));
        let choice = Choice::from([("5".into(), false), ("6".into(), true)]);
        choose(&choice, &plan, &mut disabled, &mut asked);
        assert_eq!(picks(&disabled, &asked, Some(&owned)), [true, false, true]);
        let back = Choice::from([("5".into(), true), ("6".into(), false)]);
        choose(&back, &plan, &mut disabled, &mut asked);
        assert_eq!(picks(&disabled, &asked, None), [true, true, false]);
    }

    #[test]
    fn removes_only_its_own_files() {
        let dir = tempfile::tempdir().unwrap();
        let game = dir.path().join("game");
        let outside = dir.path().join("outside");
        for f in ["Game.exe", "dlc/a", "dlc/deep/b", "saves/mine"] {
            let file = game.join(f);
            std::fs::create_dir_all(file.parent().unwrap()).unwrap();
            std::fs::write(file, "x").unwrap();
        }
        std::fs::create_dir_all(&outside).unwrap();
        std::fs::write(outside.join("precious"), "x").unwrap();
        std::os::unix::fs::symlink(&outside, game.join("link")).unwrap();
        let list = |id: u32, files: &[&str]| {
            (
                id,
                (1, files.iter().map(|f| (*f).to_owned()).collect::<Vec<_>>()),
            )
        };
        let old = BTreeMap::from([
            list(1, &["Game.exe"]),
            list(
                2,
                &[
                    "game.exe",
                    "dlc/a",
                    "dlc/deep/b",
                    "link/precious",
                    "../outside/precious",
                ],
            ),
        ]);
        remove_obsolete(&game, &old, &BTreeMap::from([list(1, &["Game.exe"])]));
        assert!(game.join("Game.exe").exists() && game.join("saves/mine").exists());
        assert!(!game.join("dlc").exists());
        assert!(outside.join("precious").exists());
    }

    #[test]
    fn reads_other_verdicts() {
        let app = |tests: &str| {
            parse(&format!(
                r#""common" {{ "oslist" "windows" "steam_deck_compatibility" {{ {tests} }} }}"#
            ))
        };
        let proton = r#""configuration" { "recommended_runtime" "proton-stable" }"#;
        let read = |t: &str| Product::read(&app(t)).tested;
        assert_eq!(
            read(&format!(r#""steamos_compatibility" "1" {proton}"#)),
            Some(Tested::Fails)
        );
        assert_eq!(
            read(&format!(
                r##""steamos_compatibility" "1" "steamos_tests" {{ "0" {{ "token" "#X_UnsupportedAntiCheat_Other" }} }} {proton}"##
            )),
            Some(Tested::AntiCheat)
        );
        assert_eq!(
            read(
                r#""steamos_compatibility" "2" "configuration" { "recommended_runtime" "native" }"#
            ),
            None,
            "a Linux version says nothing about Wine"
        );
        let mac = |more: &str| {
            Product::read(&parse(&format!(
                r#""common" {{ "oslist" "windows,macos" {more} }}"#
            )))
            .mac
        };
        assert_eq!(mac(""), Some(MacBuild::Old));
        assert_eq!(
            mac(r#""osextended" "macos64,macosapplesilicon""#),
            Some(MacBuild::AppleSilicon)
        );
    }
}
