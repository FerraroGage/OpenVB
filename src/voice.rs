//! The Studio mic panel: one-click sounds, tuning to your voice, and hearing yourself.
use crate::config::Part;
use crate::dsp::Shape;
use crate::engine::*;
use crate::fx::Cleaner;
use crate::theme::th;
use crate::ui::*;
use crate::{ai, shell};
use eframe::egui::{self, vec2, Align2, Sense, Ui};
use std::sync::atomic::Ordering::Relaxed;

#[derive(Default, PartialEq, Clone, Copy)]
enum Step {
    #[default]
    Idle,
    /// Listening to the room, then to the voice.
    Tuning,
    Testing,
}

#[derive(Default)]
pub struct State {
    strip: usize,
    step: Step,
    found: Vec<String>,
}

/// A whole chain of settings under one name. EQ gains are for the six bands; the first is a low cut.
pub struct Sound {
    pub name: &'static str,
    pub about: &'static str,
    pub noise: f32,
    pub even: f32,
    pub level: f32,
    pub deess: f32,
    pub warm: f32,
    pub eq: [f32; BANDS],
}

pub const SOUNDS: [Sound; 5] = [
    Sound { name: "Natural", about: "Clean and honest, just better", noise: 0.75, even: 0.25, level: 0.4, deess: 0.3, warm: 0.1, eq: [0.0, -1.0, -0.5, 1.5, 1.0, 1.5] },
    Sound { name: "Podcast", about: "Close, full and steady", noise: 0.85, even: 0.5, level: 0.6, deess: 0.45, warm: 0.35, eq: [0.0, 1.0, -2.0, 2.5, 1.5, 2.0] },
    Sound { name: "Radio", about: "Deep and up front", noise: 0.9, even: 0.75, level: 0.7, deess: 0.5, warm: 0.6, eq: [3.0, 1.5, -2.5, 3.0, 2.0, 1.5] },
    Sound {
        name: "Gaming",
        about: "Cuts through game sound, hides the keyboard",
        noise: 1.0,
        even: 0.6,
        level: 0.7,
        deess: 0.4,
        warm: 0.2,
        eq: [0.0, -2.5, -1.0, 3.5, 2.0, 1.0],
    },
    Sound { name: "Soft", about: "Quiet and smooth, for late nights", noise: 0.7, even: 0.45, level: 0.5, deess: 0.65, warm: 0.3, eq: [1.0, 1.5, 0.0, 0.0, -1.0, 1.0] },
];

const QUIET: f32 = 3.0;
const TALK: f32 = 7.0;
const TEST: f32 = 6.0;

pub fn chain(gains: [f32; BANDS]) -> [Band; BANDS] {
    let mut b = flat_eq();
    for (b, g) in b.iter_mut().zip(gains) {
        (b.gain, b.on) = (g, g.abs() > 0.2);
    }
    if !b[0].on {
        // Nothing useful in a voice down here, just desk bumps and rumble.
        b[0] = Band { on: true, shape: Shape::LowCut, freq: 75.0, gain: 0.0, q: 0.7 };
    }
    b
}

#[derive(Debug, PartialEq)]
struct Report {
    gain: f32,
    noise: f32,
    eq: [f32; BANDS],
    words: Vec<String>,
}

/// The range each EQ band works on, and how loud an average voice is there, in dB per third
/// of an octave (from published averages of many talkers), with a little studio polish on top.
const RANGES: [(f32, f32, f32); BANDS] =
    [(70.0, 130.0, 52.0), (160.0, 380.0, 58.8), (500.0, 1250.0, 57.5), (1800.0, 3600.0, 49.4), (4500.0, 7500.0, 45.4), (9000.0, 14000.0, 43.0)];

