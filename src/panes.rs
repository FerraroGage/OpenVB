//! Parts of the mixer that live in windows of their own, and how each one is set up.
use crate::config::{Config, Look, Pane, Part};
use crate::theme::th;
use crate::ui::*;
use eframe::egui::{self, vec2, Stroke, Ui, ViewportBuilder, ViewportCommand, ViewportId};
use std::sync::atomic::Ordering::Relaxed;

/// Parts that share the mixer's space. The others always get a whole window.
pub const MIXER: [Part; 4] = [Part::Inputs, Part::Audio, Part::Outputs, Part::Programs];

fn id_of(id: u32) -> ViewportId {
    ViewportId::from_hash_of(("pane", id))
}

/// A sensible first size for a part.
fn first_size(p: Part, columns: usize) -> [f32; 2] {
    let wide = (columns.max(1) as f32 * 160.0 + 90.0).max(300.0);
    match p {
        Part::Inputs | Part::Audio | Part::Outputs => [wide.min(900.0), 520.0],
        Part::Programs => [640.0, 180.0],
        Part::Playing => [500.0, 460.0],
        Part::Eq => [720.0, 680.0],
        Part::Wiring => [820.0, 600.0],
    }
}

fn least(p: &[Part]) -> egui::Vec2 {
    match p.first() {
        Some(Part::Eq) => vec2(640.0, 620.0),
        Some(Part::Wiring) => vec2(520.0, 360.0),
        Some(Part::Playing) => vec2(400.0, 220.0),
        Some(Part::Programs) if p.len() == 1 => vec2(300.0, 170.0),
        _ => vec2(260.0, 360.0),
    }
}

pub fn docked(c: &Config) -> Vec<Part> {
    MIXER.into_iter().filter(|p| !c.panes.iter().any(|w| w.parts.contains(p))).collect()
}

impl Window {
    /// Parts still in the main window.
    pub fn docked(&self) -> Vec<Part> {
        docked(&self.config)
    }

    pub fn is_out(&self, p: Part) -> bool {
        self.config.panes.iter().any(|w| w.parts.contains(&p))
    }

    /// Give a part its own window, or bring that window forward.
    pub fn pop_out(&mut self, ctx: &egui::Context, p: Part) {
        if let Some(w) = self.config.panes.iter().find(|w| w.parts.contains(&p)) {
            ctx.send_viewport_cmd_to(id_of(w.id), ViewportCommand::Minimized(false));
            ctx.send_viewport_cmd_to(id_of(w.id), ViewportCommand::Focus);
            return;
        }
        let n = match p {
            Part::Inputs => self.group(false).len(),
            Part::Audio => self.group(true).len(),
            _ => self.outputs().len(),
        };
        let id = self.config.panes.iter().map(|w| w.id).max().unwrap_or(0) + 1;
        let look = if self.config.look == Look::Compact { Look::Slim } else { self.config.look };
        self.config.panes.push(Pane { id, parts: vec![p], look, size: first_size(p, n), ..Default::default() });
    }

    /// Put a part back in the main window.
    pub fn bring_back(&mut self, p: Part) {
        for w in &mut self.config.panes {
            w.parts.retain(|x| *x != p);
        }
        self.config.panes.retain(|w| !w.parts.is_empty());
    }

    pub fn open_eq(&mut self, chan: usize) {
        self.eq.chan = chan;
        self.want_eq = true;
    }

