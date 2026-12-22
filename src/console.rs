//! Two more looks for the same mixer: a rack-style console, and compact rows.
use crate::config::Part;
use crate::engine::*;
use crate::theme::{ink_on, th};
use crate::ui::*;
use eframe::egui::{self, pos2, vec2, Align2, Color32, Rect, Response, Sense, Shape, Stroke, Ui};
use std::sync::atomic::Ordering::Relaxed;

fn knob(ui: &mut Ui, name: &str, v: &AtomicF32, lo: f32, hi: f32, w: f32) -> Response {
    let (r, resp) = ui.allocate_exact_size(vec2(w, 56.0), Sense::click_and_drag());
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
    arc(ang(lo), ang(hi), th().well);
    let moved = x.abs() > 0.005 * (hi - lo);
    if moved {
        arc(ang(0.0), ang(x), th().accent);
    }
    let hot = resp.hovered() || resp.dragged();
    g.circle(c, 13.0, th().well, Stroke::new(1.5, if hot { th().cap } else { th().edge }));
    let dir = egui::Vec2::angled(ang(x));
    g.line_segment([c + dir * 5.0, c + dir * 12.0], Stroke::new(2.5, th().cap));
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
    g.text(pos2(c.x, r.bottom() - 8.0), Align2::CENTER_CENTER, t, plain(13.0), if hot { th().text } else { th().dim });
    resp.widget_info(|| egui::WidgetInfo::slider(true, x as f64, name));
    resp.on_hover_cursor(egui::CursorIcon::ResizeVertical)
}

/// Push button with a lamp along its left side.
fn key(ui: &mut Ui, size: egui::Vec2, text: &str, on: bool, color: Color32) -> Response {
    let (r, resp) = ui.allocate_exact_size(size, Sense::click());
    resp.widget_info(|| egui::WidgetInfo::selected(egui::Role::Button, true, on, text));
    let g = ui.painter().with_clip_rect(r);
    let edge = if resp.hovered() || resp.has_focus() { th().cap } else { th().edge };
    g.rect(r, crate::theme::ROUND, if on { th().pressed } else { th().well }, Stroke::new(1.0, edge), egui::StrokeKind::Inside);
    let lamp = Rect::from_min_max(r.min + vec2(4.0, 5.0), pos2(r.left() + 8.0, r.bottom() - 5.0));
    g.rect_filled(lamp, 1.0, if on { color } else { th().unlit });
    let ink = if on { th().text } else { th().dim };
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
        g.hline(x - w..=x + w, y_of(r, t), Stroke::new(1.0, if t == 0.0 { th().dim } else { th().edge }));
    }
    g.rect_filled(Rect::from_x_y_ranges(x - 2.5..=x + 2.5, r.top() + 6.0..=r.bottom() - 6.0), 1.0, th().well);
    let cap = Rect::from_center_size(pos2(x, y_of(r, db)), vec2(r.width().min(40.0), 26.0));
    let hot = resp.hovered() || resp.dragged();
    g.rect(cap, crate::theme::ROUND, th().cap, Stroke::new(1.0, if hot { th().accent } else { th().well }), egui::StrokeKind::Outside);
    let t = if db <= -59.9 {
        "off".into()
    } else if db.abs() < 0.05 {
        "0".into()
    } else {
        format!("{db:+.1}")
    };
    g.text(cap.center(), Align2::CENTER_CENTER, t, bold(13.0), ink_on(th().cap));
    resp.widget_info(|| egui::WidgetInfo::slider(true, db as f64, "Volume in dB"));
    resp.on_hover_cursor(egui::CursorIcon::ResizeVertical);
}

fn leds(ui: &mut Ui, size: egui::Vec2, m: &Meter, muted: bool) {
    let (r, _) = ui.allocate_exact_size(size, Sense::hover());
    leds_in(ui, r, m, muted);
}

