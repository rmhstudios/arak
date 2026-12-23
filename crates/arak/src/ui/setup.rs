//! The first run: one button, and an honest list of what it does.

use arak_core::engine::Manifest;
use arak_core::system;
use arak_core::task::human_bytes;
use eframe::egui::{self, Rect, Ui, UiBuilder, vec2};

use super::theme::{self, c};
use super::widgets::{self, Look};
use super::{App, icons, mark};

/// What the setup needs to know about this Mac, read once.
#[derive(Clone)]
struct Machine {
    chip: String,
    macos: (u32, u32),
    rosetta: bool,
    free: Option<u64>,
    engine: Option<Manifest>,
}

fn machine(app: &App, ui: &Ui) -> Machine {
    let id = egui::Id::unique("machine");
    if let Some(m) = ui.data(|d| d.get_temp::<Machine>(id)) {
        return m;
    }
    let macos = system::macos_version();
    let m = Machine {
        chip: system::chip(),
        macos,
        rosetta: system::rosetta_ready(),
        free: system::free_space(&app.backend.core.paths.engines()),
        engine: Manifest::catalogue(macos).into_iter().next(),
    };
    ui.data_mut(|d| d.insert_temp(id, m.clone()));
    m
}

pub fn show(app: &mut App, ui: &mut Ui) {
    let whole = ui.max_rect();
    let m = machine(app, ui);
    let inner = Rect::from_center_size(whole.center(), vec2(480.0, 470.0));
    let task = app.backend.task_for("setup");
    let mut child = ui.new_child(UiBuilder::new().max_rect(inner));
    let ui = &mut child;
    ui.set_opacity(theme::arrival(ui.ctx(), ui.scope_id().with("setup"), ()));
    let (r, _) = ui.allocate_exact_size(vec2(32.0, 32.0), egui::Sense::hover());
    mark(ui.painter(), r.center(), 18.0);
    ui.add_space(14.0);
    widgets::display(ui, "Windows games,\non your Mac.", 38.0);
    ui.add_space(4.0);
    widgets::muted(
        ui,
        "Arak runs Windows games with Wine and turns their Direct3D into Metal. \
         Sign in to Steam and Epic, install, play.",
    );
    ui.add_space(12.0);

    let download = m.engine.as_ref().map_or(0, Manifest::download_size);
    let facts = [
        (
            "This Mac",
            format!("{}, macOS {}.{}", m.chip, m.macos.0, m.macos.1),
        ),
        (
            "Rosetta 2",
            if m.rosetta {
                "Installed".into()
            } else {
                "Will be installed from Apple".into()
            },
        ),
        (
            "Engine",
            m.engine.as_ref().map_or_else(
                || "Needs macOS 14 or later".into(),
                |e| format!("{}, {}", e.display_name, human_bytes(download)),
            ),
        ),
        (
            "Free space",
            m.free.map_or_else(|| "Unknown".into(), human_bytes),
        ),
    ];
    ui.spacing_mut().interact_size.y = 18.0;
    egui::Grid::new("facts")
        .num_columns(2)
        .spacing(vec2(24.0, 5.0))
        .min_row_height(18.0)
        .show(ui, |ui| {
            for (name, value) in facts {
                widgets::small(ui, name);
                ui.label(egui::RichText::new(value).size(12.5));
                ui.end_row();
            }
        });
    ui.add_space(16.0);

    match task {
        Some(task) => {
            let width = ui.available_width();
            widgets::progress(ui, task.fraction(), width);
            ui.horizontal(|ui| {
                super::activity::status(ui, &task);
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if widgets::button(ui, None, "Cancel", Look::Ghost).clicked() {
                        task.cancel();
                    }
                });
            });
        }
        None => {
            ui.add_enabled_ui(m.engine.is_some(), |ui| {
                if widgets::button_sized(
                    ui,
                    Some(icons::DOWNLOAD),
                    "Set up Arak",
                    Look::Primary,
                    40.0,
                )
                .clicked()
                {
                    app.backend.set_up();
                }
            });
            ui.add_space(4.0);
            ui.label(
                egui::RichText::new(
                    "Installing Rosetta accepts Apple’s licence for it. \
                     The engine is checked against pinned SHA-256 sums.",
                )
                .size(11.5)
                .color(c().muted),
            );
        }
    }
}
