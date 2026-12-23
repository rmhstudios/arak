//! Arak's own settings, its engines, and where things come from.

use arak_core::engine::Manifest;
use arak_core::settings::Appearance;
use arak_core::system;
use arak_core::task::human_bytes;
use eframe::egui::{self, Ui};

use super::theme::{self, c};
use super::widgets::{self, Look};
use super::{App, page, title};

pub fn show(app: &mut App, ui: &mut Ui) {
    let core = app.backend.core.clone();
    let mut settings = core.settings();
    page(ui, "settings", |ui| {
        title(ui, "Settings", "");
        let mut changed = false;
        widgets::card(ui, |ui| {
            widgets::setting(ui, "Appearance", "", |ui| {
                if widgets::segmented(
                    ui,
                    &mut settings.appearance,
                    &[
                        (Appearance::System, "Auto"),
                        (Appearance::Day, "Day"),
                        (Appearance::Night, "Night"),
                    ],
                ) {
                    super::set_appearance(ui.ctx(), settings.appearance);
                    changed = true;
                }
            });
            widgets::rule(ui);
            let bottles: Vec<(String, String)> = app
                .backend
                .state()
                .bottles
                .iter()
                .map(|b| (b.name.clone(), b.name.clone()))
                .collect();
            widgets::setting(ui, "Install new games in", "", |ui| {
                changed |= widgets::dropdown(
                    ui,
                    "default-bottle",
                    &mut settings.default_bottle,
                    &bottles,
                    200.0,
                );
            });
            widgets::rule(ui);
            widgets::setting(
                ui,
                "Look for new versions",
                "Every change to Arak becomes a release on GitHub.",
                |ui| {
                    changed |=
                        widgets::toggle(ui, &mut settings.check_updates, "Look for new versions")
                            .changed();
                },
            );
            widgets::rule(ui);
            widgets::setting(
                ui,
                "Refresh compatibility reports",
                &format!(
                    "Once a week. {} games are known to this copy.",
                    core.compat().len()
                ),
                |ui| {
                    changed |= widgets::toggle(
                        ui,
                        &mut settings.refresh_compatibility,
                        "Refresh compatibility reports",
                    )
                    .changed();
                },
            );
        });
        if changed {
            core.update_settings(|s| {
                s.appearance = settings.appearance;
                s.default_bottle = settings.default_bottle.clone();
                s.check_updates = settings.check_updates;
                s.refresh_compatibility = settings.refresh_compatibility;
            });
        }
        ui.add_space(8.0);
        engines(app, ui);
        ui.add_space(8.0);
        about(app, ui);
    });
}

fn engines(app: &mut App, ui: &mut Ui) {
    let installed = app.backend.state().engines.clone();
    let chosen = app.backend.core.default_engine().map(|e| e.id().to_owned());
    widgets::card(ui, |ui| {
        widgets::heading(ui, "Engines");
        widgets::muted(
            ui,
            "Wine with its graphics layers. New bottles use the marked one.",
        );
        for manifest in Manifest::catalogue(system::macos_version()) {
            widgets::rule(ui);
            let have = installed.iter().find(|e| e.id() == manifest.id);
            let task = app.backend.task_for(&format!("engine:{}", manifest.id));
            let current = chosen.as_ref() == Some(&manifest.id);
            let about = match (&task, have) {
                (Some(task), _) => task.phase(),
                (None, Some(_)) if current => "Installed. Used for new bottles".into(),
                (None, Some(_)) => "Installed".into(),
                (None, None) => format!("{} to download", human_bytes(manifest.download_size())),
            };
            widgets::setting(ui, &manifest.display_name, &about, |ui| {
                if let Some(task) = &task {
                    if widgets::button(ui, None, "Cancel", Look::Ghost).clicked() {
                        task.cancel();
                    }
                    widgets::progress(ui, task.fraction(), 160.0);
                } else if have.is_some() {
                    if widgets::button(ui, None, "Remove", Look::Ghost).clicked() {
                        app.backend.remove_engine(&manifest.id);
                    }
                    if !current && widgets::button(ui, None, "Use", Look::Outline).clicked() {
                        app.backend
                            .core
                            .update_settings(|s| s.engine = manifest.id.clone());
                    }
                } else if widgets::button(ui, None, "Install", Look::Outline).clicked() {
                    app.backend.install_engine(manifest.clone());
                }
            });
        }
        widgets::rule(ui);
        let accepted = app.backend.core.apple_licence_accepted();
        widgets::setting(
            ui,
            "Apple D3DMetal",
            if accepted {
                "You accepted Apple’s licence. Direct3D 12 games can use it."
            } else {
                "Most Direct3D 12 games need it. It comes under Apple’s own licence."
            },
            |ui| {
                let label = if accepted {
                    "Read again"
                } else {
                    "Read the licence"
                };
                if widgets::button(ui, None, label, Look::Outline).clicked() {
                    app.backend.state().licence_for = Some(String::new());
                }
            },
        );
    });
}

fn about(app: &mut App, ui: &mut Ui) {
    widgets::card(ui, |ui| {
        ui.horizontal(|ui| {
            let (r, _) = ui.allocate_exact_size(egui::vec2(44.0, 40.0), egui::Sense::hover());
            super::mark(ui.painter(), r.center(), 18.0);
            ui.vertical(|ui| {
                ui.label(
                    egui::RichText::new(format!("Arak {}", arak_core::update::VERSION))
                        .font(theme::strong(15.0)),
                );
                widgets::small(
                    ui,
                    "By RMH Studios. Free software under the GPL, version 3.",
                );
            });
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if widgets::button(ui, None, "Check for updates", Look::Outline).clicked() {
                    let b = app.backend.clone();
                    app.backend
                        .runtime
                        .spawn(async move { b.check_update(true).await });
                }
                if widgets::button(ui, None, "Show data folder", Look::Outline).clicked() {
                    let _ = system::open(&app.backend.core.paths.home.to_string_lossy());
                }
            });
        });
        ui.add_space(4.0);
        ui.label(
            egui::RichText::new(
                "Arak stands on Wine, DXMT, DXVK, MoltenVK and Apple’s Game Porting Toolkit, on the \
                 engine builds and reports of the Highball project, and on anti-cheat data from \
                 AreWeAntiCheatYet. It is not affiliated with Valve, Epic Games or Apple.",
            )
            .size(12.0)
            .color(c().muted),
        );
    });
}
