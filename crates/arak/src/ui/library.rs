//! Every game, from every store.

use arak_core::compat::Verdict;
use arak_core::core::{Game, Source};
use eframe::egui::{self, Align2, Color32, Rect, Sense, Ui, UiBuilder, pos2, vec2};

use super::images::Picture;
use super::theme::{self, c};
use super::widgets::{self, Look};
use super::{App, Page, icons};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum Shelf {
    #[default]
    All,
    Installed,
    Steam,
    Epic,
    Other,
}

#[derive(Default)]
pub struct View {
    pub search: String,
    pub shelf: Shelf,
    pub show_hidden: bool,
}

pub fn verdict_color(v: Verdict) -> Color32 {
    match v {
        Verdict::Played | Verdict::Works => c().success,
        Verdict::AntiCheat | Verdict::Doubtful => c().warning,
        Verdict::Blocked => c().danger,
        Verdict::Unknown => c().edge,
    }
}

/// Art in `rect`, cropped to fill it, or the title until there is any.
pub fn art(app: &App, ui: &Ui, rect: Rect, url: Option<&str>, title: &str, radius: u8) {
    let painter = ui.painter();
    let ppp = ui.ctx().pixels_per_point();
    let picture = url.map(|url| {
        let wide = (rect.width() * ppp).ceil() as u32;
        (url, app.images.get(ui.ctx(), url, wide))
    });
    // Art that arrives while you look fades in over the title.
    let ready = matches!(picture, Some((_, Picture::Ready(_))));
    let shown = url.map_or(0.0, |url| {
        ui.ctx().animate_bool(egui::Id::unique(("art", url)), ready)
    });
    if shown < 1.0 {
        painter.rect_filled(rect, radius, c().subtle);
        if rect.height() > 90.0 && !title.is_empty() {
            let galley = painter.layout_job(widgets::display_job(
                title,
                15.0,
                c().muted,
                rect.width() - 24.0,
            ));
            painter.galley(
                pos2(rect.left() + 12.0, rect.bottom() - 12.0 - galley.size().y),
                galley,
                c().muted,
            );
        }
    }
    if let Some((_, Picture::Ready(texture))) = picture {
        let size = texture.resolution_vec2();
        let (want, have) = (rect.aspect_ratio(), size.x / size.y);
        let uv = if have > want {
            let w = want / have;
            Rect::from_min_max(pos2(0.5 - w / 2.0, 0.0), pos2(0.5 + w / 2.0, 1.0))
        } else {
            let h = have / want;
            // Faces and logos sit in the upper part.
            let top = (1.0 - h) * 0.3;
            Rect::from_min_max(pos2(0.0, top), pos2(1.0, top + h))
        };
        egui::Image::from_texture(&texture)
            .uv(uv)
            .corner_radius(radius)
            .tint(Color32::WHITE.gamma_multiply(shown))
            .paint_at(ui, rect);
    }
}

pub fn show(app: &mut App, ui: &mut Ui) {
    let (games, refreshing) = {
        let s = app.backend.state();
        (s.games.clone(), s.refreshing)
    };
    let search = app.library.search.trim().to_lowercase();
    let shown: Vec<&Game> = games
        .iter()
        .filter(|g| g.hidden == app.library.show_hidden)
        .filter(|g| match app.library.shelf {
            Shelf::All => true,
            Shelf::Installed => g.installed,
            Shelf::Steam => matches!(g.source, Source::Steam | Source::MacSteam),
            Shelf::Epic => g.source == Source::Epic,
            Shelf::Other => g.source == Source::Program,
        })
        .filter(|g| search.is_empty() || g.title.to_lowercase().contains(&search))
        .collect();
    let any_hidden = games.iter().any(|g| g.hidden);

    super::page(ui, "library", |ui| {
        app_banner(app, ui);
        if search.is_empty() && app.library.shelf == Shelf::All && !app.library.show_hidden {
            hero(app, ui, &games);
            ui.add_space(18.0);
        }
        toolbar(app, ui, refreshing, any_hidden);
        ui.add_space(8.0);
        if shown.is_empty() {
            // The panel above already says what to do about it.
            if !games.is_empty() {
                empty(app, ui);
            }
        } else {
            let view = (app.library.shelf, app.library.show_hidden);
            let id = ui.scope_id().with("shelf");
            let t = theme::arrival(ui.ctx(), id, view);
            ui.scope(|ui| {
                ui.multiply_opacity(t);
                grid(app, ui, &shown);
            });
        }
    });
}

