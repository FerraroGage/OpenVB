//! The settings page, and the sound window for each output.
use crate::config::{self, Config, Look, LookProfile};
use crate::dsp::{Biquad, Fine, Shape};
use crate::engine::*;
use crate::fx::Cleaner;
use crate::theme::{self, ink_on, th, Mode, Theme};
use crate::ui::*;
use crate::{link, shell};
use eframe::egui::{self, pos2, vec2, Align2, Color32, Rect, Sense, Shape as Draw, Stroke, Ui};
use std::sync::atomic::Ordering::Relaxed;

#[derive(Clone, Copy, PartialEq, Debug, Default)]
pub enum Page {
    #[default]
    Looks,
    Presets,
    Windows,
    Shortcuts,
    Wiring,
    Audio,
}

#[derive(Default)]
pub struct State {
    pub open: bool,
    page: Page,
    look_name: String,
    preset_name: String,
    presets: Option<Vec<String>>,
    strip: usize,
    /// Which shortcut is waiting for a key press.
    listening: Option<usize>,
    starts: Option<bool>,
}

/// Ready-made tone settings: low, mid, high, noise, gate, even, limit, reverb, echo.
const VOICES: [(&str, &str, [f32; 9]); 8] = [
    ("Flat", "Everything off", [0.0; 9]),
    ("Clear voice", "Removes hiss, evens out your volume", [-3.0, 1.5, 3.0, 0.7, 0.0, 0.4, 0.05, 0.0, 0.0]),
    ("Loud room", "Strong noise removal for fans and keyboards", [-5.0, 2.0, 2.0, 1.0, 0.25, 0.35, 0.05, 0.0, 0.0]),
    ("Radio", "Deep, close and steady", [4.0, -1.5, 3.0, 0.5, 0.15, 0.7, 0.08, 0.0, 0.0]),
    ("Footsteps", "Brings quiet game sounds forward", [-6.0, 3.0, 4.0, 0.0, 0.0, 0.6, 0.1, 0.0, 0.0]),
    ("Late night", "Tames bass and loud moments", [-7.0, 0.0, 1.0, 0.0, 0.0, 0.7, 0.35, 0.0, 0.0]),
    ("Bass up", "More low end for music", [6.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.03, 0.0, 0.0]),
    ("Big hall", "Reverb and a little echo", [0.0, 0.0, 1.0, 0.0, 0.0, 0.2, 0.05, 0.5, 0.15]),
];

fn heading(ui: &mut Ui, t: &str, sub: &str) {
    ui.label(egui::RichText::new(t).font(bold(17.0)));
    if !sub.is_empty() {
        ui.label(egui::RichText::new(sub).color(th().dim));
    }
    ui.add_space(6.0);
}

fn section(ui: &mut Ui, t: &str) {
    ui.add_space(14.0);
    ui.label(egui::RichText::new(t).font(bold(14.0)).color(th().dim));
}

/// A switch with its explanation beside it.
pub fn switch(ui: &mut Ui, on: bool, name: &str, about: &str, enabled: bool) -> bool {
    let mut hit = false;
    ui.horizontal(|ui| {
        let (r, resp) = ui.allocate_exact_size(vec2(40.0, 22.0), if enabled { Sense::click() } else { Sense::hover() });
        resp.widget_info(|| egui::WidgetInfo::selected(egui::Role::CheckBox, enabled, on, name));
        let t = th();
        let g = ui.painter();
        g.rect(r, 11.0, if on { t.accent } else { t.well }, Stroke::new(1.0, if resp.hovered() || resp.has_focus() { t.text } else { t.edge }), egui::StrokeKind::Inside);
        let x = if on { r.right() - 11.0 } else { r.left() + 11.0 };
        g.rect_filled(Rect::from_center_size(pos2(x, r.center().y), vec2(14.0, 14.0)), 7.0, if on { ink_on(t.accent) } else { t.dim });
        hit = resp.clicked();
        ui.add_space(6.0);
        ui.vertical(|ui| {
            ui.label(egui::RichText::new(name).color(if enabled { t.text } else { t.dim }));
            if !about.is_empty() {
                ui.label(egui::RichText::new(about).color(t.dim).size(13.0));
            }
        });
    });
    ui.add_space(4.0);
    hit
}

/// A switch with just a name.
pub fn switch_line(ui: &mut Ui, v: &mut bool, name: &str) {
    if switch(ui, *v, name, "", true) {
        *v = !*v;
    }
}

fn name_and_save(ui: &mut Ui, name: &mut String, hint: &str) -> bool {
    let mut save = false;
    ui.horizontal(|ui| {
        ui.add(egui::TextEdit::singleline(name).hint_text(hint).char_limit(28).desired_width(200.0));
        save = ui.add_enabled(!name.trim().is_empty(), egui::Button::new("Save")).clicked();
    });
    save
}

