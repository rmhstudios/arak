//! One game: play it, see what to expect, change how it runs.

use std::collections::BTreeMap;

use arak_core::core::{Game, Source};
use arak_core::dlc::{Choice, Dlc, Extras};
use arak_core::recipe;
use arak_core::renderer::Renderer;
use arak_core::settings::GameSettings;
use arak_core::steam::workshop::{self, Mod};
use arak_core::system;
use arak_core::task::human_bytes;
use eframe::egui::{self, Rect, Sense, Ui, UiBuilder, pos2, vec2};

use super::theme::{self, c};
use super::widgets::{self, Look};
use super::{App, Confirm, Page, icons, library};

#[derive(Default)]
pub struct View {
    key: String,
    settings: GameSettings,
    environment: String,
    /// Where to install it.
    bottle: String,
    /// Add-ons switched on or off and not yet installed or removed.
    dlc: Choice,
    /// What to look for in the Workshop.
    search: String,
}

impl View {
    /// The changes to make along with an install of this game.
    fn take_dlc(&mut self, key: &str) -> Choice {
        if self.key == key {
            std::mem::take(&mut self.dlc)
        } else {
            Choice::new()
        }
    }
}

/// The button for whatever comes next: Play, Install, Update or Stop.
pub fn main_action(app: &mut App, ui: &mut Ui, game: &Game, height: f32) {
    let task = app.backend.task_for(&game.key);
    if let Some(task) = task {
        let (glyph, label) = if task.fraction().is_some() {
            (icons::X, "Pause")
        } else {
            (icons::SQUARE, "Stop")
        };
        if widgets::button_sized(ui, Some(glyph), label, Look::Outline, height).clicked() {
            task.cancel();
        }
        return;
    }
    if game.installed {
        if widgets::button_sized(ui, Some(icons::PLAY), "Play", Look::Primary, height).clicked() {
            app.backend.play(&game.key);
        }
        if game.update
            && widgets::button_sized(ui, Some(icons::DOWNLOAD), "Update", Look::Outline, height)
                .clicked()
        {
            let dlc = app.game.take_dlc(&game.key);
            app.backend.install(&game.key, &game.bottle, false, dlc);
        }
        return;
    }
    if let Some(manager) = &game.managed_by {
        widgets::small(
            ui,
            format!("Installs through {manager}. Add it under Bottles"),
        );
        return;
    }
    if widgets::button_sized(ui, Some(icons::DOWNLOAD), "Install", Look::Primary, height).clicked()
    {
        let bottle = if app.game.key == game.key && !app.game.bottle.is_empty() {
            app.game.bottle.clone()
        } else {
            app.default_bottle()
        };
        let dlc = app.game.take_dlc(&game.key);
        app.backend.install(&game.key, &bottle, false, dlc);
    }
}

pub fn show(app: &mut App, ui: &mut Ui, key: &str) {
    let Some(game) = app.backend.find(key) else {
        app.go(Page::Library);
        return;
    };
    if app.game.key != key {
        let settings = app.backend.core.settings().game(key);
        app.game = View {
            key: key.to_owned(),
            environment: lines(&settings.environment),
            settings,
            bottle: app.default_bottle(),
            dlc: Choice::new(),
            search: String::new(),
        };
        app.backend.look_at(&game);
    }
    super::page(ui, ("game", key), |ui| {
        header(app, ui, &game);
        ui.add_space(14.0);
        if let Some(task) = app.backend.task_for(key) {
            widgets::card(ui, |ui| {
                let width = ui.available_width();
                if task.fraction().is_some() {
                    widgets::progress(ui, task.fraction(), width);
                }
                super::activity::status(ui, &task);
            });
            ui.add_space(8.0);
        }
        let extras = app.backend.state().extras.get(key).cloned();
        let extras = extras.unwrap_or_default();
        let wide = ui.available_width() > 760.0;
        if wide {
            let width = ui.available_width();
            ui.horizontal_top(|ui| {
                ui.spacing_mut().item_spacing.x = 16.0;
                ui.vertical(|ui| {
                    ui.set_width(width * 0.6 - 8.0);
                    options(app, ui, &game, &extras);
                });
                ui.vertical(|ui| {
                    ui.set_width(width * 0.4 - 8.0);
                    expectations(app, ui, &game, &extras);
                    ui.add_space(8.0);
                    files(app, ui, &game);
                });
            });
        } else {
            expectations(app, ui, &game, &extras);
            ui.add_space(8.0);
            options(app, ui, &game, &extras);
            ui.add_space(8.0);
            files(app, ui, &game);
        }
    });
}

