//! The Now playing window: what each program is playing, with buttons, volume and EQ.
use crate::engine::*;
use crate::media::{owner, program, Ask, Media};
use crate::theme::th;
use crate::ui::*;
use eframe::egui::{self, pos2, vec2, Align2, Color32, Rect, Sense, Stroke, Ui};
use std::sync::atomic::Ordering::Relaxed;

pub fn clock(s: f32) -> String {
    let s = s.max(0.0) as u32;
    if s >= 3600 {
        format!("{}:{:02}:{:02}", s / 3600, s / 60 % 60, s % 60)
    } else {
        format!("{}:{:02}", s / 60, s % 60)
    }
}

/// A round button with a drawing in it.
fn press(ui: &mut Ui, name: &str, on: bool, big: bool, draw: impl FnOnce(&egui::Painter, egui::Pos2, Color32)) -> bool {
    let d = if big { 36.0 } else { 30.0 };
    let (r, resp) = ui.allocate_exact_size(vec2(d, 36.0), if on { Sense::click() } else { Sense::hover() });
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, on, name));
    let (t, hot) = (th(), on && (resp.hovered() || resp.has_focus()));
    let fill = if big { t.accent } else { t.well };
    ui.painter().circle(r.center(), d / 2.0 - 1.0, fill, Stroke::new(1.0, if hot { t.text } else { t.edge }));
    let ink = match (on, big) {
        (false, _) => t.edge,
        (_, true) => crate::theme::ink_on(fill),
        _ => t.text,
    };
    draw(ui.painter(), r.center(), ink);
    resp.on_hover_text(name).on_hover_cursor(egui::CursorIcon::PointingHand).clicked()
}

fn arrow(g: &egui::Painter, c: egui::Pos2, dir: f32, size: f32, ink: Color32) {
    g.add(egui::Shape::convex_polygon(vec![c + vec2(-0.6 * size * dir, -size), c + vec2(0.9 * size * dir, 0.0), c + vec2(-0.6 * size * dir, size)], ink, Stroke::NONE));
}

/// Back, play or pause, next. Says which was pressed: -1, 0 or 1.
fn buttons(ui: &mut Ui, playing: bool, back: bool, next: bool) -> Option<i32> {
    let mut hit = None;
    if press(ui, "Back", back, false, |g, c, ink| {
        arrow(g, c + vec2(1.0, 0.0), -1.0, 6.0, ink);
        g.rect_filled(Rect::from_center_size(c - vec2(6.0, 0.0), vec2(2.0, 11.0)), 0.0, ink);
    }) {
        hit = Some(-1);
    }
    if press(ui, if playing { "Pause" } else { "Play" }, true, true, |g, c, ink| {
        if playing {
            for x in [-4.0, 4.0] {
                g.rect_filled(Rect::from_center_size(c + vec2(x, 0.0), vec2(4.0, 13.0)), 1.0, ink);
            }
        } else {
            arrow(g, c, 1.0, 7.5, ink);
        }
    }) {
        hit = Some(0);
    }
    if press(ui, "Next", next, false, |g, c, ink| {
        arrow(g, c - vec2(1.0, 0.0), 1.0, 6.0, ink);
        g.rect_filled(Rect::from_center_size(c + vec2(6.0, 0.0), vec2(2.0, 11.0)), 0.0, ink);
    }) {
        hit = Some(1);
    }
    hit
}

/// Where the song is. Returns where to jump when it's clicked or dropped.
fn seek(ui: &mut Ui, at: f32, length: f32, can: bool) -> Option<f32> {
    let (r, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 36.0), if can { Sense::click_and_drag() } else { Sense::hover() });
    let (g, t) = (ui.painter(), th());
    if length <= 0.0 {
        return None;
    }
    let line = Rect::from_min_max(pos2(r.left(), r.top() + 9.0), pos2(r.right(), r.top() + 15.0));
    let aim = resp.interact_pointer_pos().filter(|_| resp.dragged()).map(|m| ((m.x - r.left()) / r.width()).clamp(0.0, 1.0));
    let k = aim.unwrap_or(at / length).clamp(0.0, 1.0);
    g.rect_filled(line, 3.0, t.well);
    g.rect_filled(line.with_max_x(line.left() + line.width() * k), 3.0, t.accent);
    if can {
        g.circle_filled(pos2(line.left() + line.width() * k, line.center().y), if resp.hovered() || resp.dragged() { 7.0 } else { 5.0 }, t.text);
    }
    g.text(pos2(r.left(), r.bottom() - 7.0), Align2::LEFT_CENTER, clock(k * length), plain(12.0), t.dim);
    g.text(pos2(r.right(), r.bottom() - 7.0), Align2::RIGHT_CENTER, clock(length), plain(12.0), t.dim);
    let done = can && (resp.clicked() || resp.drag_stopped());
    let to = resp.interact_pointer_pos().map(|m| ((m.x - r.left()) / r.width()).clamp(0.0, 1.0) * length);
    if can {
        resp.on_hover_cursor(egui::CursorIcon::PointingHand);
    }
    to.filter(|_| done)
}

