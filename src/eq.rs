//! The EQ window: one place to equalize every source and output, with a live picture of the
//! sound, plain names for each slider and ready-made curves.
use crate::config::{fill_eq, EqPreset};
use crate::dsp::{Biquad, Shape};
use crate::engine::*;
use crate::theme::{ink_on, th};
use crate::ui::*;
use eframe::egui::{self, pos2, vec2, Align2, Color32, Rect, Sense, Shape as Draw, Stroke, Ui};
use std::sync::atomic::Ordering::Relaxed;

const FFT: usize = 2048;
const BINS: usize = 120;

#[derive(Default)]
pub struct State {
    /// Sources first, then outputs.
    pub chan: usize,
    name: String,
    spec: Vec<f32>,
    seen: u32,
    still: u32,
    detail: bool,
    /// The slider last pointed at, which the help line talks about.
    hint: usize,
}

#[derive(Clone, Copy, PartialEq)]
enum For {
    Both,
    Mic,
    Audio,
}

/// Name, what it's for, where it fits, a gain for each band, and whether to cut rumble.
const PRESETS: [(&str, &str, For, [f32; BANDS], bool); 14] = [
    ("Flat", "No change", For::Both, [0.0; 6], false),
    ("Clear voice", "Less boom, more words", For::Mic, [0.0, -2.0, 0.0, 3.0, 1.5, 1.0], true),
    ("Radio voice", "Deep and close", For::Mic, [4.0, 1.5, -2.0, 2.0, 2.0, 0.0], false),
    ("Less boomy", "For a mic that's very close", For::Mic, [-5.0, -4.0, 0.0, 1.0, 0.0, 0.0], true),
    ("Less harsh", "Softens sharp S sounds", For::Mic, [0.0, 0.0, 0.0, -2.0, -5.0, -2.0], false),
    ("Thin mic", "Adds body to a small headset mic", For::Mic, [3.0, 4.0, 1.0, -1.0, 0.0, 1.0], false),
    ("Bass boost", "More thump", For::Audio, [6.0, 2.5, 0.0, 0.0, 0.0, 0.0], false),
    ("Less bass", "Quieter through walls", For::Audio, [-7.0, -3.0, 0.0, 0.0, 0.0, 0.0], false),
    ("Music", "Fuller lows and brighter highs", For::Audio, [4.0, 1.0, -1.5, 0.0, 2.0, 3.0], false),
    ("Warm", "Smooth, easy to listen to for hours", For::Audio, [2.5, 2.0, 0.0, -1.0, -2.5, -2.0], false),
    ("Bright", "Crisp and open", For::Audio, [-1.0, -1.0, 0.0, 1.5, 3.0, 4.0], false),
    ("Footsteps", "Quiet game sounds stand out", For::Audio, [-6.0, -3.0, 0.0, 4.0, 5.0, 1.0], false),
    ("Dialog", "Easier to follow movies and streams", For::Audio, [-3.0, -2.0, 1.0, 4.0, 2.0, 0.0], false),
    ("Small speakers", "For laptops and monitors", For::Audio, [-4.0, 3.0, 0.0, 1.0, 2.0, 2.0], false),
];

/// Top of the range, name, what turning it up or down does.
const ZONES: [(f32, &str, &str); 6] = [
    (130.0, "Bass", "Kick drums, explosions, rumble. Up for thump, down if it sounds boomy."),
    (400.0, "Warmth", "Body of voices and guitars. Up if it sounds thin, down if it sounds muddy."),
    (1300.0, "Middle", "Most of the music lives here. Down if it sounds boxy or like a phone."),
    (4000.0, "Voice", "Where words become clear. Up to understand people, down if it's tiring."),
    (8000.0, "Detail", "Footsteps, cymbals and S sounds. Up for crisp, down if it's sharp."),
    (20001.0, "Air", "Sparkle at the very top. Up to open it up, down if you hear hiss."),
];

fn zone(freq: f32) -> usize {
    ZONES.iter().position(|z| freq < z.0).unwrap_or(ZONES.len() - 1)
}

