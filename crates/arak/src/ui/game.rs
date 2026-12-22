//! One game: play it, see what to expect, change how it runs.

use std::collections::BTreeMap;

use arak_core::compat::Verdict;
use arak_core::core::{Game, Source};
use arak_core::recipe;
use arak_core::renderer::Renderer;
use arak_core::settings::GameSettings;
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
            app.backend.install(&game.key, &game.bottle, false);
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
        app.backend.install(&game.key, &bottle, false);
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
        };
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
        let wide = ui.available_width() > 760.0;
        if wide {
            let width = ui.available_width();
            ui.horizontal_top(|ui| {
                ui.spacing_mut().item_spacing.x = 16.0;
                ui.vertical(|ui| {
                    ui.set_width(width * 0.6 - 8.0);
                    options(app, ui, &game);
                });
                ui.vertical(|ui| {
                    ui.set_width(width * 0.4 - 8.0);
                    expectations(ui, &game);
                    ui.add_space(8.0);
                    files(app, ui, &game);
                });
            });
        } else {
            expectations(ui, &game);
            ui.add_space(8.0);
            options(app, ui, &game);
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
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 264.0), Sense::hover());
    theme::surface(ui.painter(), rect, 24);
    let inside = rect.shrink(1.0);
    let picture = Rect::from_min_max(
        pos2(rect.left() + rect.width() * 0.38, inside.top()),
        inside.max,
    );
    library::art(app, ui, picture, game.hero.as_deref(), "", 23);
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
    ui.label(
        egui::RichText::new(game.source.label())
            .font(theme::strong(13.0))
            .color(c().accent),
    );
    widgets::display(ui, &game.title, 40.0);
    let mut facts = Vec::new();
    if game.installed || game.minutes_played > 0 {
        facts.push(widgets::duration(game.minutes_played));
    }
    if game.last_played > 0 {
        facts.push(widgets::ago(game.last_played));
    }
    if game.size > 0 {
        facts.push(human_bytes(game.size));
    }
    if !facts.is_empty() {
        widgets::data(ui, facts.join("  ·  "));
    }
    ui.with_layout(egui::Layout::bottom_up(egui::Align::LEFT), |ui| {
        ui.horizontal(|ui| {
            main_action(app, ui, game, 46.0);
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

fn expectations(ui: &mut Ui, game: &Game) {
    widgets::card(ui, |ui| {
        widgets::heading(ui, "On this Mac");
        let report = &game.report;
        if game.source == Source::MacSteam {
            widgets::chip(ui, "Native", c().success);
            widgets::muted(ui, "A Mac game. Steam for Mac runs it without Arak’s help.");
            return;
        }
        widgets::chip(
            ui,
            report.verdict.label(),
            library::verdict_color(report.verdict),
        );
        let text = if report.text.is_empty() {
            match report.verdict {
                Verdict::Unknown => "Nobody has reported on this game yet. It may well work.",
                Verdict::Blocked => "Its anti-cheat refuses to run outside Windows.",
                _ => "",
            }
        } else {
            &report.text
        };
        if !text.is_empty() {
            widgets::muted(ui, text);
        }
        if report.native_mac {
            widgets::muted(ui, "There is also a Mac version of this game.");
        }
        if let Some(recipe) = recipe::find(&report.id) {
            ui.add_space(4.0);
            egui::CollapsingHeader::new("Fixes Arak applies")
                .id_salt("fixes")
                .show(ui, |ui| {
                    for note in recipe.notes() {
                        widgets::small(ui, note);
                    }
                });
        }
    });
}

fn options(app: &mut App, ui: &mut Ui, game: &Game) {
    if game.source == Source::MacSteam {
        if !game.description.is_empty() {
            widgets::card(ui, |ui| widgets::muted(ui, &game.description));
        }
        return;
    }
    if !game.description.is_empty() {
        widgets::card(ui, |ui| {
            widgets::heading(ui, "About");
            widgets::muted(ui, &game.description);
        });
        ui.add_space(8.0);
    }
    let before = app.game.settings.clone();
    let mut change_licence = false;
    widgets::card(ui, |ui| {
        widgets::heading(ui, "How it runs");
        ui.add_space(4.0);
        let engine = app.backend.core.default_engine();
        let macos = system::macos_version().0;
        let mut choices = vec![(None, "Choose for me".to_owned())];
        choices.extend(Renderer::ALL.into_iter().map(|r| {
            let usable = engine.as_ref().is_none_or(|e| r.is_available(e, macos));
            let label = if usable {
                r.label().to_owned()
            } else {
                format!("{} (not available)", r.label())
            };
            (Some(r), label)
        }));
        let about = app.game.settings.renderer.map_or(
            "Picked from what the game uses and what others report.",
            |r| r.description(),
        );
        let settings = &mut app.game.settings;
        widgets::setting(ui, "Graphics", about, |ui| {
            widgets::dropdown(ui, "renderer", &mut settings.renderer, &choices, 210.0);
        });
        if let (Some(r), Some(engine)) = (settings.renderer, &engine)
            && let Some(problem) = r.problem(engine, macos)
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
        widgets::setting(
            ui,
            "Launch options",
            "Added to the game’s command line.",
            |ui| {
                widgets::field(ui, &mut settings.arguments, "-windowed", 210.0, false);
            },
        );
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
        if !game.bottle.is_empty() {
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
                    app.backend.install(&game.key, &game.bottle, true);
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