fn app_banner(app: &mut App, ui: &mut Ui) {
    app.banner(ui);
}

fn hero(app: &mut App, ui: &mut Ui, games: &[Game]) {
    let recent = games
        .iter()
        .filter(|g| g.installed && !g.hidden && g.source != Source::MacSteam)
        .max_by_key(|g| (g.last_played, g.minutes_played));
    let (rect, _) = ui.allocate_exact_size(
        vec2(
            ui.available_width(),
            if recent.is_some() { 212.0 } else { 172.0 },
        ),
        Sense::hover(),
    );
    theme::surface(ui.painter(), rect, theme::CARD);
    let inside = rect.shrink(1.0);
    let picture = Rect::from_min_max(
        pos2(rect.left() + rect.width() * 0.40, inside.top()),
        inside.max,
    );
    if let Some(game) = recent {
        art(app, ui, picture, game.hero.as_deref(), "", theme::CARD - 1);
        // The art comes out of the paper.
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
    }
    let inner = Rect::from_min_max(
        rect.min + vec2(28.0, 26.0),
        pos2(rect.left() + rect.width() * 0.52, rect.bottom() - 24.0),
    );
    let mut child = ui.new_child(UiBuilder::new().max_rect(inner));
    let ui = &mut child;
    let Some(game) = recent else {
        widgets::display(ui, "Bring your games", 28.0);
        ui.add_space(2.0);
        widgets::muted(
            ui,
            "Sign in to Steam or Epic, or drop a Windows program on this window.",
        );
        ui.add_space(12.0);
        if widgets::button_sized(ui, None, "Connect a store", Look::Primary, 40.0).clicked() {
            app.go(Page::Accounts);
        }
        return;
    };
    widgets::display(ui, &game.title, 30.0);
    ui.add_space(2.0);
    let mut facts = Vec::new();
    if game.minutes_played > 0 {
        facts.push(widgets::duration(game.minutes_played));
    }
    if game.last_played > 0 {
        facts.push(widgets::ago(game.last_played));
    }
    widgets::muted(ui, facts.join("  ·  "));
    ui.with_layout(egui::Layout::bottom_up(egui::Align::LEFT), |ui| {
        ui.horizontal(|ui| {
            super::game::main_action(app, ui, game, 40.0);
            if widgets::button_sized(ui, None, "Details", Look::Outline, 40.0).clicked() {
                app.go(Page::Game(game.key.clone()));
            }
        });
    });
}

fn toolbar(app: &mut App, ui: &mut Ui, refreshing: bool, any_hidden: bool) {
    ui.horizontal(|ui| {
        widgets::segmented(
            ui,
            &mut app.library.shelf,
            &[
                (Shelf::All, "All"),
                (Shelf::Installed, "Installed"),
                (Shelf::Steam, "Steam"),
                (Shelf::Epic, "Epic"),
                (Shelf::Other, "Added"),
            ],
        );
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if widgets::button(ui, Some(icons::PLUS), "Add", Look::Outline)
                .on_hover_text("Add or install a Windows program")
                .clicked()
            {
                super::dialogs::choose_program(app);
            }
            ui.add_enabled_ui(!refreshing, |ui| {
                if widgets::icon_button(ui, icons::REFRESH_CW, "Refresh the library").clicked() {
                    app.backend.refresh();
                }
            });
            if any_hidden || app.library.show_hidden {
                let (glyph, label) = if app.library.show_hidden {
                    (icons::EYE, "Back to the library")
                } else {
                    (icons::EYE_OFF, "Show hidden games")
                };
                if widgets::icon_button(ui, glyph, label).clicked() {
                    app.library.show_hidden = !app.library.show_hidden;
                }
            }
            let width = (ui.available_width() - 8.0).clamp(120.0, 230.0);
            let field = widgets::field(ui, &mut app.library.search, "Search", width, false);
            if ui.input_mut(|i| i.consume_key(egui::Modifiers::COMMAND, egui::Key::F)) {
                field.request_focus();
            }
        });
    });
}

