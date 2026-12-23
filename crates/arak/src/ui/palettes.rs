//! The themes of rmhstudios.com: its Day and Night, and the official themes
//! from its store. The numbers are the site's (`tokens-themes.css` and
//! `lib/themes/official.ts`), and so is how surfaces come out of them
//! (`lib/themes/tokens.ts`).

use std::sync::LazyLock;

use eframe::egui::Color32;

#[derive(Clone, Copy, Debug, PartialEq)]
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

pub struct Theme {
    /// The site's name for it, kept in the settings.
    pub id: &'static str,
    pub name: &'static str,
    pub colors: Colors,
}

pub const LIGHT: &str = "paper";
pub const DARK: &str = "ember";

const fn hex(v: u32) -> Color32 {
    Color32::from_rgb((v >> 16) as u8, (v >> 8) as u8, v as u8)
}

const DAY: Colors = Colors {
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

const NIGHT: Colors = Colors {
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

/// An official theme as the site writes it. Its tint is always white; the
/// lights behind its pages are left out, Arak's are flat.
struct Tokens {
    id: &'static str,
    name: &'static str,
    canvas: u32,
    tint: f32,
    text: u32,
    muted: u32,
    border: u32,
    accent: u32,
    on_accent: u32,
}

#[rustfmt::skip]
const OFFICIAL: [Tokens; 16] = [
    Tokens { id: "paper", name: "Paper", canvas: 0xf7f2e8, tint: 0.5, text: 0x1f1a14, muted: 0x5a5044, border: 0xddd3c2, accent: 0x8a4b2a, on_accent: 0xffffff },
    Tokens { id: "ember", name: "Ember", canvas: 0x1a100c, tint: 0.07, text: 0xfbf3ee, muted: 0xd9c4b8, border: 0x3d2a22, accent: 0xff9a62, on_accent: 0x2a1206 },
    Tokens { id: "aurora", name: "Aurora", canvas: 0x0d1b2e, tint: 0.08, text: 0xf4f8ff, muted: 0xc4d2ea, border: 0x2b3d59, accent: 0x6cc9ff, on_accent: 0x042a41 },
    Tokens { id: "lagoon", name: "Lagoon", canvas: 0x06191b, tint: 0.07, text: 0xeffbf9, muted: 0xb7d6d2, border: 0x1d3a3c, accent: 0x5eead4, on_accent: 0x03201c },
    Tokens { id: "orchid", name: "Orchid", canvas: 0x160b1e, tint: 0.07, text: 0xfaf3ff, muted: 0xd6c5e3, border: 0x36254a, accent: 0xe2a6ff, on_accent: 0x22092f },
    Tokens { id: "mint", name: "Mint", canvas: 0xf0f8f3, tint: 0.5, text: 0x0f2419, muted: 0x3e5a4b, border: 0xcde2d5, accent: 0x17643f, on_accent: 0xffffff },
    Tokens { id: "fjord", name: "Fjord", canvas: 0x2e3440, tint: 0.07, text: 0xeceff4, muted: 0xd1d7e2, border: 0x434c5e, accent: 0x88c0d0, on_accent: 0x1f242d },
    Tokens { id: "nocturne", name: "Nocturne", canvas: 0x282a36, tint: 0.06, text: 0xf8f8f2, muted: 0xc9cbd6, border: 0x44475a, accent: 0xbd93f9, on_accent: 0x1e1f29 },
    Tokens { id: "sundial", name: "Sundial", canvas: 0xfdf6e3, tint: 0.5, text: 0x073642, muted: 0x4f6168, border: 0xe4dcc4, accent: 0x1d6a96, on_accent: 0xffffff },
    Tokens { id: "campfire", name: "Campfire", canvas: 0x282828, tint: 0.06, text: 0xebdbb2, muted: 0xc9b99a, border: 0x3c3836, accent: 0xfabd2f, on_accent: 0x282828 },
    Tokens { id: "neon", name: "Neon City", canvas: 0x1a1b26, tint: 0.06, text: 0xc8d0f5, muted: 0xa9b1d6, border: 0x2a2f45, accent: 0x7aa2f7, on_accent: 0x14151f },
    Tokens { id: "latte", name: "Latte", canvas: 0xeff1f5, tint: 0.5, text: 0x3a3d55, muted: 0x55586f, border: 0xccd0da, accent: 0x7029d6, on_accent: 0xffffff },
    Tokens { id: "arcade", name: "Arcade", canvas: 0x272822, tint: 0.06, text: 0xf8f8f2, muted: 0xcfcfc2, border: 0x3e3d32, accent: 0xa6e22e, on_accent: 0x1b1c17 },
    Tokens { id: "phosphor", name: "Phosphor", canvas: 0x0a0f0a, tint: 0.05, text: 0xc8ffd4, muted: 0x8fd9a0, border: 0x1c2b1f, accent: 0x33ff66, on_accent: 0x04140a },
    Tokens { id: "newsprint", name: "Newsprint", canvas: 0xf6f6ef, tint: 0.5, text: 0x1c1c1c, muted: 0x5c5c55, border: 0xe2e2d6, accent: 0xa84300, on_accent: 0xffffff },
    Tokens { id: "sunset", name: "Sunset Drive", canvas: 0x1b0f2e, tint: 0.07, text: 0xfff0fb, muted: 0xdcc3e8, border: 0x3a2456, accent: 0xff6fae, on_accent: 0x2a0718 },
];

/// Every theme, Paper and Ember first.
pub static THEMES: LazyLock<Vec<Theme>> = LazyLock::new(|| {
    let mut all: Vec<Theme> = OFFICIAL.iter().map(Tokens::theme).collect();
    for (id, name, colors) in [("day", "Day", DAY), ("night", "Night", NIGHT)] {
        all.insert(2, Theme { id, name, colors });
    }
    all
});

/// The theme called `id`, or the default when it is unknown or of the wrong
/// kind.
pub fn find(id: &str, night: bool) -> &'static Theme {
    let get = |id: &str| {
        THEMES
            .iter()
            .find(|t| t.id == id && t.colors.night == night)
    };
    get(id)
        .or_else(|| get(if night { DARK } else { LIGHT }))
        .unwrap_or(&THEMES[0])
}

impl Tokens {
    fn theme(&self) -> Theme {
        let (canvas, text) = (hex(self.canvas), hex(self.text));
        let night = luminance(canvas) < 0.5;
        let base = if night { NIGHT } else { DAY };
        let surface = mix(canvas, Color32::WHITE, self.tint);
        let accent = hex(self.accent);
        // The fill for what is hovered or chosen. It lies on panels more than
        // on the page, so at night it is lighter than both, as far as the
        // accent stays readable on it.
        let subtle = if night {
            (10..=20)
                .rev()
                .map(|i| mix(canvas, Color32::WHITE, self.tint * i as f32 / 10.0))
                .find(|fill| contrast(accent, *fill) >= 4.5)
                .unwrap_or(surface)
        } else {
            mix(canvas, text, 0.05)
        };
        // The site leaves these to its Day and Night, whose pages are paler
        // and darker than some of these.
        let on = |color, need| legible(color, &[canvas, surface, subtle], text, need);
        Theme {
            id: self.id,
            name: self.name,
            colors: Colors {
                bg: canvas,
                surface,
                subtle,
                border: hex(self.border),
                edge: on(hex(self.border), 3.0),
                text,
                muted: hex(self.muted),
                accent,
                on_accent: hex(self.on_accent),
                accent_hover: mix(accent, Color32::BLACK, 0.12),
                danger: on(base.danger, 4.5),
                success: on(base.success, 4.5),
                warning: on(base.warning, 4.5),
                night,
            },
        }
    }
}

impl Colors {
    /// Part of the way from these to `to`.
    pub fn toward(&self, to: &Colors, t: f32) -> Colors {
        let m = |a, b| mix(a, b, t);
        Colors {
            bg: m(self.bg, to.bg),
            surface: m(self.surface, to.surface),
            subtle: m(self.subtle, to.subtle),
            border: m(self.border, to.border),
            edge: m(self.edge, to.edge),
            text: m(self.text, to.text),
            muted: m(self.muted, to.muted),
            accent: m(self.accent, to.accent),
            on_accent: m(self.on_accent, to.on_accent),
            accent_hover: m(self.accent_hover, to.accent_hover),
            danger: m(self.danger, to.danger),
            success: m(self.success, to.success),
            warning: m(self.warning, to.warning),
            night: to.night,
        }
    }
}

fn mix(a: Color32, b: Color32, t: f32) -> Color32 {
    let m = |a: u8, b: u8| (f32::from(a) + (f32::from(b) - f32::from(a)) * t).round() as u8;
    Color32::from_rgb(m(a.r(), b.r()), m(a.g(), b.g()), m(a.b(), b.b()))
}

/// WCAG relative luminance.
fn luminance(c: Color32) -> f32 {
    let linear = |v: u8| {
        let v = f32::from(v) / 255.0;
        if v <= 0.04045 {
            v / 12.92
        } else {
            ((v + 0.055) / 1.055).powf(2.4)
        }
    };
    0.2126 * linear(c.r()) + 0.7152 * linear(c.g()) + 0.0722 * linear(c.b())
}

fn contrast(a: Color32, b: Color32) -> f32 {
    let (a, b) = (luminance(a), luminance(b));
    (a.max(b) + 0.05) / (a.min(b) + 0.05)
}

/// `color`, moved toward `text` only as far as it takes to stand out by `need`
/// on every one of `grounds`.
fn legible(color: Color32, grounds: &[Color32], text: Color32, need: f32) -> Color32 {
    (0..=20)
        .map(|i| mix(color, text, i as f32 / 20.0))
        .find(|c| grounds.iter().all(|g| contrast(*c, *g) >= need))
        .unwrap_or(text)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_are_paper_and_ember() {
        assert_eq!(find("", false).name, "Paper");
        assert_eq!(find("", true).name, "Ember");
        assert_eq!(find("mint", true).name, "Ember", "a light theme at night");
        assert_eq!(find("mint", false).name, "Mint");
        // As the site computes them.
        assert_eq!(find("paper", false).colors.surface, hex(0xfbf9f4));
        assert_eq!(find("ember", true).colors.surface, hex(0x2a211d));
    }

    #[test]
    fn every_theme_is_readable() {
        let mut ids: Vec<_> = THEMES.iter().map(|t| t.id).collect();
        assert_eq!(ids.len(), 18);
        ids.sort_unstable();
        ids.dedup();
        assert_eq!(ids.len(), 18);
        for Theme {
            name, colors: c, ..
        } in THEMES.iter()
        {
            for ground in [c.bg, c.surface, c.subtle] {
                for (what, ink, need) in [
                    ("text", c.text, 7.0),
                    ("muted", c.muted, 4.5),
                    ("accent", c.accent, 4.5),
                    ("danger", c.danger, 4.5),
                    ("success", c.success, 4.5),
                    ("warning", c.warning, 4.5),
                    ("edge", c.edge, 3.0),
                ] {
                    let have = contrast(ink, ground);
                    assert!(have >= need, "{name}: {what} is {have:.2} on {ground:?}");
                }
            }
            for fill in [c.accent, c.accent_hover] {
                let have = contrast(c.on_accent, fill);
                assert!(have >= 4.5, "{name}: on accent is {have:.2}");
            }
        }
    }
}