/// Compare a recording with a well-recorded voice. The first `quiet` samples are the empty room.
fn study(sound: &[f32], rate: f32, quiet: usize) -> Result<Report, String> {
    const N: usize = 2048;
    if sound.len() < quiet + N * 8 || quiet < N * 4 {
        return Err("That was too short. Try again.".into());
    }
    let mut plan = realfft::RealFftPlanner::<f32>::new();
    let fft = plan.plan_fft_forward(N);
    let mut out = fft.make_output_vec();
    // Average power in each range, and overall.
    let mut look = |s: &[f32]| -> ([f32; BANDS], f32) {
        let mut t: Vec<f32> = s.iter().enumerate().map(|(i, v)| v * (0.5 - 0.5 * (std::f32::consts::TAU * i as f32 / N as f32).cos())).collect();
        let _ = fft.process(&mut t, &mut out);
        let band = |lo: f32, hi: f32| {
            let (a, b) = ((lo * N as f32 / rate) as usize, ((hi * N as f32 / rate) as usize).min(N / 2));
            out[a..=b.max(a)].iter().map(|c| c.norm_sqr()).sum::<f32>() / ((hi / lo).log2() * 3.0) / (N * N) as f32 * 16.0
        };
        (RANGES.map(|r| band(r.0, r.1)), s.iter().map(|v| v * v).sum::<f32>() / N as f32)
    };
    let mean = |f: &[([f32; BANDS], f32)]| {
        let n = f.len().max(1) as f32;
        (std::array::from_fn::<f32, BANDS, _>(|k| f.iter().map(|x| x.0[k]).sum::<f32>() / n), f.iter().map(|x| x.1).sum::<f32>() / n)
    };
    let db = |p: f32| 10.0 * (p + 1e-12).log10();
    // Skip the very start: that's the click of the mouse.
    let room: Vec<_> = sound[(quiet / 4)..quiet].chunks_exact(N).map(&mut look).collect();
    let (room, room_all) = mean(&room);
    let frames: Vec<_> = sound[quiet..].chunks_exact(N).map(&mut look).collect();
    let top = frames.iter().map(|f| f.1).fold(0.0, f32::max);
    // Only frames with talking in them: near the loudest, and clear of the room.
    let talk: Vec<_> = frames.into_iter().filter(|f| f.1 > top * 0.01 && f.1 > room_all * 4.0).collect();
    if talk.len() < 12 || db(top) < -62.0 {
        return Err("I couldn't hear you over the room. Get closer to the mic or turn it up, then try again.".into());
    }
    let (voice, voice_all) = mean(&talk);
    let mut words = vec![];
    let have = voice.map(db);
    // Line the two curves up where a voice has most of its strength.
    let shift = (1..4).map(|k| have[k] - RANGES[k].2).sum::<f32>() / 3.0;
    let mut eq = [0f32; BANDS];
    for k in 1..BANDS {
        let miss = (RANGES[k].2 + shift - have[k]) * 0.6;
        // Turning up a range that's mostly noise would only bring out the noise.
        let clear = have[k] - db(room[k]) > 8.0;
        eq[k] = (miss.clamp(-6.0, if clear { 5.0 } else { 0.0 }) * 2.0).round() / 2.0;
    }
    let (room_db, voice_db) = (db(room_all), db(voice_all));
    words.push(match room_db {
        r if r < -68.0 => "Your room is quiet.".into(),
        r if r < -52.0 => "Your room has a little noise, so noise removal is on.".into(),
        _ => "Your room is noisy, so noise removal is up high.".into(),
    });
    for (k, up, down) in [
        (1, "Added warmth", "Took out some boom"),
        (2, "Filled in the middle", "Took out a boxy sound"),
        (3, "Made words clearer", "Softened the bite"),
        (4, "Added detail", "Took down harshness"),
        (5, "Opened up the top", "Took down hiss at the top"),
    ] {
        if eq[k].abs() >= 1.5 {
            words.push(format!("{}.", if eq[k] > 0.0 { up } else { down }));
        }
    }
    let gain = ((-20.0 - voice_db) * 0.4).clamp(-10.0, 10.0);
    if voice_db < -32.0 {
        words.push("Your mic is quiet, so I turned it up. Getting closer helps even more.".into());
    } else if voice_db > -12.0 {
        words.push("Your mic is very loud. Turn it down in Windows to avoid crackling.".into());
    }
    let noise = (0.6 + (room_db + 72.0) / 30.0 * 0.4).clamp(0.6, 1.0);
    Ok(Report { gain, noise, eq, words })
}

