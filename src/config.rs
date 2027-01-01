//! Settings, saved as readable JSON in %APPDATA%\OpenVB\settings.json.
use crate::dsp::Fine;
use crate::engine::*;
use crate::fx::Cleaner;
use crate::link::Link;
use crate::theme::{self, Mode, Theme};
use serde::{Deserialize, Serialize};
use std::path::PathBuf;
use std::sync::atomic::Ordering::Relaxed;

#[derive(Serialize, Deserialize, Clone, PartialEq, Default)]
#[serde(default)]
pub struct Strip {
    pub source: Source,
    pub gain: f32,
    pub low: f32,
    pub mid: f32,
    pub high: f32,
    pub gate: f32,
    pub comp: f32,
    pub pan: f32,
    pub denoise: f32,
    pub limit: f32,
    pub reverb: f32,
    pub echo: f32,
    pub deess: f32,
    pub warm: f32,
    pub level: f32,
    pub smart: bool,
    pub mono: bool,
    pub mute: bool,
    /// Older files only have this simple on/off list.
    pub routes: u32,
    pub wires: Option<u32>,
    pub eq: Vec<Band>,
    pub fine: Fine,
    pub cleaner: Cleaner,
    pub center: u32,
    /// Level to each output, in dB.
    pub sends: Vec<f32>,
    pub shown: bool,
    /// Sits with music and programs instead of mics, for sources that could be either.
    pub audio: bool,
}

impl Strip {
    /// Does it belong under Audio rather than Inputs?
    pub fn is_audio(&self) -> bool {
        match self.source {
            Source::DefaultMic | Source::Mic { .. } => false,
            Source::None | Source::Net { .. } => self.audio,
            _ => true,
        }
    }
}

/// An EQ curve the user saved.
#[derive(Serialize, Deserialize, Clone, PartialEq, Debug)]
pub struct EqPreset {
    pub name: String,
    pub bands: Vec<Band>,
}

#[derive(Serialize, Deserialize, Clone, PartialEq, Default)]
#[serde(default)]
pub struct Out {
    pub name: String,
    pub device: Output,
    pub mono: bool,
    pub delay: f32,
    pub reverb: f32,
    pub echo: f32,
    pub eq: Vec<Band>,
    pub gain: f32,
    pub mute: bool,
    pub shown: bool,
}

#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Default, Debug)]
pub enum Look {
    #[default]
    Console,
    Channels,
    Slim,
    Compact,
}

#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Debug)]
pub enum Part {
    Inputs,
    Audio,
    Outputs,
    Programs,
    Playing,
    Eq,
    Wiring,
    Mic,
    Tools,
    Editor,
    Scenes,
    Widgets,
    /// Details of one source. Only while someone is using it.
    Tune,
}

impl Part {
    /// Everything that can be switched on from the Layout menu.
    pub const ALL: [Part; 12] = [Part::Inputs, Part::Audio, Part::Outputs, Part::Mic, Part::Eq, Part::Tools, Part::Playing, Part::Programs, Part::Wiring, Part::Editor, Part::Scenes, Part::Widgets];

    /// Panels of channels can each have their own look.
    pub fn group(self) -> Option<usize> {
        [Part::Inputs, Part::Audio, Part::Outputs].iter().position(|p| *p == self)
    }

    pub fn name(self) -> &'static str {
        match self {
            Part::Inputs => "Inputs",
            Part::Audio => "Audio",
            Part::Outputs => "Outputs",
            Part::Programs => "Programs",
            Part::Playing => "Now playing",
            Part::Eq => "EQ",
            Part::Wiring => "Wire map",
            Part::Mic => "Studio mic",
            Part::Tools => "AI tools",
            Part::Editor => "Editor",
            Part::Scenes => "Sound presets",
            Part::Widgets => "Widgets",
            Part::Tune => "Fine-tune",
        }
    }
}

impl Look {
    pub const ALL: [Look; 4] = [Look::Console, Look::Channels, Look::Slim, Look::Compact];
    pub fn name(self) -> &'static str {
        match self {
            Look::Console => "Console",
            Look::Channels => "Channels",
            Look::Slim => "Semi-compact",
            Look::Compact => "Compact",
        }
    }
    /// Layouts with only the basics on show.
    pub fn small(self) -> bool {
        matches!(self, Look::Slim | Look::Compact)
    }
}

