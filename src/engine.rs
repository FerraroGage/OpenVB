//! Shared state and the mixer itself. The UI writes atomics, the audio thread reads
//! them, so moving a fader can never make the audio wait.

use crate::dsp::{self, Limiter, StripDsp, Tone};
use crate::resample::{Reader, Stats};
use rtrb::Producer;
use serde::{Deserialize, Serialize};
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering::Relaxed};
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

pub const STRIPS: usize = 6;
pub const OUTS: usize = 4;
const BLOCK: usize = 256;

#[derive(Default)]
pub struct AtomicF32(AtomicU32);
impl AtomicF32 {
    pub fn get(&self) -> f32 {
        f32::from_bits(self.0.load(Relaxed))
    }
    pub fn set(&self, v: f32) {
        self.0.store(v.to_bits(), Relaxed)
    }
    /// Keep the largest value until someone reads it. Positive floats sort like integers.
    fn raise(&self, v: f32) {
        self.0.fetch_max(v.max(0.0).to_bits(), Relaxed);
    }
    pub fn take(&self) -> f32 {
        f32::from_bits(self.0.swap(0, Relaxed))
    }
}

#[derive(Clone, PartialEq, Debug, Serialize, Deserialize, Default)]
pub enum Source {
    #[default]
    None,
    DefaultMic,
    Mic {
        id: String,
        name: String,
    },
    /// What an output device is playing.
    Playing {
        id: String,
        name: String,
    },
    /// Every sound on the PC except this mixer's own output.
    AllPc,
    /// One program, by .exe name.
    App(String),
}

#[derive(Clone, PartialEq, Debug, Serialize, Deserialize, Default)]
pub enum Output {
    #[default]
    None,
    Default,
    Device {
        id: String,
        name: String,
    },
}

#[derive(Clone, Debug, PartialEq, Default)]
pub enum Status {
    #[default]
    Off,
    Live {
        rate: u32,
        period_ms: f32,
    },
    Waiting(String),
}

#[derive(Clone, Copy, PartialEq, Debug, Serialize, Deserialize, Default)]
pub enum Latency {
    Lowest,
    #[default]
    Balanced,
    Safe,
}

impl Latency {
    fn safety_ms(self) -> f32 {
        match self {
            Latency::Lowest => 1.0,
            Latency::Balanced => 4.0,
            Latency::Safe => 20.0,
        }
    }
}

/// What to open, plus a counter that tells the device thread to reopen.
pub struct Slot<T> {
    want: Mutex<T>,
    gen: AtomicU64,
    status: Mutex<Status>,
    pub stats: Arc<Stats>,
}

impl<T: Clone + PartialEq + Default> Default for Slot<T> {
    fn default() -> Self {
        Self { want: Default::default(), gen: AtomicU64::new(1), status: Default::default(), stats: Default::default() }
    }
}

impl<T: Clone + PartialEq> Slot<T> {
    pub fn set(&self, v: T) {
        *self.want.lock().unwrap() = v;
        self.reopen();
    }
    pub fn get(&self) -> T {
        self.want.lock().unwrap().clone()
    }
    pub fn reopen(&self) {
        self.stats.dropouts.store(0, Relaxed);
        self.stats.extra.store(0, Relaxed);
        self.gen.fetch_add(1, Relaxed);
    }
    pub fn status(&self) -> Status {
        self.status.lock().unwrap().clone()
    }
    pub fn set_status(&self, s: Status) {
        *self.status.lock().unwrap() = s;
    }
}

#[derive(Default)]
pub struct StripParams {
    pub gain_db: AtomicF32,
    pub low: AtomicF32,
    pub mid: AtomicF32,
    pub high: AtomicF32,
    pub gate: AtomicF32,
    pub comp: AtomicF32,
    pub pan: AtomicF32,
    pub mono: AtomicBool,
    pub mute: AtomicBool,
    pub solo: AtomicBool,
    pub routes: AtomicU32,
    /// Routes switched off because they would howl.
    pub blocked: AtomicU32,
    pub meter: [AtomicF32; 2],
}

