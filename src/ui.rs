//! The mixer window. Level and fader share one channel: the fill is the sound, the
//! bar across it is the gate you drag.
use crate::config::{Config, Look};
use crate::engine::*;
use eframe::egui::{self, pos2, vec2, Align2, Color32, FontFamily, FontId, Rect, Response, Sense, Stroke, Ui};
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::sync::Arc;
use std::time::{Duration, Instant};

const BG: Color32 = Color32::from_rgb(0x1d, 0x1b, 0x19);
const PANEL: Color32 = Color32::from_rgb(0x2d, 0x2a, 0x26);
pub const WELL: Color32 = Color32::from_rgb(0x13, 0x12, 0x10);
pub const EDGE: Color32 = Color32::from_rgb(0x4a, 0x45, 0x3e);
pub const TEXT: Color32 = Color32::from_rgb(0xee, 0xe8, 0xdc);
pub const DIM: Color32 = Color32::from_rgb(0xb0, 0xa7, 0x99);
const FLOW: Color32 = Color32::from_rgb(0x86, 0xb4, 0x5e);
pub const WARM: Color32 = Color32::from_rgb(0xf0, 0xac, 0x45);
pub const HOT: Color32 = Color32::from_rgb(0xe2, 0x5a, 0x48);

pub fn bold(size: f32) -> FontId {
    FontId::new(size, FontFamily::Name("bold".into()))
}
pub fn plain(size: f32) -> FontId {
    FontId::new(size, FontFamily::Proportional)
}

pub struct Window {
    pub engine: Engine,
    pub config: Config,
    saved: Config,
    dirty: Option<Instant>,
    pub strip_meter: [Meter; STRIPS],
    pub out_meter: [Meter; OUTS],
    app_peak: std::collections::HashMap<String, f32>,
    fitted: Option<(usize, usize, Look, bool)>,
    load: f32,
    load_at: Instant,
}

#[derive(Default, Clone, Copy)]
pub struct Meter {
    pub show: [f32; 2],
    pub hold: f32,
    held: f32,
}

impl Meter {
    fn feed(&mut self, m: &[AtomicF32; 2], dt: f32) {
        for (show, m) in self.show.iter_mut().zip(m) {
            let v = m.take();
            let v = if v > 0.0 { (20.0 * v.log10()).max(-60.0) } else { -60.0 };
            *show = v.max(*show - 45.0 * dt).clamp(-60.0, 6.0);
        }
        let top = self.show[0].max(self.show[1]);
        self.held += dt;
        if top >= self.hold || self.held > 1.2 {
            self.hold = top;
            self.held = 0.0;
        }
    }
}

impl Window {
    pub fn new(cc: &eframe::CreationContext) -> Self {
        let mut f = egui::FontDefinitions::empty();
        for (n, b) in [("m", &include_bytes!("../assets/IBMPlexSansCondensed-Medium.ttf")[..]), ("b", &include_bytes!("../assets/IBMPlexSansCondensed-SemiBold.ttf")[..])]
        {
            f.font_data.insert(n.into(), Arc::new(egui::FontData::from_static(b)));
        }
        f.families.insert(FontFamily::Proportional, vec!["m".into()]);
        f.families.insert(FontFamily::Monospace, vec!["m".into()]);
        f.families.insert(FontFamily::Name("bold".into()), vec!["b".into()]);
        cc.egui_ctx.set_fonts(f);
        cc.egui_ctx.set_theme(egui::Theme::Dark);
        cc.egui_ctx.all_styles_mut(|s| {
            for f in s.text_styles.values_mut() {
                *f = plain(14.0);
            }
            s.spacing.item_spacing = vec2(6.0, 5.0);
            s.spacing.button_padding = vec2(8.0, 4.0);
            s.interaction.tooltip_delay = 0.35;
            let v = &mut s.visuals;
            v.panel_fill = BG;
            v.window_fill = PANEL;
            v.window_stroke = Stroke::new(1.0, EDGE);
            v.extreme_bg_color = WELL;
            v.override_text_color = Some(TEXT);
            v.popup_shadow = egui::Shadow::NONE;
            v.window_shadow = egui::Shadow::NONE;
            v.selection.bg_fill = FLOW.gamma_multiply(0.5);
            let r = egui::CornerRadius::same(2);
            for w in [&mut v.widgets.inactive, &mut v.widgets.hovered, &mut v.widgets.active, &mut v.widgets.open, &mut v.widgets.noninteractive] {
                w.corner_radius = r;
                w.expansion = 0.0;
                w.bg_stroke = Stroke::new(1.0, EDGE);
                w.fg_stroke = Stroke::new(1.0, TEXT);
                w.bg_fill = WELL;
                w.weak_bg_fill = WELL;
            }
            v.widgets.hovered.bg_stroke = Stroke::new(1.0, DIM);
            v.window_corner_radius = r;
            v.menu_corner_radius = r;
        });
        let shared = Arc::new(Shared::default());
        shared.visible.store(true, Relaxed);
        let config = Config::load();
        config.apply(&shared);
        Self {
            engine: Engine::start(shared),
            saved: config.clone(),
            config,
            dirty: None,
            strip_meter: [Meter { show: [-60.0; 2], hold: -60.0, held: 0.0 }; STRIPS],
            out_meter: [Meter { show: [-60.0; 2], hold: -60.0, held: 0.0 }; OUTS],
            app_peak: Default::default(),
            fitted: None,
            load: 0.0,
            load_at: Instant::now(),
        }
    }

