//! What Arak is doing, and what it did.

use std::time::Duration;

use arak_core::task::{State, Task, human_bytes};
use eframe::egui::{self, Ui, vec2};

use super::theme::{self, c};
use super::widgets::{self, Look};
use super::{App, icons, page, title};

/// `Downloading · 1.2 GB of 4 GB · 38 MB/s · 2 min left`
pub fn status(ui: &mut Ui, task: &Task) {
    let mut parts = vec![task.phase()];
    let (done, total) = task.progress();
    if total > 0 {
        parts.push(format!("{} of {}", human_bytes(done), human_bytes(total)));
        if let Some(speed) = task.speed() {
            parts.push(format!("{}/s", human_bytes(speed as u64)));
            let left = (total.saturating_sub(done)) as f64 / speed;
            parts.push(match left as u64 {
                0..60 => "under a minute left".into(),
                s @ 60..5400 => format!("{} min left", s / 60 + 1),
                s => format!("{} h left", s / 3600 + 1),
            });
        }
    }
    parts.retain(|p| !p.is_empty());
    widgets::small(ui, parts.join("  ·  "));
}

pub fn show(app: &mut App, ui: &mut Ui) {
    let tasks = app.backend.state().tasks.clone();
    page(ui, "activity", |ui| {
        title(ui, "Activity", "");
        if tasks.is_empty() {
            widgets::card(ui, |ui| {
                ui.horizontal(|ui| {
                    let (r, _) = ui.allocate_exact_size(vec2(84.0, 76.0), egui::Sense::hover());
                    theme::orbit_disc(ui.painter(), r.center(), 26.0, c().accent);
                    ui.vertical(|ui| {
                        ui.add_space(14.0);
                        widgets::heading(ui, "Nothing yet");
                        widgets::muted(ui, "Downloads, installs and running games show up here.");
                    });
                });
            });
        }
        for task in tasks {
            row(ui, &task);
            ui.add_space(6.0);
        }
    });
}

fn row(ui: &mut Ui, task: &Task) {
    widgets::card(ui, |ui| {
        let running = task.is_running();
        let id = egui::Id::unique(("log", task.id()));
        let mut open = ui.data(|d| d.get_temp::<bool>(id).unwrap_or(false));
        ui.horizontal(|ui| {
            ui.vertical(|ui| {
                ui.set_width(ui.available_width() - 180.0);
                ui.label(egui::RichText::new(task.title()).font(theme::strong(15.0)));
                match task.state() {
                    State::Running => status(ui, task),
                    State::Done => {
                        widgets::small(ui, format!("Finished in {}", length(task.elapsed())));
                    }
                    State::Cancelled => {
                        widgets::small(ui, "Stopped");
                    }
                    State::Failed(e) => {
                        ui.label(egui::RichText::new(e).size(13.0).color(c().danger));
                    }
                }
            });
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if running {
                    let label = if task.fraction().is_some() {
                        "Pause"
                    } else {
                        "Stop"
                    };
                    let button = widgets::button(ui, None, label, Look::Outline);
                    if button.clicked() {
                        task.cancel();
                    }
                }
                if widgets::icon_button(ui, icons::FILE_TEXT, "Show the log").clicked() {
                    open = !open;
                    ui.data_mut(|d| d.insert_temp(id, open));
                }
            });
        });
        if running && task.fraction().is_some() {
            ui.add_space(4.0);
            let width = ui.available_width();
            widgets::progress(ui, task.fraction(), width);
        }
        if open {
            ui.add_space(6.0);
            let lines = task.lines();
            let font = theme::mono(12.0);
            egui::ScrollArea::vertical()
                .id_salt(task.id())
                .max_height(260.0)
                .auto_shrink([false, true])
                .stick_to_bottom(true)
                .show_rows(ui, 15.0, lines.len(), |ui, range| {
                    ui.spacing_mut().item_spacing.y = 0.0;
                    ui.style_mut().interaction.selectable_labels = true;
                    for line in &lines[range] {
                        ui.add(
                            egui::Label::new(
                                egui::RichText::new(line)
                                    .font(font.clone())
                                    .color(c().muted),
                            )
                            .truncate(),
                        );
                    }
                });
        }
    });
}

fn length(d: Duration) -> String {
    match d.as_secs() {
        0..=1 => "a second".into(),
        s @ 2..60 => format!("{s} seconds"),
        s @ 60..120 => format!("1 min {} s", s - 60),
        s => widgets::duration(s / 60),
    }
}