impl StripParams {
    /// Back to a blank strip, so nothing hidden keeps affecting the mix.
    pub fn reset(&self) {
        for v in [&self.gain_db, &self.low, &self.mid, &self.high, &self.gate, &self.comp, &self.pan] {
            v.set(0.0);
        }
        for v in [&self.mono, &self.mute, &self.solo] {
            v.store(false, Relaxed);
        }
        self.routes.store(0, Relaxed);
    }
}

#[derive(Default)]
pub struct OutParams {
    pub gain_db: AtomicF32,
    pub mute: AtomicBool,
    pub meter: [AtomicF32; 2],
}

#[derive(Clone, Default, PartialEq, Debug)]
pub struct Device {
    pub id: String,
    pub name: String,
}

#[derive(Clone, Default)]
pub struct Devices {
    pub mics: Vec<Device>,
    pub outs: Vec<Device>,
    pub default_mic: Device,
    pub default_out: Device,
}

#[derive(Clone, Default)]
pub struct App {
    pub exe: String,
    pub volume: f32,
    pub mute: bool,
    pub peak: f32,
}

pub enum Cmd {
    AppVolume(String, f32),
    AppMute(String, bool),
}

#[derive(Default)]
pub struct Shared {
    pub strips: [StripParams; STRIPS],
    pub outs: [OutParams; OUTS],
    pub in_slots: [Slot<Source>; STRIPS],
    pub out_slots: [Slot<Output>; OUTS],
    pub rate: AtomicU32,
    pub latency: Mutex<Latency>,
    pub load: AtomicF32,
    pub delay_ms: AtomicF32,
    pub quit: AtomicBool,
    pub visible: AtomicBool,
    pub hotkeys: AtomicBool,
    pub devices: Mutex<Devices>,
    pub apps: Mutex<Vec<App>>,
    pub cmds: Mutex<Vec<Cmd>>,
}

/// Lets a device loop notice that it should close or reopen.
pub struct Stop<'a> {
    shared: &'a Shared,
    gen: &'a AtomicU64,
    seen: u64,
    rate: Option<u32>,
}

impl Stop<'_> {
    pub fn now(&self) -> bool {
        self.gen.load(Relaxed) != self.seen || self.shared.quit.load(Relaxed) || self.rate.is_some_and(|r| r != self.shared.rate.load(Relaxed))
    }
    fn nap(&self, ms: u64) {
        let end = Instant::now() + Duration::from_millis(ms);
        while !self.now() && Instant::now() < end {
            std::thread::sleep(Duration::from_millis(20));
        }
    }
}

enum Plug {
    Input(usize, Option<Box<Reader>>),
    Output(usize, Option<Producer<[f32; 2]>>),
}

/// Handed to device threads so they can connect themselves to the mixer.
#[derive(Clone)]
pub struct Patch {
    tx: Sender<Plug>,
    shared: Arc<Shared>,
    index: usize,
}

impl Patch {
    fn safety(&self, rate: u32) -> usize {
        (self.shared.latency.lock().unwrap().safety_ms() * rate as f32 / 1000.0) as usize
    }
    #[cfg(windows)]
    pub fn latency(&self) -> Latency {
        *self.shared.latency.lock().unwrap()
    }

    /// Called by an input once its device is open. `period` is in frames.
    pub fn input(&self, rate: u32, period: usize, bursty: bool) -> Producer<[f32; 2]> {
        let slot = &self.shared.in_slots[self.index];
        let (tx, rx) = crate::resample::queue(rate as usize / 2);
        let engine = self.shared.rate.load(Relaxed);
        let block = (BLOCK as f32 * rate as f32 / engine as f32) as usize;
        // Those sources also arrive less evenly, and can't tune themselves for the same reason.
        let target = period + block + self.safety(rate) + if bursty { rate as usize / 100 } else { 0 };
        // Programs and "what's playing" sources stop sending when silent; that is not a dropout.
        let drops = if bursty { Default::default() } else { slot.stats.clone() };
        let _ = self.tx.send(Plug::Input(self.index, Some(Box::new(Reader::new(rx, rate, engine, target, !bursty, drops)))));
        slot.set_status(Status::Live { rate, period_ms: (period + target) as f32 * 1000.0 / rate as f32 });
        tx
    }