/// A theme shown as its own colors.
fn swatch(ui: &mut Ui, t: Theme, accent: [u8; 3], on: bool) -> egui::Response {
    let (r, resp) = ui.allocate_exact_size(vec2(84.0, 44.0), Sense::click());
    resp.widget_info(|| egui::WidgetInfo::selected(egui::Role::Button, true, on, format!("{t:?}")));
    let c = t.colors(accent);
    let g = ui.painter();
    g.rect_filled(r, theme::ROUND, c.bg);
    g.rect_filled(r.shrink(6.0).with_max_y(r.top() + 24.0), 4.0, c.panel);
    g.rect_filled(Rect::from_min_size(r.min + vec2(11.0, 12.0), vec2(30.0, 6.0)), 3.0, c.flow);
    g.circle_filled(pos2(r.right() - 16.0, r.top() + 15.0), 4.0, c.accent);
    g.text(pos2(r.center().x, r.bottom() - 10.0), Align2::CENTER_CENTER, format!("{t:?}"), bold(12.0), c.text);
    let edge = if on { Stroke::new(2.0, th().accent) } else { Stroke::new(1.0, if resp.hovered() || resp.has_focus() { th().text } else { th().edge }) };
    g.rect_stroke(r, theme::ROUND, edge, egui::StrokeKind::Outside);
    resp.on_hover_cursor(egui::CursorIcon::PointingHand)
}

/// A small drawing of a look, so you can tell them apart before picking one.
fn look_card(ui: &mut Ui, p: &LookProfile, current: bool) -> egui::Response {
    let (r, resp) = ui.allocate_exact_size(vec2(148.0, 98.0), Sense::click());
    resp.widget_info(|| egui::WidgetInfo::selected(egui::Role::Button, true, current, &p.name));
    let c = p.theme.colors(p.accent);
    let t = th();
    let g = ui.painter();
    let edge = if current {
        t.accent
    } else if resp.hovered() || resp.has_focus() {
        t.text
    } else {
        t.edge
    };
    let shot = r.with_max_y(r.bottom() - 24.0);
    g.rect_filled(shot, 6.0, c.bg);
    let inner = shot.shrink(7.0);
    match p.look {
        Look::Compact => {
            for k in 0..5 {
                let y = inner.top() + k as f32 * 12.0;
                let row = Rect::from_min_size(pos2(inner.left(), y), vec2(inner.width() - 24.0, 8.0));
                g.rect_filled(row, 1.0, c.well);
                g.rect_filled(row.with_max_x(row.left() + row.width() * [0.6, 0.4, 0.7, 0.3, 0.5][k]), 1.0, c.flow);
                g.rect_filled(Rect::from_min_size(pos2(inner.right() - 20.0, y), vec2(20.0, 8.0)), 1.0, if k % 2 == 0 { c.accent } else { c.well });
            }
        }
        look => {
            for k in 0..5 {
                let w = inner.width() / 5.0;
                let col = Rect::from_min_size(pos2(inner.left() + k as f32 * w, inner.top()), vec2(w - 3.0, inner.height()));
                g.rect_filled(col, 1.0, c.panel);
                let h = [0.55, 0.4, 0.65, 0.3, 0.5][k] * col.height();
                let bar = if look == Look::Console { col.shrink2(vec2(8.0, 3.0)).translate(vec2(3.0, 0.0)) } else { col.shrink(3.0) };
                g.rect_filled(bar, 0.0, c.well);
                g.rect_filled(bar.with_min_y(bar.bottom() - h), 0.0, c.flow);
                let y = bar.bottom() - h - 8.0;
                let cap = if look == Look::Console {
                    Rect::from_center_size(pos2(col.left() + 5.0, y), vec2(8.0, 5.0))
                } else {
                    Rect::from_center_size(pos2(bar.center().x, y), vec2(bar.width(), 4.0))
                };
                g.rect_filled(cap, crate::theme::ROUND, c.cap);
                g.rect_filled(Rect::from_min_size(col.right_top() + vec2(-6.0, 4.0), vec2(4.0, 4.0)), 0.0, c.accent);
            }
        }
    }
    g.rect_stroke(r, crate::theme::ROUND, Stroke::new(if current { 2.0 } else { 1.0 }, edge), egui::StrokeKind::Inside);
    g.text(pos2(r.left() + 8.0, r.bottom() - 12.0), Align2::LEFT_CENTER, &p.name, bold(13.0), t.text);
    resp.on_hover_cursor(egui::CursorIcon::PointingHand)
}

fn key_name(s: &Shortcut) -> String {
    if s.key == 0 {
        return "Set keys".into();
    }
    let k = match s.key {
        0x70..=0x87 => format!("F{}", s.key - 0x6f),
        0x30..=0x39 | 0x41..=0x5a => char::from(s.key as u8).to_string(),
        0x20 => "Space".into(),
        0x24 => "Home".into(),
        0x23 => "End".into(),
        0x21 => "Page Up".into(),
        0x22 => "Page Down".into(),
        0x2d => "Insert".into(),
        0x2e => "Delete".into(),
        n => format!("Key {n}"),
    };
    let mut v = vec![];
    for (on, n) in [(s.ctrl, "Ctrl"), (s.alt, "Alt"), (s.shift, "Shift")] {
        if on {
            v.push(n.to_string());
        }
    }
    v.push(k);
    v.join(" + ")
}

/// Windows key code for a key the window reported.
fn key_code(k: egui::Key) -> Option<u16> {
    use egui::Key::*;
    let n = k.name();
    Some(match k {
        Space => 0x20,
        Home => 0x24,
        End => 0x23,
        PageUp => 0x21,
        PageDown => 0x22,
        Insert => 0x2d,
        Delete => 0x2e,
        _ if n.len() == 1 && n.as_bytes()[0].is_ascii_alphanumeric() => n.as_bytes()[0].to_ascii_uppercase() as u16,
        _ => match n.strip_prefix('F').and_then(|d| d.parse::<u16>().ok()) {
            Some(d @ 1..=24) => 0x6f + d,
            _ => return None,
        },
    })
}

