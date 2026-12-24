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
mod palettes;
mod settings;
mod setup;
mod theme;
mod widgets;

use std::os::unix::process::CommandExt as _;
use std::path::PathBuf;
use std::process::Stdio;
use std::sync::Arc;

use arak_core::core::Core;
use arak_core::settings::{Appearance, Settings};
use arak_core::task::Task;
use eframe::egui::{self, Align2, Rect, Sense, Stroke, Ui, UiBuilder, pos2, vec2};

use backend::Backend;
use images::Images;
use theme::{c, regular, strong};

/// How wide the sidebar is.
const SIDEBAR: f32 = 208.0;

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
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
        Box::new(move |cc| Ok(Box::new(App::new(&cc.egui_ctx, core, runtime, page)))),
    )
    .map_err(|e| anyhow::anyhow!("could not open the window: {e}"))
}

impl App {
    fn new(
        ctx: &egui::Context,
        core: Core,
        runtime: tokio::runtime::Handle,
        page: Option<Page>,
    ) -> Self {
        theme::install(ctx);
        let core = Arc::new(core);
        set_appearance(ctx, &core.settings());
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
        }
    }

    pub fn go(&mut self, page: Page) {
        self.page = page;
    }

    pub fn default_bottle(&self) -> String {
        self.backend.core.settings().default_bottle
    }

    /// The sidebar: where to go, and at its foot what is going on.
    fn rail(&mut self, ui: &mut Ui, rect: Rect) {
        let ctx = ui.ctx().clone();
        ui.painter().rect_filled(rect, 0.0, c().surface);
        ui.painter().vline(
            rect.right() - 0.5,
            rect.y_range(),
            Stroke::new(1.0, c().border),
        );
        // The window's own buttons sit above on the Mac.
        let top = rect.top()
            + if cfg!(target_os = "macos") {
                40.0
            } else {
                16.0
            };
        mark(ui.painter(), pos2(rect.left() + 27.0, top + 15.0), 13.0);
        ui.painter().text(
            pos2(rect.left() + 48.0, top + 15.0),
            Align2::LEFT_CENTER,
            "Arak",
            strong(15.0),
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
        const ROW: f32 = 34.0;
        let first = Rect::from_min_size(
            pos2(rect.left() + 8.0, top + 46.0),
            vec2(rect.width() - 17.0, ROW),
        );
        let is_current = |page: &Page| match &self.page {
            Page::Game(_) => *page == Page::Library,
            other => page == other,
        };
        // The marker moves to the page that was chosen.
        let current = items.iter().position(|(p, ..)| is_current(p)).unwrap_or(0);
        let y = theme::glide(
            &ctx,
            ui.scope_id().with("marker"),
            current as f32 * (ROW + 2.0),
        );
        let marker = first.translate(vec2(0.0, y));
        ui.painter().rect_filled(marker, theme::CONTROL, c().subtle);
        ui.painter().rect_filled(
            Rect::from_center_size(
                pos2(marker.left() + 1.0, marker.center().y),
                vec2(2.0, 16.0),
            ),
            1.0,
            c().accent,
        );
        let mut chosen = None;
        for (i, (page, glyph, label)) in items.into_iter().enumerate() {
            let row = first.translate(vec2(0.0, i as f32 * (ROW + 2.0)));
            let current = i == current;
            let response = ui.interact(row, ui.scope_id().with(label), Sense::click());
            response.widget_info(|| {
                egui::WidgetInfo::selected(egui::Role::Button, true, current, label)
            });
            let hover = ctx.animate_bool(response.id, response.hovered() && !current);
            ui.painter()
                .rect_filled(row, theme::CONTROL, c().subtle.gamma_multiply(hover * 0.6));
            let lit = ctx.animate_bool(response.id.with("current"), current);
            let ink = c().muted.lerp_to_gamma(c().text, lit.max(hover));
            widgets::icon(
                ui.painter(),
                pos2(row.left() + 19.0, row.center().y),
                glyph,
                16.0,
                ink,
            );
            ui.painter().text(
                pos2(row.left() + 40.0, row.center().y),
                Align2::LEFT_CENTER,
                label,
                regular(13.5),
                ink,
            );
            if page == Page::Activity && !running.is_empty() {
                ui.painter().text(
                    pos2(row.right() - 12.0, row.center().y),
                    Align2::RIGHT_CENTER,
                    running.len(),
                    theme::mono(12.0),
                    c().accent,
                );
            }
            widgets::focus_ring(ui, &response, row.shrink(3.0), theme::CONTROL);
            if response
                .on_hover_cursor(egui::CursorIcon::PointingHand)
                .clicked()
            {
                chosen = Some(page);
            }
        }
        if let Some(page) = chosen {
            self.go(page);
        }
        self.progress(ui, rect, &running);
    }

    /// What is running, at the foot of the sidebar: how far it is, or what it
    /// is doing when that is not known.
    fn progress(&mut self, ui: &mut Ui, rail: Rect, running: &[Task]) {
        let shown = ui
            .ctx()
            .animate_bool(ui.scope_id().with("busy"), !running.is_empty());
        let busy: Vec<&Task> = running.iter().filter(|t| t.fraction().is_some()).collect();
        let Some(task) = busy.first().copied().or(running.first()) else {
            return;
        };
        let area = Rect::from_min_max(
            pos2(rail.left() + 8.0, rail.bottom() - 62.0),
            rail.max - vec2(9.0, 8.0),
        );
        let response = ui
            .interact(area, ui.scope_id().with("progress"), Sense::click())
            .on_hover_cursor(egui::CursorIcon::PointingHand);
        response
            .widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, "Show activity"));
        let hover = ui.ctx().animate_bool(response.id, response.hovered());
        let mut painter = ui.painter().clone();
        painter.set_opacity(shown);
        painter.rect_filled(area, theme::CONTROL, c().subtle.gamma_multiply(hover * 0.6));
        let inner = area.shrink2(vec2(12.0, 10.0));
        let line = |text: String, font: egui::FontId, color, width| {
            let mut job = egui::text::LayoutJob::simple_singleline(text, font, color);
            job.wrap = egui::text::TextWrapping::truncate_at_width(width);
            painter.layout_job(job)
        };
        let mut room = inner.width();
        if busy.is_empty() {
            let phase = line(task.phase(), regular(11.5), c().muted, room);
            let at = pos2(inner.left(), inner.bottom() - phase.size().y + 1.0);
            painter.galley(at, phase, c().muted);
        } else {
            let done = busy.iter().filter_map(|t| t.fraction()).sum::<f32>() / busy.len() as f32;
            let amount = match task.speed() {
                Some(speed) => format!("{}/s", arak_core::task::human_bytes(speed as u64)),
                None => format!("{:.0} %", done * 100.0),
            };
            let amount = line(amount, theme::mono(11.0), c().muted, room);
            room -= amount.size().x + 8.0;
            let at = pos2(inner.right() - amount.size().x, inner.top() + 1.0);
            painter.galley(at, amount, c().muted);
            let track = Rect::from_min_max(pos2(inner.left(), inner.bottom() - 5.0), inner.max)
                .translate(vec2(0.0, -2.0));
            widgets::bar(&painter, track, response.id, done);
        }
        let title = line(task.title().to_owned(), regular(12.5), c().text, room);
        painter.galley(inner.min, title, c().text);
        widgets::focus_ring(ui, &response, area.shrink(3.0), theme::CONTROL);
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

