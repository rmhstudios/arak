//! Bottles: the Windows folders games live in.

use arak_core::bottle::{Bottle, Sync, check_name};
use arak_core::recipe;
use arak_core::renderer::Renderer;
use arak_core::system;
use eframe::egui::{self, Ui};

use super::theme::c;
use super::widgets::{self, Look};
use super::{App, Confirm, icons, page, title};

#[derive(Default)]
pub struct View {
    new: String,
    open: Option<String>,
    /// Where a program chosen from a panel goes.
    target: Option<String>,
}

impl View {
    pub fn target(&self) -> Option<String> {
        self.target.clone()
    }

    pub fn set_target(&mut self, bottle: Option<String>) {
        self.target = bottle;
    }
}

pub fn show(app: &mut App, ui: &mut Ui) {
    let (bottles, busy) = {
        let s = app.backend.state();
        (s.bottles.clone(), s.busy.clone())
    };
    if app.bottles.open.is_none() {
        app.bottles.open = bottles.first().map(|b| b.name.clone());
    }
    page(ui, "bottles", |ui| {
        title(
            ui,
            "Bottles",
            "Each one is its own small Windows. One is enough for most people.",
        );
        for bottle in bottles.iter() {
            card(app, ui, bottle, busy.contains(&bottle.name));
            ui.add_space(8.0);
        }
        widgets::card(ui, |ui| {
            widgets::heading(ui, "New bottle");
            ui.horizontal(|ui| {
                widgets::field(ui, &mut app.bottles.new, "Name", 240.0, false);
                let name = app.bottles.new.trim().to_owned();
                let fine = check_name(&name).is_ok() && !bottles.iter().any(|b| b.name == name);
                ui.add_enabled_ui(fine, |ui| {
                    if widgets::button(ui, None, "Create", Look::Primary).clicked() {
                        app.backend.create_bottle(name.clone());
                        app.bottles.new.clear();
                        app.bottles.open = Some(name);
                    }
                });
            });
        });
    });
}

fn card(app: &mut App, ui: &mut Ui, bottle: &Bottle, busy: bool) {
    let name = &bottle.name;
    let open = app.bottles.open.as_ref() == Some(name);
    widgets::card(ui, |ui| {
        ui.horizontal(|ui| {
            ui.vertical(|ui| {
                ui.set_width(ui.available_width() - 260.0);
                widgets::heading(ui, name);
                ui.horizontal_wrapped(|ui| {
                    if busy {
                        widgets::chip(ui, "Running", c().success);
                    }
                    let task = app.backend.task_for(&format!("bottle:{name}"));
                    match task {
                        Some(task) => super::activity::status(ui, &task),
                        None => {
                            let engines = app.backend.state().engines.clone();
                            let engine = engines
                                .iter()
                                .find(|e| e.id() == bottle.config.engine)
                                .map_or("No engine", |e| e.manifest.display_name.as_str());
                            widgets::small(ui, engine);
                        }
                    }
                });
            });
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let (glyph, label) = if open {
                    (icons::CHEVRON_DOWN, "Close")
                } else {
                    (icons::CHEVRON_RIGHT, "Settings")
                };
                if widgets::icon_button(ui, glyph, label).clicked() {
                    app.bottles.open = (!open).then(|| name.clone());
                }
                if widgets::icon_button(ui, icons::FOLDER_OPEN, "Show drive C").clicked() {
                    let _ = system::open(&bottle.drive_c().to_string_lossy());
                }
                if widgets::icon_button(ui, icons::PLUS, "Add or install a program").clicked() {
                    super::dialogs::choose_program_for(app, name.clone());
                }
                if busy
                    && widgets::button(ui, None, "Stop all", Look::Outline)
                        .on_hover_text("Ends every program in this bottle")
                        .clicked()
                {
                    app.backend.stop(name);
                }
            });
        });
        let shown = ui
            .ctx()
            .animate_bool(egui::Id::unique(("bottle", name)), open);
        if open {
            ui.multiply_opacity(shown);
            ui.add_space(6.0);
            settings(app, ui, bottle, busy);
        }
    });
}

