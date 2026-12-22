//! The RMH Studios look: warm paper or ink, white cards, burnt orange, fine
//! type, and halftone instead of decoration.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, OnceLock};

use eframe::egui::{
    self, Color32, ColorImage, CornerRadius, FontData, FontDefinitions, FontFamily, FontId,
    Painter, Pos2, Rect, Shape, Stroke, TextureHandle, TextureOptions, Vec2, pos2, vec2,
};

#[derive(Debug)]
pub struct Colors {
    pub bg: Color32,
    pub surface: Color32,
    pub subtle: Color32,
    pub border: Color32,
    /// Outlines of controls, dark enough to find them by.
    pub edge: Color32,
    pub text: Color32,
    pub muted: Color32,
    pub accent: Color32,
    pub on_accent: Color32,
    pub accent_hover: Color32,
    pub danger: Color32,
    pub success: Color32,
    pub warning: Color32,
    pub night: bool,
}

const fn hex(v: u32) -> Color32 {
    Color32::from_rgb((v >> 16) as u8, (v >> 8) as u8, v as u8)
}

static DAY: Colors = Colors {
    bg: hex(0xefeeea),
    surface: hex(0xffffff),
    subtle: hex(0xe6e4df),
    border: hex(0xd9d6cf),
    edge: hex(0x7d8088),
    text: hex(0x0f1012),
    muted: hex(0x5b5e64),
    accent: hex(0xb33507),
    on_accent: hex(0xffffff),
    accent_hover: hex(0x9f3108),
    danger: hex(0xc40016),
    success: hex(0x136b32),
    warning: hex(0x7a4a00),
    night: false,
};

static NIGHT: Colors = Colors {
    bg: hex(0x0a0c0f),
    surface: hex(0x111419),
    subtle: hex(0x1b2027),
    border: hex(0x242930),
    edge: hex(0x626b76),
    text: hex(0xe9ecef),
    muted: hex(0x949ca7),
    accent: hex(0xff6b2c),
    on_accent: hex(0x0a0c0f),
    accent_hover: hex(0xfc7a43),
    danger: hex(0xf2555a),
    success: hex(0x3fb26b),
    warning: hex(0xff9f0a),
    night: true,
};

static IS_NIGHT: AtomicBool = AtomicBool::new(false);

/// The colours of the current appearance.
pub fn c() -> &'static Colors {
    if IS_NIGHT.load(Ordering::Relaxed) {
        &NIGHT
    } else {
        &DAY
    }
}

pub const CARD: u8 = 20;
pub const CONTROL: u8 = 10;

