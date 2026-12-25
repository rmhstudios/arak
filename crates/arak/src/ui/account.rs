//! Signing in to the stores.

use arak_core::recipe;
use arak_core::steam::Guard;
use eframe::egui::{self, Color32, Rect, Sense, Ui, pos2, vec2};

use super::backend::SteamLogin;
use super::theme::{self, c};
use super::widgets::{self, Look};
use super::{App, icons, page, title};

#[derive(Default)]
pub struct View {
    name: String,
    password: String,
    code: String,
    epic_code: String,
    /// The browser is open and a code is on its way.
    epic_waiting: bool,
}

pub fn show(app: &mut App, ui: &mut Ui) {
    let settings = app.backend.core.settings();
    let (steam_games, epic_games) = {
        use arak_core::core::Source;
        let s = app.backend.state();
        let count = |source| s.games.iter().filter(|g| g.source == source).count();
        (count(Source::Steam), count(Source::Epic))
    };
    page(ui, "accounts", |ui| {
        title(ui, "Stores", "");
        widgets::card(ui, |ui| match &settings.steam_account {
            Some(name) => {
                let about = signed_in_as(name, steam_games);
                if signed_in(ui, "Steam", &about) {
                    app.backend.steam_sign_out();
                }
                ui.add_space(6.0);
                widgets::rule(ui);
                let bottle = app.default_bottle();
                widgets::setting(
                    ui,
                    "Steam for Windows",
                    "Your games start through it. It asks you to sign in once more.",
                    |ui| {
                        if widgets::button(ui, None, "Open Steam", Look::Outline).clicked() {
                            app.backend.open_steam(&bottle);
                        }
                    },
                );
                let engine = app
                    .backend
                    .core
                    .default_engine_of(&app.backend.state().engines);
                if engine.is_some_and(|e| e.steam_bridge().is_some()) {
                    widgets::rule(ui);
                    let mut on = settings.mac_steam;
                    let about = "Games use it instead. It opens hidden and closes with the game.";
                    widgets::setting(ui, "Steam for Mac", about, |ui| {
                        if widgets::toggle(ui, &mut on, "Steam for Mac").changed() {
                            app.backend.core.update_settings(|s| s.mac_steam = on);
                        }
                    });
                }
            }
            None => steam(app, ui),
        });
        ui.add_space(10.0);
        widgets::card(ui, |ui| match &settings.epic_account {
            Some(name) => {
                let about = signed_in_as(name, epic_games);
                if signed_in(ui, "Epic Games", &about) {
                    app.backend.epic_sign_out();
                }
            }
            None => epic(app, ui),
        });
        ui.add_space(10.0);
        launchers(app, ui);
    });
}

fn signed_in_as(name: &str, games: usize) -> String {
    match games {
        1 => format!("{name}  ·  1 game"),
        n => format!("{name}  ·  {n} games"),
    }
}

/// Returns true when signing out was asked for.
fn signed_in(ui: &mut Ui, store: &str, about: &str) -> bool {
    let mut out = false;
    ui.horizontal(|ui| {
        let (r, _) = ui.allocate_exact_size(vec2(24.0, 44.0), Sense::hover());
        widgets::icon(ui.painter(), r.center(), icons::CHECK, 18.0, c().success);
        ui.vertical(|ui| {
            widgets::heading(ui, store);
            widgets::muted(ui, about);
        });
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            out = widgets::button(ui, None, "Sign out", Look::Outline).clicked();
        });
    });
    out
}

fn steam(app: &mut App, ui: &mut Ui) {
    let login = app.backend.state().steam.clone();
    let width = ui.available_width();
    ui.horizontal_top(|ui| {
        ui.vertical(|ui| {
            ui.set_width(width - 236.0);
            widgets::heading(ui, "Steam");
            match &login {
                SteamLogin::Guard(guard, wrong) => guard_step(app, ui, guard, *wrong),
                SteamLogin::Finishing => {
                    widgets::muted(ui, "Finishing up…");
                }
                _ => password(app, ui, &login),
            }
            if !matches!(login, SteamLogin::Idle)
                && widgets::button(ui, None, "Cancel", Look::Ghost).clicked()
            {
                app.backend.steam_cancel();
            }
        });
        let (rect, response) = ui.allocate_exact_size(vec2(216.0, 216.0), Sense::click());
        qr_panel(app, ui, rect, &response, &login);
    });
}

fn password(app: &mut App, ui: &mut Ui, login: &SteamLogin) {
    let busy = !matches!(login, SteamLogin::Idle | SteamLogin::Qr(_));
    widgets::muted(
        ui,
        "Scan the code with the Steam app on your phone, or use your password.",
    );
    ui.add_space(6.0);
    ui.add_enabled_ui(!busy, |ui| {
        widgets::field(ui, &mut app.account.name, "Account name", 280.0, false);
        let field = widgets::field(ui, &mut app.account.password, "Password", 280.0, true);
        let entered = field.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
        ui.add_space(4.0);
        let ready = !app.account.name.trim().is_empty() && !app.account.password.is_empty();
        ui.add_enabled_ui(ready, |ui| {
            let label = if busy { "Signing in…" } else { "Sign in" };
            if widgets::button(ui, None, label, Look::Primary).clicked() || entered && ready {
                let password = std::mem::take(&mut app.account.password);
                app.backend
                    .steam_password(app.account.name.trim().to_owned(), password);
            }
        });
    });
}