fn curve(gains: [f32; BANDS], cut: bool) -> [Band; BANDS] {
    let mut b = flat_eq();
    for (b, g) in b.iter_mut().zip(gains) {
        (b.gain, b.on) = (g, g != 0.0);
    }
    if cut {
        b[0] = Band { on: true, shape: Shape::LowCut, freq: 80.0, gain: 0.0, q: 0.7 };
    }
    b
}

/// Loudness of each slice of the sound, low to high, in dB.
fn spectrum(samples: &[f32], rate: f32, out: &mut [f32]) {
    let n = samples.len();
    let mut re: Vec<f32> = samples.iter().enumerate().map(|(i, s)| s * (0.5 - 0.5 * (std::f32::consts::TAU * i as f32 / n as f32).cos())).collect();
    let mut im = vec![0f32; n];
    let bits = n.trailing_zeros();
    for i in 0..n {
        let j = i.reverse_bits() >> (usize::BITS - bits);
        if i < j {
            re.swap(i, j);
        }
    }
    let mut len = 2;
    while len <= n {
        let step = -std::f32::consts::TAU / len as f32;
        for k in 0..len / 2 {
            let (s, c) = (step * k as f32).sin_cos();
            for a in (k..n).step_by(len) {
                let b = a + len / 2;
                let (x, y) = (re[b] * c - im[b] * s, re[b] * s + im[b] * c);
                (re[b], im[b]) = (re[a] - x, im[a] - y);
                re[a] += x;
                im[a] += y;
            }
        }
        len *= 2;
    }
    let count = out.len() as f32;
    let hz = |k: f32| 20.0 * 1000f32.powf(k / count);
    for (k, o) in out.iter_mut().enumerate() {
        let (lo, hi) = (hz(k as f32) * n as f32 / rate, hz(k as f32 + 1.0) * n as f32 / rate);
        let (a, b) = ((lo as usize).min(n / 2 - 1), (hi as usize).clamp(lo as usize, n / 2 - 1));
        let top = (a.min(b)..=b).map(|i| re[i].hypot(im[i])).fold(0.0, f32::max);
        *o = 20.0 * (top * 4.0 / n as f32).max(1e-6).log10();
    }
}

impl Window {
    /// Is any EQ band on for this channel?
    pub fn has_eq(&self, chan: usize) -> bool {
        let sh = &self.engine.shared;
        let eq = if chan < STRIPS { &sh.strips[chan].eq } else { &sh.outs[chan - STRIPS].eq };
        let on = eq.lock().unwrap().iter().any(|b| b.on);
        on
    }

