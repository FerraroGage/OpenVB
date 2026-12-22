//! Two more looks for the same mixer: a rack-style console, and compact rows.
use crate::engine::*;
use crate::ui::*;
use eframe::egui::{self, pos2, vec2, Align2, Color32, Rect, Response, Sense, Shape, Stroke, Ui};
use std::sync::atomic::Ordering::Relaxed;

const CAP: Color32 = Color32::from_rgb(0xdd, 0xd3, 0xc0);
const UNLIT: Color32 = Color32::from_rgb(0x2b, 0x27, 0x22);
const LIT: Color32 = Color32::from_rgb(0x86, 0xb4, 0x5e);

fn knob(ui: &mut Ui, name: &str, v: &AtomicF32, lo: f32, hi: f32, w: f32) -> Response {
    let (r, resp) = ui.allocate_exact_size(vec2(w, 62.0), Sense::click_and_drag());
    let mut x = v.get();
    if resp.dragged() {
        let d = resp.drag_delta();
        let fine = if ui.input(|i| i.modifiers.shift) { 0.2 } else { 1.0 };
        x += (d.x - d.y) / 130.0 * (hi - lo) * fine;
    }
    if resp.hovered() {
        x += ui.input(|i| i.smooth_scroll_delta.y) / 800.0 * (hi - lo);
    }
    if resp.double_clicked() {
        x = 0.0;
    }
    x = x.clamp(lo, hi);
    v.set(x);

    let g = ui.painter();
    let c = pos2(r.center().x, r.top() + 20.0);
    let ang = |v: f32| (-225.0 + 270.0 * (v - lo) / (hi - lo)).to_radians();
    let arc = |a: f32, b: f32, col: Color32| {
        let pts = (0..=24).map(|i| c + egui::Vec2::angled(a + (b - a) * i as f32 / 24.0) * 18.0).collect();
        g.add(Shape::line(pts, Stroke::new(3.0, col)));
    };
    arc(ang(lo), ang(hi), WELL);
    let moved = x.abs() > 0.005 * (hi - lo);
    if moved {
        arc(ang(0.0), ang(x), WARM);
    }
    let hot = resp.hovered() || resp.dragged();
    g.circle(c, 13.0, WELL, Stroke::new(1.5, if hot { CAP } else { EDGE }));
    let dir = egui::Vec2::angled(ang(x));
    g.line_segment([c + dir * 5.0, c + dir * 12.0], Stroke::new(2.5, CAP));
    // While you turn it, the label shows the value.
    let t = if hot && moved {
        if hi > 1.0 {
            format!("{x:+.1}")
        } else {
            format!("{:.0}", x * 100.0)
        }
    } else {
        name.to_string()
    };
    g.text(pos2(c.x, r.bottom() - 9.0), Align2::CENTER_CENTER, t, plain(13.0), if hot { TEXT } else { DIM });
    resp.widget_info(|| egui::WidgetInfo::slider(true, x as f64, name));
    resp.on_hover_cursor(egui::CursorIcon::ResizeVertical)
}

/// Push button with a lamp along its left side.
fn key(ui: &mut Ui, size: egui::Vec2, text: &str, on: bool, color: Color32) -> Response {
    let (r, resp) = ui.allocate_exact_size(size, Sense::click());
    resp.widget_info(|| egui::WidgetInfo::selected(egui::Role::Button, true, on, text));
    let g = ui.painter().with_clip_rect(r);
    let edge = if resp.hovered() || resp.has_focus() { CAP } else { EDGE };
    g.rect(r, 2.0, if on { Color32::from_rgb(0x4d, 0x47, 0x40) } else { WELL }, Stroke::new(1.0, edge), egui::StrokeKind::Inside);
    let lamp = Rect::from_min_max(r.min + vec2(4.0, 5.0), pos2(r.left() + 8.0, r.bottom() - 5.0));
    g.rect_filled(lamp, 1.0, if on { color } else { UNLIT });
    let ink = if on { TEXT } else { DIM };
    let mut l = g.layout_no_wrap(text.to_owned(), bold(13.0), ink);
    if l.size().x > r.width() - 14.0 {
        l = g.layout_no_wrap(text.to_owned(), bold(11.0), ink);
    }
    let x = lamp.right() + ((r.right() - lamp.right() - l.size().x) / 2.0).max(2.0);
    g.galley(pos2(x, r.center().y - l.size().y / 2.0), l, ink);
    resp.on_hover_cursor(egui::CursorIcon::PointingHand)
}

fn flip(ui: &mut Ui, size: egui::Vec2, text: &str, v: &std::sync::atomic::AtomicBool, c: Color32) {
    if key(ui, size, text, v.load(Relaxed), c).clicked() {
        v.fetch_xor(true, Relaxed);
    }
}

fn y_of(r: Rect, db: f32) -> f32 {
    r.bottom() - 14.0 - height(db) * (r.height() - 28.0)
}

