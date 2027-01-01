//! One-click sound presets.
use crate::ai;
use crate::config::fill_eq;
use crate::engine::*;
use crate::fx::Cleaner;
use crate::theme::{ink_on, th};
use crate::ui::*;
use crate::voice::{chain, Sound, SOUNDS};
use eframe::egui::{self, vec2, Align2, CursorIcon, Sense, Stroke, StrokeKind, Ui};
use serde::{Deserialize, Serialize};
use std::sync::atomic::Ordering::Relaxed;

/// A mic's sound, as saved from the mixer.
#[derive(Serialize, Deserialize, Clone, PartialEq, Debug, Default)]
#[serde(default)]
pub struct MicMix {
    pub noise: f32,
    pub even: f32,
    pub level: f32,
    pub deess: f32,
    pub warm: f32,
    pub limit: f32,
    /// Low, mid and high tone knobs.
    pub tone: [f32; 3],
    pub eq: Vec<Band>,
}

/// How everything sounds. Devices, routes, mutes, faders and names are never part of it.
#[derive(Serialize, Deserialize, Clone, PartialEq, Debug, Default)]
#[serde(default)]
pub struct Scene {
    pub name: String,
    /// EQ gains for the outputs, except a chat mic.
    pub out_eq: [f32; BANDS],
    /// The exact output EQ, for saved presets. Empty means use `out_eq`.
    pub out_bands: Vec<Band>,
    /// Evening out and limit for everything that isn't a mic.
    pub app_even: f32,
    pub app_limit: f32,
    /// A ready-made mic sound, by name.
    pub mic: Option<String>,
    /// A saved mic sound. With neither, mics are left alone.
    pub mine: Option<MicMix>,
}

#[derive(Default)]
pub struct State {
    /// What was there before the last pick.
    undo: Option<Before>,
    /// The name being typed for a new preset.
    name: String,
}

struct Ready {
    name: &'static str,
    about: &'static str,
    out_eq: [f32; BANDS],
    app_even: f32,
    app_limit: f32,
    mic: Option<&'static str>,
}

impl Ready {
    fn scene(&self) -> Scene {
        Scene { name: self.name.into(), out_eq: self.out_eq, app_even: self.app_even, app_limit: self.app_limit, mic: self.mic.map(Into::into), ..Default::default() }
    }
}

const fn ready(name: &'static str, about: &'static str, out_eq: [f32; BANDS], app_even: f32, app_limit: f32, mic: Option<&'static str>) -> Ready {
    Ready { name, about, out_eq, app_even, app_limit, mic }
}

const READY: [Ready; 8] = [
    ready("Everyday", "Flat, nothing added", [0.0; BANDS], 0.0, 0.0, None),
    ready("Gaming", "Footsteps and detail", [-4.0, -2.0, 0.0, 3.0, 2.5, 0.0], 0.2, 0.1, Some("Gaming")),
    ready("Music", "Fuller lows, bright highs", [3.0, 1.0, -1.0, 0.0, 1.0, 2.5], 0.0, 0.0, None),
    ready("Movies", "Big lows, clear dialog", [3.0, 1.0, 0.0, 2.5, 0.5, 0.0], 0.25, 0.1, None),
    ready("Late night", "Quiet, even, less bass", [-5.0, -2.5, 0.0, 1.5, 0.0, -1.0], 0.7, 0.35, None),
    ready("Voice chat", "Words come first", [-4.0, -2.0, 0.0, 3.0, 2.0, 0.0], 0.3, 0.1, Some("Natural")),
    ready("Streaming", "Apps at a steady level", [0.0; BANDS], 0.5, 0.15, Some("Podcast")),
    ready("Bass boost", "More thump", [4.5, 2.0, 0.0, 0.0, 0.0, 0.0], 0.0, 0.0, None),
];

/// The sources and outputs a preset reaches.
struct Rig {
    mics: Vec<usize>,
    apps: Vec<usize>,
    outs: Vec<usize>,
}