    fn header(&mut self, ui: &mut Ui) {
        let sh = self.engine.shared.clone();
        if self.load_at.elapsed() > Duration::from_millis(700) {
            self.load = sh.load.get();
            self.load_at = Instant::now();
        }
        ui.horizontal_centered(|ui| {
            ui.label(egui::RichText::new("OpenVB").font(bold(21.0)));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let compact = self.config.look == Look::Compact;
                if !compact && toggle(ui, vec2(84.0, 26.0), "Advanced", self.config.advanced, TEXT).on_hover_text("Tone knobs, solo, mono, delay and stats").clicked() {
                    self.config.advanced = !self.config.advanced;
                    // Solo has no button in the simple view, so don't leave one stuck on.
                    sh.strips.iter().for_each(|s| s.solo.store(false, Relaxed));
                }
                let now = self.config.look;
                egui::ComboBox::from_id_salt("look").width(96.0).selected_text(format!("{now:?}")).show_ui(ui, |ui| {
                    for l in [Look::Console, Look::Channels, Look::Compact] {
                        ui.selectable_value(&mut self.config.look, l, format!("{l:?}"));
                    }
                });
                if compact || !self.config.advanced {
                    return;
                }
                ui.add_space(12.0);
                if ui.button("Restart audio").on_hover_text("Reopen every device and reset the dropout count").clicked() {
                    reopen_all(&sh);
                }
                let keys = sh.hotkeys.load(Relaxed);
                if toggle(ui, vec2(92.0, 26.0), "Mute hotkeys", keys, WARM)
                    .on_hover_text("Ctrl+Alt+F1 to F6 mutes your sources, left to right, from inside any program")
                    .clicked()
                {
                    sh.hotkeys.store(!keys, Relaxed);
                }
                let was = *sh.latency.lock().unwrap();
                let mut lat = was;
                egui::ComboBox::from_id_salt("delay").width(120.0).selected_text(format!("Delay: {}", format!("{was:?}").to_lowercase())).show_ui(ui, |ui| {
                    for (v, tip) in [
                        (Latency::Lowest, "The shortest buffers your sound drivers allow"),
                        (Latency::Balanced, "Short buffers with some spare room"),
                        (Latency::Safe, "Biggest buffers. Use this if you hear crackling"),
                    ] {
                        ui.selectable_value(&mut lat, v, format!("{v:?}")).on_hover_text(tip);
                    }
                });
                if lat != was {
                    *sh.latency.lock().unwrap() = lat;
                    reopen_all(&sh);
                }
                ui.add_space(12.0);
                let drops: u32 = sh.in_slots.iter().map(|s| s.stats.dropouts.load(Relaxed)).chain(sh.out_slots.iter().map(|s| s.stats.dropouts.load(Relaxed))).sum();
                let mut facts = vec![format!("{:.1}% load", self.load * 100.0), format!("{drops} dropout{}", if drops == 1 { "" } else { "s" })];
                if sh.delay_ms.get() > 0.0 {
                    facts.insert(0, format!("{:.0} ms buffered", sh.delay_ms.get()));
                }
                ui.label(egui::RichText::new(facts.join("   ")).color(DIM));
            });
        });
    }

    /// Which source strips are on show.
    pub fn sources(&self) -> Vec<usize> {
        (0..STRIPS).filter(|&i| self.config.strips[i].shown).collect()
    }
    pub fn outputs(&self) -> Vec<usize> {
        (0..OUTS).filter(|&o| self.config.outs[o].shown).collect()
    }

    pub fn add_source(&mut self) {
        if let Some(s) = self.config.strips.iter_mut().find(|s| !s.shown) {
            s.shown = true;
        }
    }
    pub fn add_output(&mut self) {
        if let Some(o) = self.config.outs.iter_mut().find(|o| !o.shown) {
            o.shown = true;
        }
    }

    /// Quiet unless something needs attention; the advanced view always says what's going on.
    pub fn note(&self, ui: &mut Ui, s: &Status, tuned: bool) {
        if self.config.advanced || matches!(s, Status::Waiting(_)) {
            status(ui, s);
        } else {
            ui.label(egui::RichText::new(if tuned { "Tone changed" } else { "" }).color(DIM).size(13.0));
        }
    }
    pub fn tuned(&self, i: usize) -> bool {
        let c = &self.config.strips[i];
        [c.low, c.mid, c.high, c.gate, c.comp, c.pan].iter().any(|v| v.abs() > 0.02) || c.mono
    }

    pub fn source_menu(&mut self, ui: &mut Ui, i: usize, devices: &Devices, apps: &[App]) {
        let sh = self.engine.shared.clone();
        let slot = &sh.in_slots[i];
        let src = slot.get();
        let mut pick = None;
        combo(ui, ("src", i), &short_source(&src), |ui| {
            let mut opt = |ui: &mut Ui, s: Source, label: &str| {
                if ui.selectable_label(src == s, label).clicked() {
                    pick = Some(s);
                    ui.close();
                }
            };
            let remove = ui.button("Remove this source").clicked();
            head(ui, "Microphones and inputs");
            opt(ui, Source::DefaultMic, "Default microphone");
            for d in &devices.mics {
                opt(ui, Source::Mic { id: d.id.clone(), name: d.name.clone() }, &d.name);
            }
            head(ui, "One program");
            for a in apps {
                opt(ui, Source::App(a.exe.clone()), nice(&a.exe));
            }
            if apps.is_empty() {
                ui.label(egui::RichText::new("Programs show up once they play sound").color(DIM));
            }
            head(ui, "PC sound");
            opt(ui, Source::AllPc, "Everything on this PC");
            for d in &devices.outs {
                opt(ui, Source::Playing { id: d.id.clone(), name: d.name.clone() }, &format!("Playing on {}", d.name));
            }
            if remove {
                pick = Some(Source::None);
                ui.close();
            }
        });
        if let Some(s) = pick {
            if s == Source::None {
                self.config.strips[i].shown = false;
                sh.strips[i].reset();
            }
            slot.set(s);
        }
    }

    pub fn output_menu(&mut self, ui: &mut Ui, o: usize, devices: &Devices) {
        let sh = self.engine.shared.clone();
        let slot = &sh.out_slots[o];
        let cur = slot.get();
        let label = match &cur {
            Output::None => "Pick a device".to_string(),
            Output::Default => "Default device".into(),
            Output::Device { name, .. } => name.clone(),
        };
        let mut pick = None;
        combo(ui, ("out", o), &label, |ui| {
            let mut opt = |ui: &mut Ui, s: Output, label: &str| {
                if ui.selectable_label(cur == s, label).clicked() {
                    pick = Some(s);
                    ui.close();
                }
            };
            opt(ui, Output::None, if o == 0 { "Off" } else { "Remove this output" });
            opt(ui, Output::Default, "Default device");
            for d in &devices.outs {
                opt(ui, Output::Device { id: d.id.clone(), name: d.name.clone() }, &d.name);
            }
        });
        if let Some(s) = pick {
            self.config.outs[o].shown = o == 0 || s != Output::None;
            slot.set(s);
        }
    }

    /// Button that sends strip `i` to output `o`. `draw` is the look's own button.
    pub fn route(&self, ui: &mut Ui, i: usize, o: usize, size: egui::Vec2, draw: fn(&mut Ui, egui::Vec2, &str, bool, Color32) -> Response) {
        let p = &self.engine.shared.strips[i];
        let name = &self.config.outs[o].name;
        let stop = p.blocked.load(Relaxed) >> o & 1 == 1;
        let r = draw(ui, size, name, p.routes.load(Relaxed) >> o & 1 == 1 && !stop, WARM);
        if stop {
            ui.painter().line_segment([r.rect.left_center() + vec2(6.0, 0.0), r.rect.right_center() - vec2(6.0, 0.0)], Stroke::new(1.5, HOT));
            r.on_hover_text("Off, because this output plays into this same source and would howl");
        } else if r.on_hover_text(format!("Send this strip to {name}")).clicked() {
            p.routes.fetch_xor(1 << o, Relaxed);
        }
    }

    fn strip(&mut self, ui: &mut Ui, i: usize, devices: &Devices, apps: &[App]) {
        let sh = self.engine.shared.clone();
        let (p, slot) = (&sh.strips[i], &sh.in_slots[i]);
        self.source_menu(ui, i, devices, apps);
        let tuned = self.tuned(i);
        self.note(ui, &slot.status(), tuned);
        ui.add_space(2.0);
        let adv = self.config.advanced;
        if adv {
            bar(ui, "Low", &p.low, -12.0, 12.0, 0.0, Unit::Db);
            bar(ui, "Mid", &p.mid, -12.0, 12.0, 0.0, Unit::Db);
            bar(ui, "High", &p.high, -12.0, 12.0, 0.0, Unit::Db);
            bar(ui, "Gate", &p.gate, 0.0, 1.0, 0.0, Unit::Amount).on_hover_text("Cuts background noise while you aren't talking");
            bar(ui, "Even out", &p.comp, 0.0, 1.0, 0.0, Unit::Amount).on_hover_text("Compressor: quiet parts up, loud parts down");
            bar(ui, "Pan", &p.pan, -1.0, 1.0, 0.0, Unit::Pan);
            ui.add_space(3.0);
        }
        let outs = self.outputs();

        let foot = (outs.len().div_ceil(2) + 1) as f32 * 29.0 + 1.0;
        channel(ui, foot, &p.gain_db, &self.strip_meter[i], p.mute.load(Relaxed));
        let w = (ui.available_width() - 4.0) / 2.0;
        for row in outs.chunks(2) {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 4.0;
                for &o in row {
                    self.route(ui, i, o, vec2(if row.len() == 1 { w * 2.0 + 4.0 } else { w }, 24.0), toggle);
                }
            });
        }
        if !adv {
            flag(ui, vec2(ui.available_width(), 24.0), "Mute", &p.mute, HOT);
            return;
        }
        let w = (ui.available_width() - 8.0) / 3.0;
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 4.0;
            for (name, v, c) in [("Mute", &p.mute, HOT), ("Solo", &p.solo, WARM), ("Mono", &p.mono, TEXT)] {
                flag(ui, vec2(w, 24.0), name, v, c);
            }
        });
    }

    fn output(&mut self, ui: &mut Ui, o: usize, devices: &Devices) {
        let sh = self.engine.shared.clone();
        let (p, slot) = (&sh.outs[o], &sh.out_slots[o]);
        name_box(ui, &mut self.config.outs[o].name);
        self.output_menu(ui, o, devices);
        self.note(ui, &slot.status(), false);
        ui.add_space(2.0);
        channel(ui, 24.0 + 7.0, &p.gain_db, &self.out_meter[o], p.mute.load(Relaxed));
        flag(ui, vec2(ui.available_width(), 24.0), "Mute", &p.mute, HOT);
    }

    fn apps(&mut self, ui: &mut Ui, apps: &[App], dt: f32) {
        let sh = self.engine.shared.clone();
        ui.label(egui::RichText::new("Programs").font(bold(15.0)));
        if apps.is_empty() {
            ui.label(egui::RichText::new("Volume sliders for each program appear here while it plays sound.").color(DIM));
            return;
        }
        egui::ScrollArea::horizontal().auto_shrink([false, true]).show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 8.0;
                for a in apps {
                    let peak = self.app_peak.entry(a.exe.clone()).or_default();
                    *peak = a.peak.max(*peak - 1.5 * dt);
                    let peak = *peak;
                    ui.push_id(&a.exe, |ui| {
                        egui::Frame::NONE.fill(PANEL).inner_margin(8.0).show(ui, |ui| {
                            ui.vertical(|ui| {
                                ui.set_width(182.0);
                                ui.horizontal(|ui| {
                                    let (r, _) = ui.allocate_exact_size(vec2(118.0, 22.0), Sense::hover());
                                    ui.painter().with_clip_rect(r).text(r.left_center(), Align2::LEFT_CENTER, nice(&a.exe), bold(14.0), TEXT);
                                    if toggle(ui, vec2(56.0, 22.0), "Mute", a.mute, HOT).clicked() {
                                        sh.cmds.lock().unwrap().push(Cmd::AppMute(a.exe.clone(), !a.mute));
                                    }
                                });
                                let (r, resp) = ui.allocate_exact_size(vec2(182.0, 22.0), Sense::click_and_drag());
                                let g = ui.painter();
                                g.rect_filled(r, 1.0, WELL);
                                let x = |v: f32| r.left() + r.width() * v.clamp(0.0, 1.0);
                                let c = if a.mute { EDGE } else { FLOW };
                                g.rect_filled(Rect::from_min_max(r.min, pos2(x(peak * a.volume), r.bottom())), 1.0, c);
                                g.rect_filled(
                                    Rect::from_center_size(pos2(x(a.volume).clamp(r.left() + 2.0, r.right() - 2.0), r.center().y), vec2(4.0, r.height())),
                                    0.0,
                                    TEXT,
                                );
                                g.text(r.right_center() - vec2(8.0, 0.0), Align2::RIGHT_CENTER, format!("{:.0}%", a.volume * 100.0), plain(13.0), TEXT);
                                if let (true, Some(m)) = (resp.dragged() || resp.clicked(), resp.interact_pointer_pos()) {
                                    let v = ((m.x - r.left()) / r.width()).clamp(0.0, 1.0);
                                    sh.cmds.lock().unwrap().push(Cmd::AppVolume(a.exe.clone(), v));
                                }
                            });
                        });
                    });
                }
            });
        });
    }
}