fn empty(app: &App, ui: &mut Ui) {
    ui.add_space(16.0);
    widgets::muted(
        ui,
        if app.library.search.is_empty() {
            "No games here"
        } else {
            "No game has that name"
        },
    );
}

const GAP: f32 = 16.0;

/// Covers, laid out so only the ones on screen cost anything.
fn grid(app: &mut App, ui: &mut Ui, games: &[&Game]) {
    let width = ui.available_width();
    let columns = ((width + GAP) / (158.0 + GAP)).floor().max(2.0);
    let cover = (width - GAP * (columns - 1.0)) / columns;
    let row = cover * 1.5 + 52.0;
    let columns = columns as usize;
    let rows = games.len().div_ceil(columns);
    let (area, _) = ui.allocate_exact_size(vec2(width, rows as f32 * row), Sense::hover());
    let clip = ui.clip_rect();
    let first = ((clip.top() - area.top()) / row).floor().max(0.0) as usize;
    let last = (((clip.bottom() - area.top()) / row).ceil().max(0.0) as usize).min(rows);
    for r in first..last {
        for (col, game) in games.iter().skip(r * columns).take(columns).enumerate() {
            let min = area.min + vec2(col as f32 * (cover + GAP), r as f32 * row);
            tile(
                app,
                ui,
                game,
                Rect::from_min_size(min, vec2(cover, row - 14.0)),
            );
        }
    }
}