#[derive(Serialize, Deserialize, Clone, PartialEq)]
#[serde(default)]
pub struct Config {
    pub look: Look,
    pub mode: Mode,
    pub dark: Theme,
    pub light: Theme,
    pub accent: [u8; 3],
    /// Looks the user saved.
    pub looks: Vec<LookProfile>,
    pub eqs: Vec<EqPreset>,
    /// Sound presets the user saved, and the tiles on the Widgets panel.
    pub scenes: Vec<crate::scenes::Scene>,
    pub tiles: Option<Vec<crate::widgets::Tile>>,
    /// Where the panels are, and arrangements the user saved.
    pub dock: String,
    /// The panels to go back to after the editor.
    pub dock_before: String,
    pub layouts: Vec<(String, String)>,
    pub locked: bool,
    /// A look for just the Inputs, Audio or Outputs panel.
    pub part_looks: [Option<Look>; 3],
    pub window: Option<[f32; 2]>,
    pub advanced: bool,
    pub strips: Vec<Strip>,
    pub outs: Vec<Out>,
    pub latency: Latency,
    pub shortcuts: Vec<Shortcut>,
    pub link: Link,
    /// Closing the window quits, instead of leaving OpenVB running by the clock.
    pub quit_on_close: bool,
    /// Never look for new versions.
    pub no_updates: bool,
    /// The welcome screen has been answered.
    pub greeted: bool,
    /// Where the boxes sit on the wiring page: sources first, then outputs.
    pub map: Vec<[f32; 2]>,
}

const NAMES: [&str; OUTS] = ["Main", "Second", "Stream", "Chat mic", "Out 5", "Out 6", "Out 7", "Out 8"];

impl Default for Config {
    fn default() -> Self {
        let mut strips = vec![Strip::default(); STRIPS];
        // The mic starts out routed only to "Chat mic": sending it to speakers would howl.
        strips[0] = Strip { source: Source::DefaultMic, routes: 0b1000, shown: true, ..Default::default() };
        let mut outs: Vec<Out> = NAMES.iter().map(|n| Out { name: n.to_string(), ..Default::default() }).collect();
        outs[0].device = Output::Default;
        outs[0].shown = true;
        outs[3].shown = true;
        Self {
            look: Look::Slim,
            mode: Mode::System,
            dark: Theme::Slate,
            light: Theme::Daylight,
            accent: theme::BLUE,
            looks: vec![],
            eqs: vec![],
            scenes: vec![],
            tiles: None,
            dock: String::new(),
            dock_before: String::new(),
            layouts: vec![],
            locked: false,
            part_looks: [None; 3],
            window: None,
            advanced: false,
            strips,
            outs,
            latency: Latency::Balanced,
            shortcuts: vec![],
            link: Link::default(),
            quit_on_close: false,
            no_updates: false,
            greeted: false,
            map: vec![],
        }
    }
}

#[derive(Serialize, Deserialize, Clone, PartialEq, Debug)]
pub struct LookProfile {
    pub name: String,
    pub look: Look,
    pub theme: Theme,
    pub accent: [u8; 3],
}

impl LookProfile {
    pub fn same(&self, o: &Self) -> bool {
        (self.look, self.theme, self.accent) == (o.look, o.theme, o.accent)
    }
}

pub fn built_in_looks() -> Vec<LookProfile> {
    let a = theme::ACCENTS;
    [
        ("Studio", Look::Console, Theme::Slate, a[0]),
        ("Dockside", Look::Console, Theme::Harbor, a[1]),
        ("Morning", Look::Console, Theme::Daylight, a[0]),
        ("Garden", Look::Channels, Theme::Sage, a[2]),
        ("Blackout", Look::Channels, Theme::Coal, a[4]),
        ("Sidecar", Look::Slim, Theme::Slate, a[1]),
        ("Corner", Look::Compact, Theme::Graphite, a[6]),
    ]
    .map(|(n, look, theme, accent)| LookProfile { name: n.into(), look, theme, accent })
    .to_vec()
}

/// Where a preset is kept. Odd characters are dropped so a name can't leave the folder.
pub fn preset_path(name: &str) -> Option<PathBuf> {
    let clean: String = name.chars().filter(|c| c.is_alphanumeric() || " -_".contains(*c)).collect();
    let dir = path()?.with_file_name("presets");
    if clean.trim().is_empty() {
        return None;
    }
    std::fs::create_dir_all(&dir).ok()?;
    Some(dir.join(format!("{}.json", clean.trim())))
}

pub fn presets() -> Vec<String> {
    let dir = path().map(|p| p.with_file_name("presets"));
    let mut v: Vec<String> = dir
        .and_then(|d| std::fs::read_dir(d).ok())
        .into_iter()
        .flatten()
        .filter_map(|e| Some(e.ok()?.path()))
        .filter(|p| p.extension().is_some_and(|e| e == "json"))
        .filter_map(|p| Some(p.file_stem()?.to_str()?.to_string()))
        .collect();
    v.sort_by_key(|n| n.to_lowercase());
    v
}