impl Window {
    fn mics(&self) -> Vec<usize> {
        self.group(false).into_iter().filter(|&i| self.engine.shared.in_slots[i].get() != Source::None).collect()
    }

    /// Dress a mic in one of the ready-made sounds.
    fn wear_sound(&mut self, i: usize, s: &Sound) {
        let sh = self.engine.shared.clone();
        let p = &sh.strips[i];
        for (v, x) in [(&p.denoise, s.noise), (&p.comp, s.even), (&p.level, s.level), (&p.deess, s.deess), (&p.warm, s.warm), (&p.limit, 0.05)] {
            v.set(x);
        }
        for v in [&p.low, &p.mid, &p.high] {
            v.set(0.0);
        }
        *p.eq.lock().unwrap() = chain(s.eq);
        p.fine_gen.fetch_add(1, Relaxed);
        if ai::ready(&sh, ai::VOICE) {
            *p.cleaner.lock().unwrap() = Cleaner::Studio;
        }
    }

    fn no_sound(&mut self, i: usize) {
        let sh = self.engine.shared.clone();
        let p = &sh.strips[i];
        for v in [&p.denoise, &p.comp, &p.level, &p.deess, &p.warm, &p.limit, &p.gate, &p.low, &p.mid, &p.high] {
            v.set(0.0);
        }
        p.smart.store(false, Relaxed);
        *p.eq.lock().unwrap() = flat_eq();
        p.fine_gen.fetch_add(1, Relaxed);
    }