    pub fn eq_page(&mut self, ui: &mut Ui) {
        let sh = self.engine.shared.clone();
        let all: Vec<usize> = self.sources().into_iter().chain(self.outputs().into_iter().map(|o| STRIPS + o)).collect();
        if !all.contains(&self.eq.chan) {
            // The main output is the one that changes what you hear.
            self.eq.chan = STRIPS;
        }
        let space = ui.available_size();
        // A short panel puts the sliders beside the graph; a tall one puts them under it.
        let beside = space.y < 470.0 && space.x > 560.0;
        let roomy = space.y > 560.0;
        let mut go = None;
        if roomy {
            // Everything there is to equalize, one click apart.
            ui.horizontal_wrapped(|ui| {
                for c in all {
                    let name = self.chan_name(c);
                    let w = (name.chars().count() as f32 * 7.5 + 22.0).clamp(56.0, 170.0);
                    let r = toggle(ui, vec2(w, 26.0), &name, self.eq.chan == c, th().accent);
                    if self.has_eq(c) {
                        ui.painter().circle_filled(r.rect.right_top() + vec2(-6.0, 6.0), 3.0, th().flow);
                    }
                    if r.clicked() {
                        go = Some(c);
                    }
                }
            });
        }
        let chan = self.eq.chan;
        sh.scope.target.store(chan as u32 + 1, Relaxed);
        let (slot, gen) = if chan < STRIPS { (&sh.strips[chan].eq, &sh.strips[chan].fine_gen) } else { (&sh.outs[chan - STRIPS].eq, &sh.outs[chan - STRIPS].eq_gen) };
        let mut bands = *slot.lock().unwrap();
        let before = bands;
        let mic = chan < STRIPS && !self.config.strips[chan].is_audio();
        let detail = self.eq.detail;
        let mut drop = None;
        ui.horizontal_wrapped(|ui| {
            if !roomy {
                let names: Vec<(usize, String)> =
                    self.sources().into_iter().chain(self.outputs().into_iter().map(|o| STRIPS + o)).map(|c| (c, self.chan_name(c))).collect();
                egui::ComboBox::from_id_salt("eq of").width(124.0).truncate().selected_text(self.chan_name(chan)).show_ui(ui, |ui| {
                    for (c, n) in names {
                        let n = if self.has_eq(c) { format!("{n}, EQ on") } else { n };
                        if ui.selectable_label(c == chan, n).clicked() {
                            go = Some(c);
                        }
                    }
                });
            }
            let list: Vec<(String, &str, [Band; BANDS], bool)> = PRESETS
                .iter()
                .filter(|p| p.2 != if mic { For::Audio } else { For::Mic })
                .map(|p| (p.0.to_string(), p.1, curve(p.3, p.4), false))
                .chain(self.config.eqs.iter().map(|p| (p.name.clone(), "Yours. Right-click to delete it.", fill_eq(&p.bands), true)))
                .collect();
            if roomy {
                for (name, about, c, yours) in &list {
                    let w = (name.chars().count() as f32 * 7.0 + 18.0).min(180.0);
                    let r = toggle(ui, vec2(w, 24.0), name, *c == bands, th().accent).on_hover_text(*about);
                    if r.clicked() {
                        bands = *c;
                    }
                    if *yours {
                        r.context_menu(|ui| {
                            if ui.button(format!("Delete {name}")).clicked() {
                                drop = Some(name.clone());
                                ui.close();
                            }
                        });
                    }
                }
            } else {
                let now = list.iter().find(|p| p.2 == bands).map_or("Custom", |p| p.0.as_str());
                egui::ComboBox::from_id_salt("eq preset").width(124.0).height(400.0).selected_text(now).show_ui(ui, |ui| {
                    for (name, about, c, _) in &list {
                        if ui.selectable_label(*c == bands, name).on_hover_text(*about).clicked() {
                            bands = *c;
                        }
                    }
                });
            }
            let hold = toggle(ui, vec2(104.0, 24.0), "Hold for no EQ", false, th().accent)
                .on_hover_text("Hold it down to hear the sound without the EQ, then let go to compare");
            sh.eq_skip.store(if hold.is_pointer_button_down_on() { chan as u32 + 1 } else { 0 }, Relaxed);
            if toggle(ui, vec2(50.0, 24.0), "Reset", false, th().accent).clicked() {
                bands = flat_eq();
            }
            if toggle(ui, vec2(56.0, 24.0), if detail { "Simple" } else { "Details" }, detail, th().accent)
                .on_hover_text("Choose the shape, exact pitch and width of each band")
                .clicked()
            {
                self.eq.detail = !detail;
            }
            let r = toggle(ui, vec2(46.0, 24.0), "Save", false, th().accent).on_hover_text("Keep this curve as a preset");
            egui::Popup::menu(&r).close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside).show(|ui| {
                ui.horizontal(|ui| {
                    ui.add(egui::TextEdit::singleline(&mut self.eq.name).hint_text("Name this curve").char_limit(22).desired_width(140.0));
                    let name = self.eq.name.trim().to_string();
                    if ui.add_enabled(!name.is_empty(), egui::Button::new("Save")).clicked() {
                        self.config.eqs.retain(|p| p.name != name);
                        self.config.eqs.push(EqPreset { name, bands: bands.to_vec() });
                        self.eq.name.clear();
                        ui.close();
                    }
                });
            });
        });
        if let Some(name) = drop {
            self.config.eqs.retain(|p| p.name != name);
        }
        ui.add_space(4.0);

