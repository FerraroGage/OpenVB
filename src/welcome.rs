//! First run: pick a look, pick a headset and mic, connect to Windows, go.
use crate::engine::*;
use crate::link;
use crate::settings::switch;
use crate::theme::{th, PANEL, ROUND};
use crate::ui::*;
use eframe::egui::{self, pos2, vec2, Align2, Rect, Sense, Stroke, Ui};
use std::sync::atomic::Ordering::Relaxed;

#[derive(Default)]
pub struct State {
    step: usize,
    /// What to connect, once the person has seen the choice.
    pc: Option<bool>,
    mic: Option<bool>,
}

const STEPS: usize = 4;

fn title(ui: &mut Ui, t: &str, sub: &str) {
    ui.label(egui::RichText::new(t).font(bold(24.0)));
    ui.add_space(2.0);
    ui.label(egui::RichText::new(sub).color(th().dim).size(15.0));
    ui.add_space(16.0);
}

/// One device in a list, with a level bar if it's the one in use.
fn device_row(ui: &mut Ui, name: &str, on: bool, level: Option<f32>) -> bool {
    let (r, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 34.0), Sense::click());
    resp.widget_info(|| egui::WidgetInfo::selected(egui::Role::RadioButton, true, on, name));
    let t = th();
    let g = ui.painter();
    let edge = if on {
        t.accent
    } else if resp.hovered() || resp.has_focus() {
        t.dim
    } else {
        t.edge
    };
    g.rect(r, ROUND, t.well, Stroke::new(if on { 1.5 } else { 1.0 }, edge), egui::StrokeKind::Inside);
    let c = pos2(r.left() + 17.0, r.center().y);
    g.circle_stroke(c, 6.0, Stroke::new(1.5, edge));
    if on {
        g.circle_filled(c, 3.0, t.accent);
    }
    let end = if level.is_some() { r.right() - 104.0 } else { r.right() - 8.0 };
    ui.painter().with_clip_rect(r.with_max_x(end)).text(pos2(r.left() + 32.0, r.center().y), Align2::LEFT_CENTER, name, plain(14.0), t.text);
    if let Some(v) = level {
        let bar = Rect::from_min_max(pos2(end + 8.0, r.center().y - 4.0), pos2(r.right() - 12.0, r.center().y + 4.0));
        g.rect_filled(bar, 4.0, t.unlit);
        let w = bar.width() * height(v).clamp(0.0, 1.0);
        if w > 4.0 {
            g.rect_filled(bar.with_max_x(bar.left() + w), 4.0, t.flow);
        }
    }
    resp.on_hover_cursor(egui::CursorIcon::PointingHand).clicked()
}

fn tip(ui: &mut Ui, n: usize, head: &str, body: &str) {
    ui.horizontal(|ui| {
        let (r, _) = ui.allocate_exact_size(vec2(34.0, 34.0), Sense::hover());
        ui.painter().circle_filled(r.center(), 15.0, th().accent);
        ui.painter().text(r.center(), Align2::CENTER_CENTER, n, bold(15.0), crate::theme::ink_on(th().accent));
        ui.add_space(8.0);
        ui.vertical(|ui| {
            ui.label(egui::RichText::new(head).font(bold(15.0)));
            ui.label(egui::RichText::new(body).color(th().dim));
        });
    });
    ui.add_space(12.0);
}

impl Window {
    pub fn welcome_page(&mut self, ui: &mut Ui, devices: &Devices) {
        let area = ui.available_rect_before_wrap();
        let card = Rect::from_center_size(area.center() - vec2(0.0, 6.0), vec2(area.width().min(660.0), area.height().min(500.0)));
        ui.painter().rect_filled(card, PANEL + 4.0, th().panel);
        let inner = card.shrink(28.0);
        let foot = Rect::from_min_max(pos2(inner.left(), inner.bottom() - 36.0), inner.max);
        let mut body = ui.new_child(egui::UiBuilder::new().id_salt("welcome").max_rect(inner.with_max_y(foot.top() - 12.0)));
        match self.welcome.step {
            0 => {
                title(&mut body, "Welcome to OpenVB", "Every sound on your PC, on one mixer. First, make it look right.");
                self.color_picker(&mut body);
                body.add_space(14.0);
                body.label(egui::RichText::new("Accent").color(th().dim));
                self.accent_picker(&mut body);
            }
            1 => self.pick_devices(&mut body, devices),
            2 => self.pick_connection(&mut body, devices),
            _ => {
                title(&mut body, "You're all set", "Three things worth knowing.");
                tip(&mut body, 1, "Add more with the + buttons", "Sources go on the left: mics, single programs or sound files. Outputs go on the right.");
                tip(&mut body, 2, "The buttons on each source choose who hears it", "Main is what you hear. Chat mic is what your friends hear.");
                tip(&mut body, 3, "Advanced has the rest", "Noise removal, tone, effects, EQ and recording. Settings has presets, shortcuts and wiring.");
            }
        }
        let mut foot_ui = ui.new_child(egui::UiBuilder::new().id_salt("welcome foot").max_rect(foot));
        self.footer(&mut foot_ui, foot);
    }