fn fader(ui: &mut Ui, size: egui::Vec2, gain: &AtomicF32) {
    let (r, resp) = ui.allocate_exact_size(size, Sense::click_and_drag());
    let mut db = gain.get();
    if resp.dragged() {
        let fine = if ui.input(|i| i.modifiers.shift) { 0.2 } else { 1.0 };
        db = unheight(height(db) - resp.drag_delta().y / (r.height() - 28.0) * fine);
    }
    if resp.hovered() {
        db += ui.input(|i| i.smooth_scroll_delta.y) / 40.0;
    }
    if resp.double_clicked() {
        db = 0.0;
    }
    db = db.clamp(-60.0, 12.0);
    gain.set(db);
    let g = ui.painter();
    let x = r.center().x;
    for t in [12.0, 6.0, 0.0, -6.0, -12.0, -24.0, -40.0, -60.0] {
        let w = if t == 0.0 { 15.0 } else { 10.0 };
        g.hline(x - w..=x + w, y_of(r, t), Stroke::new(1.0, if t == 0.0 { DIM } else { EDGE }));
    }
    g.rect_filled(Rect::from_x_y_ranges(x - 2.5..=x + 2.5, r.top() + 6.0..=r.bottom() - 6.0), 1.0, WELL);
    let cap = Rect::from_center_size(pos2(x, y_of(r, db)), vec2(r.width().min(40.0), 26.0));
    let hot = resp.hovered() || resp.dragged();
    g.rect(cap, 2.0, if hot { TEXT } else { CAP }, Stroke::new(1.0, WELL), egui::StrokeKind::Outside);
    let t = if db <= -59.9 {
        "off".into()
    } else if db.abs() < 0.05 {
        "0".into()
    } else {
        format!("{db:+.1}")
    };
    g.text(cap.center(), Align2::CENTER_CENTER, t, bold(13.0), WELL);
    resp.widget_info(|| egui::WidgetInfo::slider(true, db as f64, "Volume in dB"));
    resp.on_hover_cursor(egui::CursorIcon::ResizeVertical);
}

fn leds(ui: &mut Ui, size: egui::Vec2, m: &Meter, muted: bool) {
    let (r, _) = ui.allocate_exact_size(size, Sense::hover());
    let g = ui.painter();
    g.rect_filled(r, 1.0, WELL);
    let n = ((r.height() - 28.0) / 6.0) as usize;
    let w = (r.width() - 6.0) / 2.0;
    for k in 0..n {
        let db = unheight(k as f32 / (n - 1) as f32);
        let y = y_of(r, db);
        let c = if db > -1.0 {
            HOT
        } else if db > -9.0 {
            WARM
        } else {
            LIT
        };
        for ch in 0..2 {
            let on = m.show[ch] > db.max(-59.5) || (m.hold > -59.0 && (height(m.hold) * (n - 1) as f32) as usize == k);
            let x = r.left() + 2.0 + ch as f32 * (w + 2.0);
            let c = if !on {
                UNLIT
            } else if muted {
                EDGE
            } else {
                c
            };
            g.rect_filled(Rect::from_x_y_ranges(x..=x + w, y - 2.0..=y + 2.0), 0.0, c);
        }
    }
}

impl Window {
    pub fn console_strip(&mut self, ui: &mut Ui, i: usize, devices: &Devices, apps: &[App]) {
        let sh = self.engine.shared.clone();
        let p = &sh.strips[i];
        self.source_menu(ui, i, devices, apps);
        let (tuned, adv, outs) = (self.tuned(i), self.config.advanced, self.outputs());
        self.note(ui, &sh.in_slots[i].status(), tuned);
        if adv {
            let w = ui.available_width() / 3.0;
            ui.spacing_mut().item_spacing.x = 0.0;
            ui.horizontal(|ui| {
                knob(ui, "Low", &p.low, -12.0, 12.0, w);
                knob(ui, "Mid", &p.mid, -12.0, 12.0, w);
                knob(ui, "High", &p.high, -12.0, 12.0, w);
            });
            ui.horizontal(|ui| {
                knob(ui, "Gate", &p.gate, 0.0, 1.0, w).on_hover_text("Cuts background noise while you aren't talking");
                knob(ui, "Even", &p.comp, 0.0, 1.0, w).on_hover_text("Compressor: quiet parts up, loud parts down");
                knob(ui, "Pan", &p.pan, -1.0, 1.0, w);
            });
        }
        ui.spacing_mut().item_spacing.x = 7.0;
        let h = ui.available_height();
        let side = (ui.available_width() - 42.0 - 22.0 - 14.0).max(40.0);
        ui.horizontal_top(|ui| {
            fader(ui, vec2(42.0, h), &p.gain_db);
            leds(ui, vec2(22.0, h), &self.strip_meter[i], p.mute.load(Relaxed));
            ui.vertical(|ui| {
                ui.spacing_mut().item_spacing.y = 4.0;
                let foot = if adv { 3.0 } else { 1.0 };
                let rows = outs.len() as f32 + foot;
                let b = vec2(side, ((h - rows * 4.0) / rows).clamp(20.0, 30.0));
                for o in outs {
                    self.route(ui, i, o, b, key);
                }
                ui.add_space((h - rows * (b.y + 4.0)).max(0.0));
                if adv {
                    flip(ui, b, "Mono", &p.mono, WARM);
                    flip(ui, b, "Solo", &p.solo, WARM);
                }
                flip(ui, b, "Mute", &p.mute, HOT);
            });
        });
    }