fn header(app: &mut App, ui: &mut Ui, game: &Game) {
    if widgets::button(ui, Some(icons::CHEVRON_LEFT), "Library", Look::Ghost).clicked()
        || ui.input(|i| i.key_pressed(egui::Key::Escape))
            && ui.memory(|m| m.focused().is_none())
            && app.confirm.is_none()
    {
        app.go(Page::Library);
    }
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 232.0), Sense::hover());
    theme::surface(ui.painter(), rect, theme::CARD);
    let inside = rect.shrink(1.0);
    let picture = Rect::from_min_max(
        pos2(rect.left() + rect.width() * 0.38, inside.top()),
        inside.max,
    );
    library::art(app, ui, picture, game.hero.as_deref(), "", theme::CARD - 1);
    let surface = c().surface;
    theme::fade(
        ui.painter(),
        Rect::from_min_max(
            picture.min,
            pos2(picture.left() + picture.width() * 0.45, picture.bottom()),
        ),
        surface,
        surface.gamma_multiply(0.0),
    );
    let inner = Rect::from_min_max(
        rect.min + vec2(28.0, 26.0),
        pos2(rect.left() + rect.width() * 0.54, rect.bottom() - 26.0),
    );
    let mut child = ui.new_child(UiBuilder::new().max_rect(inner));
    let ui = &mut child;
    widgets::display(ui, &game.title, 32.0);
    let mut facts = vec![game.source.label().to_owned()];
    if game.minutes_played > 0 {
        facts.push(widgets::duration(game.minutes_played));
    }
    if game.last_played > 0 {
        facts.push(widgets::ago(game.last_played));
    }
    if game.size > 0 {
        facts.push(human_bytes(game.size));
    }
    widgets::data(ui, facts.join("  ·  "));
    ui.with_layout(egui::Layout::bottom_up(egui::Align::LEFT), |ui| {
        ui.horizontal(|ui| {
            main_action(app, ui, game, 40.0);
            if !game.installed && game.managed_by.is_none() {
                let bottles: Vec<(String, String)> = app
                    .backend
                    .state()
                    .bottles
                    .iter()
                    .map(|b| (b.name.clone(), b.name.clone()))
                    .collect();
                if bottles.len() > 1 {
                    widgets::dropdown(ui, "install-in", &mut app.game.bottle, &bottles, 130.0);
                }
            }
        });
    });
}

/// What to expect: the verdict, why, and how the Mac version differs.
fn expectations(app: &mut App, ui: &mut Ui, game: &Game, extras: &Extras) {
    let report = &game.report;
    let missing = extras.missing_on_mac();
    widgets::card(ui, |ui| {
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 8.0;
            let (dot, _) = ui.allocate_exact_size(vec2(8.0, 22.0), Sense::hover());
            let color = library::verdict_color(report.verdict);
            ui.painter().circle_filled(dot.center(), 4.0, color);
            widgets::heading(ui, report.verdict.label());
        });
        if !report.text.is_empty() {
            widgets::muted(ui, &report.text);
        }
        if let Some(recipe) = recipe::find(&report.id).filter(|r| !r.tip.is_empty()) {
            widgets::muted(ui, &recipe.tip);
        }
        if game.source != Source::MacSteam {
            if let Some(note) = extras.mac_note() {
                widgets::muted(ui, note);
            }
            return;
        }
        // The Windows version has what this one lacks.
        let windows = format!("steam:{}", game.steam_id.unwrap_or_default());
        if !missing.is_empty() && app.backend.find(&windows).is_some() {
            widgets::muted(ui, format!("Lacks {}.", missing.join(", ")));
            ui.add_space(4.0);
            if widgets::button(ui, None, "Use the Windows version", Look::Outline).clicked() {
                app.go(Page::Game(windows));
            }
        }
    });
}

