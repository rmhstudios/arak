//! Questions over the page, and short notices.

use std::path::PathBuf;

use arak_core::renderer::APPLE_LICENCE_TEXT;
use eframe::egui::{self, Align2, Ui, vec2};

use super::theme::{self, c};
use super::widgets::{self, Look};
use super::{App, Confirm};

fn modal(ctx: &egui::Context, id: &str, width: f32, content: impl FnOnce(&mut Ui)) -> bool {
    let frame = egui::Frame::new()
        .fill(c().surface)
        .stroke(egui::Stroke::new(1.0, c().border))
        .corner_radius(theme::CARD)
        .inner_margin(26)
        .shadow(ctx.global_style().visuals.window_shadow);
    egui::Modal::new(egui::Id::unique(id))
        .frame(frame)
        .backdrop_color(egui::Color32::from_black_alpha(90))
        .show(ctx, |ui| {
            ui.set_width(width);
            content(ui);
        })
        .should_close()
}

fn buttons(ui: &mut Ui, content: impl FnOnce(&mut Ui)) {
    ui.add_space(12.0);
    ui.allocate_ui_with_layout(
        vec2(ui.available_width(), 34.0),
        egui::Layout::right_to_left(egui::Align::Center),
        content,
    );
}

pub fn show(app: &mut App, ctx: &egui::Context) {
    confirm(app, ctx);
    dropped(app, ctx);
    licence(app, ctx);
    crash(app, ctx);
}

fn confirm(app: &mut App, ctx: &egui::Context) {
    let Some(question) = app.confirm.clone() else {
        return;
    };
    let is_program =
        matches!(&question, Confirm::Uninstall { key, .. } if key.starts_with("program:"));
    let (title, text, action) = match &question {
        Confirm::Uninstall { title, .. } if is_program => (
            format!("Remove {title}?"),
            "It leaves the library. Its files stay where they are.".to_owned(),
            "Remove",
        ),
        Confirm::Uninstall { title, .. } => (
            format!("Uninstall {title}?"),
            "Its files are deleted. Saves inside the game’s own folder go with them; most games keep theirs elsewhere in the bottle.".to_owned(),
            "Uninstall",
        ),
        Confirm::DeleteBottle(name) => (
            format!("Delete {name}?"),
            "Every game, save and program inside it is deleted. This cannot be undone.".to_owned(),
            "Delete bottle",
        ),
    };
    let mut done = false;
    let closed = modal(ctx, "confirm", 400.0, |ui| {
        widgets::heading(ui, &title);
        widgets::muted(ui, &text);
        buttons(ui, |ui| {
            if widgets::button(ui, None, action, Look::Danger).clicked() {
                match &question {
                    Confirm::Uninstall { key, .. } => app.backend.uninstall(key),
                    Confirm::DeleteBottle(name) => app.backend.delete_bottle(name),
                }
                done = true;
            }
            done |= widgets::button(ui, None, "Keep it", Look::Outline).clicked();
        });
    });
    if done || closed {
        app.confirm = None;
    }
}

fn dropped(app: &mut App, ctx: &egui::Context) {
    let Some(file) = app.dropped.clone() else {
        return;
    };
    if !arak_core::pe::is_windows_program(&file) {
        app.dropped = None;
        app.backend
            .notify("That is not a Windows program (.exe or .msi)", true);
        return;
    }
    let name = file
        .file_name()
        .unwrap_or_default()
        .to_string_lossy()
        .into_owned();
    let mut done = false;
    let closed = modal(ctx, "dropped", 440.0, |ui| {
        widgets::heading(ui, &name);
        widgets::muted(
            ui,
            "Is this an installer, or the game itself? A game stays where it is and joins your library.",
        );
        buttons(ui, |ui| {
            let bottle = app.bottles.target().unwrap_or_else(|| app.default_bottle());
            for (installer, label, look) in [
                (true, "Run the installer", Look::Primary),
                (false, "Add to library", Look::Outline),
            ] {
                if widgets::button(ui, None, label, look).clicked() {
                    app.backend.open_file(&bottle, file.clone(), installer);
                    done = true;
                }
            }
            done |= widgets::button(ui, None, "Cancel", Look::Ghost).clicked();
        });
    });
    if done || closed {
        app.dropped = None;
        app.bottles.set_target(None);
    }
}

