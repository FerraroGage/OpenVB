//! The wiring page: every source and output as a box, with separate left and right plugs.
use crate::engine::*;
use crate::theme::th;
use crate::ui::*;
use eframe::egui::{self, epaint::CubicBezierShape, pos2, vec2, Align2, Color32, Pos2, Rect, Sense, Stroke, Ui};
use std::sync::atomic::Ordering::Relaxed;

const BOX: egui::Vec2 = vec2(150.0, 48.0);

#[derive(Default)]
pub struct State {
    /// The plug a new wire is being pulled from: is it an output, which box, which side.
    from: Option<(bool, usize, usize)>,
}

fn plug(r: Rect, output: bool, side: usize) -> Pos2 {
    pos2(if output { r.left() } else { r.right() }, r.top() + 14.0 + side as f32 * 20.0)
}

fn wire(a: Pos2, b: Pos2, c: Color32, w: f32) -> CubicBezierShape {
    let pull = ((b.x - a.x).abs() * 0.5).clamp(30.0, 160.0);
    CubicBezierShape::from_points_stroke([a, a + vec2(pull, 0.0), b - vec2(pull, 0.0), b], false, Color32::TRANSPARENT, Stroke::new(w, c))
}

impl Window {
    pub fn wiring_page(&mut self, ui: &mut Ui, area: Rect, title: bool) {
        let sh = self.engine.shared.clone();
        let t = th();
        let g = ui.painter().with_clip_rect(area);
        if title {
            g.text(area.min, Align2::LEFT_TOP, "Wire map", bold(17.0), t.text);
        }
        g.text(
            area.min + vec2(0.0, if title { 24.0 } else { 4.0 }),
            Align2::LEFT_TOP,
            "Drag from plug to plug to connect. Click a wire to cut it. Scroll on a wire to change its level.",
            plain(14.0),
            t.dim,
        );
        let mut top = ui.new_child(
            egui::UiBuilder::new().id_salt("tidy").max_rect(Rect::from_min_max(pos2(area.right() - 170.0, area.top()), pos2(area.right(), area.top() + 26.0))),
        );
        top.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if ui.button("Line up boxes").clicked() {
                self.config.map.clear();
            }
        });

        let field = Rect::from_min_max(area.min + vec2(0.0, if title { 52.0 } else { 38.0 }), area.max);
        let (ins, outs) = (self.sources(), self.outputs());
        // Boxes nobody has moved line up on their own side.
        if self.config.map.len() != STRIPS + OUTS {
            self.config.map = vec![[-1.0, 0.0]; STRIPS + OUTS];
        }
        let step = (field.height() / ins.len().max(outs.len()).max(1) as f32).min(BOX.y + 14.0);
        let place = |map: &[[f32; 2]], k: usize, row: usize| {
            let home = vec2(if k < STRIPS { 6.0 } else { field.width() - BOX.x - 6.0 }, row as f32 * step);
            let at = if map[k][0] < 0.0 { home } else { vec2(map[k][0], map[k][1]) };
            let most = (field.size() - BOX).max(vec2(0.0, 0.0));
            Rect::from_min_size(field.min + at.clamp(vec2(0.0, 0.0), most), BOX)
        };
        let in_box: Vec<_> = ins.iter().enumerate().map(|(row, &i)| (i, place(&self.config.map, i, row))).collect();
        let out_box: Vec<_> = outs.iter().enumerate().map(|(row, &o)| (o, place(&self.config.map, STRIPS + o, row))).collect();

        // Boxes go first, so plugs and wires sit on top of them for clicks.
        for (output, list) in [(false, &in_box), (true, &out_box)] {
            for &(k, r) in list {
                let resp = ui.interact(r, ui.scope_id().with(("box", output, k)), Sense::drag()).on_hover_cursor(egui::CursorIcon::Grab);
                if resp.dragged() {
                    let at = r.min - field.min + resp.drag_delta();
                    self.config.map[if output { STRIPS + k } else { k }] = [at.x.max(0.0), at.y.max(0.0)];
                }
                let (name, meter, muted) = if output {
                    (self.config.outs[k].name.clone(), self.out_meter[k], sh.outs[k].mute.load(Relaxed))
                } else {
                    (short_source(&sh.in_slots[k].get()), self.strip_meter[k], sh.strips[k].mute.load(Relaxed))
                };
                g.rect(r, crate::theme::ROUND, t.bg, Stroke::new(1.0, if resp.hovered() || resp.dragged() { t.dim } else { t.edge }), egui::StrokeKind::Inside);
                let inner = r.shrink2(vec2(24.0, 6.0));
                if !output {
                    let src = sh.in_slots[k].get();
                    self.paint_source(ui, &src, Rect::from_min_size(r.min + vec2(5.0, 6.0), vec2(20.0, 20.0)));
                }
                let align = if output { Align2::LEFT_CENTER } else { Align2::RIGHT_CENTER };
                let text = pos2(if output { inner.left() } else { inner.right() }, r.top() + 16.0);
                ui.painter().with_clip_rect(r.with_min_x(r.left() + if output { 4.0 } else { 28.0 }).with_max_x(r.right() - 4.0).intersect(area)).text(
                    text,
                    align,
                    name,
                    bold(14.0),
                    if muted { t.dim } else { t.text },
                );
                for side in 0..2 {
                    let y = r.bottom() - 15.0 + side as f32 * 6.0;
                    let bar = Rect::from_min_max(pos2(inner.left(), y), pos2(inner.right(), y + 4.0));
                    g.rect_filled(bar, 0.0, t.well);
                    let level = height(meter.show[side]).clamp(0.0, 1.0);
                    g.rect_filled(bar.with_max_x(bar.left() + bar.width() * level), 0.0, if muted { t.edge } else { t.flow });
                }
            }
        }

        // Wires. The one nearest the pointer lights up, and a click cuts it.
        let mouse = ui.input(|i| i.pointer.hover_pos()).filter(|p| field.contains(*p));
        let mut all = vec![];
        for &(i, a) in &in_box {
            for &(o, b) in &out_box {
                for k in 0..4 {
                    if sh.strips[i].wires.load(Relaxed) >> (o * 4 + k) & 1 == 1 {
                        all.push((i, o, k, plug(a, false, k / 2), plug(b, true, k % 2)));
                    }
                }
            }
        }
        let near_plug = |m: Pos2| {
            in_box
                .iter()
                .flat_map(|b| [plug(b.1, false, 0), plug(b.1, false, 1)])
                .chain(out_box.iter().flat_map(|b| [plug(b.1, true, 0), plug(b.1, true, 1)]))
                .any(|p| p.distance(m) < 13.0)
        };
        let aimed = mouse.filter(|m| self.wiring.from.is_none() && !near_plug(*m)).and_then(|m| {
            all.iter()
                .enumerate()
                .map(|(n, w)| (n, wire(w.3, w.4, t.text, 1.0).flatten(Some(0.5)).windows(2).map(|s| to_segment(m, s[0], s[1])).fold(f32::MAX, f32::min)))
                .filter(|(_, d)| *d < 7.0)
                .min_by(|a, b| a.1.total_cmp(&b.1))
                .map(|(n, _)| n)
        });
        let mut labels = vec![];
        for (n, &(i, o, k, a, b)) in all.iter().enumerate() {
            let p = &sh.strips[i];
            let stopped = p.blocked.load(Relaxed) >> o & 1 == 1;
            let sounding = self.strip_meter[i].show[k / 2] > -50.0 && !p.mute.load(Relaxed);
            let c = if stopped {
                t.hot
            } else if aimed == Some(n) {
                t.text
            } else if sounding {
                t.accent
            } else {
                t.dim.gamma_multiply(0.7)
            };
            g.add(wire(a, b, c, if aimed == Some(n) { 3.5 } else { 2.0 }));
            let lv = p.send_db[o].get();
            if aimed == Some(n) || (lv != 0.0 && k % 3 == 0) {
                let text = if lv <= -59.9 { "silent".into() } else { format!("{lv:+.1} dB") };
                let at = a + (b - a) * 0.5;
                let box_ = Rect::from_center_size(at, vec2(58.0, 18.0));
                labels.push((box_, text, aimed == Some(n)));
            }
        }
        for (r, text, hot) in labels {
            g.rect(r, crate::theme::ROUND, t.well, Stroke::new(1.0, if hot { t.text } else { t.edge }), egui::StrokeKind::Inside);
            g.text(r.center(), Align2::CENTER_CENTER, text, plain(12.0), t.text);
        }
        if let Some(n) = aimed {
            let (i, o, k, ..) = all[n];
            let turn = ui.input(|i| i.smooth_scroll_delta.y);
            if turn != 0.0 {
                let v = &sh.strips[i].send_db[o];
                v.set((v.get() + turn / 40.0).clamp(-60.0, 12.0));
            }
            ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
            if ui.input(|i| i.pointer.primary_clicked()) {
                sh.strips[i].wires.fetch_and(!(1 << (o * 4 + k)), Relaxed);
            }
        }

        // Plugs, and the wire being pulled.
        let mut over = None;
        for (output, list) in [(false, &in_box), (true, &out_box)] {
            for &(b, r) in list {
                for side in 0..2 {
                    let c = plug(r, output, side);
                    let resp = ui.interact(Rect::from_center_size(c, vec2(24.0, 20.0)), ui.scope_id().with(("plug", output, b, side)), Sense::drag());
                    if resp.drag_started() {
                        self.wiring.from = Some((output, b, side));
                    }
                    let hot = mouse.is_some_and(|m| m.distance(c) < 13.0);
                    if hot {
                        over = Some((output, b, side));
                    }
                    let fits = self.wiring.from.is_some_and(|f| f.0 != output);
                    g.circle(c, if hot { 7.0 } else { 5.5 }, if hot || fits { t.accent } else { t.panel }, Stroke::new(1.5, if hot { t.text } else { t.dim }));
                    let label = pos2(c.x + if output { 14.0 } else { -14.0 }, c.y);
                    g.text(label, Align2::CENTER_CENTER, ["L", "R"][side], bold(11.0), t.dim);
                }
            }
        }
        if let Some(from) = self.wiring.from {
            let list = if from.0 { &out_box } else { &in_box };
            if let (Some(m), Some(b)) = (mouse, list.iter().find(|b| b.0 == from.1)) {
                let a = plug(b.1, from.0, from.2);
                g.add(if from.0 { wire(m, a, t.accent, 2.5) } else { wire(a, m, t.accent, 2.5) });
            }
            if !ui.input(|i| i.pointer.primary_down()) {
                if let Some(to) = over.filter(|to| to.0 != from.0) {
                    let (i, o) = if from.0 { (to, from) } else { (from, to) };
                    sh.strips[i.1].wires.fetch_or(1 << (o.1 * 4 + i.2 * 2 + o.2), Relaxed);
                }
                self.wiring.from = None;
            }
        }
        if ins.is_empty() {
            g.text(field.center(), Align2::CENTER_CENTER, "Add a source on the mixer first.", plain(14.0), t.dim);
        }
    }
}

fn to_segment(p: Pos2, a: Pos2, b: Pos2) -> f32 {
    let d = b - a;
    let k = if d.length_sq() > 0.0 { ((p - a).dot(d) / d.length_sq()).clamp(0.0, 1.0) } else { 0.0 };
    p.distance(a + d * k)
}
