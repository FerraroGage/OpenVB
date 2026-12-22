//! Settings, saved as readable JSON in %APPDATA%\OpenVB\settings.json.
use crate::engine::*;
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
    pub mono: bool,
    pub mute: bool,
    pub routes: u32,
    pub shown: bool,
}

#[derive(Serialize, Deserialize, Clone, PartialEq, Default)]
#[serde(default)]
pub struct Out {
    pub name: String,
    pub device: Output,
    pub gain: f32,
    pub mute: bool,
    pub shown: bool,
}

#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Default, Debug)]
pub enum Look {
    #[default]
    Console,
    Channels,
    Compact,
}

#[derive(Serialize, Deserialize, Clone, PartialEq)]
#[serde(default)]
pub struct Config {
    pub look: Look,
    pub advanced: bool,
    pub strips: Vec<Strip>,
    pub outs: Vec<Out>,
    pub latency: Latency,
    pub hotkeys: bool,
}

impl Default for Config {
    fn default() -> Self {
        let mut strips = vec![Strip::default(); STRIPS];
        // The mic starts out routed only to "Chat mic": sending it to speakers would howl.
        strips[0] = Strip { source: Source::DefaultMic, routes: 0b1000, shown: true, ..Default::default() };
        let mut outs: Vec<Out> = ["Main", "Second", "Stream", "Chat mic"].iter().map(|n| Out { name: n.to_string(), ..Default::default() }).collect();
        outs[0].device = Output::Default;
        outs[0].shown = true;
        outs[3].shown = true;
        Self { look: Look::Console, advanced: false, strips, outs, latency: Latency::Balanced, hotkeys: false }
    }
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
        c.strips.resize(STRIPS, Strip::default());
        c.outs.resize(OUTS, Out::default());
        c.outs[0].shown = true;
        c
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
        sh.hotkeys.store(self.hotkeys, Relaxed);
        for (i, s) in self.strips.iter().enumerate() {
            let p = &sh.strips[i];
            p.gain_db.set(s.gain);
            p.low.set(s.low);
            p.mid.set(s.mid);
            p.high.set(s.high);
            p.gate.set(s.gate);
            p.comp.set(s.comp);
            p.pan.set(s.pan);
            p.mono.store(s.mono, Relaxed);
            p.mute.store(s.mute, Relaxed);
            p.routes.store(s.routes, Relaxed);
            sh.in_slots[i].set(s.source.clone());
        }
        for (i, o) in self.outs.iter().enumerate() {
            sh.outs[i].gain_db.set(o.gain);
            sh.outs[i].mute.store(o.mute, Relaxed);
            sh.out_slots[i].set(o.device.clone());
        }
    }

    /// Read the live values back out of the engine.
    pub fn capture(&mut self, sh: &Shared) {
        self.latency = *sh.latency.lock().unwrap();
        self.hotkeys = sh.hotkeys.load(Relaxed);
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
                mono: p.mono.load(Relaxed),
                mute: p.mute.load(Relaxed),
                routes: p.routes.load(Relaxed),
                shown: s.shown || sh.in_slots[i].get() != Source::None,
            };
        }
        for (i, o) in self.outs.iter_mut().enumerate() {
            o.device = sh.out_slots[i].get();
            o.shown |= o.device != Output::None;
            o.gain = sh.outs[i].gain_db.get();
            o.mute = sh.outs[i].mute.load(Relaxed);
        }
    }
}
