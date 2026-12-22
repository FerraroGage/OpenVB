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
    Slate,
    Graphite,
    Harbor,
    Walnut,
    Coal,
    Daylight,
    Mist,
    Sage,
    Paper,
}

/// Which side to use, or whatever Windows is set to.
#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Default, Debug)]
pub enum Mode {
    #[default]
    System,
    Light,
    Dark,
}

const fn hex(v: u32) -> Color32 {
    Color32::from_rgb((v >> 16) as u8, (v >> 8) as u8, v as u8)
}

impl Theme {
    pub const DARK: [Theme; 5] = [Theme::Slate, Theme::Graphite, Theme::Harbor, Theme::Walnut, Theme::Coal];
    pub const LIGHT: [Theme; 4] = [Theme::Daylight, Theme::Mist, Theme::Sage, Theme::Paper];

    pub fn is_light(self) -> bool {
        Self::LIGHT.contains(&self)
    }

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
        // bg, panel, well, edge, text, dim, flow, warm, hot, cap, unlit, pressed
        match self {
            Theme::Slate => c([0x1a1f26, 0x242b34, 0x141920, 0x3a4552, 0xeef2f6, 0xa4b0bd, 0x4cc38a, 0xf5b84b, 0xf06a5d, 0xe3e9ef, 0x222932, 0x33404e]),
            Theme::Graphite => c([0x1e1e20, 0x2a2a2d, 0x161617, 0x434348, 0xf2f2f3, 0xaeaeb4, 0x5cc27e, 0xf2b84d, 0xee6858, 0xe6e6e8, 0x27272a, 0x3e3e44]),
            Theme::Harbor => c([0x17201f, 0x243130, 0x0e1514, 0x3e4f4c, 0xe4ece8, 0x9fb1ab, 0x6bb58c, 0xe8b04f, 0xe06552, 0xcfdcd6, 0x1d2827, 0x3a4c49]),
            Theme::Walnut => c([0x1d1b19, 0x2d2a26, 0x131210, 0x4a453e, 0xeee8dc, 0xb0a799, 0x86b45e, 0xf0ac45, 0xe25a48, 0xddd3c0, 0x2b2722, 0x4d4740]),
            Theme::Coal => c([0x0b0b0b, 0x181818, 0x000000, 0x3b3b3b, 0xf4f4f4, 0xa8a8a8, 0x7fc46a, 0xf2b63c, 0xec5b4b, 0xe6e6e6, 0x1e1e1e, 0x363636]),
            Theme::Daylight => c([0xeef1f5, 0xffffff, 0xe6eaf0, 0xc6ced8, 0x1c2430, 0x596575, 0x2f9e63, 0xd9890b, 0xd1432f, 0x3b4757, 0xd3dae3, 0xdce6f2]),
            Theme::Mist => c([0xe3e6ea, 0xf3f5f7, 0xd6dbe1, 0xb3bcc7, 0x20272f, 0x56616d, 0x378f66, 0xc7800f, 0xc4442f, 0x46525f, 0xc4ccd5, 0xd3dde7]),
            Theme::Sage => c([0xe5ebe3, 0xf6f9f4, 0xd8e1d5, 0xb0bfac, 0x1f2a20, 0x536353, 0x3b8f4b, 0xbf7f12, 0xbf4632, 0x43543f, 0xc5d1c1, 0xd6e4d1]),
            Theme::Paper => c([0xeae5da, 0xf8f5ee, 0xdcd6c8, 0xb8af9d, 0x25211b, 0x5f584c, 0x5a9440, 0xb87413, 0xc4402f, 0x4a4338, 0xcbc4b4, 0xe9dfc9]),
        }
    }
}

pub const BLUE: [u8; 3] = [0x2b, 0x78, 0xd0];
pub const ACCENTS: [[u8; 3]; 7] = [BLUE, [0x1f, 0xa8, 0x97], [0x4f, 0xa8, 0x55], [0xe0, 0x9a, 0x2b], [0xe3, 0x70, 0x4a], [0xd6, 0x5c, 0x86], [0x8d, 0x78, 0xd8]];

/// Corner sizes, so everything rounds the same way.
pub const ROUND: f32 = 6.0;
pub const PANEL: f32 = 10.0;

thread_local!(static NOW: Cell<Colors> = Cell::new(Theme::Slate.colors(BLUE)));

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
        v.dark_mode = !theme.is_light();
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
