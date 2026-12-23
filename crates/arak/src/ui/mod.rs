//! The window.

mod account;
mod activity;
mod backend;
mod bottles;
mod dialogs;
mod epic_web;
mod game;
mod icons;
mod images;
mod library;
mod settings;
mod setup;
mod theme;
mod widgets;

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use arak_core::core::Core;
use arak_core::settings::Appearance;
use arak_core::task::Task;
use eframe::egui::{self, Align2, Rect, Sense, Stroke, Ui, UiBuilder, pos2, vec2};

use backend::Backend;
use images::Images;
use theme::{c, regular, strong};

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Page {
    Library,
    Game(String),
    Accounts,
    Activity,
    Bottles,
    Settings,
}

impl Page {
    /// The page called `name` on the command line.
    pub fn named(name: &str) -> Option<Self> {
        Some(match name {
            "library" => Page::Library,
            "stores" => Page::Accounts,
            "activity" => Page::Activity,
            "bottles" => Page::Bottles,
            "settings" => Page::Settings,
            key if key.contains(':') => Page::Game(key.to_owned()),
            _ => return None,
        })
    }
}

/// A question to settle before something that cannot be undone.
#[derive(Clone, Debug)]
pub enum Confirm {
    Uninstall { key: String, title: String },
    DeleteBottle(String),
}

pub struct App {
    pub backend: Backend,
    pub images: Images,
    pub page: Page,
    pub library: library::View,
    pub game: game::View,
    pub account: account::View,
    pub bottles: bottles::View,
    pub confirm: Option<Confirm>,
    /// A dropped file waiting to hear what it is.
    pub dropped: Option<PathBuf>,
    pub epic_web: epic_web::EpicWeb,
    turn: f32,
}

pub fn run(core: Core, runtime: tokio::runtime::Handle, page: Option<Page>) -> anyhow::Result<()> {
    let mut viewport = egui::ViewportBuilder::default()
        .with_title("Arak")
        .with_app_id("com.rmhstudios.arak")
        .with_inner_size([1240.0, 820.0])
        .with_min_inner_size([940.0, 640.0])
        .with_drag_and_drop(true);
    if cfg!(target_os = "macos") {
        // The window's own buttons sit above the rail. The empty icon keeps
        // the bundle's; without it the Dock shows egui's.
        viewport = viewport
            .with_icon(egui::IconData::default())
            .with_fullsize_content_view(true)
            .with_titlebar_shown(false)
            .with_title_shown(false);
    } else {
        viewport = viewport.with_icon(
            eframe::icon_data::from_png_bytes(include_bytes!("../../assets/icon-256.png"))
                .unwrap_or_default(),
        );
    }
    let options = eframe::NativeOptions {
        viewport,
        ..Default::default()
    };
    eframe::run_native(
        "Arak",
        options,
        Box::new(move |cc| Ok(Box::new(App::new(cc, core, runtime, page)))),
    )
    .map_err(|e| anyhow::anyhow!("could not open the window: {e}"))
}

impl App {
    fn new(
        cc: &eframe::CreationContext<'_>,
        core: Core,
        runtime: tokio::runtime::Handle,
        page: Option<Page>,
    ) -> Self {
        let ctx = &cc.egui_ctx;
        theme::install(ctx);
        let core = Arc::new(core);
        set_appearance(ctx, core.settings().appearance);
        let images = Images::new(core.paths.images(), runtime.clone(), core.http.clone());
        Self {
            backend: Backend::new(core, runtime, ctx.clone()),
            images,
            page: page.unwrap_or(Page::Library),
            library: library::View::default(),
            game: game::View::default(),
            account: account::View::default(),
            bottles: bottles::View::default(),
            confirm: None,
            dropped: None,
            epic_web: epic_web::EpicWeb::new(),
            turn: 0.0,
        }
    }

    pub fn go(&mut self, page: Page) {
        self.page = page;
    }