    fn footer(&mut self, ui: &mut Ui, r: Rect) {
        let step = self.welcome.step;
        for k in 0..STEPS {
            let c = pos2(r.left() + 6.0 + k as f32 * 18.0, r.center().y);
            ui.painter().circle_filled(c, if k == step { 5.0 } else { 3.5 }, if k == step { th().accent } else { th().edge });
        }
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            let last = step + 1 == STEPS;
            if toggle(ui, vec2(128.0, 34.0), if last { "Start mixing" } else { "Next" }, true, th().accent).clicked() {
                if step == 2 {
                    let sh = self.engine.shared.clone();
                    let l = sh.link.lock().unwrap().clone();
                    let (pc, mic) = (self.welcome.pc.unwrap_or(false), self.welcome.mic.unwrap_or(false));
                    link::connect(&sh, pc, mic, &crate::backend::set_default);
                    // Keep the devices chosen on the last step, not Windows' own pick.
                    link::listen_on(&sh, &l.real_out);
                    link::talk_into(&sh, &l.real_mic);
                }
                if last {
                    self.config.greeted = true;
                } else {
                    self.welcome.step += 1;
                }
            }
            if step > 0 && toggle(ui, vec2(84.0, 34.0), "Back", false, th().accent).clicked() {
                self.welcome.step -= 1;
            }
        });
    }

    fn pick_devices(&mut self, ui: &mut Ui, devices: &Devices) {
        let sh = self.engine.shared.clone();
        title(ui, "Where do you listen and talk?", "Say something to see your mic move.");
        let mut l = sh.link.lock().unwrap().clone();
        let dev_out = |d: &Device| Output::Device { id: d.id.clone(), name: d.name.clone() };
        let dev_mic = |d: &Device| Source::Mic { id: d.id.clone(), name: d.name.clone() };
        if l.real_out.id.is_empty() {
            l.real_out = link::real(&devices.default_out, &l.real_out, &devices.outs);
        }
        if l.real_mic.id.is_empty() {
            l.real_mic = link::real(&devices.default_mic, &l.real_mic, &devices.mics);
        }
        let half = (ui.available_width() - 20.0) / 2.0;
        let high = ui.available_height();
        ui.horizontal_top(|ui| {
            ui.spacing_mut().item_spacing.x = 20.0;
            for (out, name) in [(true, "Hear it on"), (false, "Talk into")] {
                ui.allocate_ui(vec2(half, high), |ui| {
                    ui.vertical(|ui| {
                        ui.set_width(half);
                        ui.label(egui::RichText::new(name).font(bold(15.0)));
                        ui.add_space(2.0);
                        let list = link::real_devices(if out { &devices.outs } else { &devices.mics });
                        if list.is_empty() {
                            ui.label(egui::RichText::new("Nothing plugged in. Plug one in and it shows up here.").color(th().dim));
                        }
                        egui::ScrollArea::vertical().id_salt(name).max_height(high - 80.0).auto_shrink([false, true]).show(ui, |ui| {
                            for d in list {
                                let now = if out { &l.real_out } else { &l.real_mic };
                                let on = d.id == now.id;
                                let level = (!out && on).then(|| self.strip_meter[0].show[0].max(self.strip_meter[0].show[1]));
                                if device_row(ui, &d.name, on, level) {
                                    *(if out { &mut l.real_out } else { &mut l.real_mic }) = d;
                                }
                            }
                        });
                        if out && !l.real_out.id.is_empty() {
                            ui.add_space(4.0);
                            if toggle(ui, vec2(120.0, 30.0), "Play a sound", false, th().accent).clicked() {
                                sh.chime.store(true, Relaxed);
                            }
                        }
                    });
                });
            }
        });
        if !l.real_out.id.is_empty() && sh.out_slots[0].get() != dev_out(&l.real_out) {
            sh.out_slots[0].set(dev_out(&l.real_out));
        }
        if !l.real_mic.id.is_empty() && sh.in_slots[0].get() != dev_mic(&l.real_mic) {
            sh.in_slots[0].set(dev_mic(&l.real_mic));
        }
        let mut now = sh.link.lock().unwrap();
        (now.real_out, now.real_mic) = (l.real_out, l.real_mic);
    }

    fn pick_connection(&mut self, ui: &mut Ui, devices: &Devices) {
        let (can_pc, can_mic, both) = link::abilities(devices);
        title(ui, "Connect to Windows", "OpenVB can sit between your PC and your headset, with nothing else to change.");
        let pc = self.welcome.pc.get_or_insert(can_pc);
        let mic = self.welcome.mic.get_or_insert(can_mic && (both || !can_pc));
        if switch(ui, *pc, "PC sound goes through OpenVB", "Games, music and calls all get a fader. You still hear them on your headset.", can_pc) {
            *pc = !*pc;
            *mic &= both || !*pc;
        }
        ui.add_space(4.0);
        if switch(ui, *mic, "My mic goes through OpenVB", "Friends hear you after noise removal and tone.", can_mic) {
            *mic = !*mic;
            *pc &= both || !*mic;
        }
        ui.add_space(10.0);
        if !can_pc || !can_mic {
            ui.label(
                egui::RichText::new(
                    "To unlock everything here, install Steam or the free VB-CABLE and restart the PC. You can do this later in Settings, under Windows.",
                )
                .color(th().dim),
            );
            ui.hyperlink_to("Get VB-CABLE", "https://vb-audio.com/Cable/");
        } else if !both {
            ui.label(egui::RichText::new("This PC can do one of these at a time. A second virtual cable allows both.").color(th().dim));
        }
        if self.engine.shared.other_mixer.load(Relaxed) {
            ui.label(egui::RichText::new("Voicemeeter is open. Close it before you go on, or the two will fight over your devices.").color(th().warm));
        }
        ui.label(egui::RichText::new("Quitting OpenVB always gives Windows its own devices back.").color(th().dim));
    }
}