impl Window {
    pub fn settings_page(&mut self, ui: &mut Ui, devices: &Devices) {
        let area = ui.available_rect_before_wrap();
        let side = Rect::from_min_size(area.min, vec2(118.0, area.height()));
        let mut nav = ui.new_child(egui::UiBuilder::new().id_salt("nav").max_rect(side));
        for p in [Page::Looks, Page::Presets, Page::Windows, Page::Shortcuts, Page::Wiring, Page::Audio] {
            if toggle(&mut nav, vec2(112.0, 30.0), &format!("{p:?}"), self.set.page == p, th().accent).clicked() {
                self.set.page = p;
                self.set.listening = None;
            }
        }
        let main = Rect::from_min_max(pos2(side.right() + 10.0, area.top()), area.max);
        ui.painter().rect_filled(main, crate::theme::PANEL, th().panel);
        if self.set.page == Page::Wiring {
            self.wiring_page(ui, main.shrink(12.0));
            return;
        }
        let mut c = ui.new_child(egui::UiBuilder::new().id_salt("page").max_rect(main.shrink(16.0)));
        egui::ScrollArea::vertical().id_salt(self.set.page as u8).auto_shrink([false, false]).show(&mut c, |ui| match self.set.page {
            Page::Looks => self.looks(ui),
            Page::Presets => self.presets(ui),
            Page::Windows => self.windows_page(ui, devices),
            Page::Shortcuts => self.shortcuts(ui),
            Page::Wiring => {}
            Page::Audio => self.audio(ui),
        });
    }

    fn wear(&mut self, ctx: &egui::Context, p: &LookProfile) {
        self.config.look = p.look;
        self.config.accent = p.accent;
        if p.theme.is_light() {
            (self.config.mode, self.config.light) = (Mode::Light, p.theme);
        } else {
            (self.config.mode, self.config.dark) = (Mode::Dark, p.theme);
        }
        self.restyle(ctx);
    }

    fn looks(&mut self, ui: &mut Ui) {
        heading(ui, "Looks", "Pick one, or mix your own below and save it.");
        let now = LookProfile { name: String::new(), look: self.config.look, theme: self.shown, accent: self.config.accent };
        let built = config::built_in_looks();
        let mine = self.config.looks.clone();
        let (mut pick, mut drop) = (None, None);
        ui.horizontal_wrapped(|ui| {
            for p in &built {
                if look_card(ui, p, p.same(&now)).clicked() {
                    pick = Some(p.clone());
                }
            }
        });
        if !mine.is_empty() {
            section(ui, "Your looks");
            ui.horizontal_wrapped(|ui| {
                for (i, p) in mine.iter().enumerate() {
                    ui.vertical(|ui| {
                        ui.set_width(148.0);
                        if look_card(ui, p, p.same(&now)).clicked() {
                            pick = Some(p.clone());
                        }
                        if ui.small_button("Delete").clicked() {
                            drop = Some(i);
                        }
                    });
                }
            });
        }
        section(ui, "Layout");
        let mut new = now.clone();
        ui.horizontal(|ui| {
            for l in [Look::Console, Look::Channels, Look::Compact] {
                if toggle(ui, vec2(92.0, 28.0), &format!("{l:?}"), now.look == l, th().accent).clicked() {
                    new.look = l;
                }
            }
        });
        section(ui, "Colors");
        self.color_picker(ui);
        section(ui, "Accent");
        self.accent_picker(ui);
        if new != now {
            pick = Some(new);
        }
        section(ui, "Save this look");
        if name_and_save(ui, &mut self.set.look_name, "Name") {
            let name = self.set.look_name.trim().to_string();
            self.config.looks.retain(|l| l.name != name);
            self.config.looks.push(LookProfile { name, ..now });
            self.set.look_name.clear();
        }
        if let Some(i) = drop {
            self.config.looks.remove(i);
        }
        if let Some(p) = pick {
            self.wear(ui.ctx(), &p);
        }
    }

    /// Light, dark or matching Windows, with a choice of theme for each side.
    pub fn color_picker(&mut self, ui: &mut Ui) {
        let was = (self.config.mode, self.config.light, self.config.dark);
        ui.horizontal(|ui| {
            for (m, n) in [(Mode::System, "Match Windows"), (Mode::Light, "Light"), (Mode::Dark, "Dark")] {
                if toggle(ui, vec2(116.0, 30.0), n, self.config.mode == m, th().accent).clicked() {
                    self.config.mode = m;
                }
            }
        });
        ui.add_space(6.0);
        for (name, list, dark) in [("Light", &Theme::LIGHT[..], false), ("Dark", &Theme::DARK[..], true)] {
            if (dark && self.config.mode == Mode::Light) || (!dark && self.config.mode == Mode::Dark) {
                continue;
            }
            ui.horizontal(|ui| {
                ui.add_sized([44.0, 44.0], egui::Label::new(egui::RichText::new(name).color(th().dim)));
                for &t in list {
                    let on = if dark { self.config.dark == t } else { self.config.light == t };
                    if swatch(ui, t, self.config.accent, on).clicked() {
                        if dark {
                            self.config.dark = t;
                        } else {
                            self.config.light = t;
                        }
                    }
                }
            });
        }
        if was != (self.config.mode, self.config.light, self.config.dark) {
            self.restyle(ui.ctx());
        }
    }