impl Window {
    /// The channel whose EQ changes this program, and whether it's that program's alone.
    fn channel_of(&self, exe: Option<&str>) -> Option<(usize, bool)> {
        let sh = &self.engine.shared;
        let find = |f: &dyn Fn(&Source) -> bool| sh.in_slots.iter().position(|s| f(&s.get()));
        if let Some(i) = find(&|s| matches!(s, Source::App(e) if exe.is_some_and(|x| x.eq_ignore_ascii_case(e)))) {
            return Some((i, true));
        }
        find(&|s| matches!(s, Source::AllPc | Source::Playing { .. })).map(|i| (i, false))
    }

    pub fn playing_page(&mut self, ui: &mut Ui) {
        let sh = self.engine.shared.clone();
        let mut list = sh.media.lock().unwrap().clone();
        list.sort_by_key(|m| (!m.playing, m.id.clone()));
        let apps = self.apps.clone();
        let files: Vec<usize> = self.sources().into_iter().filter(|&i| matches!(sh.in_slots[i].get(), Source::File(_))).collect();
        egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
            for m in &list {
                self.media_card(ui, m, &apps);
            }
            for &i in &files {
                self.file_card(ui, i);
            }
            if list.is_empty() && files.is_empty() {
                ui.add_space(6.0);
                ui.label(egui::RichText::new("Nothing to show yet").font(bold(16.0)));
                ui.label(egui::RichText::new("Play something in Spotify, a browser or a video player and it appears here, with buttons to control it.").color(th().dim));
                ui.add_space(8.0);
            }
            let busy: Vec<&str> = list.iter().filter_map(|m| owner(&m.id, &apps)).map(|a| a.exe.as_str()).collect();
            let rest: Vec<App> = apps.iter().filter(|a| !busy.contains(&a.exe.as_str())).cloned().collect();
            if !rest.is_empty() {
                ui.add_space(4.0);
                ui.label(egui::RichText::new("Also open").color(th().dim).font(bold(13.0)));
                for a in &rest {
                    ui.horizontal(|ui| {
                        self.app_icon(ui, &a.exe, 24.0);
                        let (r, _) = ui.allocate_exact_size(vec2(110.0, 24.0), Sense::hover());
                        ui.painter().with_clip_rect(r).text(r.left_center(), Align2::LEFT_CENTER, nice(&a.exe), plain(14.0), th().text);
                        self.volume_row(ui, a);
                    });
                }
            }
        });
    }

    /// Volume, mute and EQ for one program.
    fn volume_row(&mut self, ui: &mut Ui, a: &App) {
        let sh = self.engine.shared.clone();
        let peak = self.app_peak.get(&a.exe).copied().unwrap_or(0.0);
        let w = (ui.available_width() - 56.0 - 44.0 - 12.0).max(60.0);
        app_volume(ui, w, a, peak, &sh);
        if toggle(ui, vec2(52.0, 24.0), "Mute", a.mute, th().hot).clicked() {
            sh.cmds.lock().unwrap().push(Cmd::AppMute(a.exe.clone(), !a.mute));
        }
        if let Some((i, own)) = self.channel_of(Some(&a.exe)) {
            let tip = if own { "Equalize this program" } else { "Equalize PC sound. This changes every program that plays through it." };
            if toggle(ui, vec2(40.0, 24.0), "EQ", self.has_eq(i), th().accent).on_hover_text(tip).clicked() {
                self.open_eq(i);
            }
        }
    }

    fn media_card(&mut self, ui: &mut Ui, m: &Media, apps: &[App]) {
        let sh = self.engine.shared.clone();
        let ask = |a: Ask| sh.media_asks.lock().unwrap().push(a);
        let app = owner(&m.id, apps).cloned();
        egui::Frame::NONE.fill(th().panel).corner_radius(crate::theme::PANEL).inner_margin(12.0).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                let (r, _) = ui.allocate_exact_size(vec2(84.0, 84.0), Sense::hover());
                let exe = app.as_ref().map(|a| a.exe.clone()).unwrap_or_else(|| m.id.clone());
                match self.art(ui.ctx(), m) {
                    Some(tex) => {
                        // Fill the square, trimming whichever side is longer.
                        let s = tex.resolution_vec2();
                        let k = vec2((s.y / s.x).min(1.0), (s.x / s.y).min(1.0)) / 2.0;
                        let uv = Rect::from_min_max(pos2(0.5 - k.x, 0.5 - k.y), pos2(0.5 + k.x, 0.5 + k.y));
                        egui::Image::new(&tex).uv(uv).corner_radius(8.0).paint_at(ui, r);
                        let small = Rect::from_min_size(r.max - vec2(26.0, 26.0), vec2(24.0, 24.0));
                        self.paint_icon(ui, &exe, small);
                    }
                    None => {
                        ui.painter().rect_filled(r, 8.0, th().well);
                        self.paint_icon(ui, &exe, Rect::from_center_size(r.center(), vec2(48.0, 48.0)));
                    }
                }
                ui.add_space(6.0);
                ui.vertical(|ui| {
                    let title = if m.title.is_empty() { "Untitled" } else { &m.title };
                    ui.add(egui::Label::new(egui::RichText::new(title).font(bold(16.0))).truncate());
                    let who = program(&m.id, apps);
                    let line = if m.artist.is_empty() { who } else { format!("{}  ·  {who}", m.artist) };
                    ui.add(egui::Label::new(egui::RichText::new(line).color(th().dim)).truncate());
                    ui.add_space(2.0);
                    ui.horizontal(|ui| {
                        match buttons(ui, m.playing, m.can_back, m.can_next) {
                            Some(-1) => ask(Ask::Back(m.id.clone())),
                            Some(0) => ask(Ask::Toggle(m.id.clone())),
                            Some(_) => ask(Ask::Next(m.id.clone())),
                            None => {}
                        }
                        ui.add_space(8.0);
                        if let Some(to) = seek(ui, m.now(), m.length, m.can_seek) {
                            ask(Ask::Seek(m.id.clone(), to));
                        }
                    });
                });
            });
            if let Some(a) = &app {
                ui.add_space(4.0);
                ui.horizontal(|ui| self.volume_row(ui, a));
            }
        });
        ui.add_space(8.0);
    }

    /// A sound file played by OpenVB itself.
    fn file_card(&mut self, ui: &mut Ui, i: usize) {
        let sh = self.engine.shared.clone();
        let p = &sh.players[i];
        egui::Frame::NONE.fill(th().panel).corner_radius(crate::theme::PANEL).inner_margin(12.0).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.add(egui::Label::new(egui::RichText::new(short_source(&sh.in_slots[i].get())).font(bold(16.0))).truncate());
            ui.horizontal(|ui| {
                let paused = p.pause.load(Relaxed);
                match buttons(ui, !paused, true, false) {
                    Some(-1) => p.jump_to(0.0),
                    Some(0) => {
                        if paused && sh.in_slots[i].status() == Status::Off {
                            p.jump_to(0.0);
                        }
                        p.pause.store(!paused, Relaxed);
                    }
                    _ => {}
                }
                ui.add_space(8.0);
                if toggle(ui, vec2(60.0, 24.0), "Repeat", p.repeat.load(Relaxed), th().accent).clicked() {
                    p.repeat.fetch_xor(true, Relaxed);
                }
                if toggle(ui, vec2(40.0, 24.0), "EQ", self.has_eq(i), th().accent).clicked() {
                    self.open_eq(i);
                }
                if let Some(to) = seek(ui, p.at.get(), p.length.get(), true) {
                    p.jump_to(to);
                }
            });
        });
        ui.add_space(8.0);
    }

    fn art(&mut self, ctx: &egui::Context, m: &Media) -> Option<egui::TextureHandle> {
        let a = m.art.as_ref()?;

        if let Some((k, t)) = self.covers.get(&m.id) {
            if std::sync::Arc::ptr_eq(k, a) {
                return Some(t.clone());
            }
        }
        let img = egui::ColorImage::from_rgba_unmultiplied(a.size, &a.rgba);
        let t = ctx.load_texture(format!("cover {}", m.id), img, egui::TextureOptions::LINEAR);
        self.covers.insert(m.id.clone(), (a.clone(), t.clone()));
        Some(t)
    }
}