    /// Called by outputs 2 and up. The first output drives the mixer directly instead.
    pub fn output(&self, rate: u32, period: usize) -> Reader {
        let slot = &self.shared.out_slots[self.index];
        let engine = self.shared.rate.load(Relaxed);
        let (tx, rx) = crate::resample::queue(engine as usize / 2);
        let per = (period as f32 * engine as f32 / rate as f32) as usize;
        // The mixer may hand over a full 10 ms at once.
        let target = per + engine as usize / 100 + self.safety(engine);
        let _ = self.tx.send(Plug::Output(self.index, Some(tx)));
        slot.set_status(Status::Live { rate, period_ms: target as f32 * 1000.0 / engine as f32 + period as f32 * 1000.0 / rate as f32 });
        Reader::new(rx, engine, rate, target, true, slot.stats.clone())
    }
}

pub struct Mixer {
    shared: Arc<Shared>,
    rx: Receiver<Plug>,
    trash: Sender<Plug>,
    rate: u32,
    inputs: [Option<Box<Reader>>; STRIPS],
    aux: [Option<Producer<[f32; 2]>>; OUTS],
    dsp: [StripDsp; STRIPS],
    limit: [Limiter; OUTS],
    sends: [[f32; OUTS]; STRIPS],
    strip_gain: [f32; STRIPS],
    out_gain: [f32; OUTS],
    buses: [[[f32; 2]; BLOCK]; OUTS],
}

impl Mixer {
    fn new(shared: Arc<Shared>, rx: Receiver<Plug>, trash: Sender<Plug>, rate: u32) -> Self {
        Self {
            shared,
            rx,
            trash,
            rate,
            inputs: Default::default(),
            aux: Default::default(),
            dsp: std::array::from_fn(|_| StripDsp::new(rate as f32)),
            limit: std::array::from_fn(|_| Limiter::new(rate as f32)),
            sends: [[0.0; OUTS]; STRIPS],
            strip_gain: [0.0; STRIPS],
            out_gain: [0.0; OUTS],
            buses: [[[0.0; 2]; BLOCK]; OUTS],
        }
    }

    /// Match the sample rate of the first output, so the main path is never resampled twice.
    pub fn set_rate(&mut self, rate: u32) {
        if rate != self.rate {
            self.rate = rate;
            self.dsp = std::array::from_fn(|_| StripDsp::new(rate as f32));
            self.limit = std::array::from_fn(|_| Limiter::new(rate as f32));
            self.inputs = Default::default();
            self.aux = Default::default();
        }
        self.shared.rate.store(rate, Relaxed);
    }

    /// Mix the next `out.len()` frames. `out` receives output 1.
    pub fn process(&mut self, out: &mut [[f32; 2]]) {
        let t = Instant::now();
        // Old queues go to another thread to be freed, so nothing here touches the allocator.
        while let Ok(p) = self.rx.try_recv() {
            let old = match p {
                Plug::Input(i, r) => Plug::Input(i, std::mem::replace(&mut self.inputs[i], r)),
                Plug::Output(i, w) => Plug::Output(i, std::mem::replace(&mut self.aux[i], w)),
            };
            let _ = self.trash.send(old);
        }
        let n = out.len();
        for c in out.chunks_mut(BLOCK) {
            self.block(c);
        }
        if n > 0 {
            let used = t.elapsed().as_secs_f32() * self.rate as f32 / n as f32;
            let l = &self.shared.load;
            l.set(l.get() + (used - l.get()) * 0.02);
        }
    }