/// The game's add-ons: those the account owns with a switch, the rest with a
/// way to the store.
fn dlc(app: &mut App, ui: &mut Ui, game: &Game, extras: &Extras) {
    if extras.dlc.is_empty() || game.source == Source::MacSteam {
        return;
    }
    let busy = app.backend.task_for(&game.key).is_some();
    let (owned, others): (Vec<&Dlc>, Vec<&Dlc>) = extras.dlc.iter().partition(|d| d.owned);
    widgets::card(ui, |ui| {
        widgets::heading(ui, "DLC");
        ui.add_space(2.0);
        for (i, d) in owned.iter().enumerate() {
            if i > 0 {
                widgets::rule(ui);
            }
            let mut on = app.game.dlc.get(&d.id).copied().unwrap_or(d.wanted);
            widgets::setting(ui, &d.title, &about_dlc(d), |ui| {
                ui.add_enabled_ui(!busy, |ui| {
                    if widgets::toggle(ui, &mut on, &d.title).changed() {
                        if on == d.wanted {
                            app.game.dlc.remove(&d.id);
                        } else {
                            app.game.dlc.insert(d.id.clone(), on);
                        }
                    }
                });
            });
        }
        if game.installed && !busy && !app.game.dlc.is_empty() {
            ui.add_space(6.0);
            if widgets::button(ui, None, "Apply", Look::Primary).clicked() {
                let dlc = app.game.take_dlc(&game.key);
                app.backend.install(&game.key, &game.bottle, false, dlc);
            }
        }
        if others.is_empty() {
            return;
        }
        if !owned.is_empty() {
            widgets::rule(ui);
        }
        egui::CollapsingHeader::new(format!("Not owned ({})", others.len()))
            .id_salt("not-owned")
            .show(ui, |ui| {
                for d in others {
                    widgets::setting(ui, &d.title, &about_dlc(d), |ui| {
                        if let Some(page) = &d.store_page
                            && widgets::icon_button(ui, icons::EXTERNAL_LINK, "Open in the store")
                                .clicked()
                        {
                            let _ = system::open(page);
                        }
                    });
                }
            });
    });
    ui.add_space(8.0);
}

/// The game's Workshop mods and a search for more.
fn mods(app: &mut App, ui: &mut Ui, game: &Game, extras: &Extras) {
    let (Some(mods), Some(id)) = (&extras.mods, game.steam_id) else {
        return;
    };
    let busy = app.backend.task_for(&game.key).is_some();
    let mut change: Option<(Mod, bool)> = None;
    widgets::card(ui, |ui| {
        ui.horizontal(|ui| {
            widgets::heading(ui, "Workshop");
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if widgets::icon_button(ui, icons::EXTERNAL_LINK, "Open the Workshop").clicked() {
                    let _ = system::open(&workshop::page(id));
                }
            });
        });
        let width = ui.available_width();
        if widgets::field(ui, &mut app.game.search, "Search for mods", width, false).changed() {
            app.backend.search_mods(game, &app.game.search);
        }
        ui.add_space(4.0);
        let search = app.backend.state().mod_search.clone();
        if app.game.search.trim().is_empty() || search.key != game.key {
            for (i, m) in mods.iter().enumerate() {
                if i > 0 {
                    widgets::rule(ui);
                }
                mod_row(ui, m, true, busy, &mut change);
            }
            return;
        }
        match &search.found {
            None => {
                ui.spinner();
            }
            Some(Err(e)) => {
                widgets::muted(ui, e);
            }
            Some(Ok(found)) if found.is_empty() => {
                widgets::muted(ui, "Nothing found");
            }
            Some(Ok(found)) => {
                for (i, m) in found.iter().enumerate() {
                    if i > 0 {
                        widgets::rule(ui);
                    }
                    let have = mods.iter().any(|have| have.id == m.id);
                    mod_row(ui, m, have, busy, &mut change);
                }
            }
        }
    });
    ui.add_space(8.0);
    if let Some((item, on)) = change {
        app.backend.set_mod(&game.key, &item, on);
    }
}