    pub fn default_bottle(&self) -> String {
        self.backend.core.settings().default_bottle
    }

    fn rail(&mut self, ui: &mut Ui, rect: Rect) {
        let radius = egui::CornerRadius {
            nw: 28,
            ne: 28,
            sw: 112,
            se: 112,
        };
        theme::surface(ui.painter(), rect, radius);
        let top = rect.top() + 18.0;
        mark(ui.painter(), pos2(rect.left() + 34.0, top + 15.0), 17.0);
        ui.painter().text(
            pos2(rect.left() + 59.0, top + 15.0),
            Align2::LEFT_CENTER,
            "Arak",
            strong(16.0),
            c().text,
        );

        let running: Vec<Task> = {
            let state = self.backend.state();
            state
                .tasks
                .iter()
                .filter(|t| t.is_running())
                .cloned()
                .collect()
        };
        let items = [
            (Page::Library, icons::LIBRARY, "Library"),
            (Page::Accounts, icons::STORE, "Stores"),
            (Page::Activity, icons::ACTIVITY, "Activity"),
            (Page::Bottles, icons::LAYERS, "Bottles"),
            (Page::Settings, icons::SETTINGS, "Settings"),
        ];
        let mut y = top + 46.0;
        for (page, glyph, label) in items {
            if page == Page::Bottles {
                ui.painter().hline(
                    rect.left() + 24.0..=rect.right() - 24.0,
                    y + 6.0,
                    Stroke::new(1.0, c().border),
                );
                y += 13.0;
            }
            let row =
                Rect::from_min_size(pos2(rect.left() + 10.0, y), vec2(rect.width() - 20.0, 34.0));
            y += 36.0;
            let current =
                self.page == page || (page == Page::Library && matches!(self.page, Page::Game(_)));
            let response = ui.interact(row, ui.scope_id().with(label), Sense::click());
            response.widget_info(|| {
                egui::WidgetInfo::selected(egui::Role::Button, true, current, label)
            });
            let hover = ui.ctx().animate_bool(response.id, response.hovered());
            if current {
                ui.painter().rect_filled(row, theme::CONTROL, c().subtle);
                ui.painter().rect_filled(
                    Rect::from_center_size(pos2(row.left() - 1.0, row.center().y), vec2(3.0, 14.0)),
                    1.0,
                    c().accent,
                );
            } else {
                ui.painter().rect_filled(
                    row,
                    theme::CONTROL,
                    c().subtle.gamma_multiply(hover * 0.6),
                );
            }
            let ink = if current { c().text } else { c().muted };
            widgets::icon(
                ui.painter(),
                pos2(row.left() + 24.0, row.center().y),
                glyph,
                18.0,
                if current { c().accent } else { c().muted },
            );
            ui.painter().text(
                pos2(row.left() + 46.0, row.center().y),
                Align2::LEFT_CENTER,
                label,
                regular(14.0),
                ink,
            );
            if page == Page::Activity && !running.is_empty() {
                let at = pos2(row.right() - 18.0, row.center().y);
                ui.painter().circle_filled(at, 9.0, c().accent);
                ui.painter().text(
                    at,
                    Align2::CENTER_CENTER,
                    running.len(),
                    theme::mono(11.0),
                    c().on_accent,
                );
            }
            widgets::focus_ring(ui, &response, row, theme::CONTROL);
            if response
                .on_hover_cursor(egui::CursorIcon::PointingHand)
                .clicked()
            {
                self.go(page);
            }
        }

        // The dial: progress of whatever is running.
        let radius = 46.0;
        let center = pos2(rect.center().x, rect.bottom() - 84.0);
        if center.y - radius * 1.6 < y + 40.0 {
            return;
        }
        let busy: Vec<&Task> = running.iter().filter(|t| t.fraction().is_some()).collect();
        let progress = (!busy.is_empty())
            .then(|| busy.iter().filter_map(|t| t.fraction()).sum::<f32>() / busy.len() as f32);
        let focused = ui.input(|i| i.focused);
        if progress.is_some() && focused {
            self.turn += ui.input(|i| i.stable_dt).min(0.1) * 0.5;
            ui.ctx().request_repaint_after(Duration::from_millis(33));
        }
        theme::dial(ui.painter(), center, radius, self.turn, progress);
        if let Some(task) = busy.first() {
            let text = match task.speed() {
                Some(speed) => format!("{}/s", arak_core::task::human_bytes(speed as u64)),
                None => format!("{:.0} %", task.fraction().unwrap_or(0.0) * 100.0),
            };
            ui.painter().text(
                pos2(center.x, center.y - radius * 1.34 - 14.0),
                Align2::CENTER_CENTER,
                text,
                theme::mono(12.0),
                c().muted,
            );
        }
        let dial = Rect::from_center_size(center, vec2(radius * 2.7, radius * 2.7));
        let response = ui
            .interact(dial, ui.scope_id().with("dial"), Sense::click())
            .on_hover_cursor(egui::CursorIcon::PointingHand);
        response
            .widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, "Show activity"));
        if response.clicked() {
            self.go(Page::Activity);
        }
    }

    fn banner(&mut self, ui: &mut Ui) {
        let (release, updated) = {
            let s = self.backend.state();
            (s.update.clone(), s.updated.clone())
        };
        if let Some(app) = updated {
            strip(ui, "The new version is in place", |ui| {
                if widgets::button(ui, None, "Restart Arak", widgets::Look::Primary).clicked() {
                    match arak_core::update::relaunch(&app) {
                        Ok(()) => ui.ctx().send_viewport_cmd(egui::ViewportCommand::Close),
                        Err(e) => self.backend.notify(format!("Could not restart: {e}"), true),
                    }
                }
            });
        } else if let Some(release) = release
            && self.backend.task_for("update").is_none()
        {
            strip(ui, &format!("Arak {} is out", release.version), |ui| {
                if widgets::button(ui, None, "Update", widgets::Look::Primary).clicked() {
                    self.backend.install_update(release.clone());
                }
                if widgets::button(ui, None, "What’s new", widgets::Look::Outline).clicked() {
                    let _ = arak_core::system::open(&release.page);
                }
            });
        }
    }
}

