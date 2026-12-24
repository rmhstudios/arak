//! Controls in the studio's style.

use eframe::egui::{
    self, Align2, Color32, CornerRadius, Pos2, Rect, Response, Role, Sense, Stroke, StrokeKind, Ui,
    Vec2, WidgetInfo, pos2, vec2,
};

use crate::ui::theme::{self, c, regular, strong};

pub fn icon(painter: &egui::Painter, center: Pos2, icon: char, size: f32, color: Color32) {
    painter.text(
        center,
        Align2::CENTER_CENTER,
        icon,
        egui::FontId::new(size, theme::icons()),
        color,
    );
}

/// Large, tight display type.
pub fn display(ui: &mut Ui, text: &str, size: f32) -> Response {
    ui.label(display_job(text, size, c().text, ui.available_width()))
}

pub fn display_job(text: &str, size: f32, color: Color32, width: f32) -> egui::text::LayoutJob {
    let mut job = egui::text::LayoutJob::default();
    job.append(
        text,
        0.0,
        egui::TextFormat {
            font_id: strong(size),
            color,
            extra_letter_spacing: -0.035 * size,
            line_height: Some(size * 1.08),
            ..Default::default()
        },
    );
    job.wrap.max_width = width;
    job.wrap.max_rows = 2;
    job
}

pub fn heading(ui: &mut Ui, text: &str) -> Response {
    ui.label(display_job(text, 19.0, c().text, ui.available_width()))
}

pub fn muted(ui: &mut Ui, text: impl Into<String>) -> Response {
    ui.label(egui::RichText::new(text).color(c().muted))
}

pub fn small(ui: &mut Ui, text: impl Into<String>) -> Response {
    ui.label(egui::RichText::new(text).size(12.5).color(c().muted))
}