fn mod_row(ui: &mut Ui, m: &Mod, have: bool, busy: bool, change: &mut Option<(Mod, bool)>) {
    let size = if m.size > 0 {
        human_bytes(m.size)
    } else {
        String::new()
    };
    widgets::setting(ui, &m.title, &size, |ui| {
        ui.add_enabled_ui(!busy, |ui| {
            let (glyph, label) = if have {
                (icons::X, "Unsubscribe")
            } else {
                (icons::PLUS, "Subscribe")
            };
            if widgets::icon_button(ui, glyph, label).clicked() {
                *change = Some((m.clone(), !have));
            }
        });
        if widgets::icon_button(ui, icons::EXTERNAL_LINK, "Open its page").clicked() {
            let _ = system::open(&m.page());
        }
    });
}

/// `618 MB · Windows only`
fn about_dlc(d: &Dlc) -> String {
    let mut parts = Vec::new();
    if d.size > 0 {
        parts.push(human_bytes(d.size));
    }
    if d.windows_only {
        parts.push("Windows only".to_owned());
    }
    parts.join("  ·  ")
}

fn options(app: &mut App, ui: &mut Ui, game: &Game, extras: &Extras) {
    if game.source == Source::MacSteam {
        if !game.description.is_empty() {
            widgets::card(ui, |ui| widgets::muted(ui, &game.description));
        }
        return;
    }
    if !game.description.is_empty() {
        widgets::card(ui, |ui| widgets::muted(ui, &game.description));
        ui.add_space(8.0);
    }
    dlc(app, ui, game, extras);
    mods(app, ui, game, extras);
    let before = app.game.settings.clone();
    let mut change_licence = false;
    widgets::card(ui, |ui| {
        widgets::heading(ui, "How it runs");
        ui.add_space(4.0);
        let renderers = app.backend.state().renderers.clone();
        let mut choices = vec![(None, "Choose for me".to_owned())];
        choices.extend(renderers.iter().map(|(r, problem)| {
            let label = if problem.is_none() {
                r.label().to_owned()
            } else {
                format!("{} (not available)", r.label())
            };
            (Some(*r), label)
        }));
        let chosen = app.game.settings.renderer;
        let about = chosen.map_or("", Renderer::description);
        let settings = &mut app.game.settings;
        widgets::setting(ui, "Graphics", about, |ui| {
            widgets::dropdown(ui, "renderer", &mut settings.renderer, &choices, 210.0);
        });
        if let Some(r) = settings.renderer
            && let Some((_, Some(problem))) = renderers.iter().find(|(known, _)| *known == r)
        {
            ui.horizontal(|ui| {
                ui.label(egui::RichText::new(problem).size(12.5).color(c().warning));
                if r == Renderer::D3dmetal && !app.backend.core.apple_licence_accepted() {
                    change_licence =
                        widgets::button(ui, None, "Read the licence", Look::Outline).clicked();
                }
            });
        }
        widgets::rule(ui);
        widgets::setting(ui, "Launch options", "", |ui| {
            widgets::field(ui, &mut settings.arguments, "-windowed", 210.0, false);
        });
        if game.source == Source::Steam {
            widgets::rule(ui);
            let mut through = !settings.without_steam;
            widgets::setting(
                ui,
                "Start through Steam",
                "Needed for online play, achievements and most copy protection.",
                |ui| {
                    widgets::toggle(ui, &mut through, "Start through Steam");
                },
            );
            settings.without_steam = !through;
        }
        widgets::rule(ui);
        widgets::setting(ui, "Hide from the library", "", |ui| {
            widgets::toggle(ui, &mut settings.hidden, "Hide from the library");
        });
        widgets::rule(ui);
        egui::CollapsingHeader::new("Environment variables")
            .id_salt("env")
            .show(ui, |ui| {
                let edit = ui.add(
                    egui::TextEdit::multiline(&mut app.game.environment)
                        .id(egui::Id::unique("environment"))
                        .font(theme::mono(12.5))
                        .hint_text("NAME=value, one per line")
                        .desired_rows(3)
                        .margin(egui::Margin::same(12))
                        .desired_width(f32::INFINITY),
                );
                if edit.lost_focus() {
                    app.game.settings.environment = parse(&app.game.environment);
                }
            });
    });
    if change_licence {
        app.backend.state().licence_for = Some(String::new());
    }
    if app.game.settings != before {
        let (key, new) = (game.key.clone(), app.game.settings.clone());
        app.backend.core.update_settings(|s| {
            let entry = s.games.entry(key).or_default();
            // Time played may have moved on since this page opened.
            *entry = GameSettings {
                seconds_played: entry.seconds_played,
                best_run: entry.best_run.take(),
                last_played: entry.last_played,
                ..new
            };
        });
        app.backend.reload();
    }
}