/// Tall "+" tile that adds a source or output.
fn add_tile(ui: &mut Ui, r: Rect, what: &str) -> bool {
    let resp = ui.interact(r, ui.scope_id().with(what), Sense::click()).on_hover_cursor(egui::CursorIcon::PointingHand);
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, what));
    let ink = if resp.hovered() || resp.has_focus() { TEXT } else { DIM };
    let g = ui.painter();
    g.rect_stroke(r, 2.0, Stroke::new(1.0, if resp.hovered() { DIM } else { EDGE }), egui::StrokeKind::Inside);
    let c = r.center();
    g.hline(c.x - 8.0..=c.x + 8.0, c.y, Stroke::new(2.0, ink));
    g.vline(c.x, c.y - 8.0..=c.y + 8.0, Stroke::new(2.0, ink));
    resp.on_hover_text(what).clicked()
}

pub fn name_box(ui: &mut Ui, name: &mut String) {
    let edit =
        egui::TextEdit::singleline(name).font(bold(15.0)).text_color(TEXT).frame(egui::Frame::NONE).char_limit(12).margin(vec2(0.0, 0.0)).desired_width(f32::INFINITY);
    ui.add(edit).on_hover_text("Click to rename");
}

const ADD: f32 = 34.0;
const GAP: f32 = 6.0;