pub fn fill_eq(saved: &[Band]) -> [Band; BANDS] {
    let mut eq = flat_eq();
    eq.iter_mut().zip(saved).for_each(|(b, s)| *b = *s);
    eq
}

/// Where OpenVB keeps its settings and downloads.
pub fn folder() -> Option<PathBuf> {
    path()?.parent().map(|p| p.to_path_buf())
}

fn path() -> Option<PathBuf> {
    let base = std::env::var_os("OPENVB_DIR")
        .map(PathBuf::from)
        .or_else(|| Some(PathBuf::from(std::env::var_os("APPDATA").or_else(|| std::env::var_os("HOME"))?).join("OpenVB")))?;
    Some(base.join("settings.json"))
}

impl Config {
    pub fn load() -> Self {
        let mut c: Self = path().and_then(|p| std::fs::read(p).ok()).and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default();
        // Versions before 0.4 had an amber default that clashes with the new themes.
        if c.accent == [0xf0, 0xac, 0x45] {
            c.accent = theme::BLUE;
        }
        c.tidy();
        c.drop_twins();
        c
    }

    /// Setup in 0.4 could add the same mic twice, which doubled its volume.
    fn drop_twins(&mut self) {
        for i in 1..self.strips.len() {
            let s = &self.strips[i];
            if matches!(s.source, Source::Mic { .. } | Source::DefaultMic) && self.strips[..i].contains(s) {
                self.strips[i] = Strip::default();
            }
        }
    }

    fn tidy(&mut self) {
        self.strips.resize(STRIPS, Strip::default());
        self.outs.resize(OUTS, Out::default());
        for (o, n) in self.outs.iter_mut().zip(NAMES) {
            if o.name.is_empty() {
                o.name = n.into();
            }
        }
        self.outs[0].shown = true;
    }

    /// The theme to show, given whether Windows itself is set to light.
    pub fn theme(&self, windows_light: bool) -> Theme {
        match self.mode {
            Mode::Light => self.light,
            Mode::Dark => self.dark,
            Mode::System if windows_light => self.light,
            Mode::System => self.dark,
        }
    }

    /// Read a preset. The window and the Windows connection stay as they are.
    pub fn open(&self, p: &std::path::Path) -> Option<Self> {
        let mut c: Self = serde_json::from_slice(&std::fs::read(p).ok()?).ok()?;
        c.tidy();
        (c.look, c.mode, c.dark, c.light, c.accent, c.looks) = (self.look, self.mode, self.dark, self.light, self.accent, self.looks.clone());
        (c.advanced, c.quit_on_close, c.link, c.latency) = (self.advanced, self.quit_on_close, self.link.clone(), self.latency);
        c.no_updates = self.no_updates;
        (c.greeted, c.map, c.eqs) = (true, self.map.clone(), self.eqs.clone());
        (c.dock, c.layouts, c.locked) = (self.dock.clone(), self.layouts.clone(), self.locked);
        (c.scenes, c.tiles) = (self.scenes.clone(), self.tiles.clone());
        c.dock_before = self.dock_before.clone();
        (c.part_looks, c.window) = (self.part_looks, self.window);
        Some(c)
    }

    pub fn save_as(&self, p: &std::path::Path) -> bool {
        serde_json::to_vec_pretty(self).is_ok_and(|b| std::fs::write(p, b).is_ok())
    }

    pub fn save(&self) {
        let Some(p) = path() else { return };
        let _ = std::fs::create_dir_all(p.parent().unwrap());
        // Write beside it, then swap, so a crash can't leave half a file.
        let tmp = p.with_extension("tmp");
        if serde_json::to_vec_pretty(self).is_ok_and(|b| std::fs::write(&tmp, b).is_ok()) {
            let _ = std::fs::rename(tmp, p);
        }
    }