    fn block(&mut self, out: &mut [[f32; 2]]) {
        let n = out.len();
        let shared = &*self.shared;
        for b in self.buses.iter_mut() {
            b[..n].fill([0.0; 2]);
        }
        let any_solo = shared.strips.iter().any(|s| s.solo.load(Relaxed));
        let mut tmp = [[0f32; 2]; BLOCK];
        for (i, p) in shared.strips.iter().enumerate() {
            let Some(rd) = self.inputs[i].as_mut() else {
                self.sends[i] = [0.0; OUTS];
                continue;
            };
            let buf = &mut tmp[..n];
            rd.pull(buf);
            self.dsp[i].run(
                buf,
                Tone { low: p.low.get(), mid: p.mid.get(), high: p.high.get(), gate: p.gate.get(), comp: p.comp.get(), pan: p.pan.get(), mono: p.mono.load(Relaxed) },
            );
            let g = level(p.gain_db.get());
            dsp::ramp(buf, self.strip_gain[i], g);
            self.strip_gain[i] = g;
            let pk = dsp::peak2(buf);
            p.meter[0].raise(pk[0]);
            p.meter[1].raise(pk[1]);
            let on = !p.mute.load(Relaxed) && (!any_solo || p.solo.load(Relaxed));
            let routes = if on { p.routes.load(Relaxed) & !p.blocked.load(Relaxed) } else { 0 };
            for o in 0..OUTS {
                let g = if routes >> o & 1 == 1 { 1.0 } else { 0.0 };
                dsp::add_ramp(&mut self.buses[o][..n], buf, self.sends[i][o], g);
                self.sends[i][o] = g;
            }
        }
        for (o, p) in shared.outs.iter().enumerate() {
            let buf = &mut self.buses[o][..n];
            let g = if p.mute.load(Relaxed) { 0.0 } else { level(p.gain_db.get()) };
            dsp::ramp(buf, self.out_gain[o], g);
            self.out_gain[o] = g;
            self.limit[o].run(buf);
            let pk = dsp::peak2(buf);
            p.meter[0].raise(pk[0]);
            p.meter[1].raise(pk[1]);
            if let Some(w) = self.aux[o].as_mut() {
                for f in buf.iter() {
                    let _ = w.push(*f);
                }
            }
        }
        out.copy_from_slice(&self.buses[0][..n]);
    }

    /// Keep the other outputs running when there is no first output to set the pace.
    fn run_timer(&mut self, stop: &Stop, limit: Option<Duration>) {
        let start = Instant::now();
        let mut done = 0u64;
        let mut buf = [[0f32; 2]; BLOCK];
        while !stop.now() && limit.is_none_or(|l| start.elapsed() < l) {
            std::thread::sleep(Duration::from_millis(3));
            let due = (start.elapsed().as_secs_f64() * self.rate as f64) as u64;
            if due - done > self.rate as u64 / 5 {
                done = due; // asleep or stalled: don't try to catch up
            }
            while due - done >= BLOCK as u64 {
                self.process(&mut buf);
                done += BLOCK as u64;
            }
        }
    }
}

/// The bottom of the fader is true silence.
fn level(gain_db: f32) -> f32 {
    if gain_db <= -59.9 {
        0.0
    } else {
        dsp::db(gain_db)
    }
}

pub struct Engine {
    pub shared: Arc<Shared>,
    threads: Vec<std::thread::JoinHandle<()>>,
}

