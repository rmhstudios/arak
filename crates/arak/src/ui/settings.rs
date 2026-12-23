//! Arak's own settings, its engines, and where things come from.

use arak_core::engine::Manifest;
use arak_core::settings::{Appearance, Settings};
use arak_core::system;
use arak_core::task::human_bytes;
use eframe::egui::{self, Rect, Sense, Stroke, Ui, pos2, vec2};

use super::palettes::{self, THEMES, Theme};
use super::theme::{self, c};
use super::widgets::{self, Look};
use super::{App, icons, page, title};

pub fn show(app: &mut App, ui: &mut Ui) {
    let core = app.backend.core.clone();
    let mut settings = core.settings();
    page(ui, "settings", |ui| {
        title(ui, "Settings", "");
        let mut changed = false;
        widgets::card(ui, |ui| changed |= appearance(ui, &mut settings));
        if changed {
            super::set_appearance(ui.ctx(), &settings);
        }
        ui.add_space(8.0);
        widgets::card(ui, |ui| {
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
                s.light_theme = settings.light_theme.clone();
                s.dark_theme = settings.dark_theme.clone();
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

/// Light or dark, and the theme for each.
fn appearance(ui: &mut Ui, settings: &mut Settings) -> bool {
    let mut changed = false;
    widgets::setting(ui, "Appearance", "", |ui| {
        changed = widgets::segmented(
            ui,
            &mut settings.appearance,
            &[
                (Appearance::System, "Auto"),
                (Appearance::Day, "Light"),
                (Appearance::Night, "Dark"),
            ],
        );
    });
    for (night, label) in [(false, "Light theme"), (true, "Dark theme")] {
        widgets::rule(ui);
        ui.label(label);
        ui.add_space(2.0);
        let chosen = if night {
            &mut settings.dark_theme
        } else {
            &mut settings.light_theme
        };
        if let Some(id) = themes(ui, palettes::find(chosen, night), night) {
            id.clone_into(chosen);
            changed = true;
            // What was just chosen should show.
            if settings.appearance != Appearance::System {
                settings.appearance = if night {
                    Appearance::Night
                } else {
                    Appearance::Day
                };
            }
        }
        if !night {
            ui.add_space(4.0);
        }
    }
    changed
}

/// The themes of one kind as small pictures of the window. Returns the id of
/// one that was clicked.
fn themes(ui: &mut Ui, chosen: &Theme, night: bool) -> Option<&'static str> {
    const GAP: f32 = 12.0;
    let all: Vec<&'static Theme> = THEMES.iter().filter(|t| t.colors.night == night).collect();
    let width = ui.available_width();
    // Numbers that divide both lists, so that no row is left with one.
    let columns = [6.0, 3.0]
        .into_iter()
        .find(|n| (width + GAP) / n - GAP >= 112.0)
        .unwrap_or(2.0);
    let size = vec2((width - GAP * (columns - 1.0)) / columns, 100.0);
    let columns = columns as usize;
    let rows = all.len().div_ceil(columns) as f32;
    let (area, _) = ui.allocate_exact_size(
        vec2(width, rows * size.y + (rows - 1.0) * GAP),
        Sense::hover(),
    );
    let mut clicked = None;
    for (i, theme) in all.into_iter().enumerate() {
        let at = vec2((i % columns) as f32, (i / columns) as f32) * (size + vec2(GAP, GAP));
        let rect = Rect::from_min_size(area.min + at, size);
        let current = theme.id == chosen.id;
        let response = ui.interact(rect, egui::Id::unique(("theme", theme.id)), Sense::click());
        response.widget_info(|| {
            egui::WidgetInfo::selected(egui::Role::RadioButton, true, current, theme.name)
        });
        let hover = ui.ctx().animate_bool(response.id, response.hovered());
        let lit = ui.ctx().animate_bool(response.id.with("current"), current);
        let picture = Rect::from_min_size(rect.min, vec2(size.x, 74.0));
        preview(ui.painter(), picture, theme);
        let line = c().border.lerp_to_gamma(c().edge, hover);
        ui.painter().rect_stroke(
            picture,
            theme::CONTROL,
            Stroke::new(1.0 + lit, line.lerp_to_gamma(c().accent, lit)),
            egui::StrokeKind::Inside,
        );
        widgets::focus_ring(ui, &response, picture, theme::CONTROL);
        ui.painter().text(
            pos2(rect.left() + 1.0, rect.bottom() - 10.0),
            egui::Align2::LEFT_CENTER,
            theme.name,
            theme::regular(12.5),
            c().muted.lerp_to_gamma(c().text, lit.max(hover)),
        );
        if current {
            widgets::icon(
                ui.painter(),
                pos2(rect.right() - 8.0, rect.bottom() - 10.0),
                icons::CHECK,
                13.0,
                c().accent,
            );
        }
        if response
            .on_hover_cursor(egui::CursorIcon::PointingHand)
            .clicked()
            && !current
        {
            clicked = Some(theme.id);
        }
    }
    clicked
}

/// The window in small: sidebar, a title and a line of text, the main button.
fn preview(painter: &egui::Painter, rect: Rect, theme: &Theme) {
    let c = &theme.colors;
    let round = theme::CONTROL;
    painter.rect_filled(rect, round, c.bg);
    let rail = Rect::from_min_size(rect.min, vec2(rect.width() * 0.26, rect.height()));
    painter.rect_filled(
        rail,
        egui::CornerRadius {
            nw: round,
            sw: round,
            ne: 0,
            se: 0,
        },
        c.surface,
    );
    painter.vline(rail.right(), rect.y_range(), Stroke::new(1.0, c.border));
    let bar = |x: f32, y: f32, w: f32, h: f32, color| {
        let min = rect.min + vec2(x, y);
        painter.rect_filled(Rect::from_min_size(min, vec2(w, h)), h / 3.0, color);
    };
    let item = rail.width() - 16.0;
    bar(8.0, 12.0, item, 3.0, c.accent);
    bar(8.0, 20.0, item, 3.0, c.muted);
    bar(8.0, 28.0, item, 3.0, c.muted);
    let x = rail.width() + 12.0;
    let room = rect.width() - x - 12.0;
    bar(x, 13.0, room * 0.6, 6.0, c.text);
    bar(x, 26.0, room * 0.9, 3.0, c.muted);
    bar(x, 33.0, room * 0.7, 3.0, c.muted);
    bar(x, 48.0, 28.0, 11.0, c.accent);
}

fn engines(app: &mut App, ui: &mut Ui) {
    let installed = app.backend.state().engines.clone();
    let chosen = app
        .backend
        .core
        .default_engine_of(&installed)
        .map(|e| e.id().to_owned());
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
                        app.backend.reload();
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