        self.listen(&sh);
        let rate = sh.rate.load(Relaxed) as f32;
        let knobs = if chan < STRIPS { [sh.strips[chan].low.get(), sh.strips[chan].mid.get(), sh.strips[chan].high.get()] } else { [0.0; 3] };
        let space = ui.available_size();
        let help = |w: &Self| {
            let mut t = format!("{}. {}", ZONES[w.eq.hint].1, ZONES[w.eq.hint].2);
            if knobs.iter().any(|k| k.abs() > 0.05) {
                t += " The curve includes this source's Low, Mid and High knobs.";
            }
            egui::Label::new(egui::RichText::new(t).color(th().dim).size(13.0)).truncate()
        };
        let extra = if chan >= STRIPS && (roomy || !beside) { 30.0 } else { 0.0 };
        if beside {
            let h = (space.y - 24.0).max(110.0);
            ui.horizontal_top(|ui| {
                ui.spacing_mut().item_spacing.x = 8.0;
                let side = if detail { 400.0f32.min(space.x * 0.55) } else { (space.x * 0.42).clamp(250.0, 460.0) };
                graph(ui, vec2(space.x - side - 8.0, h), &mut bands, rate, &self.eq.spec, knobs, &mut self.eq.hint);
                ui.allocate_ui(vec2(side, h), |ui| {
                    egui::ScrollArea::both().auto_shrink([false, false]).show(ui, |ui| {
                        if detail {
                            ui.vertical(|ui| {
                                band_rows(ui, &mut bands);
                                if chan >= STRIPS {
                                    self.output_effects(ui, chan - STRIPS);
                                }
                            });
                        } else {
                            sliders(ui, &mut bands, &mut self.eq.hint, h);
                        }
                    });
                });
            });
            ui.add(help(self));
        } else {
            egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
                let low = if detail { 180.0 } else { 140.0 };
                let h = (space.y - low - extra - 40.0).max(120.0);
                graph(ui, vec2(space.x, h), &mut bands, rate, &self.eq.spec, knobs, &mut self.eq.hint);
                ui.add_space(2.0);
                ui.add(help(self));
                if detail {
                    egui::ScrollArea::horizontal().show(ui, |ui| ui.vertical(|ui| band_rows(ui, &mut bands)));
                } else {
                    sliders(ui, &mut bands, &mut self.eq.hint, 140.0);
                }
                if chan >= STRIPS {
                    ui.add_space(4.0);
                    self.output_effects(ui, chan - STRIPS);
                }
            });
        }
        if let Some(c) = go {
            self.eq.chan = c;
            self.eq.spec.clear();
        }
        if bands != before {
            *slot.lock().unwrap() = bands;
            gen.fetch_add(1, Relaxed);
        }
    }

    /// Take the newest sound and let the picture fall gently.
    fn listen(&mut self, sh: &Shared) {
        let s = &mut self.eq;
        let at = sh.scope.at.load(Relaxed);
        s.still = if at == s.seen { s.still + 1 } else { 0 };
        s.seen = at;
        let mut now = vec![-120.0; BINS];
        if s.still < 6 {
            let mut buf = [0f32; FFT];
            sh.scope.read(&mut buf);
            spectrum(&buf, sh.rate.load(Relaxed) as f32, &mut now);
        }
        if s.spec.len() != BINS {
            s.spec = now;
        } else {
            for (a, b) in s.spec.iter_mut().zip(now) {
                *a = if b > *a { *a + (b - *a) * 0.6 } else { (*a - 1.6).max(b) };
            }
        }
    }

    fn output_effects(&mut self, ui: &mut Ui, o: usize) {
        let p = &self.engine.shared.clone().outs[o];
        ui.horizontal(|ui| {
            ui.label(egui::RichText::new("Delay").color(th().dim));
            let mut d = p.delay_ms.get();
            ui.add(egui::DragValue::new(&mut d).range(0.0..=500.0).speed(0.5).suffix(" ms").max_decimals(1))
                .on_hover_text("Holds this output back to line it up with a slower one, such as Bluetooth");
            p.delay_ms.set(d);
            for (n, a) in [("Reverb", &p.reverb), ("Echo", &p.echo)] {
                let mut v = a.get() * 100.0;
                ui.add_space(12.0);
                ui.label(egui::RichText::new(n).color(th().dim));
                ui.add(egui::DragValue::new(&mut v).range(0.0..=100.0).speed(0.5).suffix("%").max_decimals(0));
                a.set(v / 100.0);
            }
        });
        ui.add_space(4.0);
    }
}