    pub fn mic_page(&mut self, ui: &mut Ui) {
        let sh = self.engine.shared.clone();
        let mics = self.mics();
        egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
            // Room for the scroll bar, so it never covers a value.
            ui.set_max_width(ui.available_width() - 8.0);
            if mics.is_empty() {
                ui.label(egui::RichText::new("Add your mic first").font(bold(16.0)));
                ui.label(egui::RichText::new("It then gets a studio sound in one click.").color(th().dim));
                ui.add_space(6.0);
                if toggle(ui, vec2(140.0, 32.0), "Add my mic", true, th().accent).clicked() {
                    if let Some(k) = (0..STRIPS).find(|&k| !self.config.strips[k].shown) {
                        (self.config.strips[k].shown, self.config.strips[k].audio) = (true, false);
                        sh.in_slots[k].set(Source::DefaultMic);
                        sh.strips[k].wires.store(straight(1 << CHAT), Relaxed);
                    }
                }
                return;
            }
            if !mics.contains(&self.voice.strip) {
                self.voice.strip = mics[0];
            }
            if mics.len() > 1 {
                ui.horizontal_wrapped(|ui| {
                    for &m in &mics {
                        let mut name = self.chan_name(m);
                        // Two headsets can both be "Headset Microphone". The maker's name tells them apart.
                        if mics.iter().any(|&o| o != m && self.chan_name(o) == name) {
                            if let Source::Mic { name: full, .. } = sh.in_slots[m].get() {
                                if let Some(maker) = full.split_once(" (").and_then(|f| f.1.strip_suffix(')')) {
                                    name = maker.into();
                                }
                            }
                        }
                        if toggle(ui, vec2((name.chars().count() as f32 * 7.5 + 20.0).min(180.0), 24.0), &name, m == self.voice.strip, th().accent).clicked() {
                            (self.voice.strip, self.voice.step) = (m, Step::Idle);
                            sh.take.stop();
                        }
                    }
                });
            }
            let i = self.voice.strip;
            self.hearing(ui, i);
            if self.voice.step != Step::Idle {
                return;
            }
            ui.add_space(4.0);
            ui.label(egui::RichText::new("Sound").color(th().dim).font(bold(13.0)));
            let p = &sh.strips[i];
            let near = |s: &Sound| [(&p.comp, s.even), (&p.level, s.level), (&p.deess, s.deess), (&p.warm, s.warm)].iter().all(|(a, b)| (a.get() - b).abs() < 0.005);
            ui.horizontal_wrapped(|ui| {
                for s in &SOUNDS {
                    if toggle(ui, vec2(60.0, 28.0), s.name, near(s), th().accent).on_hover_text(s.about).clicked() {
                        self.wear_sound(i, s);
                    }
                }
                if toggle(ui, vec2(38.0, 28.0), "Off", false, th().accent).on_hover_text("Your mic with nothing done to it").clicked() {
                    self.no_sound(i);
                }
            });
            ui.add_space(4.0);
            self.studio_row(ui, i);
            ui.add_space(2.0);
            bar(ui, "Noise removal", &p.denoise, 0.0, 1.0, 0.0, Unit::Amount);
            bar(ui, "Even volume", &p.comp, 0.0, 1.0, 0.0, Unit::Amount).on_hover_text("Brings quiet words up and loud ones down");
            bar(ui, "Auto level", &p.level, 0.0, 1.0, 0.0, Unit::Amount).on_hover_text("Keeps you equally loud when you lean in or back");
            bar(ui, "Warmth", &p.warm, 0.0, 1.0, 0.0, Unit::Amount).on_hover_text("Rich overtones, like an expensive preamp");
            bar(ui, "Soften S sounds", &p.deess, 0.0, 1.0, 0.0, Unit::Amount);
            bar(ui, "Cut out when quiet", &p.gate, 0.0, 1.0, 0.0, Unit::Amount).on_hover_text("Silence while you aren't talking. The smart gate does this better.");
            ui.add_space(6.0);
            ui.horizontal_wrapped(|ui| {
                if toggle(ui, vec2(56.0, 26.0), "EQ", self.has_eq(i), th().accent).clicked() {
                    self.open_eq(i);
                }
                if toggle(ui, vec2(84.0, 26.0), "Fine-tune", false, th().accent).clicked() {
                    self.open_tune(i);
                }
                if toggle(ui, vec2(76.0, 26.0), "AI tools", false, th().accent).clicked() {
                    self.show(Part::Tools);
                }
            });
        });
    }

    /// The mic's level, tuning, and playing yourself back.
    fn hearing(&mut self, ui: &mut Ui, i: usize) {
        let sh = self.engine.shared.clone();
        let take = &sh.take;
        let rate = sh.rate.load(Relaxed).max(8000) as f32;
        let have = take.len.load(Relaxed) as f32 / rate;
        match self.voice.step {
            Step::Idle => {
                let m = self.strip_meter[i];
                let lv = m.show[0].max(m.show[1]);
                let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 24.0), Sense::hover());
                let g = ui.painter();
                g.rect_filled(r, crate::theme::ROUND, th().well);
                let x = |db: f32| r.left() + height(db) * r.width();
                let c = if lv > -3.0 {
                    th().hot
                } else if lv > -9.0 {
                    th().warm
                } else {
                    th().flow
                };
                if lv > -59.0 {
                    g.rect_filled(r.with_max_x(x(lv)), crate::theme::ROUND, c);
                }
                let word = match self.strip_meter[i].hold {
                    h if sh.strips[i].mute.load(Relaxed) && h > -59.0 => "Muted",
                    h if h > -3.0 => "Too loud",
                    h if h > -30.0 => "Good level",
                    h if h > -50.0 => "A bit quiet",
                    _ => "Say something",
                };
                g.text(r.right_center() - vec2(8.0, 0.0), Align2::RIGHT_CENTER, word, bold(13.0), th().text);
                ui.add_space(2.0);
                let playing = take.state.load(Relaxed) == 2;
                ui.horizontal_wrapped(|ui| {
                    if toggle(ui, vec2(146.0, 32.0), "Tune to my voice", true, th().accent)
                        .on_hover_text("Listens for ten seconds, then sets everything for your voice and room")
                        .clicked()
                    {
                        self.voice.found.clear();
                        self.voice.step = Step::Tuning;
                        take.record(i);
                    }
                    if playing {
                        if toggle(ui, vec2(60.0, 32.0), "Stop", true, th().hot).clicked() {
                            take.stop();
                        }
                        let raw = take.raw.load(Relaxed);
                        if toggle(ui, vec2(64.0, 32.0), "Before", raw, th().accent).clicked() {
                            take.raw.store(true, Relaxed);
                        }
                        if toggle(ui, vec2(56.0, 32.0), "After", !raw, th().accent).clicked() {
                            take.raw.store(false, Relaxed);
                        }
                    } else {
                        if toggle(ui, vec2(104.0, 32.0), "Hear myself", false, th().accent)
                            .on_hover_text("Records six seconds and plays it back on a loop, only to you, so you can hear every change you make")
                            .clicked()
                        {
                            self.voice.step = Step::Testing;
                            take.record(i);
                        }
                        if have > 1.0 && take.strip.load(Relaxed) as usize == i && toggle(ui, vec2(84.0, 32.0), "Play again", false, th().accent).clicked() {
                            take.play();
                        }
                    }
                });
                if playing {
                    ui.label(
                        egui::RichText::new("Playing your recording to you. Your friends hear nothing from this mic until you press Stop.").color(th().dim).size(13.0),
                    );
                } else if !self.voice.found.is_empty() {
                    ui.label(egui::RichText::new(self.voice.found.join(" ")).color(th().dim).size(13.0));
                }
            }
            Step::Tuning | Step::Testing => {
                let tuning = self.voice.step == Step::Tuning;
                let all = if tuning { QUIET + TALK } else { TEST };
                let (head, body) = match (tuning, have < QUIET) {
                    (true, true) => (format!("Stay quiet... {:.0}", (QUIET - have).ceil()), "Listening to your room."),
                    (true, false) => (
                        format!("Now talk... {:.0}", (all - have).ceil()),
                        "Say this the way you normally talk: \"Hey, can everyone hear me okay? I just set up my mic, and I'm checking how my voice sounds when I'm relaxed, and when I get a little louder.\"",
                    ),
                    _ => (format!("Talk to me... {:.0}", (all - have).ceil()), "Say anything. It plays back to you in a moment."),
                };
                ui.label(egui::RichText::new(head).font(bold(20.0)));
                ui.label(egui::RichText::new(body).size(15.0));
                ui.add_space(6.0);
                let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 10.0), Sense::hover());
                ui.painter().rect_filled(r, 5.0, th().well);
                ui.painter().rect_filled(r.with_max_x(r.left() + r.width() * (have / all).min(1.0)), 5.0, th().accent);
                ui.add_space(6.0);
                if toggle(ui, vec2(72.0, 28.0), "Cancel", false, th().accent).clicked() {
                    take.stop();
                    self.voice.step = Step::Idle;
                } else if have >= all || take.state.load(Relaxed) == 0 {
                    take.stop();
                    self.voice.step = Step::Idle;
                    if tuning {
                        self.finish_tuning(i, rate);
                    }
                    take.raw.store(false, Relaxed);
                    if !tuning {
                        take.play();
                    }
                }
                if have == 0.0 {
                    ui.label(egui::RichText::new("Waiting for the mic").color(th().warm));
                }
            }
        }
    }

    fn finish_tuning(&mut self, i: usize, rate: f32) {
        let sh = self.engine.shared.clone();
        match study(&sh.take.copy(), rate, (QUIET * rate) as usize) {
            Err(e) => self.voice.found = vec![e],
            Ok(r) => {
                let p = &sh.strips[i];
                let near = |s: &&Sound| (p.warm.get() - s.warm).abs() < 0.005 && (p.comp.get() - s.even).abs() < 0.005;
                let base = SOUNDS.iter().find(near).unwrap_or(&SOUNDS[1]);
                self.wear_sound(i, base);
                let mut eq = r.eq;
                for (e, s) in eq.iter_mut().zip(base.eq) {
                    *e = (*e + s * 0.6).clamp(-7.0, 6.0);
                }
                *p.eq.lock().unwrap() = chain(eq);
                p.fine_gen.fetch_add(1, Relaxed);
                p.denoise.set(r.noise);
                p.gain_db.set(r.gain);
                self.voice.found = r.words;
                self.voice.found.insert(0, format!("Done, with the {} sound.", base.name));
                self.voice.found.push("Press Play again to hear it.".into());
            }
        }
    }

    /// Studio noise removal and the smart gate: get them, or switch them on.
    fn studio_row(&mut self, ui: &mut Ui, i: usize) {
        let sh = self.engine.shared.clone();
        let p = &sh.strips[i];
        let state = sh.tools.lock().unwrap().clone();
        ui.horizontal_wrapped(|ui| {
            for (t, name) in [(ai::VOICE, "Studio AI noise removal"), (ai::GATE, "Smart gate")] {
                let w = name.len() as f32 * 7.0 + 22.0;
                match &state[t] {
                    ai::State::Ready => {
                        let on = if t == ai::VOICE { *p.cleaner.lock().unwrap() == Cleaner::Studio && p.denoise.get() > 0.0 } else { p.smart.load(Relaxed) };
                        if toggle(ui, vec2(w, 28.0), name, on, th().flow).on_hover_text(ai::LIST[t].about).clicked() {
                            if t == ai::GATE {
                                p.smart.store(!on, Relaxed);
                            } else {
                                *p.cleaner.lock().unwrap() = if on { Cleaner::Standard } else { Cleaner::Studio };
                                if !on && p.denoise.get() < 0.3 {
                                    p.denoise.set(0.9);
                                }
                            }
                        }
                    }
                    ai::State::Getting(k) => {
                        toggle(ui, vec2(w + 30.0, 28.0), &format!("Getting it, {:.0}%", k * 100.0), false, th().accent);
                    }
                    _ => {
                        let text = format!("Get {} ({} MB)", name.to_lowercase().replace("ai ", "AI "), ai::size(t).div_ceil(1_000_000));
                        if toggle(ui, vec2(text.len() as f32 * 6.8 + 18.0, 28.0), &text, false, th().accent).on_hover_text(ai::LIST[t].about).clicked() {
                            self.get_tool(t, Some(i));
                        }
                    }
                }
            }
        });
        if !(44_000..=48_000).contains(&sh.rate.load(Relaxed)) {
            ui.label(egui::RichText::new("Noise removal needs your speakers set to 48 kHz in Windows' sound settings.").color(th().warm).size(13.0));
        }
        for s in &state {
            if let ai::State::Failed(e) = s {
                ui.label(egui::RichText::new(e).color(th().warm).size(13.0));
            }
        }
    }

    fn get_tool(&mut self, t: usize, strip: Option<usize>) {
        ai::install(&self.engine.shared, t);
        self.when_ready = strip.or(self.mics().first().copied()).map(|i| (t, i));
    }

    /// Switch a tool on by itself once its download is done.
    pub fn use_new_tools(&mut self) {
        let Some((t, i)) = self.when_ready else { return };
        let sh = self.engine.shared.clone();
        let state = sh.tools.lock().unwrap()[t].clone();
        match state {
            ai::State::Ready if t == ai::VOICE => {
                *sh.strips[i].cleaner.lock().unwrap() = Cleaner::Studio;
                sh.strips[i].denoise.set(sh.strips[i].denoise.get().max(0.9));
            }
            ai::State::Ready => sh.strips[i].smart.store(true, Relaxed),
            ai::State::Failed(_) | ai::State::Missing => {}
            ai::State::Getting(_) => return,
        }
        self.when_ready = None;
    }

    pub fn tools_page(&mut self, ui: &mut Ui) {
        let sh = self.engine.shared.clone();
        egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
            ui.label(egui::RichText::new("Free extras that run on this PC. Your voice never leaves it.").color(th().dim));
            ui.add_space(4.0);
            for (t, tool) in ai::LIST.iter().enumerate() {
                let state = sh.tools.lock().unwrap()[t].clone();
                egui::Frame::NONE.fill(th().well).corner_radius(8.0).inner_margin(10.0).show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.horizontal(|ui| {
                        let wide = ui.available_width() > 290.0;
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            match &state {
                                ai::State::Ready => {
                                    if toggle(ui, vec2(70.0, 26.0), "Remove", false, th().accent).clicked() {
                                        for (s, p) in sh.strips.iter().enumerate() {
                                            if t == ai::VOICE && *p.cleaner.lock().unwrap() == Cleaner::Studio {
                                                *p.cleaner.lock().unwrap() = Cleaner::Standard;
                                            }
                                            if t == ai::GATE && s < STRIPS {
                                                p.smart.store(false, Relaxed);
                                            }
                                        }
                                        ai::remove(&sh, t);
                                    }
                                    if wide {
                                        ui.label(egui::RichText::new("Ready").color(th().flow));
                                    }
                                }
                                ai::State::Getting(k) => {
                                    let (r, _) = ui.allocate_exact_size(vec2(110.0, 24.0), Sense::hover());
                                    let g = ui.painter();
                                    g.rect_filled(r, crate::theme::ROUND, th().panel);
                                    g.rect_filled(r.with_max_x(r.left() + r.width() * k), crate::theme::ROUND, th().accent);
                                    g.text(r.center(), Align2::CENTER_CENTER, format!("{:.0}%", k * 100.0), bold(12.5), th().text);
                                }
                                _ => {
                                    let mb = ai::size(t).div_ceil(1_000_000);
                                    if toggle(ui, vec2(104.0, 28.0), &format!("Get, {mb} MB"), true, th().accent).clicked() {
                                        self.get_tool(t, None);
                                    }
                                }
                            }
                            ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                                ui.add(egui::Label::new(egui::RichText::new(tool.name).font(bold(15.0))).truncate());
                            });
                        });
                    });
                    ui.label(egui::RichText::new(tool.about).color(th().dim).size(13.0));
                    if let ai::State::Failed(e) = &state {
                        ui.label(egui::RichText::new(e).color(th().warm).size(13.0));
                    }
                    if ui.link(egui::RichText::new(tool.credit).size(12.0)).clicked() {
                        shell::open_page(tool.page);
                    }
                });
                ui.add_space(6.0);
            }
            ui.label(
                egui::RichText::new("The first one also brings Microsoft's ONNX Runtime (MIT), which they all share. Built-in noise removal works without any of this.")
                    .color(th().dim)
                    .size(12.5),
            );
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Something shaped like speech: an average voice's spectrum, in bursts, with a tilt added.
    fn talker(rate: usize, level: f32, room: f32, tilt: [f32; BANDS]) -> Vec<f32> {
        let mut seed = 1u32;
        let mut noise = move || {
            seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
            (seed >> 16) as f32 / 32768.0 - 1.0
        };
        let n = rate * 10;
        let mut out: Vec<f32> = (0..n).map(|_| noise() * room).collect();
        let mut tones = vec![];
        let mut f = 72.0f32;
        while f < 14_000.0 {
            // Fill the gaps between ranges by the nearest range.
            let k = (0..BANDS)
                .min_by(|a, b| ((RANGES[*a].0 * RANGES[*a].1).sqrt() / f).ln().abs().total_cmp(&((RANGES[*b].0 * RANGES[*b].1).sqrt() / f).ln().abs()))
                .unwrap();
            tones.push((f, 10f32.powf((RANGES[k].2 + tilt[k] - 60.0) / 20.0)));
            f *= 1.06;
        }
        let norm = tones.iter().map(|t| t.1 * t.1 / 2.0).sum::<f32>().sqrt();
        for (i, o) in out.iter_mut().enumerate().skip(rate * 3) {
            if (i / (rate / 4)) % 3 != 2 {
                let t = i as f32 / rate as f32;
                *o += tones.iter().enumerate().map(|(k, (f, a))| a * (std::f32::consts::TAU * (f * t).fract() + k as f32 * 2.4).sin()).sum::<f32>() / norm * level;
            }
        }
        out
    }

    #[test]
    fn a_good_voice_is_left_alone_and_a_boomy_one_is_fixed() {
        let r = 16_000 * 3;
        let good = study(&talker(r, 0.1, 0.0002, [0.0; 6]), r as f32, r * 3).unwrap();
        assert!(good.eq.iter().all(|g| g.abs() <= 1.0), "{good:?}");
        assert!(good.gain.abs() < 1.0 && good.noise < 0.75, "{good:?}");
        let boomy = study(&talker(r, 0.1, 0.0002, [0.0, 9.0, 0.0, -9.0, 0.0, 0.0]), r as f32, r * 3).unwrap();
        assert!(boomy.eq[1] < -2.0 && boomy.eq[3] > 2.0, "{boomy:?}");
        let quiet = study(&talker(r, 0.01, 0.003, [0.0; 6]), r as f32, r * 3).unwrap();
        assert!(quiet.gain > 5.0 && quiet.noise > 0.8, "{quiet:?}");
    }

    #[test]
    fn silence_asks_you_to_try_again() {
        let r = 48_000;
        assert!(study(&vec![0.0; r * 10], r as f32, r * 3).is_err());
        assert!(study(&talker(r, 0.0, 0.01, [0.0; 6]), r as f32, r * 3).is_err());
        assert!(study(&[], r as f32, r * 3).is_err());
    }

    /// Every ready-made sound, through the real mixer.
    #[test]
    fn sounds_are_loud_enough_and_never_crackle() {
        let sh = std::sync::Arc::new(Shared::default());
        let (mut m, patches) = test_mixer(sh.clone());
        let mut tx = patches[0].input(48_000, 480, false);
        let p = &sh.strips[0];
        p.wires.store(straight(1), Relaxed);
        for amp in [0.02, 0.4] {
            for s in &SOUNDS {
                for (v, x) in [(&p.denoise, 0.0), (&p.comp, s.even), (&p.level, s.level), (&p.deess, s.deess), (&p.warm, s.warm), (&p.limit, 0.05)] {
                    v.set(x);
                }
                *p.eq.lock().unwrap() = chain(s.eq);
                p.fine_gen.fetch_add(1, Relaxed);
                let voice = talker(48_000, amp, 0.0001, [0.0; 6]);
                let (mut peak, mut sum, mut n) = (0f32, 0f32, 0);
                for (k, c) in voice[48_000 * 3..].chunks_exact(240).enumerate() {
                    c.iter().for_each(|v| {
                        let _ = tx.push([*v, *v]);
                    });
                    let mut out = [[0f32; 2]; 240];
                    m.process(&mut out);
                    if k > 800 {
                        for f in out {
                            assert!(f[0].is_finite());
                            peak = peak.max(f[0].abs());
                            sum += f[0] * f[0];
                            n += 1;
                        }
                    }
                }
                let rms = 10.0 * (sum / n as f32).log10();
                println!("{:8} from {:5.1} dB: average {rms:.1} dB, peak {:.1} dB", s.name, 20.0 * amp.log10(), 20.0 * peak.log10());
                assert!(peak <= 0.98 && (-34.0..-12.0).contains(&rms), "{} {rms}", s.name);
            }
        }
    }
}