pub fn data(ui: &mut Ui, text: impl Into<String>) -> Response {
    ui.label(
        egui::RichText::new(text)
            .font(theme::mono(12.0))
            .color(c().muted),
    )
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Look {
    /// The one thing to do here.
    Primary,
    Outline,
    Ghost,
    Danger,
}

/// A button. `size` 34 is normal, 44 is the page's main action.
pub fn button_sized(
    ui: &mut Ui,
    glyph: Option<char>,
    label: &str,
    look: Look,
    height: f32,
) -> Response {
    let font = if height > 40.0 {
        regular(15.0)
    } else {
        regular(13.5)
    };
    let galley = ui
        .painter()
        .layout_no_wrap(label.to_owned(), font, Color32::PLACEHOLDER);
    let glyph_size = if height > 40.0 { 18.0 } else { 15.0 };
    let glyph_room = match (glyph, label.is_empty()) {
        (Some(_), false) => glyph_size + 8.0,
        (Some(_), true) => glyph_size,
        (None, _) => 0.0,
    };
    let pad = if label.is_empty() {
        (height - glyph_size) / 2.0
    } else {
        height * 0.46
    };
    let size = vec2(galley.size().x + glyph_room + pad * 2.0, height);
    let (rect, response) = ui.allocate_exact_size(size, Sense::click());
    let enabled = ui.is_enabled();
    response.widget_info(|| WidgetInfo::labeled(Role::Button, enabled, label));
    if ui.is_rect_visible(rect) {
        let t = ui
            .ctx()
            .animate_bool(response.id, response.hovered() && enabled);
        let c = c();
        let painter = ui.painter();
        let mut rect = rect;
        if response.is_pointer_button_down_on() {
            rect = rect.shrink(0.8);
        }
        let (fill, edge, ink) = match look {
            Look::Primary => (c.accent.lerp_to_gamma(c.accent_hover, t), None, c.on_accent),
            Look::Outline => (c.surface.lerp_to_gamma(c.subtle, t), Some(c.edge), c.text),
            Look::Ghost => (c.subtle.gamma_multiply(t), None, c.text),
            Look::Danger => (
                c.surface.lerp_to_gamma(c.danger.gamma_multiply(0.12), t),
                Some(c.danger.gamma_multiply(0.6)),
                c.danger,
            ),
        };
        // Something to do later: there, but quiet.
        let (fill, ink) = match (look, enabled) {
            (Look::Primary, false) => (c.subtle, c.muted),
            _ => (fill, ink),
        };
        let fade = if enabled || look == Look::Primary {
            1.0
        } else {
            0.45
        };
        painter.rect(
            rect,
            theme::CONTROL,
            fill.gamma_multiply(fade),
            Stroke::new(
                1.0,
                edge.unwrap_or(Color32::TRANSPARENT).gamma_multiply(fade),
            ),
            StrokeKind::Inside,
        );
        focus_ring(ui, &response, rect, theme::CONTROL);
        let ink = ink.gamma_multiply(fade);
        let mut x = rect.left() + pad;
        if let Some(glyph) = glyph {
            icon(
                painter,
                pos2(x + glyph_size / 2.0, rect.center().y),
                glyph,
                glyph_size,
                ink,
            );
            x += glyph_room;
        }
        painter.galley(
            pos2(x, rect.center().y - galley.size().y / 2.0),
            galley,
            ink,
        );
    }
    response.on_hover_cursor(egui::CursorIcon::PointingHand)
}

pub fn button(ui: &mut Ui, glyph: Option<char>, label: &str, look: Look) -> Response {
    button_sized(ui, glyph, label, look, 34.0)
}

/// A button with only an icon; `label` is its tooltip and its name for
/// screen readers.
pub fn icon_button(ui: &mut Ui, glyph: char, label: &str) -> Response {
    let (rect, response) = ui.allocate_exact_size(Vec2::splat(34.0), Sense::click());
    let enabled = ui.is_enabled();
    response.widget_info(|| WidgetInfo::labeled(Role::Button, enabled, label));
    let t = ui.ctx().animate_bool(response.id, response.hovered());
    ui.painter()
        .rect_filled(rect, theme::CONTROL, c().subtle.gamma_multiply(t));
    focus_ring(ui, &response, rect, theme::CONTROL);
    let ink = if enabled { c().text } else { c().edge };
    icon(ui.painter(), rect.center(), glyph, 16.0, ink);
    response
        .on_hover_cursor(egui::CursorIcon::PointingHand)
        .on_hover_text(label)
}

pub fn focus_ring(ui: &Ui, response: &Response, rect: Rect, radius: u8) {
    if response.has_focus() {
        ui.painter().rect_stroke(
            rect.expand(3.0),
            CornerRadius::same(radius.saturating_add(3)),
            Stroke::new(2.0, c().accent),
            StrokeKind::Inside,
        );
    }
}

/// A card around `content`, as wide as what is available.
pub fn card<R>(ui: &mut Ui, content: impl FnOnce(&mut Ui) -> R) -> R {
    let slot = ui.painter().add(egui::Shape::Noop);
    let inner = egui::Frame::new()
        .inner_margin(egui::Margin::same(20))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            content(ui)
        });
    // Painted into the slot kept before the content, so it sits behind it.
    ui.painter().set(
        slot,
        egui::epaint::RectShape::new(
            inner.response.rect,
            theme::CARD,
            c().surface,
            Stroke::new(1.0, c().border),
            StrokeKind::Inside,
        ),
    );
    inner.inner
}