impl Rig {
    /// Sort the shown sources, and leave out outputs that feed a chat.
    fn new(sh: &Shared, strips: &[usize], outs: &[(usize, &str)]) -> Rig {
        let (mut mics, mut apps) = (vec![], vec![]);
        for &i in strips {
            match sh.in_slots[i].get() {
                Source::None => {}
                Source::DefaultMic | Source::Mic { .. } => mics.push(i),
                _ => apps.push(i),
            }
        }
        let outs = outs.iter().filter(|(_, n)| !n.to_lowercase().contains("mic")).map(|o| o.0).collect();
        Rig { mics, apps, outs }
    }
}

/// Every value a preset changed, so it can be put back.
struct Before {
    outs: Vec<(usize, [Band; BANDS])>,
    apps: Vec<(usize, [f32; 2])>,
    mics: Vec<(usize, MicMix, Cleaner)>,
}

fn gains_eq(gains: [f32; BANDS]) -> [Band; BANDS] {
    let mut b = flat_eq();
    for (b, g) in b.iter_mut().zip(gains) {
        (b.gain, b.on) = (g, g != 0.0);
    }
    b
}

fn out_bands(s: &Scene) -> [Band; BANDS] {
    if s.out_bands.is_empty() {
        gains_eq(s.out_eq)
    } else {
        fill_eq(&s.out_bands)
    }
}

/// What the scene wants a mic to be, if it cares.
fn mic_of(s: &Scene) -> Option<MicMix> {
    let named = |w: &Sound| MicMix { noise: w.noise, even: w.even, level: w.level, deess: w.deess, warm: w.warm, limit: 0.05, tone: [0.0; 3], eq: chain(w.eq).to_vec() };
    match &s.mic {
        Some(n) => SOUNDS.iter().find(|w| w.name == n).map(named),
        None => s.mine.clone(),
    }
}

fn read_mic(p: &StripParams) -> MicMix {
    MicMix {
        noise: p.denoise.get(),
        even: p.comp.get(),
        level: p.level.get(),
        deess: p.deess.get(),
        warm: p.warm.get(),
        limit: p.limit.get(),
        tone: [p.low.get(), p.mid.get(), p.high.get()],
        eq: p.eq.lock().unwrap().to_vec(),
    }
}

fn write_mic(p: &StripParams, m: &MicMix) {
    for (v, x) in [(&p.denoise, m.noise), (&p.comp, m.even), (&p.level, m.level), (&p.deess, m.deess), (&p.warm, m.warm), (&p.limit, m.limit)] {
        v.set(x);
    }
    for (v, x) in [&p.low, &p.mid, &p.high].into_iter().zip(m.tone) {
        v.set(x);
    }
    *p.eq.lock().unwrap() = fill_eq(&m.eq);
    p.fine_gen.fetch_add(1, Relaxed);
}

fn write_out(p: &OutParams, eq: [Band; BANDS]) {
    *p.eq.lock().unwrap() = eq;
    p.eq_gen.fetch_add(1, Relaxed);
}

fn apply(sh: &Shared, rig: &Rig, s: &Scene) -> Before {
    let mic = mic_of(s);
    let before = Before {
        outs: rig.outs.iter().map(|&o| (o, *sh.outs[o].eq.lock().unwrap())).collect(),
        apps: rig.apps.iter().map(|&i| (i, [sh.strips[i].comp.get(), sh.strips[i].limit.get()])).collect(),
        mics: match mic {
            Some(_) => rig.mics.iter().map(|&i| (i, read_mic(&sh.strips[i]), sh.strips[i].cleaner.lock().unwrap().clone())).collect(),
            None => vec![],
        },
    };
    for &o in &rig.outs {
        write_out(&sh.outs[o], out_bands(s));
    }
    for &i in &rig.apps {
        sh.strips[i].comp.set(s.app_even);
        sh.strips[i].limit.set(s.app_limit);
    }
    if let Some(m) = mic {
        // The ready-made sounds are tuned for the studio cleaner.
        let studio = s.mic.is_some() && ai::ready(sh, ai::VOICE);
        for &i in &rig.mics {
            write_mic(&sh.strips[i], &m);
            if studio {
                *sh.strips[i].cleaner.lock().unwrap() = Cleaner::Studio;
            }
        }
    }
    before
}