/// Follows the system's appearance; call once per frame.
pub fn update(ctx: &egui::Context) {
    IS_NIGHT.store(ctx.theme() == egui::Theme::Dark, Ordering::Relaxed);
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

pub fn install(ctx: &egui::Context) {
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

    for (theme, c) in [(egui::Theme::Light, &DAY), (egui::Theme::Dark, &NIGHT)] {
        ctx.style_mut_of(theme, |style| {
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
            v.menu_corner_radius = CornerRadius::same(14);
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
                (&mut v.widgets.inactive, c.surface, c.border),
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
}

fn depth(night: bool) -> egui::Shadow {
    egui::Shadow {
        offset: [0, 12],
        blur: 32,
        spread: 0,
        color: if night {
            Color32::from_black_alpha(150)
        } else {
            Color32::from_rgba_unmultiplied(15, 16, 18, 30)
        },
    }
}

/// The two-part shadow under cards: contact and depth.
pub fn shadow(painter: &Painter, rect: Rect, radius: impl Into<CornerRadius>) {
    let radius = radius.into();
    let night = c().night;
    let ink = |a: u8| Color32::from_rgba_unmultiplied(15, 16, 18, if night { a * 3 } else { a });
    for (offset, blur, spread, color) in [([0, 12], 30, -10, ink(38)), ([0, 1], 2, 0, ink(16))] {
        let shadow = egui::Shadow {
            offset,
            blur,
            spread: 0,
            color,
        };
        let rect = rect.expand(f32::from(spread as i16));
        painter.add(shadow.as_shape(rect, radius));
    }
}

/// A raised white surface.
pub fn surface(painter: &Painter, rect: Rect, radius: impl Into<CornerRadius>) {
    let radius = radius.into();
    shadow(painter, rect, radius);
    let line = if c().night {
        c().border
    } else {
        c().border.gamma_multiply(0.6)
    };
    painter.rect(
        rect,
        radius,
        c().surface,
        Stroke::new(1.0, line),
        egui::StrokeKind::Inside,
    );
}

struct Textures {
    /// One dot, repeated over the page.
    grid: TextureHandle,
    /// Dots that shrink away from the centre.
    halftone: TextureHandle,
    glow: TextureHandle,
}

fn textures(ctx: &egui::Context) -> &'static Textures {
    static TEXTURES: OnceLock<Textures> = OnceLock::new();
    TEXTURES.get_or_init(|| {
        let alpha = |size: usize, f: &dyn Fn(f32, f32) -> f32| {
            let pixels = (0..size * size)
                .map(|i| {
                    let (x, y) = ((i % size) as f32 + 0.5, (i / size) as f32 + 0.5);
                    let a = (f(x, y).clamp(0.0, 1.0) * 255.0) as u8;
                    Color32::from_white_alpha(a)
                })
                .collect();
            ColorImage::new([size, size], pixels)
        };
        let dot = |x: f32, y: f32, r: f32| (r - (x * x + y * y).sqrt() + 0.5).clamp(0.0, 1.0);
        let grid = alpha(88, &|x, y| dot(x - 44.0, y - 44.0, 3.6));
        let halftone = alpha(512, &|x, y| {
            let step = 21.0;
            let (cx, cy) = (
                (x / step).floor() * step + step / 2.0,
                (y / step).floor() * step + step / 2.0,
            );
            let d = ((cx - 256.0).powi(2) + (cy - 256.0).powi(2)).sqrt() / 256.0;
            if d > 0.98 {
                return 0.0;
            }
            dot(x - cx, y - cy, 7.6 * (1.0 - d * d).max(0.0).sqrt() + 0.4)
        });
        let glow = alpha(256, &|x, y| {
            let d = ((x - 128.0).powi(2) + (y - 128.0).powi(2)).sqrt() / 128.0;
            (1.0 - d).max(0.0).powi(2)
        });
        let repeat = TextureOptions {
            wrap_mode: egui::TextureWrapMode::Repeat,
            mipmap_mode: Some(egui::TextureFilter::Linear),
            ..TextureOptions::LINEAR
        };
        let mips = TextureOptions {
            mipmap_mode: Some(egui::TextureFilter::Linear),
            ..TextureOptions::LINEAR
        };
        Textures {
            grid: ctx.load_texture("grid", grid, repeat),
            halftone: ctx.load_texture("halftone", halftone, mips),
            glow: ctx.load_texture("glow", glow, TextureOptions::LINEAR),
        }
    })
}

/// The page behind everything: paper with a dotted grid and a warm light.
pub fn backdrop(painter: &Painter, rect: Rect) {
    let t = textures(painter.ctx());
    painter.rect_filled(rect, 0.0, c().bg);
    let whole = Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0));
    let light = |center: Pos2, size: f32, strength: f32| {
        painter.image(
            t.glow.id(),
            Rect::from_center_size(center, Vec2::splat(size)),
            whole,
            c().accent.gamma_multiply(strength),
        );
    };
    let strength = if c().night { 0.10 } else { 0.11 };
    light(
        pos2(rect.left() + rect.width() * 0.45, rect.top()),
        760.0,
        strength,
    );
    light(rect.right_bottom(), 620.0, strength * 0.6);
    const STEP: f32 = 22.0;
    painter.image(
        t.grid.id(),
        rect,
        Rect::from_min_size(Pos2::ZERO, rect.size() / STEP),
        c().text.gamma_multiply(if c().night { 0.09 } else { 0.10 }),
    );
}

/// A halftone disc, tinted.
pub fn halftone(painter: &Painter, center: Pos2, radius: f32, color: Color32) {
    painter.image(
        textures(painter.ctx()).halftone.id(),
        Rect::from_center_size(center, Vec2::splat(radius * 2.0)),
        Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)),
        color,
    );
}