impl Engine {
    pub fn start(shared: Arc<Shared>) -> Self {
        shared.rate.store(48000, Relaxed);
        let (tx, rx) = channel();
        let (trash, bin) = channel::<Plug>();
        let mut threads = vec![];
        let mut go = |name: String, f: Box<dyn FnOnce() + Send>| {
            threads.push(std::thread::Builder::new().name(name).spawn(f).unwrap());
        };

        let sh = shared.clone();
        go(
            "mixer".into(),
            Box::new(move || {
                crate::backend::audio_thread_setup();
                let mut mixer = Mixer::new(sh.clone(), rx, trash, 48000);
                let slot = &sh.out_slots[0];
                while !sh.quit.load(Relaxed) {
                    let stop = Stop { shared: &sh, gen: &slot.gen, seen: slot.gen.load(Relaxed), rate: None };
                    let want = slot.get();
                    if want == Output::None {
                        slot.set_status(Status::Off);
                        mixer.run_timer(&stop, None);
                        continue;
                    }
                    let lat = *sh.latency.lock().unwrap();
                    if let Err(e) = crate::backend::run_main(&want, lat, &mut mixer, slot, &stop) {
                        slot.set_status(Status::Waiting(e));
                        mixer.run_timer(&stop, Some(Duration::from_secs(1)));
                    }
                }
            }),
        );

        for i in 0..STRIPS {
            let sh = shared.clone();
            let patch = Patch { tx: tx.clone(), shared: shared.clone(), index: i };
            go(
                format!("input {}", i + 1),
                Box::new(move || {
                    crate::backend::audio_thread_setup();
                    let slot = &sh.in_slots[i];
                    while !sh.quit.load(Relaxed) {
                        let stop = Stop { shared: &sh, gen: &slot.gen, seen: slot.gen.load(Relaxed), rate: Some(sh.rate.load(Relaxed)) };
                        let want = slot.get();
                        if want == Source::None {
                            slot.set_status(Status::Off);
                            stop.nap(3_600_000);
                            continue;
                        }
                        let r = crate::backend::run_input(&want, &patch, &stop);
                        let _ = patch.tx.send(Plug::Input(i, None));
                        if let Err(e) = r {
                            slot.set_status(Status::Waiting(e));
                            stop.nap(1000);
                        }
                    }
                }),
            );
        }

        for i in 1..OUTS {
            let sh = shared.clone();
            let patch = Patch { tx: tx.clone(), shared: shared.clone(), index: i };
            go(
                format!("output {}", i + 1),
                Box::new(move || {
                    crate::backend::audio_thread_setup();
                    let slot = &sh.out_slots[i];
                    while !sh.quit.load(Relaxed) {
                        let stop = Stop { shared: &sh, gen: &slot.gen, seen: slot.gen.load(Relaxed), rate: Some(sh.rate.load(Relaxed)) };
                        let want = slot.get();
                        if want == Output::None {
                            slot.set_status(Status::Off);
                            stop.nap(3_600_000);
                            continue;
                        }
                        let r = crate::backend::run_output(&want, &patch, &stop);
                        let _ = patch.tx.send(Plug::Output(i, None));
                        if let Err(e) = r {
                            slot.set_status(Status::Waiting(e));
                            stop.nap(1000);
                        }
                    }
                }),
            );
        }

        let sh = shared.clone();
        go(
            "watcher".into(),
            Box::new(move || {
                crate::backend::watch(&sh, &mut || {
                    while bin.try_recv().is_ok() {}
                    housekeeping(&sh);
                });
            }),
        );
        Self { shared, threads }
    }

    pub fn stop(&mut self) {
        self.shared.quit.store(true, Relaxed);
        for t in self.threads.drain(..) {
            let _ = t.join();
        }
    }
}

/// Follow changed Windows defaults and switch off routes that would feed back.
fn housekeeping(sh: &Shared) {
    let d = sh.devices.lock().unwrap().clone();
    let outs: [Device; OUTS] = std::array::from_fn(|o| match sh.out_slots[o].get() {
        Output::None => Device::default(),
        Output::Default => d.default_out.clone(),
        Output::Device { id, name } => Device { id, name },
    });
    let mut widest = 0f32;
    for (i, s) in sh.strips.iter().enumerate() {
        let src = sh.in_slots[i].get();
        let mask = (0..OUTS).filter(|&o| howls(&src, &outs[o], &d.default_mic)).fold(0, |m, o| m | 1 << o);
        s.blocked.store(mask, Relaxed);
        if let Status::Live { period_ms, .. } = sh.in_slots[i].status() {
            widest = widest.max(period_ms + sh.in_slots[i].stats.extra.load(Relaxed) as f32 / 10.0);
        }
    }
    let main = match sh.out_slots[0].status() {
        Status::Live { period_ms, .. } => period_ms,
        _ => 0.0,
    };
    sh.delay_ms.set(if widest > 0.0 && main > 0.0 { widest + main } else { 0.0 });
}

/// Would sending `src` to `out` feed it back into itself?
pub fn howls(src: &Source, out: &Device, default_mic: &Device) -> bool {
    if out.id.is_empty() {
        return false;
    }
    match src {
        Source::Playing { id, .. } => *id == out.id,
        Source::Mic { name, .. } => same_cable(name, &out.name),
        Source::DefaultMic => same_cable(&default_mic.name, &out.name),
        _ => false,
    }
}

/// A virtual cable's two ends share the name in brackets: "CABLE Output (X)" / "CABLE Input (X)".
fn same_cable(mic: &str, out: &str) -> bool {
    let tag = |s: &str| s.split_once('(').map(|(a, b)| (a.to_lowercase(), b.to_lowercase()));
    match (tag(mic), tag(out)) {
        (Some((ma, mb)), Some((oa, ob))) => mb == ob && ma.contains("cable") && oa.contains("cable"),
        _ => false,
    }
}