    pub fn accent_picker(&mut self, ui: &mut Ui) {
        let was = self.config.accent;
        ui.horizontal(|ui| {
            for a in theme::ACCENTS {
                let (r, resp) = ui.allocate_exact_size(vec2(30.0, 30.0), Sense::click());
                resp.widget_info(|| egui::WidgetInfo::selected(egui::Role::Button, true, a == was, "Accent color"));
                ui.painter().circle_filled(r.center(), 10.0, Color32::from_rgb(a[0], a[1], a[2]));
                if a == was || resp.hovered() || resp.has_focus() {
                    ui.painter().circle_stroke(r.center(), 13.5, Stroke::new(1.5, if a == was { th().text } else { th().dim }));
                }
                if resp.on_hover_cursor(egui::CursorIcon::PointingHand).clicked() {
                    self.config.accent = a;
                }
            }
            ui.add_space(6.0);
            ui.color_edit_button_srgb(&mut self.config.accent).on_hover_text("Any color");
        });
        if was != self.config.accent {
            self.restyle(ui.ctx());
        }
    }

    fn presets(&mut self, ui: &mut Ui) {
        let sh = self.engine.shared.clone();
        heading(ui, "Presets", "Save the whole mixer: sources, faders, tone, outputs and shortcuts.");
        let list = self.set.presets.get_or_insert_with(config::presets).clone();
        if list.is_empty() {
            ui.label(egui::RichText::new("Nothing saved yet.").color(th().dim));
        }
        let mut load = None;
        for n in &list {
            ui.horizontal(|ui| {
                ui.allocate_ui(vec2(220.0, 26.0), |ui| ui.add(egui::Label::new(n).truncate()));
                if ui.button("Load").clicked() {
                    load = config::preset_path(n);
                }
                if ui.button("Save over").on_hover_text("Replace this preset with the mixer as it is now").clicked() {
                    self.write_preset(n);
                }
                if ui.button("Delete").clicked() {
                    if let Some(p) = config::preset_path(n) {
                        let _ = std::fs::remove_file(p);
                    }
                    self.set.presets = None;
                }
            });
        }
        ui.add_space(6.0);
        if name_and_save(ui, &mut self.set.preset_name, "Name, such as Streaming") {
            let n = std::mem::take(&mut self.set.preset_name);
            self.write_preset(n.trim());
        }
        ui.horizontal(|ui| {
            if ui.button("Import a file").clicked() {
                load = shell::open_preset();
            }
            if ui.button("Export a file").clicked() {
                if let Some(p) = shell::save_preset("OpenVB preset") {
                    self.config.save_as(&p);
                }
            }
        });
        if let Some(p) = load {
            match self.config.open(&p) {
                Some(c) => self.load_mixer(c),
                None => *sh.message.lock().unwrap() = "That file isn't an OpenVB preset".into(),
            }
        }

        ui.add_space(12.0);
        heading(ui, "Sound for one source", "A quick starting point. Change anything after with Advanced on.");
        let ins = self.sources();
        if ins.is_empty() {
            ui.label(egui::RichText::new("Add a source first.").color(th().dim));
            return;
        }
        if !ins.contains(&self.set.strip) {
            self.set.strip = ins[0];
        }
        ui.horizontal_wrapped(|ui| {
            for i in ins {
                if toggle(ui, vec2(110.0, 28.0), &short_source(&sh.in_slots[i].get()), self.set.strip == i, th().accent).clicked() {
                    self.set.strip = i;
                }
            }
        });
        ui.add_space(4.0);
        let p = &sh.strips[self.set.strip];
        let dials = [&p.low, &p.mid, &p.high, &p.denoise, &p.gate, &p.comp, &p.limit, &p.reverb, &p.echo];
        for (name, about, v) in VOICES {
            ui.horizontal(|ui| {
                let on = dials.iter().zip(v).all(|(d, v)| (d.get() - v).abs() < 0.001);
                if toggle(ui, vec2(110.0, 26.0), name, on, th().accent).clicked() {
                    dials.iter().zip(v).for_each(|(d, v)| d.set(v));
                }
                ui.label(egui::RichText::new(about).color(th().dim));
            });
        }
    }

    /// Switch presets straight from the top bar.
    pub fn preset_menu(&mut self, ui: &mut Ui) {
        let list = self.set.presets.get_or_insert_with(config::presets).clone();
        if list.is_empty() {
            return;
        }
        let mut pick = None;
        egui::ComboBox::from_id_salt("quick presets").width(90.0).selected_text("Presets").show_ui(ui, |ui| {
            for n in &list {
                if ui.selectable_label(false, n).clicked() {
                    pick = config::preset_path(n);
                }
            }
        });
        if let Some(c) = pick.and_then(|p| self.config.open(&p)) {
            self.load_mixer(c);
        }
    }

    fn write_preset(&mut self, name: &str) {
        self.config.capture(&self.engine.shared);
        let ok = config::preset_path(name).is_some_and(|p| self.config.save_as(&p));
        if !ok {
            *self.engine.shared.message.lock().unwrap() = "Couldn't save that preset".into();
        }
        self.set.presets = None;
    }

