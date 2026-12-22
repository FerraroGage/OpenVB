//! Color themes and saved looks.
use eframe::egui::{self, Color32};
use serde::{Deserialize, Serialize};
use std::cell::Cell;

#[derive(Clone, Copy)]
pub struct Colors {
    pub bg: Color32,
    pub panel: Color32,
    pub well: Color32,
    pub edge: Color32,
    pub text: Color32,
    pub dim: Color32,
    pub flow: Color32,
    pub warm: Color32,
    pub hot: Color32,
    pub cap: Color32,
    pub unlit: Color32,
    pub pressed: Color32,
    pub accent: Color32,
}

#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Default, Debug)]
pub enum Theme {
    #[default]
    Walnut,
    Harbor,
    Coal,
    Paper,
}

const fn hex(v: u32) -> Color32 {
    Color32::from_rgb((v >> 16) as u8, (v >> 8) as u8, v as u8)
}

impl Theme {
    pub const ALL: [Theme; 4] = [Theme::Walnut, Theme::Harbor, Theme::Coal, Theme::Paper];

    pub fn colors(self, accent: [u8; 3]) -> Colors {
        let c = |v: [u32; 12]| Colors {
            bg: hex(v[0]),
            panel: hex(v[1]),
            well: hex(v[2]),
            edge: hex(v[3]),
            text: hex(v[4]),
            dim: hex(v[5]),
            flow: hex(v[6]),
            warm: hex(v[7]),
            hot: hex(v[8]),
            cap: hex(v[9]),
            unlit: hex(v[10]),
            pressed: hex(v[11]),
            accent: Color32::from_rgb(accent[0], accent[1], accent[2]),
        };
        match self {
            Theme::Walnut => c([0x1d1b19, 0x2d2a26, 0x131210, 0x4a453e, 0xeee8dc, 0xb0a799, 0x86b45e, 0xf0ac45, 0xe25a48, 0xddd3c0, 0x2b2722, 0x4d4740]),
            Theme::Harbor => c([0x17201f, 0x243130, 0x0e1514, 0x3e4f4c, 0xe4ece8, 0x9fb1ab, 0x6bb58c, 0xe8b04f, 0xe06552, 0xcfdcd6, 0x1d2827, 0x3a4c49]),
            Theme::Coal => c([0x0b0b0b, 0x181818, 0x000000, 0x3b3b3b, 0xf4f4f4, 0xa8a8a8, 0x7fc46a, 0xf2b63c, 0xec5b4b, 0xe6e6e6, 0x1e1e1e, 0x363636]),
            Theme::Paper => c([0xe4e0d6, 0xf4f1e9, 0xd2cdc0, 0xa79f8e, 0x25211b, 0x5f584c, 0x5a9440, 0xc9821a, 0xc4402f, 0x3a342b, 0xc0baab, 0xe6ddc8]),
        }
    }
}

pub const AMBER: [u8; 3] = [0xf0, 0xac, 0x45];
pub const ACCENTS: [[u8; 3]; 6] = [AMBER, [0xe8, 0x7b, 0x52], [0xd9, 0x6c, 0x8a], [0x5f, 0xa8, 0xd8], [0x4f, 0xb8, 0xa4], [0x9b, 0xbf, 0x4e]];

thread_local!(static NOW: Cell<Colors> = Cell::new(Theme::Walnut.colors(AMBER)));

/// The colors in use. Only the window's own thread draws, so this needs no lock.
pub fn th() -> Colors {
    NOW.with(|c| c.get())
}

/// Readable text for the top of a filled button.
pub fn ink_on(c: Color32) -> Color32 {
    let l = 0.3 * c.r() as f32 + 0.59 * c.g() as f32 + 0.11 * c.b() as f32;
    if l > 115.0 {
        hex(0x131210)
    } else {
        hex(0xf6f2ea)
    }
}

pub fn apply(ctx: &egui::Context, theme: Theme, accent: [u8; 3]) {
    let t = theme.colors(accent);
    NOW.with(|c| c.set(t));
    ctx.all_styles_mut(|s| {
        let v = &mut s.visuals;
        v.panel_fill = t.bg;
        v.window_fill = t.panel;
        v.window_stroke = egui::Stroke::new(1.0, t.edge);
        v.extreme_bg_color = t.well;
        v.override_text_color = Some(t.text);
        v.selection.bg_fill = t.accent.gamma_multiply(0.45);
        v.selection.stroke.color = t.text;
        v.hyperlink_color = t.accent;
        for w in [&mut v.widgets.inactive, &mut v.widgets.hovered, &mut v.widgets.active, &mut v.widgets.open, &mut v.widgets.noninteractive] {
            w.bg_stroke = egui::Stroke::new(1.0, t.edge);
            w.fg_stroke = egui::Stroke::new(1.0, t.text);
            w.bg_fill = t.well;
            w.weak_bg_fill = t.well;
        }
        v.widgets.hovered.bg_stroke = egui::Stroke::new(1.0, t.dim);
    });
}