/// The level bar with its slider on top, all one piece.
fn led_fader(ui: &mut Ui, size: egui::Vec2, gain: &AtomicF32, m: &Meter, muted: bool) {
    let (r, resp) = ui.allocate_exact_size(size, Sense::click_and_drag());
    leds_in(ui, r, m, muted);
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
    let hot = resp.hovered() || resp.dragged();
    let cap = Rect::from_center_size(pos2(r.center().x, y_of(r, db)), vec2(r.width() + 4.0, 22.0));
    let g = ui.painter();
    g.rect(cap, crate::theme::ROUND, th().cap, Stroke::new(1.5, if hot { th().accent } else { th().well }), egui::StrokeKind::Outside);
    let t = if db <= -59.9 {
        "off".into()
    } else if db.abs() < 0.05 {
        "0 dB".into()
    } else {
        format!("{db:+.1} dB")
    };
    g.text(cap.center(), Align2::CENTER_CENTER, t, bold(13.0), ink_on(th().cap));
    resp.widget_info(|| egui::WidgetInfo::slider(true, db as f64, "Volume in dB"));
    resp.on_hover_cursor(egui::CursorIcon::ResizeVertical);
}

fn leds_in(ui: &Ui, r: Rect, m: &Meter, muted: bool) {
    let g = ui.painter();
    g.rect_filled(r, crate::theme::ROUND, th().well);
    let n = ((r.height() - 28.0) / 6.0) as usize;
    let w = (r.width() - 6.0) / 2.0;
    for k in 0..n {
        let db = unheight(k as f32 / (n - 1) as f32);
        let y = y_of(r, db);
        let c = if db > -1.0 {
            th().hot
        } else if db > -9.0 {
            th().warm
        } else {
            th().flow
        };
        for ch in 0..2 {
            let on = m.show[ch] > db.max(-59.5) || (m.hold > -59.0 && (height(m.hold) * (n - 1) as f32) as usize == k);
            let x = r.left() + 2.0 + ch as f32 * (w + 2.0);
            let c = if !on {
                th().unlit
            } else if muted {
                th().edge
            } else {
                c
            };
            g.rect_filled(Rect::from_x_y_ranges(x..=x + w, y - 2.0..=y + 2.0), 0.0, c);
        }
    }
}