/// Window size and minimum for the columns on show.
pub fn window_size(c: &Config) -> (egui::Vec2, egui::Vec2) {
    let (n, m) = (c.strips.iter().filter(|s| s.shown).count(), c.outs.iter().filter(|o| o.shown).count());
    if c.look == Look::Compact {
        let h = 48.0 + (n + m) as f32 * 33.0 + 60.0;
        return (vec2(640.0, h), vec2(600.0, h));
    }
    let need = (n + m) as f32 * (148.0 + GAP) + 2.0 * ADD + 60.0;
    let min = vec2(need.max(if c.advanced { 920.0 } else { 560.0 }), if c.advanced { 640.0 } else { 520.0 });
    (vec2(min.x.max(820.0), if c.advanced { 760.0 } else { 600.0 }), min)
}

fn reopen_all(sh: &Shared) {
    for s in &sh.in_slots {
        s.reopen();
    }
    for s in &sh.out_slots {
        s.reopen();
    }
}

fn nice(exe: &str) -> &str {
    let n = exe.strip_suffix(".exe").or(exe.strip_suffix(".EXE")).unwrap_or(exe);
    if n.eq_ignore_ascii_case("javaw") {
        "Java (Minecraft)"
    } else {
        n
    }
}

pub fn short_source(s: &Source) -> String {
    match s {
        Source::None => "Pick a source".into(),
        Source::DefaultMic => "Default mic".into(),
        Source::Mic { name, .. } => name.split(" (").next().unwrap_or(name).into(),
        Source::AllPc => "All PC sound".into(),
        Source::Playing { name, .. } => name.split(" (").next().unwrap_or(name).into(),
        Source::App(e) => nice(e).into(),
    }
}