    fn load_mixer(&mut self, c: Config) {
        let sh = self.engine.shared.clone();
        let l = c.link.clone();
        self.config = c;
        self.config.link.pc = false;
        self.config.link.mic = false;
        self.config.apply(&sh);
        // Lay the Windows connection back over the preset's devices.
        link::connect(&sh, l.pc, l.mic, &crate::backend::set_default);
    }

    fn windows_page(&mut self, ui: &mut Ui, devices: &Devices) {
        heading(ui, "Connect to Windows", "Send the PC's sound and your mic through OpenVB without touching Sound settings.");
        self.connection(ui, devices);

        section(ui, "Starting and closing");
        let starts = *self.set.starts.get_or_insert_with(shell::starts_with_windows);
        if switch(ui, starts, "Start with Windows", "Opens hidden, next to the clock", true) {
            shell::start_with_windows(!starts);
            self.set.starts = None;
            self.config.tray = self.config.tray || !starts;
        }
        if switch(ui, self.config.tray, "Keep running when closed", "The X button hides OpenVB next to the clock. Right-click the icon to quit.", true) {
            self.config.tray = !self.config.tray;
        }
    }

    /// The switches, and which real devices sit behind them.
    fn connection(&mut self, ui: &mut Ui, devices: &Devices) {
        let sh = self.engine.shared.clone();
        let (can_pc, can_mic, both) = link::abilities(devices);
        let l = sh.link.lock().unwrap().clone();
        if !can_pc || !can_mic {
            ui.label("This PC has no virtual speakers or mic to borrow. Installing Steam or the free VB-CABLE adds them. Restart the PC after, and the switches below turn on.");
            ui.hyperlink_to("Get VB-CABLE", "https://vb-audio.com/Cable/");
            ui.add_space(8.0);
        }
        let (mut pc, mut mic) = (l.pc, l.mic);
        if switch(ui, pc, "PC sound goes through OpenVB", "Games, music and calls all get a fader here. Plug in a headset and it moves over.", can_pc || l.pc) {
            pc = !pc;
            mic &= both || !pc;
        }
        if switch(ui, mic, "My mic goes through OpenVB", "Programs hear your mic after your tone and noise settings.", can_mic || l.mic) {
            mic = !mic;
            pc &= both || !mic;
        }
        if can_pc && can_mic && !both {
            ui.label(egui::RichText::new("This PC can do one of these at a time. A second virtual cable allows both.").color(th().dim));
        }
        if (pc, mic) != (l.pc, l.mic) {
            link::connect(&sh, pc, mic, &crate::backend::set_default);
        }
        self.real_pickers(ui, devices, l.pc, l.mic);
        if l.mic && l.mic_in.name.contains("Steam") {
            ui.label(
                egui::RichText::new("If friends can't hear you, install VB-CABLE and turn the mic switch off and on. Steam's mic doesn't work on every PC.")
                    .color(th().dim),
            );
        }
        ui.label(egui::RichText::new("Windows gets its own devices back when you quit OpenVB.").color(th().dim));
    }

    fn real_pickers(&mut self, ui: &mut Ui, devices: &Devices, out: bool, mic: bool) {
        let sh = self.engine.shared.clone();
        let l = sh.link.lock().unwrap().clone();
        for (show, id, label, now, all) in [(out, "hear", "Hear it on", &l.real_out, &devices.outs), (mic, "talk", "Talk into", &l.real_mic, &devices.mics)] {
            if !show {
                continue;
            }
            let mut pick = None;
            ui.horizontal(|ui| {
                ui.add_sized([80.0, 24.0], egui::Label::new(label));
                egui::ComboBox::from_id_salt(id).width(320.0).truncate().selected_text(&now.name).show_ui(ui, |ui| {
                    for d in link::real_devices(all) {
                        if ui.selectable_label(d.id == now.id, &d.name).clicked() {
                            pick = Some(d);
                        }
                    }
                });
            });
            match pick {
                Some(d) if id == "hear" => link::listen_on(&sh, &d),
                Some(d) => link::talk_into(&sh, &d),
                None => {}
            }
        }
        ui.add_space(4.0);
    }