/// Sliders reach 12 dB either way, or as far as the band already goes.
fn within(db: f32, now: f32) -> f32 {
    db.clamp(now.min(-12.0), now.max(12.0))
}

/// One named slider for each band.
fn sliders(ui: &mut Ui, bands: &mut [Band; BANDS], hint: &mut usize, h: f32) {
    let gap = if ui.available_width() < 400.0 { 3.0 } else { 6.0 };
    let w = ((ui.available_width() - 5.0 * gap) / 6.0).max(36.0);
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = gap;
        for b in bands.iter_mut() {
            let (r, resp) = ui.allocate_exact_size(vec2(w, h), Sense::click_and_drag());
            let t = th();
            let g = ui.painter();
            let z = zone(b.freq);
            let hot = resp.hovered() || resp.dragged();
            if hot {
                *hint = z;
            }
            g.rect_filled(r, crate::theme::ROUND, t.bg);
            let track = Rect::from_x_y_ranges(r.center().x - 3.0..=r.center().x + 3.0, r.top() + 26.0..=r.bottom() - 24.0);
            let reach = track.height() / 2.0;
            let mut db = b.gain;
            if resp.dragged() {
                let fine = if ui.input(|i| i.modifiers.shift) { 0.2 } else { 1.0 };
                db -= resp.drag_delta().y / reach * 12.0 * fine;
            }
            if resp.hovered() {
                db += ui.input(|i| i.smooth_scroll_delta.y) / 60.0;
            }
            if resp.double_clicked() {
                db = 0.0;
            }
            db = within(db, b.gain);
            if db != b.gain {
                if b.shape.cuts() {
                    b.shape = if b.shape == Shape::LowCut { Shape::LowShelf } else { Shape::HighShelf };
                }
                b.gain = db;
                b.on = db != 0.0;
            }
            let shown = if b.on { b.gain } else { 0.0 };
            let y = track.center().y - (shown / 12.0).clamp(-1.0, 1.0) * reach;
            g.rect_filled(track, 3.0, t.well);
            g.hline(r.center().x - 11.0..=r.center().x + 11.0, track.center().y, Stroke::new(1.0, t.edge));
            g.rect_filled(Rect::from_x_y_ranges(track.x_range(), y.min(track.center().y)..=y.max(track.center().y)), 3.0, t.accent);
            let cap = Rect::from_center_size(pos2(r.center().x, y), vec2(46.0f32.min(w - 2.0), 20.0));
            g.rect(cap, crate::theme::ROUND, t.cap, Stroke::new(1.0, if hot { t.accent } else { t.well }), egui::StrokeKind::Outside);
            let text = if b.on && b.shape.cuts() {
                "cut".into()
            } else if shown.abs() < 0.05 {
                "0".into()
            } else {
                format!("{shown:+.1}")
            };
            g.text(cap.center(), Align2::CENTER_CENTER, text, bold(13.0), ink_on(t.cap));
            g.text(pos2(r.center().x, r.top() + 13.0), Align2::CENTER_CENTER, ZONES[z].1, bold(13.0), if hot { t.text } else { t.dim });
            let hz = if b.freq >= 1000.0 { format!("{:.1} kHz", b.freq / 1000.0) } else { format!("{:.0} Hz", b.freq) };
            g.text(pos2(r.center().x, r.bottom() - 11.0), Align2::CENTER_CENTER, hz.replace(".0 k", " k"), plain(12.0), t.dim);
            resp.widget_info(|| egui::WidgetInfo::slider(true, shown as f64, ZONES[z].1));
            resp.on_hover_cursor(egui::CursorIcon::ResizeVertical);
        }
    });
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
                ui.label(egui::RichText::new(ZONES[zone(b.freq)].1).color(th().dim));
            });
        });
    }
}