/// A choice between a few things. The marker slides to the chosen one.
pub fn segmented<T: PartialEq + Copy>(ui: &mut Ui, value: &mut T, options: &[(T, &str)]) -> bool {
    let mut changed = false;
    let galleys: Vec<_> = options
        .iter()
        .map(|(_, label)| {
            ui.painter()
                .layout_no_wrap((*label).to_owned(), regular(13.0), Color32::PLACEHOLDER)
        })
        .collect();
    let width: f32 = galleys.iter().map(|g| g.size().x + 26.0).sum::<f32>() + 6.0;
    let (track, _) = ui.allocate_exact_size(vec2(width, 34.0), Sense::hover());
    ui.painter().rect_filled(track, theme::CONTROL, c().subtle);
    let marker = ui.painter().add(egui::Shape::Noop);
    let mut x = track.left() + 3.0;
    for ((option, label), galley) in options.iter().zip(galleys) {
        let rect = Rect::from_min_size(
            pos2(x, track.top() + 3.0),
            vec2(galley.size().x + 26.0, 28.0),
        );
        x = rect.right();
        let response = ui.interact(
            rect,
            ui.scope_id().with(("segment", *label)),
            Sense::click(),
        );
        let selected = *value == *option;
        response.widget_info(|| WidgetInfo::selected(Role::RadioButton, true, selected, *label));
        if response.clicked() && !selected {
            *value = *option;
            changed = true;
        }
        if selected {
            let id = ui.scope_id().with(("marker", options[0].1));
            let from = theme::glide(ui.ctx(), id.with("x"), rect.left() - track.left());
            let width = theme::glide(ui.ctx(), id.with("width"), rect.width());
            ui.painter().set(
                marker,
                egui::epaint::RectShape::new(
                    Rect::from_min_size(
                        pos2(track.left() + from, rect.top()),
                        vec2(width, rect.height()),
                    ),
                    theme::CONTROL - 2,
                    c().surface,
                    Stroke::new(1.0, c().border),
                    StrokeKind::Inside,
                ),
            );
        }
        focus_ring(ui, &response, rect, theme::CONTROL - 2);
        let lit = ui
            .ctx()
            .animate_bool(response.id, selected || response.hovered());
        let ink = c().muted.lerp_to_gamma(c().text, lit);
        ui.painter()
            .galley(rect.center() - galley.size() / 2.0, galley, ink);
        response.on_hover_cursor(egui::CursorIcon::PointingHand);
    }
    changed
}

pub fn toggle(ui: &mut Ui, on: &mut bool, label: &str) -> Response {
    let (rect, mut response) = ui.allocate_exact_size(vec2(40.0, 24.0), Sense::click());
    if response.clicked() {
        *on = !*on;
        response.mark_changed();
    }
    let value = *on;
    let enabled = ui.is_enabled();
    response.widget_info(|| WidgetInfo::selected(Role::CheckBox, enabled, value, label));
    let t = ui.ctx().animate_bool_responsive(response.id, *on);
    let c = c();
    let fill = c.subtle.lerp_to_gamma(c.accent, t);
    ui.painter().rect(
        rect,
        255,
        fill,
        Stroke::new(1.0, c.edge.gamma_multiply(1.0 - t)),
        StrokeKind::Inside,
    );
    let x = egui::lerp(rect.left() + 12.0..=rect.right() - 12.0, t);
    ui.painter().circle_filled(
        pos2(x, rect.center().y),
        8.0,
        if *on { c.on_accent } else { c.edge },
    );
    focus_ring(ui, &response, rect, 255);
    response.on_hover_cursor(egui::CursorIcon::PointingHand)
}

/// A titled line with its control on the right.
pub fn setting(ui: &mut Ui, title: &str, about: &str, control: impl FnOnce(&mut Ui)) {
    ui.horizontal(|ui| {
        let room = if ui.available_width() > 600.0 {
            330.0
        } else {
            238.0
        };
        let width = (ui.available_width() - room).max(180.0);
        ui.vertical(|ui| {
            ui.set_width(width);
            ui.spacing_mut().item_spacing.y = 2.0;
            if about.is_empty() {
                ui.add_space(8.0);
            }
            ui.label(title);
            if !about.is_empty() {
                small(ui, about);
            }
        });
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), control);
    });
}

pub fn rule(ui: &mut Ui) {
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 9.0), Sense::hover());
    ui.painter().hline(
        rect.x_range(),
        rect.center().y,
        Stroke::new(1.0, c().border),
    );
}