#[cfg(test)]
pub fn test_mixer(shared: Arc<Shared>) -> (Mixer, Vec<Patch>) {
    shared.rate.store(48000, Relaxed);
    let (tx, rx) = channel();
    let (trash, bin) = channel();
    std::mem::forget(bin);
    let p = (0..STRIPS).map(|index| Patch { tx: tx.clone(), shared: shared.clone(), index }).collect();
    (Mixer::new(shared, rx, trash, 48000), p)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn feedback_is_caught() {
        let dev = |id: &str, name: &str| Device { id: id.into(), name: name.into() };
        let cable = dev("x", "CABLE Input (VB-Audio Virtual Cable)");
        let mic = Source::Mic { id: "m".into(), name: "CABLE Output (VB-Audio Virtual Cable)".into() };
        assert!(howls(&mic, &cable, &Device::default()));
        assert!(!howls(&mic, &dev("s", "Speakers (Realtek Audio)"), &Device::default()));
        // A headset's own mic and earphones share a name but are not a loop.
        let hs = Source::Mic { id: "m".into(), name: "Microphone (USB Headset)".into() };
        assert!(!howls(&hs, &dev("h", "Speakers (USB Headset)"), &Device::default()));
        assert!(howls(&Source::Playing { id: "s".into(), name: String::new() }, &dev("s", "Speakers"), &Device::default()));
    }

    #[test]
    fn routing_mute_and_solo() {
        let sh = Arc::new(Shared::default());
        let (mut m, p) = test_mixer(sh.clone());
        let mut a = p[0].input(48000, 480, false);
        let mut b = p[1].input(48000, 480, false);
        let mut o2 = p[1].output(48000, 480);
        sh.strips[0].routes.store(0b01, Relaxed);
        sh.strips[1].routes.store(0b10, Relaxed);
        let mut step = |sh: &Shared| {
            let mut out = [[0f32; 2]; 480];
            let mut two = [[0f32; 2]; 480];
            for _ in 0..40 {
                for _ in 0..480 {
                    a.push([0.25; 2]).unwrap();
                    b.push([0.5; 2]).unwrap();
                }
                m.process(&mut out);
                o2.pull(&mut two);
            }
            let _ = sh;
            (out[479][0], two[479][0])
        };
        let near = |x: (f32, f32), y: (f32, f32)| assert!((x.0 - y.0).abs() < 0.002 && (x.1 - y.1).abs() < 0.002, "{x:?} {y:?}");
        near(step(&sh), (0.25, 0.5));
        sh.strips[0].routes.store(0b11, Relaxed);
        near(step(&sh), (0.25, 0.75));
        sh.strips[1].mute.store(true, Relaxed);
        near(step(&sh), (0.25, 0.25));
        sh.strips[1].mute.store(false, Relaxed);
        sh.strips[1].solo.store(true, Relaxed);
        near(step(&sh), (0.0, 0.5));
        sh.strips[1].blocked.store(0b10, Relaxed);
        near(step(&sh), (0.0, 0.0));
    }

    /// Six strips, every effect on, every route on.
    #[test]
    fn worst_case_cpu() {
        let sh = Arc::new(Shared::default());
        let (mut m, p) = test_mixer(sh.clone());
        let mut tx: Vec<_> = p.iter().map(|p| p.input(48000, 480, false)).collect();
        for s in &sh.strips {
            s.routes.store(15, Relaxed);
            for v in [&s.low, &s.mid, &s.high] {
                v.set(4.0);
            }
            s.gate.set(0.3);
            s.comp.set(0.5);
        }
        let mut out = [[0f32; 2]; 480];
        let (mut spent, mut worst) = (Duration::ZERO, Duration::ZERO);
        for k in 0..3000 {
            for t in &mut tx {
                for i in 0..480 {
                    let s = ((k * 480 + i) as f32 * 0.05).sin() * 0.3;
                    t.push([s, s]).unwrap();
                }
            }
            let t = Instant::now();
            m.process(&mut out);
            spent += t.elapsed();
            worst = worst.max(t.elapsed());
        }
        println!("30 s of audio mixed in {spent:?} = {:.2}% of one core, slowest 10 ms block {worst:?}", spent.as_secs_f64() / 30.0 * 100.0);
    }
}