/// A line above the page with something to act on.
fn strip(ui: &mut Ui, text: &str, buttons: impl FnOnce(&mut Ui)) {
    widgets::card(ui, |ui| {
        ui.horizontal(|ui| {
            ui.label(text);
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), buttons);
        });
    });
    ui.add_space(8.0);
}

/// Arak's mark: the RMH flower as the hub of an eight-handled wheel. It is the
/// drawing in `packaging/macos/icon-small.svg`, without the tile.
pub fn mark(painter: &egui::Painter, center: egui::Pos2, radius: f32) {
    let unit = radius / 418.0;
    let turn = |x: f32, y: f32, angle: f32| {
        center + egui::emath::Rot2::from_angle(angle) * (vec2(x, y) * unit)
    };
    for i in 0..8 {
        let angle = i as f32 * std::f32::consts::FRAC_PI_4;
        let handle = turn(0.0, -366.0, angle);
        let spoke = egui::Stroke::new(30.0 * unit, c().text);
        painter.line_segment([turn(0.0, -270.0, angle), handle], spoke);
        painter.circle_filled(handle, 52.0 * unit, c().text);
    }
    painter.circle_stroke(
        center,
        268.0 * unit,
        egui::Stroke::new(40.0 * unit, c().text),
    );
    for i in 0..6 {
        let angle = i as f32 * std::f32::consts::FRAC_PI_3;
        // One side is the cubic (0,0) (w,.32l) (w,.72l) (0,l); the other mirrors it.
        let side = |t: f32| {
            let (s, l, w) = (1.0 - t, 214.0, 77.0);
            let x = 3.0 * s * t * w;
            let y = 3.0 * s * s * t * 0.32 * l + 3.0 * s * t * t * 0.72 * l + t * t * t * l;
            (x, -y)
        };
        let steps = 10;
        let right = (0..=steps).map(|k| side(k as f32 / steps as f32));
        let left = (1..steps).rev().map(|k| {
            let (x, y) = side(k as f32 / steps as f32);
            (-x, y)
        });
        let petal = right.chain(left).map(|(x, y)| turn(x, y, angle)).collect();
        painter.add(egui::Shape::convex_polygon(
            petal,
            c().accent,
            egui::Stroke::NONE,
        ));
    }
}

