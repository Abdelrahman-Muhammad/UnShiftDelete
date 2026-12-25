//! Colours, worked out from the user's choices.
use crate::prefs::{Accent, Background, Corners, Prefs, TextSize, Theme};
use crate::sys;
use eframe::egui::{self, *};
use std::cell::Cell;

#[derive(Clone, Copy)]
pub struct Palette {
    pub light: bool,
    pub glow: bool,
    pub ground: Color32,
    pub card: Color32,
    pub popup: Color32,
    pub text: Color32,
    pub soft: Color32,
    pub dim: Color32,
    pub accent: Color32,
    /// Text on the accent colour.
    pub ink: Color32,
    pub good: Color32,
    pub fair: Color32,
    pub poor: Color32,
    pub round: f32,
}

const fn c(rgb: u32) -> Color32 {
    Color32::from_rgb((rgb >> 16) as u8, (rgb >> 8) as u8, rgb as u8)
}

const PETROL: Palette = Palette {
    light: false,
    glow: true,
    ground: c(0x0C1416),
    card: c(0x142023),
    popup: c(0x1F2E32),
    text: c(0xEEF4F3),
    soft: c(0xB4C4C4),
    dim: c(0x7C9092),
    accent: c(0xC8E46A),
    ink: c(0x12180A),
    good: c(0x5FD39A),
    fair: c(0xF0BE64),
    poor: c(0xF27D72),
    round: 1.0,
};
const MIDNIGHT: Palette = Palette { ground: c(0x0B0F1C), card: c(0x141B2E), popup: c(0x202A44), text: c(0xEEF1FA), soft: c(0xB5BED6), dim: c(0x7C87A6), accent: c(0x7FB0FF), ..PETROL };
const PLUM: Palette = Palette { ground: c(0x15101A), card: c(0x201828), popup: c(0x30243C), text: c(0xF5EFF8), soft: c(0xC9BBD2), dim: c(0x93839E), accent: c(0xE3A8F2), ..PETROL };
const GRAPHITE: Palette = Palette { ground: c(0x131315), card: c(0x1D1D20), popup: c(0x2B2B2F), text: c(0xF3F3F5), soft: c(0xBEBEC4), dim: c(0x87878F), accent: c(0xAEBBFF), ..PETROL };
const BLACK: Palette = Palette { ground: c(0x000000), card: c(0x0D0D0E), popup: c(0x1C1C1E), text: c(0xFFFFFF), soft: c(0xC2C2C6), dim: c(0x86868C), accent: c(0xF2F2F4), ..PETROL };
const LIGHT: Palette = Palette {
    light: true,
    ground: c(0xEDF0F4),
    card: c(0xFFFFFF),
    popup: c(0xFFFFFF),
    text: c(0x15191F),
    soft: c(0x454D59),
    dim: c(0x6A7380),
    accent: c(0x2B62E3),
    good: c(0x15804A),
    fair: c(0x946200),
    poor: c(0xC5362E),
    ..PETROL
};
const SAND: Palette = Palette {
    ground: c(0xEBE4D8),
    card: c(0xFAF6EF),
    popup: c(0xFFFCF6),
    text: c(0x2A2119),
    soft: c(0x5B4E42),
    dim: c(0x7E6F61),
    accent: c(0xAD4A26),
    ..LIGHT
};

/// The colours of a theme as it comes, `light` telling what Windows itself uses.
pub fn palette(t: Theme, light: bool) -> Palette {
    match t {
        Theme::System if light => LIGHT,
        Theme::System | Theme::Graphite => GRAPHITE,
        Theme::Petrol => PETROL,
        Theme::Midnight => MIDNIGHT,
        Theme::Plum => PLUM,
        Theme::Black => BLACK,
        Theme::Light => LIGHT,
        Theme::Sand => SAND,
    }
}

/// How round a corner is, after the user's taste.
pub fn round(r: f32) -> f32 {
    r * pal().round
}

thread_local!(static NOW: Cell<Palette> = const { Cell::new(PETROL) });

pub fn pal() -> Palette {
    NOW.get()
}

/// A faint layer over the background: white on dark, black on light.
pub fn veil(a: u8) -> Color32 {
    if pal().light {
        Color32::from_black_alpha((a as f32 * 0.8) as u8)
    } else {
        Color32::from_white_alpha(a)
    }
}

/// Makes a colour picked for the dark themes readable on the light one.
pub fn tone(c: Color32) -> Color32 {
    if pal().light {
        c.lerp_to_gamma(Color32::BLACK, 0.38)
    } else {
        c
    }
}

/// Strong colours, each picked for light and for dark ground.
pub fn accent_color(a: Accent, light: bool) -> Color32 {
    let (on_light, on_dark) = match a {
        Accent::Own => return pal().accent,
        Accent::Blue => (0x2B62E3, 0x4C9BFF),
        Accent::Purple => (0x7C3AED, 0xA97BFF),
        Accent::Teal => (0x0B8A86, 0x22D3C5),
        Accent::Green => (0x12894A, 0x4ADE80),
        Accent::Orange => (0xD9480F, 0xFF8A3D),
        Accent::Red => (0xDC2626, 0xFF6262),
        Accent::Pink => (0xDB2777, 0xFF6BB5),
        Accent::System => {
            let [r, g, b] = sys::accent().unwrap_or([0, 120, 212]);
            let own = Color32::from_rgb(r, g, b);
            // Only as far as it takes to stand out from the ground.
            return match own.intensity() {
                i if light && i > 0.5 => own.lerp_to_gamma(Color32::BLACK, 0.35),
                i if !light && i < 0.45 => own.lerp_to_gamma(Color32::WHITE, 0.35),
                _ => own,
            };
        }
    };
    c(if light { on_light } else { on_dark })
}

pub fn apply(ctx: &Context, p: &Prefs) {
    let mut n = palette(p.theme, ctx.system_theme() == Some(egui::Theme::Light));
    n.glow &= p.background == Background::Glow;
    n.round = match p.corners {
        Corners::Sharp => 0.25,
        Corners::Soft => 1.0,
        Corners::Round => 1.7,
    };
    NOW.set(n);
    if p.tint != Accent::Own {
        n.accent = accent_color(p.tint, n.light);
    }
    let light = n.light;
    // Whichever of the two stands out on the accent colour.
    n.ink = if n.accent.intensity() > 0.55 { c(0x14170F) } else { Color32::WHITE };
    NOW.set(n);
    ctx.set_theme(if light { egui::Theme::Light } else { egui::Theme::Dark });
    ctx.set_zoom_factor(match p.text_size {
        TextSize::Small => 0.9,
        TextSize::Normal => 1.0,
        TextSize::Large => 1.12,
        TextSize::Larger => 1.25,
    });
    ctx.all_styles_mut(|s| {
        s.visuals.selection.bg_fill = n.accent.gamma_multiply(0.35);
        s.visuals.override_text_color = Some(n.text);
        s.visuals.weak_text_color = Some(n.dim);
        s.interaction.selectable_labels = false;
        s.interaction.tooltip_delay = 0.35;
        s.visuals.window_fill = n.popup;
        s.visuals.window_stroke = Stroke::new(1.0, veil(16));
        s.visuals.menu_corner_radius = CornerRadius::same(round(11.0) as u8);
        s.visuals.window_corner_radius = CornerRadius::same(round(16.0) as u8);
        s.spacing.menu_margin = 7.into();
        s.spacing.scroll = style::ScrollStyle::floating();
    });
}