    fn shortcuts(&mut self, ui: &mut Ui) {
        let sh = self.engine.shared.clone();
        heading(ui, "Shortcuts", "These work from inside any program.");
        let mut list = sh.shortcuts.lock().unwrap().clone();
        if let Some(k) = self.set.listening {
            let hit =
                ui.input(|i| i.events.iter().find_map(|e| if let egui::Event::Key { key, pressed: true, modifiers, .. } = e { Some((*key, *modifiers)) } else { None }));
            if let (Some((key, m)), Some(s)) = (hit, list.get_mut(k)) {
                if key == egui::Key::Escape {
                    self.set.listening = None;
                } else if let Some(code) = key_code(key) {
                    (s.key, s.ctrl, s.alt, s.shift) = (code, m.ctrl, m.alt, m.shift);
                    self.set.listening = None;
                }
            }
        }
        let mut drop = None;
        for (k, s) in list.iter_mut().enumerate() {
            ui.push_id(k, |ui| {
                ui.horizontal(|ui| {
                    let waiting = self.set.listening == Some(k);
                    let name = if waiting { "Press keys".into() } else { key_name(s) };
                    if toggle(ui, vec2(150.0, 28.0), &name, waiting, th().accent).clicked() {
                        self.set.listening = if waiting { None } else { Some(k) };
                    }
                    let label = |a: Action| match a {
                        Action::MuteSource => "Mute source",
                        Action::PushToTalk => "Hold to talk",
                        Action::MuteOutput => "Mute output",
                    };
                    egui::ComboBox::from_id_salt("what").width(130.0).selected_text(label(s.action)).show_ui(ui, |ui| {
                        for a in [Action::MuteSource, Action::PushToTalk, Action::MuteOutput] {
                            if ui.selectable_value(&mut s.action, a, label(a)).changed() {
                                s.target = 0;
                            }
                        }
                    });
                    let outs = s.action == Action::MuteOutput;
                    let name = |i: usize| if outs { self.config.outs[i].name.clone() } else { short_source(&sh.in_slots[i].get()) };
                    egui::ComboBox::from_id_salt("which").width(150.0).selected_text(name(s.target)).show_ui(ui, |ui| {
                        for i in if outs { self.outputs() } else { self.sources() } {
                            ui.selectable_value(&mut s.target, i, name(i));
                        }
                    });
                    if ui.button("Remove").clicked() {
                        drop = Some(k);
                    }
                });
            });
        }
        if let Some(k) = drop {
            list.remove(k);
            self.set.listening = None;
        }
        ui.add_space(6.0);
        if list.len() < 24 && ui.button("Add shortcut").clicked() {
            list.push(Shortcut { ctrl: false, alt: false, shift: false, key: 0, action: Action::MuteSource, target: 0 });
            self.set.listening = Some(list.len() - 1);
        }
        ui.add_space(4.0);
        ui.label(egui::RichText::new("A key keeps doing its normal job in the program you're using, so pick one it doesn't need.").color(th().dim));
        let mut held = sh.shortcuts.lock().unwrap();
        if *held != list {
            *held = list;
        }
    }

    fn audio(&mut self, ui: &mut Ui) {
        let sh = self.engine.shared.clone();
        heading(ui, "Audio", "");
        let was = *sh.latency.lock().unwrap();
        for (v, tip) in [
            (Latency::Lowest, "The shortest delay your sound drivers allow"),
            (Latency::Balanced, "Short delay with some spare room"),
            (Latency::Safe, "Most delay. Use this if you hear crackling"),
        ] {
            ui.horizontal(|ui| {
                if toggle(ui, vec2(110.0, 28.0), &format!("{v:?}"), was == v, th().accent).clicked() {
                    *sh.latency.lock().unwrap() = v;
                    reopen_all(&sh);
                }
                ui.label(egui::RichText::new(tip).color(th().dim));
            });
        }
        section(ui, "Right now");
        ui.label(self.facts());
        ui.horizontal(|ui| {
            if ui.button("Restart audio").on_hover_text("Reopen every device and reset the dropout count").clicked() {
                reopen_all(&sh);
            }
            if ui.button("Open recordings folder").clicked() {
                shell::open_folder(&crate::extra::recordings());
            }
        });
        section(ui, "About");
        ui.label(format!("OpenVB {}", env!("CARGO_PKG_VERSION")));
        ui.hyperlink_to("Source code and help", "https://github.com/FerraroGage/OpenVB");
    }