/// The live sound, the curve over it, and a numbered point to drag for each band.
fn graph(ui: &mut Ui, size: egui::Vec2, bands: &mut [Band; BANDS], rate: f32, spec: &[f32], knobs: [f32; 3], hint: &mut usize) {
    let (r, back) = ui.allocate_exact_size(size, Sense::hover());
    let t = th();
    let x_of = |f: f32| r.left() + (f / 20.0).ln() / 1000f32.ln() * r.width();
    let f_of = |x: f32| 20.0 * 1000f32.powf(((x - r.left()) / r.width()).clamp(0.0, 1.0));
    let y_of = |db: f32| r.center().y + 6.0 - db / 20.0 * (r.height() / 2.0 - 12.0);
    let g = ui.painter().with_clip_rect(r);
    g.rect_filled(r, crate::theme::ROUND, t.well);
    let mouse = back.hover_pos();
    if let Some(m) = mouse {
        *hint = zone(f_of(m.x));
    }
    let mut left = r.left();
    for (k, z) in ZONES.iter().enumerate() {
        let right = x_of(z.0.min(20000.0));
        let on = k == *hint;
        if on {
            g.rect_filled(Rect::from_x_y_ranges(left..=right, r.y_range()), 0.0, t.unlit.gamma_multiply(0.5));
        }
        if k > 0 {
            g.vline(left, r.y_range(), Stroke::new(1.0, t.unlit));
        }
        g.text(pos2((left + right) / 2.0, r.top() + 12.0), Align2::CENTER_CENTER, z.1, bold(12.0), if on { t.text } else { t.dim });
        left = right;
    }
    for (f, n) in [(50.0, "50"), (100.0, "100"), (200.0, "200"), (500.0, "500"), (1000.0, "1k"), (2000.0, "2k"), (5000.0, "5k"), (10000.0, "10k")] {
        g.text(pos2(x_of(f), r.bottom() - 8.0), Align2::CENTER_CENTER, n, plain(11.0), t.dim);
    }
    for db in [-12.0, 0.0, 12.0] {
        g.hline(r.x_range(), y_of(db), Stroke::new(1.0, if db == 0.0 { t.edge } else { t.unlit }));
    }
    for (db, n) in [(12.0, "louder"), (-12.0, "quieter")] {
        g.text(pos2(r.left() + 5.0, y_of(db) - 7.0), Align2::LEFT_CENTER, n, plain(11.0), t.dim);
    }
    // The sound itself, as bars from the floor up.
    let w = r.width() / spec.len().max(1) as f32;
    for (k, db) in spec.iter().enumerate() {
        let h = ((db + 84.0) / 78.0).clamp(0.0, 1.0) * (r.height() - 26.0);
        if h > 1.0 {
            let x = r.left() + k as f32 * w;
            g.rect_filled(Rect::from_min_max(pos2(x, r.bottom() - h), pos2(x + w - 1.0, r.bottom())), 0.0, t.flow.gamma_multiply(0.35));
        }
    }
    let filter = |shape, freq, q, gain| {
        let mut b = Biquad::default();
        b.set(shape, rate, freq, q, gain);
        b
    };
    let mut on: Vec<Biquad> = bands.iter().filter(|b| b.on).map(|b| filter(b.shape, b.freq, b.q, b.gain)).collect();
    // The Low, Mid and High knobs shape the same sound, so show them too.
    for (gain, (shape, freq)) in knobs.into_iter().zip([(Shape::LowShelf, 120.0), (Shape::Peak, 1200.0), (Shape::HighShelf, 6000.0)]) {
        if gain.abs() > 0.05 {
            on.push(filter(shape, freq, 0.7, gain));
        }
    }
    let steps = (r.width() / 3.0) as usize;
    let line: Vec<egui::Pos2> = (0..=steps)
        .map(|i| {
            let x = r.left() + i as f32 * r.width() / steps as f32;
            pos2(x, y_of(on.iter().map(|q| q.response(rate, f_of(x).min(rate * 0.49))).sum::<f32>().clamp(-40.0, 40.0)))
        })
        .collect();
    let fill = t.accent.gamma_multiply(0.22);
    for p in line.windows(2) {
        let zero = y_of(0.0);
        if (p[0].y - zero).abs() > 0.5 || (p[1].y - zero).abs() > 0.5 {
            g.add(Draw::Mesh(std::sync::Arc::new(quad([p[0], p[1], pos2(p[1].x, zero), pos2(p[0].x, zero)], fill))));
        }
    }
    g.add(Draw::line(line, Stroke::new(2.5, t.accent)));
    for (k, b) in bands.iter_mut().enumerate() {
        let c = pos2(x_of(b.freq), y_of(if b.shape.cuts() || !b.on { 0.0 } else { b.gain }));
        let resp = ui.interact(Rect::from_center_size(c, vec2(24.0, 24.0)), ui.scope_id().with(("dot", k)), Sense::click_and_drag());
        if resp.dragged() {
            if let Some(m) = resp.interact_pointer_pos() {
                b.freq = f_of(m.x);
                b.gain = ((y_of(0.0) - m.y) / (r.height() / 2.0 - 12.0) * 20.0).clamp(-18.0, 18.0);
                b.on = true;
                *hint = zone(b.freq);
            }
        }
        if resp.hovered() {
            let s = ui.input(|i| i.smooth_scroll_delta.y);
            b.q = (b.q * (1.0 + s / 300.0)).clamp(0.2, 10.0);
        }
        if resp.double_clicked() {
            (b.gain, b.on) = (0.0, false);
        }
        let fill = if b.on { t.accent } else { t.panel };
        g.circle(c, 10.0, fill, Stroke::new(1.5, if resp.hovered() || resp.dragged() { t.text } else { t.dim }));
        g.text(c, Align2::CENTER_CENTER, k + 1, bold(12.0), if b.on { ink_on(fill) } else { t.dim });
        resp.on_hover_cursor(egui::CursorIcon::Grab).on_hover_text("Drag it. Scroll to make it wider or narrower, double-click to clear it.");
    }
}

