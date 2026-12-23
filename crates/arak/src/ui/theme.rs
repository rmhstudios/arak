//! How Arak looks and moves: flat paper or ink, fine lines, one accent, and
//! short movements that say where things went. Colours are in `palettes.rs`.

use std::cell::{Cell, RefCell};
use std::sync::Arc;

use eframe::egui::{
    self, Color32, Context, CornerRadius, FontData, FontDefinitions, FontFamily, FontId, Id,
    Painter, Rect, Shape, Stroke, emath, vec2,
};

pub use super::palettes::Colors;
use super::palettes::{self, Theme};

pub const CARD: u8 = 10;
pub const CONTROL: u8 = 8;

/// How long a movement takes, in seconds.
const MOTION: f32 = 0.2;

struct Look {
    light: &'static Theme,
    dark: &'static Theme,
    /// The theme shown, or being faded to, and what it is faded from.
    shown: &'static Theme,
    from: Colors,
    since: f64,
}

thread_local! {
    static COLORS: Cell<Colors> = Cell::new(palettes::find("", false).colors);
    static LOOK: RefCell<Option<Look>> = const { RefCell::new(None) };
}

/// The colours of the moment.
pub fn c() -> Colors {
    COLORS.get()
}

/// The themes to use on light and on dark, by their ids.
pub fn choose(ctx: &Context, light: &str, dark: &str) {
    let (light, dark) = (palettes::find(light, false), palettes::find(dark, true));
    LOOK.with_borrow_mut(|look| match look {
        Some(look) => (look.light, look.dark) = (light, dark),
        None => {
            let shown = if ctx.theme() == egui::Theme::Dark {
                dark
            } else {
                light
            };
            COLORS.set(shown.colors);
            style(ctx);
            *look = Some(Look {
                light,
                dark,
                shown,
                from: shown.colors,
                since: f64::MIN,
            });
        }
    });
    ctx.request_repaint();
}

/// Follows the system's appearance and the chosen themes; call once per frame.
pub fn update(ctx: &Context) {
    let now = ctx.input(|i| i.time);
    LOOK.with_borrow_mut(|look| {
        let Some(look) = look else { return };
        let wanted = if ctx.theme() == egui::Theme::Dark {
            look.dark
        } else {
            look.light
        };
        if wanted.id != look.shown.id {
            (look.shown, look.from, look.since) = (wanted, c(), now);
        }
        let t = eased(ctx, look.since);
        let colors = look.from.toward(&look.shown.colors, t);
        if colors != c() {
            COLORS.set(colors);
            style(ctx);
        }
    });
}

/// Whether the person asked their system for less movement.
fn still() -> bool {
    #[cfg(target_os = "macos")]
    {
        use objc2_app_kit::NSWorkspace;
        NSWorkspace::sharedWorkspace().accessibilityDisplayShouldReduceMotion()
    }
    #[cfg(not(target_os = "macos"))]
    false
}

/// 0 to 1 over one movement that began at `since`: quick at first, then soft.
fn eased(ctx: &Context, since: f64) -> f32 {
    let t = ((ctx.input(|i| i.time) - since) / f64::from(MOTION)) as f32;
    if t >= 1.0 || still() {
        return 1.0;
    }
    ctx.request_repaint();
    emath::easing::cubic_out(t.max(0.0))
}

/// `target`, reached smoothly whenever it changes.
pub fn glide(ctx: &Context, id: Id, target: f32) -> f32 {
    let at_rest = (target, target, f64::MIN);
    let (mut from, mut to, mut since) = ctx.data(|d| d.get_temp(id)).unwrap_or(at_rest);
    #[expect(clippy::float_cmp, reason = "a new target, not a computed one")]
    if to != target {
        from = emath::lerp(from..=to, eased(ctx, since));
        (to, since) = (target, ctx.input(|i| i.time));
    }
    ctx.data_mut(|d| d.insert_temp(id, (from, to, since)));
    emath::lerp(from..=to, eased(ctx, since))
}

/// How far what `id` shows has come in, 0 to 1. It starts over when `what`
/// changes.
pub fn arrival(ctx: &Context, id: Id, what: impl std::hash::Hash + std::fmt::Debug) -> f32 {
    let what = Id::unique(what);
    let now = ctx.input(|i| i.time);
    let since = match ctx.data(|d| d.get_temp::<(Id, f64)>(id)) {
        Some((shown, since)) if shown == what => since,
        _ => {
            ctx.data_mut(|d| d.insert_temp(id, (what, now)));
            now
        }
    };
    eased(ctx, since)
}

pub fn semibold() -> FontFamily {
    FontFamily::Name("semibold".into())
}
pub fn icons() -> FontFamily {
    FontFamily::Name("icons".into())
}
pub fn regular(size: f32) -> FontId {
    FontId::new(size, FontFamily::Proportional)
}
pub fn strong(size: f32) -> FontId {
    FontId::new(size, semibold())
}
pub fn mono(size: f32) -> FontId {
    FontId::new(size, FontFamily::Monospace)
}

/// The studio's own typeface is commercial, so it is used only where the
/// person has it installed. Inter stands in for it everywhere else.
fn studio_face(weight: &str) -> Option<FontData> {
    let mut folders = vec![
        std::path::PathBuf::from("/Library/Fonts"),
        "/usr/share/fonts".into(),
    ];
    if let Some(home) = std::env::var_os("HOME") {
        folders.insert(0, std::path::Path::new(&home).join("Library/Fonts"));
    }
    folders.iter().find_map(|folder| {
        ["otf", "ttf"].iter().find_map(|ext| {
            let file = folder.join(format!("PPNeueMontreal-{weight}.{ext}"));
            std::fs::read(file).ok().map(FontData::from_owned)
        })
    })
}