pub fn set_appearance(ctx: &egui::Context, settings: &Settings) {
    ctx.set_theme(match settings.appearance {
        Appearance::System => egui::ThemePreference::System,
        Appearance::Day => egui::ThemePreference::Light,
        Appearance::Night => egui::ThemePreference::Dark,
    });
    theme::choose(ctx, &settings.light_theme, &settings.dark_theme);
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
            let width = (ui.available_width() - 56.0).min(1080.0);
            let side = ((ui.available_width() - width) / 2.0).max(0.0);
            ui.add_space(28.0);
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
    widgets::display(ui, title, 26.0);
    if !about.is_empty() {
        widgets::muted(ui, about);
    }
    ui.add_space(12.0);
}

impl eframe::App for App {
    /// The Windows Steam would go on without a window. Another process sees to
    /// it, so that Arak is gone at once and a game can be played to its end.
    fn on_exit(&mut self, #[cfg(not(target_os = "macos"))] _gl: Option<&eframe::glow::Context>) {
        if !self.backend.core.has_leftovers() {
            return;
        }
        let finish = std::env::current_exe().and_then(|arak| {
            std::process::Command::new(arak)
                .arg("finish")
                .process_group(0)
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn()
        });
        if let Err(e) = finish {
            tracing::warn!("Steam may stay open: {e}");
        }
    }

    fn ui(&mut self, ui: &mut Ui, frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        theme::update(&ctx);
        self.images.tick();
        let whole = ui.max_rect();
        ui.painter().rect_filled(whole, 0.0, c().bg);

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
            let rail = Rect::from_min_size(whole.min, vec2(SIDEBAR, whole.height()));
            self.rail(ui, rail);
            // A page rises a little as it comes in.
            let t = theme::arrival(&ctx, ui.scope_id().with("page"), &self.page);
            let body = Rect::from_min_max(pos2(rail.right(), whole.top()), whole.max)
                .translate(vec2(0.0, 8.0 * (1.0 - t)));
            let mut body = ui.new_child(UiBuilder::new().max_rect(body));
            body.set_opacity(t);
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
        let sidebar = if ready == Some(true) { SIDEBAR } else { 0.0 };
        dialogs::notices(self, &ctx, sidebar);
    }
}