fn undo(sh: &Shared, b: &Before) {
    for &(o, eq) in &b.outs {
        write_out(&sh.outs[o], eq);
    }
    for &(i, [even, limit]) in &b.apps {
        sh.strips[i].comp.set(even);
        sh.strips[i].limit.set(limit);
    }
    for (i, m, cleaner) in &b.mics {
        *sh.strips[*i].cleaner.lock().unwrap() = cleaner.clone();
        write_mic(&sh.strips[*i], m);
    }
}

/// Whether everything the preset sets still has its values.
fn matches(sh: &Shared, rig: &Rig, s: &Scene) -> bool {
    let eq = out_bands(s);
    let mic = mic_of(s);
    rig.outs.iter().all(|&o| *sh.outs[o].eq.lock().unwrap() == eq)
        && rig.apps.iter().all(|&i| sh.strips[i].comp.get() == s.app_even && sh.strips[i].limit.get() == s.app_limit)
        && mic.is_none_or(|m| rig.mics.iter().all(|&i| read_mic(&sh.strips[i]) == m))
}

/// A preset holding what's set now, taken from the first output, app and mic.
fn capture(sh: &Shared, rig: &Rig, name: &str) -> Scene {
    let eq = rig.outs.first().map_or_else(flat_eq, |&o| *sh.outs[o].eq.lock().unwrap());
    let app = rig.apps.first().map(|&i| &sh.strips[i]);
    Scene {
        name: name.into(),
        out_eq: std::array::from_fn(|k| if eq[k].on { eq[k].gain } else { 0.0 }),
        out_bands: eq.to_vec(),
        app_even: app.map_or(0.0, |p| p.comp.get()),
        app_limit: app.map_or(0.0, |p| p.limit.get()),
        mic: None,
        mine: rig.mics.first().map(|&i| read_mic(&sh.strips[i])),
    }
}

fn taken(name: &str) -> bool {
    READY.iter().any(|r| r.name.eq_ignore_ascii_case(name))
}

/// One preset. Returns the click and the right-click.
fn tile(ui: &mut Ui, width: f32, name: &str, about: &str, on: bool) -> egui::Response {
    let (r, resp) = ui.allocate_exact_size(vec2(width, 66.0), Sense::click());
    resp.widget_info(|| egui::WidgetInfo::selected(egui::Role::Button, true, on, name));
    let hot = resp.hovered() || resp.has_focus();
    let (fill, ink, soft) = if on { (th().accent, ink_on(th().accent), ink_on(th().accent)) } else { (th().bg, th().text, th().dim) };
    let edge = match (on, hot) {
        (true, true) => th().text,
        (true, false) | (false, true) => th().accent,
        _ => th().edge,
    };
    ui.painter().rect(r, 8.0, fill, Stroke::new(1.0, edge), StrokeKind::Inside);
    let g = ui.painter().with_clip_rect(r.shrink2(vec2(8.0, 0.0)));
    g.text(r.min + vec2(12.0, 12.0), Align2::LEFT_TOP, name, bold(14.5), ink);
    g.text(r.min + vec2(12.0, 38.0), Align2::LEFT_TOP, about, plain(13.0), soft);
    resp.on_hover_cursor(CursorIcon::PointingHand)
}

impl Window {
    fn rig(&self) -> Rig {
        let outs = self.outputs();
        let named: Vec<(usize, &str)> = outs.iter().map(|&o| (o, self.config.outs[o].name.as_str())).collect();
        Rig::new(&self.engine.shared, &self.sources(), &named)
    }

    fn scene(&self, name: &str) -> Option<Scene> {
        READY.iter().find(|r| r.name == name).map(Ready::scene).or_else(|| self.config.scenes.iter().find(|s| s.name == name).cloned())
    }