/// Loads the typefaces.
pub fn install(ctx: &Context) {
    let mut fonts = FontDefinitions::empty();
    let mut add = |name: &str, data: FontData| {
        fonts.font_data.insert(name.to_owned(), Arc::new(data));
    };
    add(
        "regular",
        FontData::from_static(include_bytes!("../../assets/fonts/Inter-Regular.ttf")),
    );
    add(
        "semibold",
        FontData::from_static(include_bytes!("../../assets/fonts/Inter-SemiBold.ttf")),
    );
    add(
        "mono",
        FontData::from_static(include_bytes!("../../assets/fonts/DMMono-400.ttf")),
    );
    add(
        "icons",
        FontData::from_static(include_bytes!("../../assets/fonts/Lucide.ttf")),
    );
    let mut text = vec!["regular".to_owned()];
    let mut heavy = vec!["semibold".to_owned(), "regular".to_owned()];
    if let (Some(book), Some(medium)) = (studio_face("Regular"), studio_face("Medium")) {
        add("studio", book);
        add("studio-medium", medium);
        text.insert(0, "studio".into());
        heavy.insert(0, "studio-medium".into());
    }
    let families = [
        (FontFamily::Proportional, text),
        (semibold(), heavy),
        (
            FontFamily::Monospace,
            vec!["mono".to_owned(), "regular".to_owned()],
        ),
        (icons(), vec!["icons".to_owned()]),
    ];
    for (family, list) in families {
        fonts.families.insert(family, list);
    }
    ctx.set_fonts(fonts);
}

/// Puts the current colours into egui's own controls.
fn style(ctx: &Context) {
    let c = c();
    ctx.all_styles_mut(|style| {
        use egui::TextStyle as T;
        style.text_styles = [
            (T::Heading, strong(22.0)),
            (T::Body, regular(14.0)),
            (T::Button, regular(14.0)),
            (T::Small, regular(12.0)),
            (T::Monospace, mono(12.5)),
        ]
        .into();
        style.animation_time = 0.16;
        style.spacing.item_spacing = vec2(10.0, 8.0);
        style.spacing.button_padding = vec2(14.0, 8.0);
        style.spacing.interact_size = vec2(36.0, 34.0);
        style.spacing.scroll = egui::style::ScrollStyle::floating();
        style.interaction.selectable_labels = false;
        style.url_in_tooltip = true;
        let v = &mut style.visuals;
        v.panel_fill = c.bg;
        v.window_fill = c.surface;
        v.window_stroke = Stroke::new(1.0, c.border);
        v.window_corner_radius = CornerRadius::same(CARD);
        v.menu_corner_radius = CornerRadius::same(CARD);
        v.window_shadow = depth(c.night);
        v.popup_shadow = depth(c.night);
        v.extreme_bg_color = c.surface;
        v.text_edit_bg_color = Some(c.surface);
        v.faint_bg_color = c.subtle;
        v.override_text_color = Some(c.text);
        v.weak_text_color = Some(c.muted);
        v.hyperlink_color = c.accent;
        v.selection.bg_fill = c.accent.gamma_multiply(0.25);
        v.selection.stroke = Stroke::new(1.5, c.accent);
        v.error_fg_color = c.danger;
        v.warn_fg_color = c.warning;
        let radius = CornerRadius::same(CONTROL);
        for (w, fill, edge) in [
            (&mut v.widgets.noninteractive, c.surface, c.border),
            (
                &mut v.widgets.inactive,
                c.surface,
                c.border.lerp_to_gamma(c.edge, 0.4),
            ),
            (&mut v.widgets.hovered, c.subtle, c.edge),
            (&mut v.widgets.active, c.subtle, c.edge),
            (&mut v.widgets.open, c.subtle, c.edge),
        ] {
            w.bg_fill = fill;
            w.weak_bg_fill = fill;
            w.bg_stroke = Stroke::new(1.0, edge);
            w.fg_stroke = Stroke::new(1.5, c.text);
            w.corner_radius = radius;
            w.expansion = 0.0;
        }
    });
}

fn depth(night: bool) -> egui::Shadow {
    egui::Shadow {
        offset: [0, 8],
        blur: 24,
        spread: 0,
        color: if night {
            Color32::from_black_alpha(150)
        } else {
            Color32::from_rgba_unmultiplied(15, 16, 18, 30)
        },
    }
}

/// A flat panel with a fine outline.
pub fn surface(painter: &Painter, rect: Rect, radius: impl Into<CornerRadius>) {
    painter.rect(
        rect,
        radius,
        c().surface,
        Stroke::new(1.0, c().border),
        egui::StrokeKind::Inside,
    );
}

/// A gradient between two colours, left to right.
pub fn fade(painter: &Painter, rect: Rect, from: Color32, to: Color32) {
    let mut mesh = egui::Mesh::default();
    for (pos, color) in [
        (rect.left_top(), from),
        (rect.right_top(), to),
        (rect.right_bottom(), to),
        (rect.left_bottom(), from),
    ] {
        mesh.colored_vertex(pos, color);
    }
    mesh.add_triangle(0, 1, 2);
    mesh.add_triangle(0, 2, 3);
    painter.add(Shape::mesh(mesh));
}
