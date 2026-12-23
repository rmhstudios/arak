//! Epic's sign-in page inside the window.
//!
//! Epic shows the authorization code as JSON on a page of its own once
//! someone has signed in. The Mac's web view reads it from there; nothing
//! else on the page is touched.

use eframe::egui;

use super::backend::Backend;

#[cfg(not(target_os = "macos"))]
pub struct EpicWeb;

#[cfg(not(target_os = "macos"))]
impl EpicWeb {
    pub fn new() -> Self {
        Self
    }

    pub fn open(&mut self) {}

    #[expect(clippy::unused_self, reason = "the Mac's version keeps a web view")]
    pub fn show(
        &mut self,
        _ctx: &egui::Context,
        _frame: &eframe::Frame,
        _backend: &Backend,
        _window: egui::Rect,
    ) {
    }
}

#[cfg(target_os = "macos")]
pub use mac::EpicWeb;

#[cfg(target_os = "macos")]
mod mac {
    use std::sync::mpsc::{Receiver, channel};

    use eframe::egui::{Rect, Vec2, vec2};
    use wry::dpi::{LogicalPosition, LogicalSize};

    use super::{Backend, egui};
    use crate::ui::theme::{self, c};
    use crate::ui::widgets::{self, Look};

    /// Posts the page holding the code, and only that page.
    const SCRIPT: &str = r"
if (location.hostname === 'www.epicgames.com' && location.pathname === '/id/api/redirect') {
  addEventListener('DOMContentLoaded', () => window.ipc.postMessage(document.body.innerText));
}";

    struct Open {
        view: wry::WebView,
        code: Receiver<String>,
        rect: Rect,
    }

    #[derive(Default)]
    pub struct EpicWeb {
        wanted: bool,
        open: Option<Open>,
    }

    impl EpicWeb {
        pub fn new() -> Self {
            Self::default()
        }

        pub fn open(&mut self) {
            self.wanted = true;
        }

        pub fn show(
            &mut self,
            ctx: &egui::Context,
            frame: &eframe::Frame,
            backend: &Backend,
            window: Rect,
        ) {
            if !self.wanted {
                self.open = None;
                return;
            }
            let size = Vec2::new(
                (window.width() - 120.0).min(520.0),
                (window.height() - 80.0).min(760.0),
            );
            let panel = Rect::from_center_size(window.center(), size);
            let web = Rect::from_min_max(panel.min + vec2(1.0, 52.0), panel.max - vec2(1.0, 16.0));
            egui::Area::new(egui::Id::unique("epic-web"))
                .order(egui::Order::Foreground)
                .fixed_pos(window.min)
                .show(ctx, |ui| {
                    // Takes the clicks meant for the page underneath.
                    ui.allocate_exact_size(window.size(), egui::Sense::click());
                    ui.painter()
                        .rect_filled(window, 0.0, egui::Color32::from_black_alpha(90));
                    theme::surface(ui.painter(), panel, theme::CARD);
                    ui.painter().text(
                        panel.min + vec2(20.0, 26.0),
                        egui::Align2::LEFT_CENTER,
                        "Sign in to Epic Games",
                        theme::strong(15.0),
                        c().text,
                    );
                    let button = Rect::from_min_size(
                        egui::pos2(panel.right() - 92.0, panel.top() + 9.0),
                        vec2(80.0, 34.0),
                    );
                    let mut child = ui.new_child(egui::UiBuilder::new().max_rect(button));
                    if widgets::button(&mut child, None, "Cancel", Look::Ghost).clicked() {
                        self.wanted = false;
                    }
                });

            let bounds = |r: Rect| wry::Rect {
                position: LogicalPosition::new(f64::from(r.min.x), f64::from(r.min.y)).into(),
                size: LogicalSize::new(f64::from(r.width()), f64::from(r.height())).into(),
            };
            let open = match &mut self.open {
                Some(open) => open,
                empty @ None => {
                    let (sender, code) = channel();
                    let ctx = ctx.clone();
                    let built = wry::WebViewBuilder::new()
                        .with_url(arak_core::epic::api::login_url())
                        // Leaves no cookies behind: the keychain holds the session.
                        .with_incognito(true)
                        .with_bounds(bounds(web))
                        .with_initialization_script(SCRIPT)
                        .with_navigation_handler(|url| {
                            url.starts_with("https://") || url == "about:blank"
                        })
                        // Other ways to sign in open in windows of their own.
                        .with_new_window_req_handler(|url, _| {
                            if url.starts_with("https://") {
                                wry::NewWindowResponse::Allow
                            } else {
                                wry::NewWindowResponse::Deny
                            }
                        })
                        .with_ipc_handler(move |message| {
                            let from = message.uri();
                            if from.host() == Some("www.epicgames.com")
                                && from.path() == "/id/api/redirect"
                            {
                                let _ = sender.send(message.into_body());
                                ctx.request_repaint();
                            }
                        })
                        .build_as_child(frame);
                    match built {
                        Ok(view) => empty.insert(Open {
                            view,
                            code,
                            rect: web,
                        }),
                        Err(e) => {
                            self.wanted = false;
                            backend.notify(
                                format!("The sign-in page did not open ({e}). Use your browser"),
                                true,
                            );
                            return;
                        }
                    }
                }
            };
            if open.rect != web {
                open.rect = web;
                let _ = open.view.set_bounds(bounds(web));
            }
            if let Ok(page) = open.code.try_recv() {
                self.wanted = false;
                backend.epic_sign_in(page);
            }
        }
    }
}