fn files(app: &mut App, ui: &mut Ui, game: &Game) {
    if !game.installed || game.source == Source::MacSteam {
        return;
    }
    let busy = app.backend.task_for(&game.key).is_some();
    widgets::card(ui, |ui| {
        widgets::heading(ui, "Files");
        if app.backend.state().bottles.len() > 1 {
            widgets::small(ui, format!("In the bottle {}", game.bottle));
        }
        ui.add_space(2.0);
        ui.horizontal_wrapped(|ui| {
            if let Some(dir) = &game.dir
                && widgets::button(ui, Some(icons::FOLDER_OPEN), "Show", Look::Outline).clicked()
            {
                let _ = system::open(&dir.to_string_lossy());
            }
            ui.add_enabled_ui(!busy, |ui| {
                if matches!(game.source, Source::Steam | Source::Epic)
                    && game.managed_by.is_none()
                    && widgets::button(ui, Some(icons::SHIELD_CHECK), "Verify", Look::Outline)
                        .on_hover_text("Checks every file and downloads what is damaged")
                        .clicked()
                {
                    app.backend
                        .install(&game.key, &game.bottle, true, Choice::new());
                }
                let label = if game.source == Source::Program {
                    "Remove from library"
                } else {
                    "Uninstall"
                };
                if widgets::button(ui, Some(icons::TRASH_2), label, Look::Danger).clicked() {
                    app.confirm = Some(Confirm::Uninstall {
                        key: game.key.clone(),
                        title: game.title.clone(),
                    });
                }
            });
        });
    });
}

fn lines(environment: &BTreeMap<String, String>) -> String {
    environment
        .iter()
        .map(|(k, v)| format!("{k}={v}"))
        .collect::<Vec<_>>()
        .join("\n")
}

pub fn parse(text: &str) -> BTreeMap<String, String> {
    text.lines()
        .filter_map(|line| line.trim().split_once('='))
        .map(|(k, v)| (k.trim().to_owned(), v.trim().to_owned()))
        .filter(|(k, _)| !k.is_empty() && k.chars().all(|c| c.is_ascii_alphanumeric() || c == '_'))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn environment_lines_round_trip() {
        let env = parse("A=1\n not a line \nB = x=y \n=bad\nBAD NAME=1");
        assert_eq!(env.len(), 2);
        assert_eq!(env["B"], "x=y");
        assert_eq!(parse(&lines(&env)), env);
    }
}