fn tile(app: &mut App, ui: &mut Ui, game: &Game, rect: Rect) {
    let response = ui
        .interact(rect, egui::Id::unique(&game.key), Sense::click())
        .on_hover_cursor(egui::CursorIcon::PointingHand);
    response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, &game.title));
    let hover = ui.ctx().animate_bool(response.id, response.hovered());
    let cover = Rect::from_min_size(rect.min, vec2(rect.width(), rect.width() * 1.5))
        .translate(vec2(0.0, -2.0 * hover));
    art(
        app,
        ui,
        cover,
        game.cover.as_deref(),
        &game.title,
        theme::CONTROL,
    );
    ui.painter().rect_stroke(
        cover,
        theme::CONTROL,
        egui::Stroke::new(1.0, c().text.gamma_multiply(0.10 + 0.25 * hover)),
        egui::StrokeKind::Inside,
    );
    widgets::focus_ring(ui, &response, cover, theme::CONTROL);

    let task = app.backend.task_for(&game.key);
    if let Some(task) = &task {
        let bar = Rect::from_min_max(
            pos2(cover.left() + 12.0, cover.bottom() - 16.0),
            pos2(cover.right() - 12.0, cover.bottom() - 12.0),
        );
        ui.painter().rect_filled(bar.expand(5.0), 5, c().surface);
        let mut child = ui.new_child(UiBuilder::new().max_rect(bar));
        widgets::progress(&mut child, task.fraction(), bar.width());
    }

    let y = rect.top() + rect.width() * 1.5 + 8.0;
    let ink = if game.installed { c().text } else { c().muted };
    let mut job =
        egui::text::LayoutJob::simple_singleline(game.title.clone(), theme::strong(13.0), ink);
    job.wrap = egui::text::TextWrapping::truncate_at_width(rect.width());
    let galley = ui.painter().layout_job(job);
    ui.painter().galley(pos2(rect.left(), y), galley, ink);

    let (color, text) = match &task {
        Some(task) => (c().accent, task.phase()),
        None if game.update => (c().accent, "Update available".to_owned()),
        None if game.source == Source::MacSteam => (c().success, "Mac version".to_owned()),
        None => (
            verdict_color(game.report.verdict),
            game.report.verdict.label().to_owned(),
        ),
    };
    let at = pos2(rect.left(), y + 25.0);
    ui.painter().circle_filled(at + vec2(3.0, 0.0), 3.0, color);
    let mut job = egui::text::LayoutJob::simple_singleline(text, theme::mono(11.0), c().muted);
    job.wrap = egui::text::TextWrapping::truncate_at_width(rect.width() - 14.0);
    let galley = ui.painter().layout_job(job);
    ui.painter()
        .galley(at + vec2(12.0, -galley.size().y / 2.0), galley, c().muted);
    if game.installed && task.is_none() {
        let button =
            Rect::from_center_size(cover.right_bottom() - vec2(26.0, 26.0), vec2(36.0, 36.0));
        let play = ui.interact(button, response.id.with("play"), Sense::click());
        play.widget_info(|| {
            egui::WidgetInfo::labeled(egui::Role::Button, true, format!("Play {}", game.title))
        });
        let show = hover.max(if play.hovered() || play.has_focus() {
            1.0
        } else {
            0.0
        });
        if show > 0.0 {
            let fill = if play.hovered() {
                c().accent_hover
            } else {
                c().accent
            };
            ui.painter()
                .rect_filled(button, theme::CONTROL, fill.gamma_multiply(show));
            ui.painter().text(
                button.center() + vec2(1.0, 0.0),
                Align2::CENTER_CENTER,
                icons::PLAY,
                egui::FontId::new(16.0, theme::icons()),
                c().on_accent.gamma_multiply(show),
            );
        }
        if play
            .on_hover_cursor(egui::CursorIcon::PointingHand)
            .clicked()
        {
            app.backend.play(&game.key);
            return;
        }
    }
    if response.clicked() {
        app.go(Page::Game(game.key.clone()));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use arak_core::{core::Core, paths::Paths};

    #[tokio::test(flavor = "multi_thread", worker_threads = 1)]
    async fn typing_goes_on_when_the_page_changes() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(
            dir.path().join("settings.json"),
            r#"{"checkUpdates": false}"#,
        )
        .unwrap();
        let core = Core::open(Paths::new(dir.path())).unwrap();
        assert!(!core.settings().check_updates);
        let ctx = egui::Context::default();
        let runtime = tokio::runtime::Handle::current();
        let mut app = App::new(&ctx, core, runtime, None);

        let frame = |app: &mut App, events: Vec<egui::Event>| {
            let input = egui::RawInput {
                screen_rect: Some(Rect::from_min_size(pos2(0.0, 0.0), vec2(1100.0, 800.0))),
                events,
                ..Default::default()
            };
            let mut out = ctx.run_ui(input, |ui| show(app, ui));
            out.textures_delta.clear();
            out.shapes.iter().find_map(|s| match &s.shape {
                egui::Shape::Text(t) if t.galley.text() == "Search" => {
                    Some(t.visual_bounding_rect().center())
                }
                _ => None,
            })
        };
        frame(&mut app, vec![]);
        let at = frame(&mut app, vec![]).expect("the field says what it is for");
        for pressed in [true, false] {
            let click = egui::Event::PointerButton {
                pos: at,
                button: egui::PointerButton::Primary,
                pressed,
                modifiers: egui::Modifiers::NONE,
            };
            frame(&mut app, vec![egui::Event::PointerMoved(at), click]);
        }
        let key = |key| egui::Event::Key {
            key,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers::NONE,
        };
        // The first letter hides the panel above, deleting it brings it back.
        for letter in ["i", "s", "a"] {
            frame(&mut app, vec![egui::Event::Text(letter.into())]);
        }
        assert_eq!(app.library.search, "isa");
        for _ in 0..3 {
            frame(&mut app, vec![key(egui::Key::Backspace)]);
        }
        assert_eq!(app.library.search, "");
        for letter in ["h", "e"] {
            frame(&mut app, vec![egui::Event::Text(letter.into())]);
        }
        assert_eq!(app.library.search, "he");
    }
}