fn quad(p: [egui::Pos2; 4], c: Color32) -> egui::Mesh {
    let mut m = egui::Mesh::default();
    p.iter().for_each(|p| m.colored_vertex(*p, c));
    m.add_triangle(0, 1, 2);
    m.add_triangle(0, 2, 3);
    m
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn spectrum_finds_the_note() {
        for hz in [100.0, 1000.0, 8000.0f32] {
            let s: Vec<f32> = (0..FFT).map(|i| (std::f32::consts::TAU * hz * i as f32 / 48000.0).sin() * 0.5).collect();
            let mut out = vec![0.0; BINS];
            spectrum(&s, 48000.0, &mut out);
            let top = (0..BINS).max_by(|a, b| out[*a].total_cmp(&out[*b])).unwrap();
            let found = 20.0 * 1000f32.powf((top as f32 + 0.5) / BINS as f32);
            assert!((found / hz).log2().abs() < 0.35, "{hz} Hz showed up at {found}");
            assert!((out[top] + 6.0).abs() < 2.0, "{} dB", out[top]);
        }
    }

    #[test]
    fn sliders_go_both_ways_and_leave_presets_alone() {
        for g in [-7.0, -2.0, 0.0, 3.0, 15.0] {
            assert_eq!(within(g, g), g);
        }
        assert_eq!((within(-20.0, 0.0), within(20.0, 0.0)), (-12.0, 12.0));
    }

    #[test]
    fn presets_do_what_they_say() {
        let at = |name: &str, hz: f32| {
            let p = PRESETS.iter().find(|p| p.0 == name).unwrap();
            curve(p.3, p.4)
                .iter()
                .filter(|b| b.on)
                .map(|b| {
                    let mut q = Biquad::default();
                    q.set(b.shape, 48000.0, b.freq, b.q, b.gain);
                    q.response(48000.0, hz)
                })
                .sum::<f32>()
        };
        assert!(at("Flat", 500.0) == 0.0);
        assert!(at("Bass boost", 50.0) > 4.0 && at("Bass boost", 3000.0).abs() < 0.5);
        assert!(at("Clear voice", 30.0) < -10.0 && at("Clear voice", 2500.0) > 2.0);
        assert!(at("Footsteps", 5000.0) > 4.0 && at("Footsteps", 50.0) < -4.0);
        for p in PRESETS {
            for k in 0..100 {
                assert!(at(p.0, 20.0 * 1000f32.powf(k as f32 / 100.0)) < 9.0, "{} is too loud", p.0);
            }
        }
    }
}
