//! Pictures that say what a source is: a program's own icon, or a small drawing.
use crate::engine::*;
use crate::theme::{ink_on, th, ROUND};
use crate::ui::*;
use eframe::egui::{self, pos2, vec2, Align2, Color32, Rect, Sense, Shape, Stroke, Ui};

#[derive(Clone, Copy, PartialEq)]
pub enum Glyph {
    Mic,
    Speaker,
    File,
    Net,
    Empty,
}

pub fn glyph(s: &Source) -> Glyph {
    match s {
        Source::DefaultMic | Source::Mic { .. } => Glyph::Mic,
        Source::AllPc | Source::Playing { .. } | Source::App(_) => Glyph::Speaker,
        Source::File(_) => Glyph::File,
        Source::Net { .. } => Glyph::Net,
        Source::None => Glyph::Empty,
    }
}

pub fn draw(g: &egui::Painter, r: Rect, kind: Glyph, ink: Color32) {
    let (c, u) = (r.center(), r.width() / 24.0);
    let s = Stroke::new(1.8 * u, ink);
    let p = |x: f32, y: f32| c + vec2(x, y) * u;
    let arc = |c: egui::Pos2, rad: f32, a: f32, b: f32| {
        let pts = (0..=14).map(|i| c + egui::Vec2::angled((a + (b - a) * i as f32 / 14.0).to_radians()) * rad * u).collect();
        g.add(Shape::line(pts, s));
    };
    match kind {
        Glyph::Mic => {
            g.rect_filled(Rect::from_center_size(p(0.0, -3.0), vec2(7.0, 12.0) * u), 3.5 * u, ink);
            arc(p(0.0, -1.5), 6.5, 0.0, 180.0);
            g.line_segment([p(0.0, 5.0), p(0.0, 9.0)], s);
            g.line_segment([p(-4.0, 9.0), p(4.0, 9.0)], s);
        }
        Glyph::Speaker => {
            g.rect_filled(Rect::from_min_max(p(-9.0, -3.0), p(-5.0, 3.0)), 1.0, ink);
            g.add(Shape::convex_polygon(vec![p(-6.0, -3.0), p(0.0, -8.0), p(0.0, 8.0), p(-6.0, 3.0)], ink, Stroke::NONE));
            arc(p(0.0, 0.0), 5.0, -45.0, 45.0);
            arc(p(0.0, 0.0), 9.0, -45.0, 45.0);
        }
        Glyph::File => {
            g.circle_filled(p(-3.5, 6.0), 3.4 * u, ink);
            g.line_segment([p(-0.6, 6.0), p(-0.6, -8.0)], s);
            g.line_segment([p(-0.6, -8.0), p(6.0, -5.0)], Stroke::new(2.8 * u, ink));
        }
        Glyph::Net => {
            for k in 1..4 {
                arc(p(0.0, 7.0), k as f32 * 4.6, -135.0, -45.0);
            }
            g.circle_filled(p(0.0, 7.0), 1.9 * u, ink);
        }
        Glyph::Empty => {
            g.line_segment([p(-5.0, 0.0), p(5.0, 0.0)], s);
            g.line_segment([p(0.0, -5.0), p(0.0, 5.0)], s);
        }
    }
}

impl Window {
    /// The program's own icon, or its first letter when it has none.
    pub fn paint_icon(&mut self, ui: &Ui, exe: &str, r: Rect) {
        let key = exe.to_lowercase();
        if !self.icons.contains_key(&key) {
            let found = self.engine.shared.icons.lock().unwrap().get(&key).cloned();
            if let Some(Some(a)) = found {
                let img = egui::ColorImage::from_rgba_unmultiplied(a.size, &a.rgba);
                let o = egui::TextureOptions { mipmap_mode: Some(egui::TextureFilter::Linear), ..egui::TextureOptions::LINEAR };
                self.icons.insert(key.clone(), ui.ctx().load_texture(format!("icon {key}"), img, o));
            }
        }
        if let Some(t) = self.icons.get(&key) {
            egui::Image::new(t).paint_at(ui, r);
            return;
        }
        let hue = key.bytes().fold(7u32, |h, b| h.wrapping_mul(31).wrapping_add(b as u32)) as usize;
        let c = crate::theme::ACCENTS[hue % crate::theme::ACCENTS.len()];
        let c = Color32::from_rgb(c[0], c[1], c[2]);
        ui.painter().rect_filled(r, r.width() * 0.22, c);
        let letter = nice(exe).chars().next().unwrap_or('?').to_uppercase().to_string();
        ui.painter().text(r.center(), Align2::CENTER_CENTER, letter, bold(r.width() * 0.62), ink_on(c));
    }

    pub fn app_icon(&mut self, ui: &mut Ui, exe: &str, size: f32) {
        let (r, resp) = ui.allocate_exact_size(vec2(size, size), Sense::hover());
        self.paint_icon(ui, exe, r);
        resp.on_hover_text(nice(exe));
    }

    pub fn paint_source(&mut self, ui: &Ui, s: &Source, r: Rect) {
        if let Source::App(exe) = s {
            return self.paint_icon(ui, exe, r);
        }
        ui.painter().rect_filled(r, ROUND, th().well);
        draw(ui.painter(), r.shrink(r.width() * 0.12), glyph(s), th().dim);
    }

    /// Icons of the programs making sound right now, for the PC sound source.
    pub fn busy_icons(&mut self, ui: &mut Ui, size: f32) {
        let live: Vec<String> = self.apps.iter().filter(|a| self.app_peak.get(&a.exe).copied().unwrap_or(0.0) > 0.002 && !a.mute).map(|a| a.exe.clone()).collect();
        let room = ((ui.available_width() + 4.0) / (size + 4.0)) as usize;
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 4.0;
            let (_, _) = ui.allocate_exact_size(vec2(0.0, size), Sense::hover());
            for exe in live.iter().take(if live.len() > room { room.saturating_sub(1) } else { room }) {
                self.app_icon(ui, exe, size);
            }
            if live.len() > room && room > 0 {
                let (r, resp) = ui.allocate_exact_size(vec2(size, size), Sense::hover());
                ui.painter().text(pos2(r.center().x, r.center().y), Align2::CENTER_CENTER, format!("+{}", live.len() + 1 - room), bold(11.0), th().dim);
                resp.on_hover_text(live.iter().map(|e| nice(e)).collect::<Vec<_>>().join(", "));
            }
        });
    }
}