    pub fn windows_menu(&mut self, ui: &mut Ui) {
        let r = toggle(ui, vec2(84.0, 26.0), "Windows", !self.config.panes.is_empty(), th().accent);
        egui::Popup::menu(&r).close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside).show(|ui| {
            ui.set_width(250.0);
            ui.label(egui::RichText::new("Open a window").font(bold(14.0)));
            for (p, about) in [
                (Part::Playing, "Songs and videos, with buttons to control them"),
                (Part::Eq, "Shape how any source or output sounds"),
                (Part::Wiring, "The wire map: connect anything to anything"),
            ] {
                if toggle(ui, vec2(250.0, 28.0), p.name(), self.is_out(p), th().accent).on_hover_text(about).clicked() {
                    self.pop_out(ui.ctx(), p);
                }
            }
            ui.add_space(6.0);
            ui.label(egui::RichText::new("Move out of this window").font(bold(14.0)));
            for p in MIXER {
                let out = self.is_out(p);
                if crate::settings::switch(ui, out, p.name(), "", true) {
                    if out {
                        self.bring_back(p);
                    } else {
                        self.pop_out(ui.ctx(), p);
                    }
                }
            }
            ui.label(egui::RichText::new("Each window has its own Customize menu.").color(th().dim).size(13.0));
            if !self.config.panes.is_empty() && ui.button("Close them all").clicked() {
                self.config.panes.clear();
                ui.close();
            }
        });
    }

    pub fn show_panes(&mut self, ctx: &egui::Context) {
        if std::mem::take(&mut self.want_eq) {
            self.pop_out(ctx, Part::Eq);
        }
        let sh = self.engine.shared.clone();
        sh.media_on.store(self.is_out(Part::Playing), Relaxed);
        if !self.is_out(Part::Eq) {
            sh.scope.target.store(0, Relaxed);
            sh.eq_skip.store(0, Relaxed);
        }
        let ids: Vec<u32> = self.config.panes.iter().map(|p| p.id).collect();
        self.born.retain(|id, _| ids.contains(id));
        for id in ids {
            let Some(p) = self.config.panes.iter().find(|p| p.id == id).cloned() else { continue };
            // Where it opens is decided once. After that the window belongs to the user's mouse.
            let (at, size) = *self.born.entry(id).or_insert((p.at.filter(|a| crate::shell::on_screen(*a)), p.size));
            let title = p.parts.iter().map(|p| p.name()).collect::<Vec<_>>().join(" and ");
            let mut b = ViewportBuilder::default()
                .with_title(format!("{title} - OpenVB"))
                .with_icon(self.badge.clone())
                .with_decorations(false)
                .with_inner_size(size)
                .with_min_inner_size(least(&p.parts))
                .with_window_level(if p.top { egui::WindowLevel::AlwaysOnTop } else { egui::WindowLevel::Normal });
            if let Some(a) = at {
                b = b.with_position(a);
            }
            let mut close = false;
            ctx.show_viewport_immediate(id_of(id), b, |ui, _| {
                close = self.pane(ui, id, &title);
            });
            if close {
                self.config.panes.retain(|p| p.id != id);
            }
        }
        self.tune_window(ctx);
    }

    /// Bar, contents and edges of one window. Says if it should close.
    fn pane(&mut self, ui: &mut Ui, id: u32, title: &str) -> bool {
        let ctx = ui.ctx().clone();
        let mut p = self.config.panes.iter().find(|p| p.id == id).cloned().unwrap_or_default();
        let before = p.clone();
        window_bar(ui, title, |ui| self.customize(ui, &mut p));
        crate::frame::edges(&ctx);
        egui::CentralPanel::default().frame(egui::Frame::NONE.fill(th().bg).inner_margin(egui::Margin { left: 12, right: 12, top: 0, bottom: 10 })).show(
            ui,
            |ui| match p.parts[..] {
                [Part::Eq] => self.eq_page(ui),
                [Part::Playing] => self.playing_page(ui),
                [Part::Wiring] => {
                    let area = ui.available_rect_before_wrap();
                    self.wiring_page(ui, area, false)
                }
                _ => self.mixer(ui, &p.parts, p.look, p.advanced && !p.look.small()),
            },
        );
        ctx.input(|i| {
            let v = i.viewport();
            if v.minimized != Some(true) && v.maximized != Some(true) {
                if let Some(o) = v.outer_rect.filter(|o| o.left() > -30000.0) {
                    p.at = Some([o.left(), o.top()]);
                }
                let s = i.content_rect().size();
                if s.x > 100.0 && s.y > 100.0 {
                    p.size = s.into();
                }
            }
        });
        if p != before {
            // A part can only be in one window, so taking it here takes it from there.
            for w in self.config.panes.iter_mut().filter(|w| w.id != id) {
                w.parts.retain(|x| !p.parts.contains(x));
            }
            if let Some(w) = self.config.panes.iter_mut().find(|w| w.id == id) {
                *w = p;
            }
            self.config.panes.retain(|w| !w.parts.is_empty() || w.id == id);
        }
        ctx.input(|i| i.viewport().close_requested())
    }

    fn customize(&mut self, ui: &mut Ui, p: &mut Pane) {
        let r = toggle(ui, vec2(92.0, 26.0), "Customize", false, th().accent);
        egui::Popup::menu(&r).close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside).show(|ui| {
            ui.set_width(230.0);
            crate::settings::switch_line(ui, &mut p.top, "Keep on top of other windows");
            if !p.parts.iter().any(|x| MIXER.contains(x)) {
                return;
            }
            ui.separator();
            ui.label(egui::RichText::new("Show in this window").color(th().dim).font(bold(13.0)));
            for part in MIXER {
                let on = p.parts.contains(&part);
                // The last part can't be switched off; closing the window does that.
                if crate::settings::switch(ui, on, part.name(), "", !on || p.parts.len() > 1) {
                    if on {
                        p.parts.retain(|x| *x != part);
                    } else {
                        p.parts.push(part);
                        p.parts.sort();
                    }
                }
            }
            if p.parts == [Part::Programs] {
                return;
            }
            ui.separator();
            ui.label(egui::RichText::new("Layout").color(th().dim).font(bold(13.0)));
            ui.horizontal_wrapped(|ui| {
                for l in Look::ALL {
                    if toggle(ui, vec2(108.0, 26.0), l.name(), p.look == l, th().accent).clicked() {
                        p.look = l;
                    }
                }
            });
            if !p.look.small() {
                ui.add_space(4.0);
                crate::settings::switch_line(ui, &mut p.advanced, "Advanced controls");
            }
        });
    }
}

/// The title bar of a smaller window, with room for one control beside the close button.
pub fn window_bar(ui: &mut Ui, title: &str, extra: impl FnOnce(&mut Ui)) {
    let frame = egui::Frame::NONE.fill(th().bg).inner_margin(egui::Margin { left: 14, right: 0, top: 0, bottom: 0 });
    egui::Panel::top("bar").exact_size(48.0).show_separator_line(false).frame(frame).show(ui, |ui| {
        crate::frame::drag_area(ui);
        ui.horizontal_centered(|ui| {
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                crate::frame::close_button(ui);
                ui.add_space(4.0);
                extra(ui);
                ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                    ui.add(egui::Label::new(egui::RichText::new(title).font(bold(16.0))).truncate().selectable(false));
                });
            });
        });
    });
}

/// The heading over a group of channels.
pub fn group_head(ui: &Ui, r: egui::Rect, name: &str) {
    let g = ui.painter();
    let t = g.text(r.left_center() + vec2(2.0, 0.0), egui::Align2::LEFT_CENTER, name, bold(14.0), th().dim);
    if t.right() + 8.0 < r.right() {
        g.hline(t.right() + 8.0..=r.right(), r.center().y, Stroke::new(1.0, th().edge));
    }
}