fn head(ui: &mut Ui, t: &str) {
    ui.add_space(6.0);
    ui.label(egui::RichText::new(t).color(DIM).font(bold(13.0)));
}

fn combo(ui: &mut Ui, id: impl egui::AsIdSalt, text: &str, body: impl FnOnce(&mut Ui)) {
    let w = ui.available_width();
    egui::ComboBox::from_id_salt(id).width(w).height(420.0).truncate().selected_text(text).show_ui(ui, |ui| {
        ui.set_min_width(290.0);
        body(ui)
    });
}

pub fn status(ui: &mut Ui, s: &Status) {
    let (t, c) = match s {
        Status::Off => ("Off".to_string(), DIM),
        Status::Live { rate, .. } => (format!("On, {:.1} kHz", *rate as f32 / 1000.0), FLOW),
        Status::Waiting(e) => (e.clone(), WARM),
    };
    let r = ui.add(egui::Label::new(egui::RichText::new(&t).color(c).size(13.0)).truncate());
    if matches!(s, Status::Waiting(_)) {
        r.on_hover_text(format!("{t}. Trying again every second."));
    }
}

pub fn toggle(ui: &mut Ui, size: egui::Vec2, text: &str, on: bool, color: Color32) -> Response {
    let (r, resp) = ui.allocate_exact_size(size, Sense::click());
    resp.widget_info(|| egui::WidgetInfo::selected(egui::Role::Button, true, on, text));
    let edge = if resp.hovered() || resp.has_focus() { DIM } else { EDGE };
    let g = ui.painter().with_clip_rect(r);
    if on {
        g.rect_filled(r, 2.0, color);
    } else {
        g.rect(r, 2.0, WELL, Stroke::new(1.0, edge), egui::StrokeKind::Inside);
    }
    let ink = if on { WELL } else { DIM };
    let mut galley = g.layout_no_wrap(text.to_owned(), bold(13.0), ink);
    if galley.size().x > r.width() - 6.0 {
        galley = g.layout_no_wrap(text.to_owned(), bold(11.5), ink);
    }
    let x = (r.center().x - galley.size().x / 2.0).max(r.left() + 2.0);
    g.galley(pos2(x, r.center().y - galley.size().y / 2.0), galley, TEXT);
    resp.on_hover_cursor(egui::CursorIcon::PointingHand)
}