impl Window {
    /// Narrow channel: the slider sits right on the level bar.
    pub fn slim(&mut self, ui: &mut Ui, c: usize, devices: &Devices) {
        let sh = self.engine.shared.clone();
        ui.spacing_mut().item_spacing.y = 4.0;
        let (gain, mute, meter) = if c < STRIPS {
            // The name gets the full width here, with the icon on the line below.
            let apps = self.apps.clone();
            self.source_menu(ui, c, devices, &apps);
            let src = sh.in_slots[c].get();
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 4.0;
                let (r, _) = ui.allocate_exact_size(vec2(22.0, 22.0), Sense::hover());
                self.paint_source(ui, &src, r);
                ui.vertical(|ui| {
                    if !matches!(src, Source::File(_)) {
                        ui.add_space(2.0);
                        self.source_note(ui, c, self.tuned(c));
                    }
                });
            });
            if matches!(src, Source::File(_)) {
                self.source_note(ui, c, false);
            }
            (&sh.strips[c].gain_db, &sh.strips[c].mute, self.strip_meter[c])
        } else {
            let o = c - STRIPS;
            name_box(ui, &mut self.config.outs[o].name);
            self.output_menu(ui, o, devices);
            (&sh.outs[o].gain_db, &sh.outs[o].mute, self.out_meter[o])
        };
        let outs = if c < STRIPS { self.outputs() } else { vec![] };
        let two = outs.len() > 3;
        let rows = if two { outs.len().div_ceil(2) } else { outs.len() } as f32 + 1.0;
        let h = (ui.available_height() - rows * 28.0).max(80.0);
        led_fader(ui, vec2(ui.available_width(), h), gain, &meter, mute.load(Relaxed));
        let w = if two { (ui.available_width() - 4.0) / 2.0 } else { ui.available_width() };
        for row in outs.chunks(if two { 2 } else { 1 }) {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 4.0;
                for &o in row {
                    self.route(ui, c, o, vec2(w, 24.0), key);
                }
            });
        }
        self.eq_mute(ui, c, 24.0, toggle);
    }

    pub fn console_strip(&mut self, ui: &mut Ui, i: usize) {
        let sh = self.engine.shared.clone();
        let p = &sh.strips[i];
        self.source_head(ui, i);
        let (tuned, adv, outs) = (self.tuned(i), self.adv, self.outputs());
        self.source_note(ui, i, tuned);
        if adv {
            let w = ui.available_width() / 3.0;
            ui.spacing_mut().item_spacing.x = 0.0;
            ui.horizontal(|ui| {
                knob(ui, "Low", &p.low, -12.0, 12.0, w);
                knob(ui, "Mid", &p.mid, -12.0, 12.0, w);
                knob(ui, "High", &p.high, -12.0, 12.0, w);
            });
            ui.horizontal(|ui| {
                knob(ui, "Noise", &p.denoise, 0.0, 1.0, w).on_hover_text("Removes hiss, fans and keyboards from a voice. Adds 20 ms of delay");
                knob(ui, "Gate", &p.gate, 0.0, 1.0, w).on_hover_text("Goes silent while you aren't talking");
                knob(ui, "Even", &p.comp, 0.0, 1.0, w).on_hover_text("Compressor: quiet parts up, loud parts down");
            });
            ui.horizontal(|ui| {
                knob(ui, "Limit", &p.limit, 0.0, 1.0, w).on_hover_text("Sets a ceiling this source can't go over");
                knob(ui, "Reverb", &p.reverb, 0.0, 1.0, w);
                knob(ui, "Echo", &p.echo, 0.0, 1.0, w);
            });
            bar(ui, "Pan", &p.pan, -1.0, 1.0, 0.0, Unit::Pan);
        }
        ui.spacing_mut().item_spacing.x = 7.0;
        let h = ui.available_height();
        let side = (ui.available_width() - 42.0 - 22.0 - 14.0).max(40.0);
        ui.horizontal_top(|ui| {
            fader(ui, vec2(42.0, h), &p.gain_db);
            leds(ui, vec2(22.0, h), &self.strip_meter[i], p.mute.load(Relaxed));
            ui.vertical(|ui| {
                ui.spacing_mut().item_spacing.y = 4.0;
                let foot = if adv { 4.0 } else { 2.0 };
                let rows = outs.len() as f32 + foot;
                let b = vec2(side, ((h - rows * 4.0) / rows).clamp(20.0, 30.0));
                for o in outs {
                    self.route(ui, i, o, b, key);
                }
                ui.add_space((h - rows * (b.y + 4.0)).max(0.0));
                if adv {
                    flip(ui, b, "Mono", &p.mono, th().accent);
                    flip(ui, b, "Solo", &p.solo, th().accent);
                }
                if key(ui, b, "EQ", self.has_eq(i), th().accent).on_hover_text("Shape the sound").clicked() {
                    self.open_eq(i);
                }
                flip(ui, b, "Mute", &p.mute, th().hot);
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
        let adv = self.adv;
        let h = ui.available_height() - if adv { 71.0 } else { 36.0 };
        ui.horizontal_top(|ui| {
            let left = ui.available_width() - 46.0 - 34.0 - 10.0;
            ui.add_space((left / 2.0).max(0.0));
            fader(ui, vec2(46.0, h), &p.gain_db);
            leds(ui, vec2(34.0, h), &self.out_meter[o], p.mute.load(Relaxed));
        });
        if adv {
            self.output_extras(ui, o, 30.0, key);
        }
        self.eq_mute(ui, STRIPS + o, 30.0, key);
    }

    pub fn compact(&mut self, ui: &mut Ui, parts: &[Part]) {
        let sh = self.engine.shared.clone();
        let devices = sh.devices.lock().unwrap().clone();
        let outs = self.outputs();
        for (part, ins) in [(Part::Inputs, self.group(false)), (Part::Audio, self.group(true))] {
            if !parts.contains(&part) {
                continue;
            }
            if row_head(ui, part.name(), self.sources().len() < STRIPS) {
                self.add_source(part == Part::Audio);
            }
            for i in ins {
                let p = &sh.strips[i];
                ui.horizontal(|ui| {
                    ui.allocate_ui(vec2(160.0, 28.0), |ui| self.source_head(ui, i));
                    let rest = outs.len() as f32 * 62.0 + 58.0 + 46.0;
                    level_row(ui, ui.available_width() - rest, &p.gain_db, &self.strip_meter[i], p.mute.load(Relaxed));
                    for &o in &outs {
                        self.route(ui, i, o, vec2(56.0, 26.0), toggle);
                    }
                    if toggle(ui, vec2(40.0, 26.0), "EQ", self.has_eq(i), th().accent).clicked() {
                        self.open_eq(i);
                    }
                    if toggle(ui, vec2(52.0, 26.0), "Mute", p.mute.load(Relaxed), th().hot).clicked() {
                        p.mute.fetch_xor(true, Relaxed);
                    }
                });
            }
        }
        if !parts.contains(&Part::Outputs) {
            return;
        }
        if row_head(ui, "Outputs", self.outputs().len() < OUTS) {
            self.add_output();
        }
        for o in outs {
            let p = &sh.outs[o];
            ui.horizontal(|ui| {
                ui.allocate_ui(vec2(74.0, 26.0), |ui| name_box(ui, &mut self.config.outs[o].name));
                ui.allocate_ui(vec2(170.0, 28.0), |ui| self.output_menu(ui, o, &devices));
                level_row(ui, ui.available_width() - 58.0 - 46.0, &p.gain_db, &self.out_meter[o], p.mute.load(Relaxed));
                if toggle(ui, vec2(40.0, 26.0), "EQ", self.has_eq(STRIPS + o), th().accent).clicked() {
                    self.open_eq(STRIPS + o);
                }
                if toggle(ui, vec2(52.0, 26.0), "Mute", p.mute.load(Relaxed), th().hot).clicked() {
                    p.mute.fetch_xor(true, Relaxed);
                }
            });
        }
    }
}

/// Name of a group of rows, with a button to add one. True when it's pressed.
fn row_head(ui: &mut Ui, name: &str, more: bool) -> bool {
    let mut add = false;
    ui.horizontal(|ui| {
        let (r, _) = ui.allocate_exact_size(vec2(ui.available_width() - 40.0, 24.0), Sense::hover());
        crate::panes::group_head(ui, r, name);
        add = more && toggle(ui, vec2(32.0, 22.0), "+", false, th().accent).on_hover_text(format!("Add to {}", name.to_lowercase())).clicked();
    });
    add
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
    g.rect_filled(r, crate::theme::ROUND, th().well);
    let x = |db: f32| r.left() + height(db) * r.width();
    let lv = m.show[0].max(m.show[1]);
    if lv > -59.5 {
        let c = if muted {
            th().edge
        } else if lv > -1.0 {
            th().hot
        } else if lv > -9.0 {
            th().warm
        } else {
            th().flow.gamma_multiply(0.6)
        };
        g.rect_filled(r.with_max_x(x(lv)), crate::theme::ROUND, c);
    }
    let hx = x(db).clamp(r.left() + 2.0, r.right() - 2.0);
    g.rect_filled(Rect::from_center_size(pos2(hx, r.center().y), vec2(4.0, r.height())), 0.0, th().text);
    let t = if db <= -59.9 {
        "silent".into()
    } else if db.abs() < 0.05 {
        "0 dB".into()
    } else {
        format!("{db:+.1} dB")
    };
    g.text(r.left_center() + vec2(7.0, 0.0), Align2::LEFT_CENTER, t, plain(13.0), th().text);
    resp.widget_info(|| egui::WidgetInfo::slider(true, db as f64, "Volume in dB"));
    resp.on_hover_cursor(egui::CursorIcon::ResizeHorizontal);
}