    /// Every preset's name: the ready-made ones, then the user's.
    pub fn scene_names(&self) -> Vec<String> {
        READY.iter().map(|r| r.name.to_string()).chain(self.config.scenes.iter().map(|s| s.name.clone())).collect()
    }

    /// The first preset whose values are all in place.
    pub fn scene_on(&self) -> Option<String> {
        let rig = self.rig();
        self.scene_names().into_iter().find(|n| self.scene(n).is_some_and(|s| matches(&self.engine.shared, &rig, &s)))
    }

    pub fn use_scene(&mut self, name: &str) {
        let Some(s) = self.scene(name) else { return };
        let rig = self.rig();
        // Picking what's already on would only wipe the way back.
        if !matches(&self.engine.shared, &rig, &s) {
            self.scenes.undo = Some(apply(&self.engine.shared, &rig, &s));
        }
    }

    pub fn scenes_page(&mut self, ui: &mut Ui) {
        egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
            // Room for the scroll bar.
            let wide = ui.available_width() - 12.0;
            ui.set_max_width(wide);
            ui.horizontal(|ui| {
                ui.set_min_height(26.0);
                ui.label(egui::RichText::new("One click changes how it all sounds.").color(th().dim));
                if self.scenes.undo.is_some() {
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if toggle(ui, vec2(60.0, 26.0), "Undo", false, th().accent).on_hover_text("Put the sound back how it was").clicked() {
                            if let Some(b) = self.scenes.undo.take() {
                                undo(&self.engine.shared, &b);
                            }
                        }
                    });
                }
            });
            ui.add_space(4.0);
            let rig = self.rig();
            let all: Vec<(Scene, &str, bool)> = READY
                .iter()
                .map(|r| (r.scene(), r.about, false))
                .chain(self.config.scenes.iter().map(|s| (s.clone(), "Yours, right-click me", true)))
                .collect();
            let across = ((wide + 8.0) / 208.0).floor().max(1.0);
            let w = (wide + 8.0) / across - 8.0;
            let (mut pick, mut drop) = (None, None);
            for row in all.chunks(across as usize) {
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing = vec2(8.0, 8.0);
                    for (s, about, mine) in row {
                        let resp = tile(ui, w, &s.name, about, matches(&self.engine.shared, &rig, s));
                        if resp.clicked() {
                            pick = Some(s.name.clone());
                        }
                        if *mine {
                            resp.context_menu(|ui| {
                                if ui.button(format!("Delete {}", s.name)).clicked() {
                                    drop = Some(s.name.clone());
                                    ui.close();
                                }
                            });
                        }
                    }
                });
                ui.add_space(3.0);
            }
            if let Some(n) = pick {
                self.use_scene(&n);
            }
            if let Some(n) = drop {
                self.config.scenes.retain(|s| s.name != n);
            }

            ui.add_space(8.0);
            ui.label(egui::RichText::new("Save what I have now").font(bold(14.5)));
            let mut save = false;
            ui.horizontal_wrapped(|ui| {
                let field = egui::TextEdit::singleline(&mut self.scenes.name).hint_text("Name this preset").char_limit(20).desired_width(160.0);
                let typed = ui.add(field).lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                let name = self.scenes.name.trim();
                let can = !name.is_empty() && !taken(name);
                let button = ui.add_enabled_ui(can, |ui| toggle(ui, vec2(60.0, 24.0), "Save", false, th().accent).clicked()).inner;
                save = can && (button || typed);
            });
            if taken(self.scenes.name.trim()) {
                ui.label(egui::RichText::new("A ready-made preset has that name.").color(th().warm));
            }
            if save {
                let s = capture(&self.engine.shared, &rig, self.scenes.name.trim());
                // Saving under a name again replaces it.
                match self.config.scenes.iter_mut().find(|o| o.name == s.name) {
                    Some(o) => *o = s,
                    None => self.config.scenes.push(s),
                }
                self.scenes.name.clear();
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dsp::Shape;

    /// A mic, two apps, speakers and a chat mic, with uneven values already set.
    fn mixer() -> (Shared, Rig) {
        let sh = Shared::default();
        sh.in_slots[0].set(Source::DefaultMic);
        sh.in_slots[1].set(Source::AllPc);
        sh.in_slots[2].set(Source::AllPc);
        for (k, i) in [0, 1, 2].into_iter().enumerate() {
            let p = &sh.strips[i];
            let x = 0.1 + k as f32 * 0.2;
            for v in [&p.denoise, &p.comp, &p.level, &p.deess, &p.warm, &p.limit, &p.low, &p.gate] {
                v.set(x);
            }
            p.eq.lock().unwrap()[2] = Band { on: true, shape: Shape::Peak, freq: 900.0, gain: x, q: 2.0 };
            p.gain_db.set(-3.0);
            p.mute.store(k == 1, Relaxed);
            p.wires.store(0b1001, Relaxed);
        }
        for o in [0, 3] {
            sh.outs[o].eq.lock().unwrap()[1] = Band { on: true, shape: Shape::Peak, freq: 300.0, gain: 2.0, q: 1.0 };
            sh.outs[o].gain_db.set(-6.0);
        }
        let rig = Rig::new(&sh, &[0, 1, 2, 3], &[(0, "Speakers"), (3, "Chat Mic")]);
        (sh, rig)
    }

    fn sound(sh: &Shared) -> Vec<(MicMix, f32)> {
        (0..3).map(|i| (read_mic(&sh.strips[i]), sh.strips[i].gate.get())).collect()
    }

    fn outs(sh: &Shared) -> [[Band; BANDS]; 2] {
        [0, 3].map(|o| *sh.outs[o].eq.lock().unwrap())
    }

    fn kept(sh: &Shared) -> Vec<(f32, bool, u32)> {
        let strips = (0..3).map(|i| (sh.strips[i].gain_db.get(), sh.strips[i].mute.load(Relaxed), sh.strips[i].wires.load(Relaxed)));
        strips.chain([0, 3].map(|o| (sh.outs[o].gain_db.get(), sh.outs[o].mute.load(Relaxed), 0))).collect()
    }

    #[test]
    fn ready_made_stay_in_limits() {
        for (k, r) in READY.iter().enumerate() {
            assert!(r.out_eq.iter().all(|g| g.abs() <= 5.0), "{}", r.name);
            assert!((0.0..=1.0).contains(&r.app_even) && (0.0..=1.0).contains(&r.app_limit), "{}", r.name);
            assert!(r.mic.is_none_or(|m| SOUNDS.iter().any(|s| s.name == m)), "{}", r.name);
            assert!(READY[k + 1..].iter().all(|o| o.name != r.name), "{}", r.name);
        }
    }

    #[test]
    fn undo_restores_and_routes_never_move() {
        for r in &READY {
            let (sh, rig) = mixer();
            let (was, was_outs, was_kept) = (sound(&sh), outs(&sh), kept(&sh));
            let before = apply(&sh, &rig, &r.scene());
            assert!(matches(&sh, &rig, &r.scene()), "{}", r.name);
            assert_eq!(kept(&sh), was_kept);
            assert_eq!(outs(&sh)[1], was_outs[1], "the chat mic was touched");
            if r.mic.is_none() {
                assert_eq!(sound(&sh)[0], was[0], "the mic was touched");
            }
            undo(&sh, &before);
            assert_eq!((sound(&sh), outs(&sh), kept(&sh)), (was, was_outs, was_kept), "{}", r.name);
        }
    }

    #[test]
    fn a_saved_one_comes_back() {
        let (sh, rig) = mixer();
        let mine = capture(&sh, &rig, "Mine");
        let text = serde_json::to_string(&mine).unwrap();
        assert_eq!(serde_json::from_str::<Scene>(&text).unwrap(), mine);
        apply(&sh, &rig, &READY[1].scene());
        assert!(!matches(&sh, &rig, &mine));
        apply(&sh, &rig, &mine);
        assert!(matches(&sh, &rig, &mine));
        sh.strips[1].comp.set(0.99);
        assert!(!matches(&sh, &rig, &mine));
    }
}