/// A bar for `Some(fraction)`; a sweep when the length is unknown.
pub fn progress(ui: &mut Ui, fraction: Option<f32>, width: f32) {
    let (rect, response) = ui.allocate_exact_size(vec2(width, 4.0), Sense::hover());
    if let Some(fraction) = fraction {
        bar(ui.painter(), rect, response.id, fraction);
        return;
    }
    ui.painter().rect_filled(rect, 2, c().subtle);
    ui.ctx()
        .request_repaint_after(std::time::Duration::from_millis(33));
    let t = (ui.input(|i| i.time) * 0.7).fract() as f32;
    let w = rect.width() * 0.3;
    let x = rect.left() - w + (rect.width() + w) * egui::emath::easing::quadratic_in_out(t);
    let part = Rect::from_min_size(pos2(x, rect.top()), vec2(w, rect.height())).intersect(rect);
    ui.painter().rect_filled(part, 2, c().accent);
}

/// A bar in `rect` that moves smoothly up to `fraction`.
pub fn bar(painter: &egui::Painter, rect: Rect, id: egui::Id, fraction: f32) {
    // Forward only: the next file starts at nothing, it does not run back.
    let fraction = fraction.clamp(0.0, 1.0);
    let fraction = theme::glide(painter.ctx(), id.with("bar"), fraction).min(fraction);
    painter.rect_filled(rect, 2, c().subtle);
    let width = (rect.width() * fraction).max(rect.height());
    painter.rect_filled(
        Rect::from_min_size(rect.min, vec2(width, rect.height())),
        2,
        c().accent,
    );
}

/// A dot and a word: a game's verdict.
pub fn chip(ui: &mut Ui, label: &str, color: Color32) -> Response {
    let galley = ui
        .painter()
        .layout_no_wrap(label.to_owned(), theme::mono(11.5), c().muted);
    let (rect, response) =
        ui.allocate_exact_size(vec2(galley.size().x + 14.0, 18.0), Sense::hover());
    ui.painter()
        .circle_filled(pos2(rect.left() + 4.0, rect.center().y), 3.0, color);
    ui.painter().galley(
        pos2(rect.left() + 14.0, rect.center().y - galley.size().y / 2.0),
        galley,
        c().muted,
    );
    response
}

/// A one-line field in the studio's shape. No two on a page have the same hint:
/// it is what the field is known by, so that typing goes on when something
/// above it comes or goes.
pub fn field(ui: &mut Ui, value: &mut String, hint: &str, width: f32, secret: bool) -> Response {
    ui.add(
        egui::TextEdit::singleline(value)
            .id(egui::Id::unique(("field", hint)))
            .hint_text(hint)
            .password(secret)
            .margin(egui::Margin::symmetric(14, 9))
            .desired_width(width - 28.0),
    )
}

pub fn dropdown<T: PartialEq + Clone>(
    ui: &mut Ui,
    id: &str,
    value: &mut T,
    options: &[(T, String)],
    width: f32,
) -> bool {
    let current = options
        .iter()
        .find(|(v, _)| v == value)
        .map_or_else(String::new, |(_, l)| l.clone());
    let mut changed = false;
    egui::ComboBox::from_id_salt(id)
        .selected_text(current)
        .width(width)
        .show_ui(ui, |ui| {
            for (option, label) in options {
                if ui
                    .selectable_label(value == option, label.as_str())
                    .clicked()
                    && value != option
                {
                    *value = option.clone();
                    changed = true;
                }
            }
        });
    changed
}

/// `1 h 5 min`, `45 min`.
pub fn duration(minutes: u64) -> String {
    match minutes {
        0 => "Not played yet".into(),
        1..60 => format!("{minutes} min"),
        60..600 => format!("{} h {} min", minutes / 60, minutes % 60),
        _ => format!("{} h", minutes / 60),
    }
}

/// `today`, `3 days ago`.
pub fn ago(unix: u64) -> String {
    if unix == 0 {
        return "Never".into();
    }
    let days = arak_core::system::now().saturating_sub(unix) / 86_400;
    match days {
        0 => "Today".into(),
        1 => "Yesterday".into(),
        2..30 => format!("{days} days ago"),
        30..60 => "Last month".into(),
        60..365 => format!("{} months ago", days / 30),
        365..730 => "Last year".into(),
        _ => format!("{} years ago", days / 365),
    }
}