fn flag(ui: &mut Ui, size: egui::Vec2, text: &str, v: &AtomicBool, color: Color32) {
    if toggle(ui, size, text, v.load(Relaxed), color).clicked() {
        v.fetch_xor(true, Relaxed);
    }
}

#[derive(Clone, Copy)]
enum Unit {
    Db,
    Amount,
    Pan,
}

/// Thin horizontal control. Drag sideways or scroll; double-click to reset.
fn bar(ui: &mut Ui, name: &str, v: &AtomicF32, lo: f32, hi: f32, home: f32, unit: Unit) -> Response {
    let (r, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 20.0), Sense::click_and_drag());
    let mut x = v.get();
    if resp.dragged() {
        let fine = if ui.input(|i| i.modifiers.shift) { 0.2 } else { 1.0 };
        x += resp.drag_delta().x / r.width() * (hi - lo) * fine;
    }
    if resp.hovered() {
        x += ui.input(|i| i.smooth_scroll_delta.y) / 800.0 * (hi - lo);
    }
    if resp.double_clicked() {
        x = home;
    }
    v.set(x.clamp(lo, hi));
    let x = v.get();
    let g = ui.painter();
    let at = |v: f32| r.left() + (v - lo) / (hi - lo) * r.width();
    let track = Rect::from_min_max(pos2(r.left(), r.bottom() - 4.0), pos2(r.right(), r.bottom() - 1.0));
    g.rect_filled(track, 0.0, WELL);
    let (a, b) = (at(home).min(at(x)), at(home).max(at(x)));
    let c = if resp.hovered() || resp.dragged() { TEXT } else { FLOW };
    g.rect_filled(Rect::from_min_max(pos2(a, track.top()), pos2(b.max(a + 1.0), track.bottom())), 0.0, c);
    let moved = (x - home).abs() > 0.005 * (hi - lo);
    let val = match unit {
        _ if !moved && !matches!(unit, Unit::Pan) => {
            if matches!(unit, Unit::Db) {
                "0".into()
            } else {
                "off".into()
            }
        }
        Unit::Db => format!("{x:+.1}"),
        Unit::Amount => format!("{:.0}%", x * 100.0),
        Unit::Pan if !moved => "center".into(),
        Unit::Pan => format!("{} {:.0}", if x < 0.0 { "L" } else { "R" }, x.abs() * 100.0),
    };
    let ty = r.top() + 7.0;
    g.text(pos2(r.left(), ty), Align2::LEFT_CENTER, name, plain(13.0), DIM);
    g.text(pos2(r.right(), ty), Align2::RIGHT_CENTER, val, plain(13.0), if moved { TEXT } else { DIM });
    resp.on_hover_cursor(egui::CursorIcon::ResizeHorizontal)
}