    /// Everything adjustable about one source that the knobs don't cover.
    pub fn tune_window(&mut self, ctx: &egui::Context) {
        let Some(i) = self.tune else { return };
        let sh = self.engine.shared.clone();
        let p = &sh.strips[i];
        let mut open = true;
        let (mut bands, mut f, mut clean) = (*p.eq.lock().unwrap(), *p.fine.lock().unwrap(), p.cleaner.lock().unwrap().clone());
        let before = (bands, f);
        let title = format!("Fine-tune {}", short_source(&sh.in_slots[i].get()));
        egui::Window::new(title)
            .id(egui::Id::unique("tune"))
            .open(&mut open)
            .resizable(false)
            .collapsible(false)
            .default_width(560.0)
            .min_height((ctx.content_rect().height() - 120.0).clamp(200.0, 760.0))
            .vscroll(true)
            .show(ctx, |ui| {
                let small = |ui: &mut Ui, name: &str, v: &mut f32, lo: f32, hi: f32, unit: &str| {
                    ui.label(egui::RichText::new(name).color(th().dim));
                    ui.add(egui::DragValue::new(v).range(lo..=hi).speed((hi - lo) / 300.0).suffix(unit).max_decimals(if hi > 20.0 { 0 } else { 2 }));
                };
                let percent = |ui: &mut Ui, name: &str, a: &AtomicF32| {
                    let mut v = a.get() * 100.0;
                    ui.label(egui::RichText::new(name).color(th().dim));
                    ui.add(egui::DragValue::new(&mut v).range(0.0..=100.0).speed(0.5).suffix("%").max_decimals(0));
                    a.set(v / 100.0);
                };
                section(ui, "Noise removal");
                ui.horizontal(|ui| {
                    percent(ui, "Amount", &p.denoise);
                    let name = match &clean {
                        Cleaner::File(p) => std::path::Path::new(p).file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default(),
                        c => Cleaner::ALL.iter().find(|a| a.0 == *c).map(|a| a.1.to_string()).unwrap_or_default(),
                    };
                    egui::ComboBox::from_id_salt("model").width(190.0).height(360.0).selected_text(name).show_ui(ui, |ui| {
                        for (c, n, about) in Cleaner::ALL {
                            if ui.selectable_label(clean == c, n).on_hover_text(about).clicked() {
                                clean = c;
                            }
                        }
                        if ui.selectable_label(matches!(clean, Cleaner::File(_)), "Your own model").on_hover_text("An RNNoise model file, .rnn or .rnnn").clicked() {
                            if let Some(p) = shell::open_model() {
                                clean = Cleaner::File(p.display().to_string());
                            }
                        }
                    });
                });
                if let Some(a) = Cleaner::ALL.iter().find(|a| a.0 == clean) {
                    ui.label(egui::RichText::new(a.2).color(th().dim).size(13.0));
                }
                section(ui, "EQ");
                eq_graph(ui, &mut bands, sh.rate.load(Relaxed) as f32);
                ui.add_space(4.0);
                band_rows(ui, &mut bands);
                section(ui, "Gate");
                ui.horizontal(|ui| {
                    percent(ui, "Amount", &p.gate);
                    small(ui, "Stay open", &mut f.gate_hold, 0.0, 1000.0, " ms");
                    small(ui, "Close over", &mut f.gate_close, 5.0, 500.0, " ms");
                });
                section(ui, "Even out");
                ui.horizontal(|ui| {
                    percent(ui, "Amount", &p.comp);
                    small(ui, "Strength", &mut f.even_ratio, 1.0, 20.0, " to 1");
                    small(ui, "React", &mut f.even_attack, 0.1, 100.0, " ms");
                    small(ui, "Let go", &mut f.even_release, 10.0, 1000.0, " ms");
                });
                section(ui, "Center of the stereo");
                ui.horizontal(|ui| {
                    for (k, n, tip) in [
                        (0, "Keep", "No change"),
                        (1, "Cut", "Removes whatever is dead center, usually the singer or announcer"),
                        (2, "Karaoke", "Cuts the center but keeps the bass and drums"),
                    ] {
                        if toggle(ui, vec2(92.0, 26.0), n, p.center.load(Relaxed) == k, th().accent).on_hover_text(tip).clicked() {
                            p.center.store(k, Relaxed);
                        }
                    }
                });
                section(ui, "Level to each output");
                ui.horizontal_wrapped(|ui| {
                    for o in self.outputs() {
                        let mut v = p.send_db[o].get();
                        ui.label(egui::RichText::new(&self.config.outs[o].name).color(th().dim));
                        ui.add_enabled(p.goes_to(o), egui::DragValue::new(&mut v).range(-60.0..=12.0).speed(0.1).suffix(" dB").max_decimals(1));
                        p.send_db[o].set(v);
                    }
                });
                section(ui, "Reverb and echo");
                ui.horizontal(|ui| {
                    percent(ui, "Reverb", &p.reverb);
                    small(ui, "Size", &mut f.reverb_size, 0.0, 1.0, "");
                    small(ui, "Brightness", &mut f.reverb_tone, 0.0, 1.0, "");
                });
                ui.horizontal(|ui| {
                    percent(ui, "Echo", &p.echo);
                    small(ui, "Gap", &mut f.echo_ms, 20.0, 1000.0, " ms");
                    small(ui, "Repeats", &mut f.echo_repeat, 0.0, 0.9, "");
                });
                ui.add_space(8.0);
                if ui.button("Reset fine-tuning").clicked() {
                    (bands, f, clean) = (flat_eq(), Fine::default(), Cleaner::default());
                }
            });
        if (bands, f) != before {
            *p.eq.lock().unwrap() = bands;
            *p.fine.lock().unwrap() = f;
            p.fine_gen.fetch_add(1, Relaxed);
        }
        *p.cleaner.lock().unwrap() = clean;
        if !open {
            self.tune = None;
        }
    }

    /// EQ and delay for one output, in a small window over the mixer.
    pub fn sound_window(&mut self, ctx: &egui::Context) {
        let Some(o) = self.sound else { return };
        let sh = self.engine.shared.clone();
        let p = &sh.outs[o];
        let mut open = true;
        let mut bands = *p.eq.lock().unwrap();
        let before = bands;
        egui::Window::new(format!("{} sound", self.config.outs[o].name))
            .id(egui::Id::unique("sound"))
            .open(&mut open)
            .resizable(false)
            .collapsible(false)
            .default_width(560.0)
            .show(ctx, |ui| {
                eq_graph(ui, &mut bands, sh.rate.load(Relaxed) as f32);
                ui.add_space(4.0);
                band_rows(ui, &mut bands);
                ui.add_space(8.0);
                ui.horizontal(|ui| {
                    ui.label("Delay");
                    let mut d = p.delay_ms.get();
                    ui.add(egui::DragValue::new(&mut d).range(0.0..=500.0).speed(0.5).suffix(" ms").max_decimals(1))
                        .on_hover_text("Holds this output back to line it up with a slower one, such as Bluetooth");
                    p.delay_ms.set(d);
                    ui.add_space(12.0);
                    for (n, a) in [("Reverb", &p.reverb), ("Echo", &p.echo)] {
                        let mut v = a.get() * 100.0;
                        ui.label(n);
                        ui.add(egui::DragValue::new(&mut v).range(0.0..=100.0).speed(0.5).suffix("%").max_decimals(0));
                        a.set(v / 100.0);
                    }
                    ui.add_space(12.0);
                    if ui.button("Reset EQ").clicked() {
                        bands = flat_eq();
                    }
                });
            });
        if bands != before {
            *p.eq.lock().unwrap() = bands;
            p.eq_gen.fetch_add(1, Relaxed);
        }
        if !open {
            self.sound = None;
        }
    }
}