    pub fn apply(&self, sh: &Shared) {
        *sh.latency.lock().unwrap() = self.latency;
        *sh.shortcuts.lock().unwrap() = self.shortcuts.clone();
        *sh.link.lock().unwrap() = self.link.clone();
        for (i, s) in self.strips.iter().enumerate() {
            let p = &sh.strips[i];
            p.gain_db.set(s.gain);
            p.low.set(s.low);
            p.mid.set(s.mid);
            p.high.set(s.high);
            p.gate.set(s.gate);
            p.comp.set(s.comp);
            p.pan.set(s.pan);
            p.denoise.set(s.denoise);
            p.limit.set(s.limit);
            p.reverb.set(s.reverb);
            p.echo.set(s.echo);
            p.deess.set(s.deess);
            p.warm.set(s.warm);
            p.level.set(s.level);
            p.smart.store(s.smart, Relaxed);
            p.mono.store(s.mono, Relaxed);
            p.mute.store(s.mute, Relaxed);
            p.wires.store(s.wires.unwrap_or_else(|| straight(s.routes)), Relaxed);
            p.center.store(s.center, Relaxed);
            for (o, v) in p.send_db.iter().enumerate() {
                v.set(s.sends.get(o).copied().unwrap_or(0.0));
            }
            *p.eq.lock().unwrap() = fill_eq(&s.eq);
            *p.fine.lock().unwrap() = s.fine;
            *p.cleaner.lock().unwrap() = s.cleaner.clone();
            p.fine_gen.fetch_add(1, Relaxed);
            // A file from last time waits for the play button.
            sh.players[i].pause.store(true, Relaxed);
            sh.in_slots[i].set(s.source.clone());
        }
        for (i, o) in self.outs.iter().enumerate() {
            sh.outs[i].gain_db.set(o.gain);
            sh.outs[i].mono.store(o.mono, Relaxed);
            sh.outs[i].delay_ms.set(o.delay);
            sh.outs[i].reverb.set(o.reverb);
            sh.outs[i].echo.set(o.echo);
            *sh.outs[i].eq.lock().unwrap() = fill_eq(&o.eq);
            sh.outs[i].eq_gen.fetch_add(1, Relaxed);
            sh.outs[i].mute.store(o.mute, Relaxed);
            sh.out_slots[i].set(o.device.clone());
        }
    }

    /// Read the live values back out of the engine.
    pub fn capture(&mut self, sh: &Shared) {
        self.latency = *sh.latency.lock().unwrap();
        self.shortcuts = sh.shortcuts.lock().unwrap().clone();
        self.link = sh.link.lock().unwrap().clone();
        for (i, s) in self.strips.iter_mut().enumerate() {
            let p = &sh.strips[i];
            *s = Strip {
                source: sh.in_slots[i].get(),
                gain: p.gain_db.get(),
                low: p.low.get(),
                mid: p.mid.get(),
                high: p.high.get(),
                gate: p.gate.get(),
                comp: p.comp.get(),
                pan: p.pan.get(),
                denoise: p.denoise.get(),
                limit: p.limit.get(),
                reverb: p.reverb.get(),
                echo: p.echo.get(),
                deess: p.deess.get(),
                warm: p.warm.get(),
                level: p.level.get(),
                smart: p.smart.load(Relaxed),
                mono: p.mono.load(Relaxed),
                mute: p.mute.load(Relaxed),
                routes: (0..OUTS).filter(|&o| p.goes_to(o)).fold(0, |m, o| m | 1 << o),
                wires: Some(p.wires.load(Relaxed)),
                eq: p.eq.lock().unwrap().to_vec(),
                fine: *p.fine.lock().unwrap(),
                center: p.center.load(Relaxed),
                sends: p.send_db.iter().map(|v| v.get()).collect(),
                cleaner: p.cleaner.lock().unwrap().clone(),
                shown: s.shown || sh.in_slots[i].get() != Source::None,
                audio: s.audio,
            };
        }
        for (i, o) in self.outs.iter_mut().enumerate() {
            o.device = sh.out_slots[i].get();
            o.shown |= o.device != Output::None;
            o.gain = sh.outs[i].gain_db.get();
            o.mono = sh.outs[i].mono.load(Relaxed);
            o.delay = sh.outs[i].delay_ms.get();
            o.reverb = sh.outs[i].reverb.get();
            o.echo = sh.outs[i].echo.get();
            o.eq = sh.outs[i].eq.lock().unwrap().to_vec();
            o.mute = sh.outs[i].mute.load(Relaxed);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn doubled_mic_goes_and_different_ones_stay() {
        let mut c = Config::default();
        let mic = Strip { source: Source::Mic { id: "a".into(), name: "Headset".into() }, shown: true, wires: Some(9), ..Default::default() };
        c.strips[0] = mic.clone();
        c.strips[1] = Strip { source: Source::AllPc, shown: true, ..Default::default() };
        c.strips[2] = mic.clone();
        c.strips[3] = Strip { gain: -6.0, ..mic.clone() };
        c.drop_twins();
        assert!(c.strips[0] == mic && c.strips[1].shown && c.strips[2] == Strip::default() && c.strips[3].shown);
    }

    #[test]
    fn sources_land_in_the_right_group() {
        let s = |source, audio| Strip { source, audio, ..Default::default() }.is_audio();
        assert!(!s(Source::DefaultMic, true) && s(Source::App("a.exe".into()), false) && s(Source::AllPc, false));
        assert!(s(Source::None, true) && !s(Source::None, false));
    }
}