    pub fn console_output(&mut self, ui: &mut Ui, o: usize, devices: &Devices) {
        let sh = self.engine.shared.clone();
        let p = &sh.outs[o];
        name_box(ui, &mut self.config.outs[o].name);
        self.output_menu(ui, o, devices);
        self.note(ui, &sh.out_slots[o].status(), false);
        ui.add_space(4.0);
        let h = ui.available_height() - 36.0;
        ui.horizontal_top(|ui| {
            let left = ui.available_width() - 46.0 - 34.0 - 10.0;
            ui.add_space((left / 2.0).max(0.0));
            fader(ui, vec2(46.0, h), &p.gain_db);
            leds(ui, vec2(34.0, h), &self.out_meter[o], p.mute.load(Relaxed));
        });
        flip(ui, vec2(ui.available_width(), 30.0), "Mute", &p.mute, HOT);
    }

    pub fn compact(&mut self, ui: &mut Ui, devices: &Devices, apps: &[App]) {
        let sh = self.engine.shared.clone();
        let (ins, outs) = (self.sources(), self.outputs());
        for i in ins {
            let p = &sh.strips[i];
            ui.horizontal(|ui| {
                ui.allocate_ui(vec2(150.0, 28.0), |ui| self.source_menu(ui, i, devices, apps));
                let rest = outs.len() as f32 * 62.0 + 58.0;
                level_row(ui, ui.available_width() - rest, &p.gain_db, &self.strip_meter[i], p.mute.load(Relaxed));
                for &o in &outs {
                    self.route(ui, i, o, vec2(56.0, 26.0), toggle);
                }
                if toggle(ui, vec2(52.0, 26.0), "Mute", p.mute.load(Relaxed), HOT).clicked() {
                    p.mute.fetch_xor(true, Relaxed);
                }
            });
        }
        ui.add_space(12.0);
        for o in outs {
            let p = &sh.outs[o];
            ui.horizontal(|ui| {
                ui.allocate_ui(vec2(74.0, 26.0), |ui| name_box(ui, &mut self.config.outs[o].name));
                ui.allocate_ui(vec2(170.0, 28.0), |ui| self.output_menu(ui, o, devices));
                level_row(ui, ui.available_width() - 58.0, &p.gain_db, &self.out_meter[o], p.mute.load(Relaxed));
                if toggle(ui, vec2(52.0, 26.0), "Mute", p.mute.load(Relaxed), HOT).clicked() {
                    p.mute.fetch_xor(true, Relaxed);
                }
            });
        }
        ui.add_space(8.0);
        ui.horizontal(|ui| {
            if self.sources().len() < STRIPS && toggle(ui, vec2(92.0, 26.0), "Add source", false, TEXT).clicked() {
                self.add_source();
            }
            if self.outputs().len() < OUTS && toggle(ui, vec2(92.0, 26.0), "Add output", false, TEXT).clicked() {
                self.add_output();
            }
        });
    }
}

/// Sideways fader with the level drawn inside it.
fn level_row(ui: &mut Ui, w: f32, gain: &AtomicF32, m: &Meter, muted: bool) {
    let (r, resp) = ui.allocate_exact_size(vec2(w, 26.0), Sense::click_and_drag());
    let mut db = gain.get();
    if resp.dragged() {
        db = unheight(height(db) + resp.drag_delta().x / r.width());
    }
    if resp.hovered() {
        db += ui.input(|i| i.smooth_scroll_delta.y) / 40.0;
    }
    if resp.double_clicked() {
        db = 0.0;
    }
    db = db.clamp(-60.0, 12.0);
    gain.set(db);
    let g = ui.painter();
    g.rect_filled(r, 2.0, WELL);
    let x = |db: f32| r.left() + height(db) * r.width();
    let lv = m.show[0].max(m.show[1]);
    if lv > -59.5 {
        let c = if muted {
            EDGE
        } else if lv > -1.0 {
            HOT
        } else if lv > -9.0 {
            WARM
        } else {
            Color32::from_rgb(0x59, 0x76, 0x40)
        };
        g.rect_filled(r.with_max_x(x(lv)), 2.0, c);
    }
    let hx = x(db).clamp(r.left() + 2.0, r.right() - 2.0);
    g.rect_filled(Rect::from_center_size(pos2(hx, r.center().y), vec2(4.0, r.height())), 0.0, TEXT);
    let t = if db <= -59.9 {
        "silent".into()
    } else if db.abs() < 0.05 {
        "0 dB".into()
    } else {
        format!("{db:+.1} dB")
    };
    g.text(r.left_center() + vec2(7.0, 0.0), Align2::LEFT_CENTER, t, plain(13.0), TEXT);
    resp.widget_info(|| egui::WidgetInfo::slider(true, db as f64, "Volume in dB"));
    resp.on_hover_cursor(egui::CursorIcon::ResizeHorizontal);
}