fn band_rows(ui: &mut Ui, bands: &mut [Band; BANDS]) {
    for (k, b) in bands.iter_mut().enumerate() {
        ui.push_id(k, |ui| {
            ui.horizontal(|ui| {
                if toggle(ui, vec2(30.0, 24.0), &(k + 1).to_string(), b.on, th().accent).on_hover_text("Turn this band on or off").clicked() {
                    b.on = !b.on;
                }
                let name = Shape::ALL.iter().find(|s| s.0 == b.shape).unwrap().1;
                egui::ComboBox::from_id_salt("shape").width(96.0).selected_text(name).show_ui(ui, |ui| {
                    for (s, n) in Shape::ALL {
                        ui.selectable_value(&mut b.shape, s, n);
                    }
                });
                let speed = b.freq * 0.01;
                ui.add(egui::DragValue::new(&mut b.freq).range(20.0..=20000.0).speed(speed).suffix(" Hz").max_decimals(0));
                ui.add_enabled(!b.shape.cuts(), egui::DragValue::new(&mut b.gain).range(-24.0..=24.0).speed(0.1).suffix(" dB").max_decimals(1));
                ui.add(egui::DragValue::new(&mut b.q).range(0.2..=10.0).speed(0.02).prefix("Width ").max_decimals(2)).on_hover_text("Higher is narrower");
            });
        });
    }
}

/// The curve, with a numbered point to drag for each band.
fn eq_graph(ui: &mut Ui, bands: &mut [Band; BANDS], rate: f32) {
    let (r, _) = ui.allocate_exact_size(vec2(560.0, 190.0), Sense::hover());
    let t = th();
    let x_of = |f: f32| r.left() + (f / 20.0).ln() / 1000f32.ln() * r.width();
    let f_of = |x: f32| 20.0 * 1000f32.powf(((x - r.left()) / r.width()).clamp(0.0, 1.0));
    let y_of = |db: f32| r.center().y - db / 26.0 * r.height() / 2.0;
    let g = ui.painter().with_clip_rect(r);
    g.rect_filled(r, crate::theme::ROUND, t.well);
    for (f, n) in [(50.0, "50"), (100.0, "100"), (200.0, "200"), (500.0, "500"), (1000.0, "1k"), (2000.0, "2k"), (5000.0, "5k"), (10000.0, "10k")] {
        g.vline(x_of(f), r.y_range(), Stroke::new(1.0, t.unlit));
        g.text(pos2(x_of(f) + 3.0, r.bottom() - 8.0), Align2::LEFT_CENTER, n, plain(11.0), t.dim);
    }
    for db in [-12.0, 0.0, 12.0] {
        g.hline(r.x_range(), y_of(db), Stroke::new(1.0, if db == 0.0 { t.edge } else { t.unlit }));
        g.text(pos2(r.left() + 3.0, y_of(db) - 7.0), Align2::LEFT_CENTER, format!("{db:+.0}"), plain(11.0), t.dim);
    }
    let on: Vec<Biquad> = bands
        .iter()
        .filter(|b| b.on)
        .map(|b| {
            let mut q = Biquad::default();
            q.set(b.shape, rate, b.freq, b.q, b.gain);
            q
        })
        .collect();
    let curve = (0..=280)
        .map(|i| {
            let x = r.left() + i as f32 * 2.0;
            pos2(x, y_of(on.iter().map(|q| q.response(rate, f_of(x).min(rate * 0.49))).sum::<f32>().clamp(-40.0, 40.0)))
        })
        .collect();
    g.add(Draw::line(curve, Stroke::new(2.0, t.accent)));
    for (k, b) in bands.iter_mut().enumerate() {
        let c = pos2(x_of(b.freq), y_of(if b.shape.cuts() { 0.0 } else { b.gain }));
        let resp = ui.interact(Rect::from_center_size(c, vec2(22.0, 22.0)), ui.scope_id().with(("dot", k)), Sense::click_and_drag());
        if resp.dragged() {
            if let Some(m) = resp.interact_pointer_pos() {
                b.freq = f_of(m.x);
                b.gain = ((r.center().y - m.y) / (r.height() / 2.0) * 26.0).clamp(-24.0, 24.0);
                b.on = true;
            }
        }
        if resp.hovered() {
            let s = ui.input(|i| i.smooth_scroll_delta.y);
            b.q = (b.q * (1.0 + s / 300.0)).clamp(0.2, 10.0);
        }
        if resp.double_clicked() {
            b.gain = 0.0;
        }
        let fill = if b.on { t.accent } else { t.panel };
        g.circle(c, 9.0, fill, Stroke::new(1.0, if resp.hovered() || resp.dragged() { t.text } else { t.edge }));
        g.text(c, Align2::CENTER_CENTER, k + 1, bold(12.0), if b.on { ink_on(fill) } else { t.dim });
        resp.on_hover_cursor(egui::CursorIcon::Grab);
    }
}