pub fn set_appearance(ctx: &egui::Context, appearance: Appearance) {
    ctx.set_theme(match appearance {
        Appearance::System => egui::ThemePreference::System,
        Appearance::Day => egui::ThemePreference::Light,
        Appearance::Night => egui::ThemePreference::Dark,
    });
}

/// A scrolling page of cards, centred when the window is wide.
pub fn page(
    ui: &mut Ui,
    id: impl std::hash::Hash + std::fmt::Debug,
    content: impl FnOnce(&mut Ui),
) {
    egui::ScrollArea::vertical()
        .id_salt(id)
        .auto_shrink(false)
        .show(ui, |ui| {
            let width = (ui.available_width() - 28.0).min(1120.0);
            let side = ((ui.available_width() - width) / 2.0).max(0.0);
            ui.add_space(20.0);
            ui.horizontal_top(|ui| {
                ui.spacing_mut().item_spacing.x = 0.0;
                ui.add_space(side);
                ui.vertical(|ui| {
                    ui.spacing_mut().item_spacing = vec2(10.0, 8.0);
                    ui.set_width(width);
                    content(ui);
                    ui.add_space(28.0);
                });
            });
        });
}

/// A page's title, with room for what belongs beside it.
pub fn title(ui: &mut Ui, title: &str, about: &str) {
    widgets::display(ui, title, 38.0);
    if !about.is_empty() {
        widgets::muted(ui, about);
    }
    ui.add_space(12.0);
}

impl eframe::App for App {
    fn ui(&mut self, ui: &mut Ui, frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        theme::update(&ctx);
        self.images.tick();
        let whole = ui.max_rect();
        theme::backdrop(ui.painter(), whole);

        // The strip the title bar would cover still moves the window.
        let strip = Rect::from_min_size(whole.min, vec2(whole.width(), 26.0));
        if ui
            .interact(strip, ui.scope_id().with("move"), Sense::drag())
            .drag_started()
        {
            ctx.send_viewport_cmd(egui::ViewportCommand::StartDrag);
        }

        let ready = self.backend.state().ready;
        if ready != Some(true) {
            if ready == Some(false) {
                setup::show(self, ui);
            }
        } else {
            let above = if cfg!(target_os = "macos") {
                34.0
            } else {
                14.0
            };
            let rail = Rect::from_min_size(
                whole.min + vec2(14.0, above),
                vec2(222.0, whole.height() - above - 14.0),
            );
            self.rail(ui, rail);
            let body = Rect::from_min_max(pos2(rail.right() + 14.0, whole.top()), whole.max);
            let mut body = ui.new_child(UiBuilder::new().max_rect(body));
            let ui = &mut body;
            match self.page.clone() {
                Page::Library => library::show(self, ui),
                Page::Game(key) => game::show(self, ui, &key),
                Page::Accounts => account::show(self, ui),
                Page::Activity => activity::show(self, ui),
                Page::Bottles => bottles::show(self, ui),
                Page::Settings => settings::show(self, ui),
            }
            if let Some(file) =
                ctx.input(|i| i.raw.dropped_files.first().map(|f| f.path().to_owned()))
            {
                self.dropped = Some(file);
            }
        }
        self.epic_web.show(&ctx, frame, &self.backend, whole);
        dialogs::show(self, &ctx);
        dialogs::notices(self, &ctx);
    }
}