/// 0 dB sits at three quarters of the way up, with finer control near the top.
pub fn height(db: f32) -> f32 {
    if db >= -12.0 {
        0.5 + (db + 12.0) / 48.0
    } else {
        0.5 * ((db + 60.0) / 48.0).max(0.0).powf(1.2)
    }
}
pub fn unheight(h: f32) -> f32 {
    if h >= 0.5 {
        (h - 0.5) * 48.0 - 12.0
    } else {
        (h.max(0.0) * 2.0).powf(1.0 / 1.2) * 48.0 - 60.0
    }
}

/// The big fader. Fills whatever height is left after `foot`.
fn channel(ui: &mut Ui, foot: f32, gain: &AtomicF32, m: &Meter, muted: bool) {
    let h = (ui.available_height() - foot).max(90.0);
    let (full, resp) = ui.allocate_exact_size(vec2(ui.available_width(), h), Sense::click_and_drag());
    let r = full.with_max_x(full.right() - 28.0);
    let y = |db: f32| r.bottom() - 9.0 - height(db) * (r.height() - 18.0);
    let mut db = gain.get();
    if resp.dragged() {
        let fine = if ui.input(|i| i.modifiers.shift) { 0.2 } else { 1.0 };
        db = unheight(height(db) - resp.drag_delta().y / (r.height() - 18.0) * fine);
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
    let half = r.width() / 2.0;
    for ch in 0..2 {
        let x0 = r.left() + ch as f32 * half + if ch == 1 { 0.5 } else { 0.0 };
        let x1 = x0 + half - 0.5;
        let lv = m.show[ch];
        if lv <= -59.5 {
            continue;
        }
        for (lo, hi, c) in [(-60.0, -9.0, FLOW), (-9.0, -1.0, WARM), (-1.0, 12.0, HOT)] {
            if lv > lo {
                let bottom = if lo == -60.0 { r.bottom() } else { y(lo) };
                let c = if muted { EDGE } else { c };
                g.rect_filled(Rect::from_min_max(pos2(x0, y(lv.min(hi))), pos2(x1, bottom)), 0.0, c);
            }
        }
    }
    if m.hold > -59.0 {
        g.hline(r.x_range(), y(m.hold), Stroke::new(1.0, DIM));
    }
    for t in [12.0, 0.0, -12.0, -24.0, -40.0] {
        g.hline(r.right() + 2.0..=r.right() + 6.0, y(t), Stroke::new(1.0, EDGE));
        g.text(pos2(full.right(), y(t)), Align2::RIGHT_CENTER, format!("{t:.0}"), plain(12.0), DIM);
    }
    let gate = Rect::from_center_size(pos2(r.center().x, y(db)), vec2(r.width(), 18.0));
    let hot = resp.hovered() || resp.dragged();
    g.rect(gate, 1.0, if hot { TEXT } else { Color32::from_rgb(0xc9, 0xc7, 0xbd) }, Stroke::new(1.0, WELL), egui::StrokeKind::Outside);
    let t = if db <= -59.9 {
        "silent".into()
    } else {
        if db.abs() < 0.05 {
            "0 dB".into()
        } else {
            format!("{db:+.1} dB")
        }
    };
    g.text(gate.center(), Align2::CENTER_CENTER, t, bold(13.0), WELL);
    resp.on_hover_cursor(egui::CursorIcon::ResizeVertical);
}

impl eframe::App for Window {
    fn logic(&mut self, ctx: &egui::Context, _: &mut eframe::Frame) {
        let hidden = ctx.input(|i| i.viewport().minimized == Some(true) || i.viewport().occluded == Some(true));
        self.engine.shared.visible.store(!hidden, Relaxed);
        ctx.request_repaint_after(Duration::from_millis(if hidden { 500 } else { 33 }));

        self.config.capture(&self.engine.shared);
        if self.config != self.saved {
            let t = *self.dirty.get_or_insert_with(Instant::now);
            if t.elapsed() > Duration::from_secs(1) {
                self.config.save();
                self.saved = self.config.clone();
                self.dirty = None;
            }
        }
    }

    fn ui(&mut self, ui: &mut Ui, _: &mut eframe::Frame) {
        let sh = self.engine.shared.clone();
        let dt = ui.input(|i| i.stable_dt).min(0.1);
        for i in 0..STRIPS {
            self.strip_meter[i].feed(&sh.strips[i].meter, dt);
        }
        for o in 0..OUTS {
            self.out_meter[o].feed(&sh.outs[o].meter, dt);
        }
        let devices = sh.devices.lock().unwrap().clone();
        let apps = sh.apps.lock().unwrap().clone();

        let pad = egui::Frame::NONE.fill(BG).inner_margin(egui::Margin::symmetric(12, 6));
        egui::Panel::top("head").exact_size(48.0).show_separator_line(false).frame(pad).show(ui, |ui| self.header(ui));
        let look = self.config.look;
        // Grow the window when a new column or the advanced controls need the room.
        let fit = (self.sources().len(), self.outputs().len(), look, self.config.advanced);
        if self.fitted != Some(fit) {
            let (size, min) = window_size(&self.config);
            let now = ui.ctx().content_rect().size();
            if look == Look::Compact {
                sh.strips.iter().for_each(|s| s.solo.store(false, Relaxed));
            }
            let new_look = self.fitted.is_some_and(|f| (f.2 == Look::Compact) != (look == Look::Compact));
            ui.ctx().send_viewport_cmd(egui::ViewportCommand::MinInnerSize(min));
            if new_look {
                ui.ctx().send_viewport_cmd(egui::ViewportCommand::InnerSize(size));
            } else if now.x < min.x || now.y < min.y {
                ui.ctx().send_viewport_cmd(egui::ViewportCommand::InnerSize(now.max(min)));
            }
            self.fitted = Some(fit);
        }
        if look == Look::Compact {
            egui::CentralPanel::default().frame(pad).show(ui, |ui| self.compact(ui, &devices, &apps));
            return;
        }
        egui::Panel::bottom("apps").exact_size(108.0).show_separator_line(false).frame(pad).show(ui, |ui| self.apps(ui, &apps, dt));
        egui::CentralPanel::default().frame(egui::Frame::NONE.fill(BG).inner_margin(egui::Margin { left: 12, right: 12, top: 0, bottom: 4 })).show(ui, |ui| {
            let area = ui.available_rect_before_wrap();
            let (ins, outs) = (self.sources(), self.outputs());
            let (more_in, more_out) = (ins.len() < STRIPS, outs.len() < OUTS);
            let split = 14.0;
            let adds = [more_in, more_out].iter().filter(|b| **b).count() as f32 * (ADD + GAP);
            let n = (ins.len() + outs.len()) as f32;
            let w = ((area.width() - adds - split - n * GAP + GAP) / n).min(210.0);
            let col = |x: f32, w: f32| Rect::from_min_size(pos2(x, area.top()), vec2(w, area.height()));
            let mut x = area.left();
            for (k, i) in ins.iter().map(|i| (*i, *i)).chain(outs.iter().map(|o| (STRIPS + o, *o))) {
                if k >= STRIPS && Some(&i) == outs.first() {
                    if more_in {
                        if add_tile(ui, col(x, ADD), "Add a source") {
                            self.add_source();
                        }
                        x += ADD + GAP;
                    }
                    // Outputs sit against the right edge.
                    let right = outs.len() as f32 * (w + GAP) - GAP + if more_out { ADD + GAP } else { 0.0 };
                    x = (x + split - GAP).max(area.right() - right);
                }
                let r = col(x, w);
                x += w + GAP;
                ui.painter().rect_filled(r, 2.0, PANEL);
                let mut c = ui.new_child(egui::UiBuilder::new().id_salt(k).max_rect(r.shrink(9.0)));
                c.set_clip_rect(r);
                match (look, k < STRIPS) {
                    (Look::Console, true) => self.console_strip(&mut c, i, &devices, &apps),
                    (Look::Console, false) => self.console_output(&mut c, i, &devices),
                    (_, true) => self.strip(&mut c, i, &devices, &apps),
                    (_, false) => self.output(&mut c, i, &devices),
                }
            }
            if more_out && add_tile(ui, col(x, ADD), "Add an output") {
                self.add_output();
            }
        });
    }

    fn on_exit(&mut self, _: Option<&eframe::glow::Context>) {
        self.config.capture(&self.engine.shared);
        self.config.save();
        self.engine.stop();
    }
}