fn licence(app: &mut App, ctx: &egui::Context) {
    if app.backend.state().licence_for.is_none() {
        return;
    }
    let accepted = app.backend.core.apple_licence_accepted();
    let mut done = false;
    let closed = modal(ctx, "licence", 620.0, |ui| {
        widgets::heading(ui, "Apple’s licence for D3DMetal");
        widgets::muted(
            ui,
            "D3DMetal runs Direct3D 12 games. It is Apple’s, not Arak’s, and Apple asks you to agree to this first.",
        );
        ui.add_space(6.0);
        egui::Frame::new()
            .fill(c().subtle)
            .corner_radius(theme::CONTROL)
            .inner_margin(14)
            .show(ui, |ui| {
                egui::ScrollArea::vertical()
                    .max_height(300.0)
                    .auto_shrink(false)
                    .show(ui, |ui| {
                        ui.label(egui::RichText::new(APPLE_LICENCE_TEXT).size(12.0));
                    });
            });
        buttons(ui, |ui| {
            if accepted {
                done |= widgets::button(ui, None, "Close", Look::Outline).clicked();
                return;
            }
            if widgets::button(ui, None, "I agree", Look::Primary).clicked() {
                app.backend.accept_licence();
                done = true;
            }
            done |= widgets::button(ui, None, "Not now", Look::Outline).clicked();
        });
    });
    if done || closed {
        app.backend.state().licence_for = None;
    }
}

fn crash(app: &mut App, ctx: &egui::Context) {
    let Some(crash) = app.backend.state().crash.clone() else {
        return;
    };
    let mut done = false;
    let closed = modal(ctx, "crash", 460.0, |ui| {
        widgets::heading(ui, &format!("{} closed right away", crash.title));
        let text = match crash.suggestion {
            Some(r) => format!(
                "That often comes down to graphics. {} is worth a try, and Arak will remember it.",
                r.label()
            ),
            None => "The log may say why.".to_owned(),
        };
        widgets::muted(ui, text);
        buttons(ui, |ui| {
            if let Some(renderer) = crash.suggestion
                && widgets::button(
                    ui,
                    None,
                    &format!("Play with {}", renderer.label()),
                    Look::Primary,
                )
                .clicked()
            {
                app.backend.core.update_settings(|s| {
                    s.games.entry(crash.key.clone()).or_default().renderer = Some(renderer);
                });
                app.game = super::game::View::default();
                app.backend.play(&crash.key);
                done = true;
            }
            if let Some(log) = &crash.log
                && widgets::button(ui, None, "Open the log", Look::Outline).clicked()
            {
                let _ = arak_core::system::open(&log.to_string_lossy());
            }
            done |= widgets::button(ui, None, "Close", Look::Ghost).clicked();
        });
    });
    if done || closed {
        app.backend.state().crash = None;
    }
}

pub fn choose_program(app: &mut App) {
    choose_program_for(app, app.default_bottle());
}

/// The system's file panel.
pub fn choose_program_for(app: &mut App, bottle: String) {
    app.bottles.set_target(Some(bottle));
    let chosen: Option<PathBuf> = rfd::FileDialog::new()
        .set_title("Choose a Windows program or installer")
        .add_filter("Windows programs", &["exe", "msi", "bat", "EXE", "MSI"])
        .pick_file();
    app.dropped = chosen;
}

/// Short messages at the foot of the window.
///
/// `sidebar` is how much of the window's left the sidebar takes.
pub fn notices(app: &App, ctx: &egui::Context, sidebar: f32) {
    let notices = app.backend.state().notices.clone();
    let mut close = None;
    let room = ctx.content_rect().width() - sidebar - 2.0 * 22.0;
    let mut below = 22.0;
    for notice in notices.iter().rev() {
        let area = egui::Area::new(egui::Id::unique(("notice", notice.id)))
            .anchor(
                Align2::CENTER_BOTTOM,
                vec2(
                    sidebar / 2.0,
                    -theme::glide(ctx, egui::Id::unique(("notice-y", notice.id)), below),
                ),
            )
            .order(egui::Order::Foreground)
            .show(ctx, |ui| {
                egui::Frame::new()
                    .fill(c().text)
                    .corner_radius(theme::CARD)
                    .inner_margin(egui::Margin::symmetric(20, 13))
                    .shadow(ctx.global_style().visuals.popup_shadow)
                    .show(ui, |ui| {
                        ui.set_max_width((room - 40.0).min(560.0));
                        ui.horizontal(|ui| {
                            if notice.error {
                                let (r, _) =
                                    ui.allocate_exact_size(vec2(18.0, 18.0), egui::Sense::hover());
                                widgets::icon(
                                    ui.painter(),
                                    r.center(),
                                    super::icons::CIRCLE_ALERT,
                                    17.0,
                                    c().bg,
                                );
                            }
                            let label = ui.add(
                                egui::Label::new(
                                    egui::RichText::new(&notice.text).color(c().bg).size(13.5),
                                )
                                .sense(egui::Sense::click())
                                .wrap(),
                            );
                            if label.clicked() {
                                close = Some(notice.id);
                            }
                        });
                    });
            });
        below += area.response.rect.height() + 10.0;
    }
    if let Some(id) = close {
        app.backend.state().notices.retain(|n| n.id != id);
    }
}