fn guard_step(app: &mut App, ui: &mut Ui, guard: &Guard, wrong: bool) {
    match guard {
        Guard::Code { from } => {
            widgets::muted(ui, format!("Enter the code from {from}."));
            let field = widgets::field(ui, &mut app.account.code, "Code", 160.0, false);
            if wrong {
                ui.label(
                    egui::RichText::new("That code was not right. Try the next one")
                        .color(c().danger),
                );
            }
            let entered = field.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
            if widgets::button(ui, None, "Continue", Look::Primary).clicked() || entered {
                let code = std::mem::take(&mut app.account.code);
                app.backend.steam_code(code.trim().to_uppercase());
            }
        }
        Guard::Approve { from } => {
            widgets::muted(ui, format!("Approve this sign-in in {from}."));
            widgets::progress(ui, None, 220.0);
        }
    }
}

fn qr_panel(app: &App, ui: &Ui, rect: Rect, response: &egui::Response, login: &SteamLogin) {
    // Codes stay black on white: cameras expect it.
    let painter = ui.painter();
    painter.rect(
        rect,
        theme::CARD,
        Color32::WHITE,
        egui::Stroke::new(1.0, c().border),
        egui::StrokeKind::Inside,
    );
    let ink = Color32::from_rgb(15, 16, 18);
    if let SteamLogin::Qr(url) = login
        && let Ok(code) = qrcode::QrCode::new(url.as_bytes())
    {
        let area = rect.shrink(18.0);
        let n = code.width();
        let step = area.width() / n as f32;
        for (i, module) in code.to_colors().into_iter().enumerate() {
            if module == qrcode::Color::Dark {
                let at = area.min + vec2((i % n) as f32 * step, (i / n) as f32 * step);
                painter.rect_filled(
                    Rect::from_min_size(at, vec2(step + 0.3, step + 0.3)),
                    0.0,
                    ink,
                );
            }
        }
        return;
    }
    let label = if matches!(login, SteamLogin::Idle) {
        "Show QR code"
    } else {
        "One moment…"
    };
    widgets::icon(
        painter,
        rect.center() - vec2(0.0, 14.0),
        icons::QR_CODE,
        30.0,
        ink,
    );
    painter.text(
        pos2(rect.center().x, rect.center().y + 20.0),
        egui::Align2::CENTER_CENTER,
        label,
        theme::strong(13.5),
        ink,
    );
    response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, label));
    widgets::focus_ring(ui, response, rect, theme::CARD);
    if response.hovered() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    if response.clicked() && *login == SteamLogin::Idle {
        app.backend.steam_qr();
    }
}

fn epic(app: &mut App, ui: &mut Ui) {
    let busy = app.backend.state().epic_busy;
    widgets::heading(ui, "Epic Games");
    ui.add_space(4.0);
    ui.horizontal(|ui| {
        if cfg!(target_os = "macos") {
            ui.add_enabled_ui(!busy, |ui| {
                let label = if busy { "Signing in…" } else { "Sign in" };
                if widgets::button(ui, None, label, Look::Primary).clicked() {
                    app.epic_web.open();
                }
            });
        }
        let look = if cfg!(target_os = "macos") {
            Look::Outline
        } else {
            Look::Primary
        };
        if widgets::button(ui, Some(icons::EXTERNAL_LINK), "Use my browser", look).clicked() {
            app.account.epic_waiting = true;
            let _ = arak_core::system::open(&arak_core::epic::api::login_url());
        }
    });
    if app.account.epic_waiting {
        ui.add_space(4.0);
        widgets::small(
            ui,
            "After signing in, the page shows a line with “authorizationCode”. Copy everything on it and paste it here.",
        );
        ui.horizontal(|ui| {
            let field = widgets::field(
                ui,
                &mut app.account.epic_code,
                "Paste it here",
                320.0,
                false,
            );
            let entered = field.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
            ui.add_enabled_ui(!busy && !app.account.epic_code.trim().is_empty(), |ui| {
                if widgets::button(ui, None, "Continue", Look::Primary).clicked() || entered {
                    app.account.epic_waiting = false;
                    app.backend
                        .epic_sign_in(std::mem::take(&mut app.account.epic_code));
                }
            });
        });
    }
}

fn launchers(app: &mut App, ui: &mut Ui) {
    let bottle = app.default_bottle();
    let installed = app
        .backend
        .state()
        .bottles
        .iter()
        .find(|b| b.name == bottle)
        .map(|b| b.config.recipes.clone())
        .unwrap_or_default();
    widgets::card(ui, |ui| {
        widgets::heading(ui, "Other launchers");
        ui.add_space(4.0);
        for recipe in recipe::launchers().filter(|r| r.id != "steam") {
            let running = app
                .backend
                .task_for(&format!("recipe:{bottle}:{}", recipe.id))
                .is_some();
            widgets::rule(ui);
            widgets::setting(ui, &recipe.title, recipe.summary(), |ui| {
                let label = match (running, installed.contains(&recipe.id)) {
                    (true, _) => "Installing…",
                    (_, true) => "Install again",
                    _ => "Install",
                };
                ui.add_enabled_ui(!running, |ui| {
                    if widgets::button(ui, None, label, Look::Outline).clicked() {
                        app.backend.apply_recipe(&bottle, &recipe.id, &recipe.title);
                    }
                });
            });
        }
    });
}