/// A disc in its orbit: the mark on cards.
pub fn orbit_disc(painter: &Painter, center: Pos2, radius: f32, color: Color32) {
    halftone(painter, center, radius, color.gamma_multiply(0.75));
    let points: Vec<Pos2> = (0..=60)
        .map(|i| {
            let a = i as f32 / 60.0 * std::f32::consts::TAU;
            center + vec2(a.cos() * radius * 1.36, a.sin() * radius * 1.12)
        })
        .collect();
    painter.add(Shape::line(
        points,
        Stroke::new(0.8, c().edge.gamma_multiply(0.6)),
    ));
    let a = -0.55f32;
    painter.circle_filled(
        center + vec2(a.cos() * radius * 1.36, a.sin() * radius * 1.12),
        radius * 0.11,
        color,
    );
}

/// The dial at the foot of the rail. A glass globe inside a ring of ticks;
/// while something runs it turns, the ring counts progress and the globe
/// clouds over from below, as arak does when water reaches it.
pub fn dial(painter: &Painter, center: Pos2, radius: f32, turn: f32, progress: Option<f32>) {
    let c = c();
    let ring = radius * 1.34;
    const TICKS: usize = 72;
    let done = progress.map(|p| (p * TICKS as f32).round() as usize);
    for i in 0..TICKS {
        let a = i as f32 / TICKS as f32 * std::f32::consts::TAU - std::f32::consts::FRAC_PI_2;
        let long = i % 6 == 0;
        let on = done.is_some_and(|d| i < d);
        let dir = vec2(a.cos(), a.sin());
        let color = if on {
            c.accent
        } else {
            c.text.gamma_multiply(if long { 0.6 } else { 0.3 })
        };
        painter.line_segment(
            [
                center + dir * (ring - if long { 7.0 } else { 4.0 }),
                center + dir * ring,
            ],
            Stroke::new(if on { 1.6 } else { 1.0 }, color),
        );
    }
    painter.circle(
        center,
        radius,
        c.bg.gamma_multiply(0.7),
        Stroke::new(1.0, c.border),
    );
    let level = progress.map(|p| 1.0 - 2.0 * p);
    for row in 1..15 {
        let lat = (row as f32 / 15.0 - 0.5) * std::f32::consts::PI;
        let count = (26.0 * lat.cos()).round().max(3.0) as usize;
        for k in 0..count {
            let lon = k as f32 / count as f32 * std::f32::consts::TAU + turn;
            let z = lat.cos() * lon.cos();
            if z < 0.0 {
                continue;
            }
            let p = vec2(lat.cos() * lon.sin(), lat.sin());
            let clouded = level.is_some_and(|l| p.y >= l);
            // A few fixed places stand out, as on the studio's globe.
            let place = matches!((row, k), (4, 3) | (6, 17) | (9, 8) | (10, 20) | (7, 2));
            let color = if clouded || place {
                c.accent
            } else {
                c.text.gamma_multiply(0.18 + 0.4 * z)
            };
            painter.circle_filled(
                center + p * radius * 0.94,
                radius * (0.012 + 0.022 * z) * if clouded || place { 1.4 } else { 1.0 },
                color,
            );
        }
    }
    let tilt = -0.32f32;
    let orbit: Vec<Pos2> = (0..=72)
        .map(|i| {
            let a = i as f32 / 72.0 * std::f32::consts::TAU;
            let (x, y) = (a.cos() * radius * 1.12, a.sin() * radius * 0.34);
            center
                + vec2(
                    x * tilt.cos() - y * tilt.sin(),
                    x * tilt.sin() + y * tilt.cos(),
                )
        })
        .collect();
    let front = orbit[..=36].to_vec();
    painter.add(Shape::line(
        front,
        Stroke::new(1.3, c.text.gamma_multiply(0.65)),
    ));
    let at = ((turn * 0.6).rem_euclid(1.0) * 36.0) as usize;
    painter.circle_filled(orbit[at.min(36)], 2.6, c.text);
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