fn settings(app: &mut App, ui: &mut Ui, bottle: &Bottle, busy: bool) {
    let name = bottle.name.clone();
    let mut config = bottle.config.clone();
    let before = serde_json::to_string(&config).unwrap_or_default();
    let engines = app.backend.state().engines.clone();

    widgets::rule(ui);
    let mut engine = config.engine.clone();
    let choices: Vec<(String, String)> = engines
        .iter()
        .map(|e| (e.id().to_owned(), e.manifest.display_name.clone()))
        .collect();
    widgets::setting(
        ui,
        "Engine",
        if busy {
            "Stop what is running to change it."
        } else {
            "The Wine build this bottle runs on. More are under Settings."
        },
        |ui| {
            ui.add_enabled_ui(!busy, |ui| {
                if widgets::dropdown(ui, &format!("engine-{name}"), &mut engine, &choices, 260.0) {
                    app.backend.switch_engine(&name, &engine);
                }
            });
        },
    );
    widgets::rule(ui);
    let mut renderers = vec![(None, "Choose per game".to_owned())];
    renderers.extend(Renderer::ALL.map(|r| (Some(r), r.label().to_owned())));
    widgets::setting(
        ui,
        "Graphics",
        "For every game here that has no choice of its own.",
        |ui| {
            widgets::dropdown(
                ui,
                &format!("renderer-{name}"),
                &mut config.renderer,
                &renderers,
                260.0,
            );
        },
    );
    widgets::rule(ui);
    widgets::setting(
        ui,
        "Thread sync",
        "Msync is fastest. Try the others when a game freezes.",
        |ui| {
            widgets::segmented(
                ui,
                &mut config.sync,
                &[
                    (Sync::Msync, "Msync"),
                    (Sync::Esync, "Esync"),
                    (Sync::None, "Off"),
                ],
            );
        },
    );
    widgets::rule(ui);
    widgets::setting(
        ui,
        "Frame rate limit",
        "A steady rate keeps a laptop cool.",
        |ui| {
            let options = [0, 30, 40, 60, 90, 120].map(|n| {
                (
                    n,
                    if n == 0 {
                        "No limit".to_owned()
                    } else {
                        format!("{n} fps")
                    },
                )
            });
            widgets::dropdown(
                ui,
                &format!("fps-{name}"),
                &mut config.fps_cap,
                &options,
                140.0,
            );
        },
    );
    for (value, label, about) in [
        (
            &mut config.hud,
            "Performance display",
            "Metal’s frame rate and GPU readout over the game.",
        ),
        (
            &mut config.metalfx,
            "MetalFX upscaling",
            "Games that offer DLSS get Apple’s upscaler in its place.",
        ),
        (
            &mut config.steam_overlay,
            "Steam overlay",
            "Shift+Tab in games. It leaves some of them black.",
        ),
        (
            &mut config.avx,
            "AVX instructions",
            "Newer games need them. Needs macOS 15.",
        ),
        (
            &mut config.retina,
            "Full Retina resolution",
            "Sharper, and four times the pixels to draw.",
        ),
        (
            &mut config.command_is_control,
            "Command acts as Control",
            "Mac shortcuts work in Windows programs.",
        ),
    ] {
        widgets::rule(ui);
        widgets::setting(ui, label, about, |ui| {
            widgets::toggle(ui, value, label);
        });
    }
    if serde_json::to_string(&config).unwrap_or_default() != before {
        app.backend.configure(&name, |c| *c = config);
    }

    widgets::rule(ui);
    egui::CollapsingHeader::new("Windows components")
        .id_salt(("components", &name))
        .show(ui, |ui| {
            for recipe in recipe::components() {
                let done = bottle.config.recipes.contains(&recipe.id);
                let running = app
                    .backend
                    .task_for(&format!("recipe:{name}:{}", recipe.id))
                    .is_some();
                widgets::setting(ui, &recipe.title, recipe.summary(), |ui| {
                    ui.add_enabled_ui(!running, |ui| {
                        let label = match (running, done) {
                            (true, _) => "Installing…",
                            (_, true) => "Install again",
                            _ => "Install",
                        };
                        if widgets::button(ui, None, label, Look::Outline).clicked() {
                            app.backend.apply_recipe(&name, &recipe.id, &recipe.title);
                        }
                    });
                });
                ui.add_space(6.0);
            }
        });
    ui.add_space(6.0);
    ui.horizontal(|ui| {
        if widgets::button(ui, None, "Open Steam", Look::Outline).clicked() {
            app.backend.open_steam(&name);
        }
        if widgets::button(ui, None, "Wine settings", Look::Outline).clicked() {
            app.backend.run_program(&name, "winecfg");
        }
        if widgets::button(ui, None, "Registry editor", Look::Outline).clicked() {
            app.backend.run_program(&name, "regedit");
        }
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            ui.add_enabled_ui(!busy, |ui| {
                if widgets::button(ui, Some(icons::TRASH_2), "Delete", Look::Danger).clicked() {
                    app.confirm = Some(Confirm::DeleteBottle(name.clone()));
                }
            });
        });
    });
}
