//! Shared state and the mixer itself. The UI writes atomics, the audio thread reads
//! them, so moving a fader can never make the audio wait.

use crate::dsp::{self, Biquad, Fine, Limiter, Shape, StripDsp, Tone};
use crate::fx::{Center, Cleaner, Delay, Denoise, Echo, Reverb};
use crate::link::Link;
use crate::resample::{Reader, Stats};
use rtrb::{Consumer, Producer};
use serde::{Deserialize, Serialize};
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering::Relaxed};
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

pub const STRIPS: usize = 8;
pub const OUTS: usize = 8;
pub const BANDS: usize = 6;
/// Everything that can be recorded: outputs first, then sources.
pub const TAPES: usize = OUTS + STRIPS;
/// The output called "Chat mic" to begin with.
pub const CHAT: usize = 3;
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
    /// An audio file, played once.
    File(String),
    /// A VBAN stream from another device, by name.
    Net {
        stream: String,
        port: u16,
    },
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
    /// Sent to another device as a VBAN stream.
    Net {
        host: String,
        port: u16,
        stream: String,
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

/// Left to left and right to right.
pub const STRAIGHT: u32 = 0b1001;

/// Turn a simple on/off list of outputs into wires.
pub fn straight(routes: u32) -> u32 {
    (0..OUTS).filter(|o| routes >> o & 1 == 1).fold(0, |w, o| w | STRAIGHT << (o * 4))
}

pub struct StripParams {
    pub gain_db: AtomicF32,
    pub low: AtomicF32,
    pub mid: AtomicF32,
    pub high: AtomicF32,
    pub gate: AtomicF32,
    pub comp: AtomicF32,
    pub pan: AtomicF32,
    pub denoise: AtomicF32,
    /// 0 is off, 1 holds the source under -40 dB.
    pub limit: AtomicF32,
    pub reverb: AtomicF32,
    pub echo: AtomicF32,
    /// Softens sharp S sounds.
    pub deess: AtomicF32,
    /// Adds gentle overtones.
    pub warm: AtomicF32,
    /// Keeps talking at one loudness.
    pub level: AtomicF32,
    /// Open only for speech. Needs the smart gate tool.
    pub smart: AtomicBool,
    /// How sure the smart gate is that someone is talking.
    pub talking: AtomicF32,
    /// 0 keeps the center, 1 cuts it, 2 cuts it but keeps the bass.
    pub center: AtomicU32,
    /// Extra level on the way to each output, in dB.
    pub send_db: [AtomicF32; OUTS],
    pub mono: AtomicBool,
    pub mute: AtomicBool,
    pub solo: AtomicBool,
    /// Four bits per output: left to left, left to right, right to left, right to right.
    pub wires: AtomicU32,
    pub eq: Mutex<[Band; BANDS]>,
    pub fine: Mutex<Fine>,
    /// Goes up whenever `eq` or `fine` changes.
    pub fine_gen: AtomicU32,
    pub cleaner: Mutex<Cleaner>,
    /// Routes switched off because they would howl.
    pub blocked: AtomicU32,
    pub meter: [AtomicF32; 2],
}

impl StripParams {
    /// Back to a blank strip, so nothing hidden keeps affecting the mix.
    pub fn reset(&self) {
        for v in [
            &self.gain_db,
            &self.low,
            &self.mid,
            &self.high,
            &self.gate,
            &self.comp,
            &self.pan,
            &self.denoise,
            &self.limit,
            &self.reverb,
            &self.echo,
            &self.deess,
            &self.warm,
            &self.level,
        ] {
            v.set(0.0);
        }
        for v in [&self.mono, &self.mute, &self.solo, &self.smart] {
            v.store(false, Relaxed);
        }
        self.wires.store(0, Relaxed);
        self.center.store(0, Relaxed);
        self.send_db.iter().for_each(|v| v.set(0.0));
        *self.eq.lock().unwrap() = flat_eq();
        *self.fine.lock().unwrap() = Fine::default();
        *self.cleaner.lock().unwrap() = Cleaner::default();
        self.fine_gen.fetch_add(1, Relaxed);
    }

    /// Is any wire going to this output?
    pub fn goes_to(&self, o: usize) -> bool {
        self.wires.load(Relaxed) >> (o * 4) & 15 != 0
    }
    pub fn toggle(&self, o: usize) {
        let w = self.wires.load(Relaxed);
        let on = if self.goes_to(o) { 0 } else { STRAIGHT };
        self.wires.store(w & !(15 << (o * 4)) | on << (o * 4), Relaxed);
    }
}

#[derive(Clone, Copy, PartialEq, Debug, Serialize, Deserialize)]
pub struct Band {
    pub on: bool,
    pub shape: Shape,
    pub freq: f32,
    pub gain: f32,
    pub q: f32,
}

pub fn flat_eq() -> [Band; BANDS] {
    let b = |shape, freq| Band { on: false, shape, freq, gain: 0.0, q: 0.7 };
    [b(Shape::LowShelf, 80.0), b(Shape::Peak, 250.0), b(Shape::Peak, 800.0), b(Shape::Peak, 2500.0), b(Shape::Peak, 6000.0), b(Shape::HighShelf, 10000.0)]
}

#[derive(Clone, Copy, PartialEq, Debug, Serialize, Deserialize)]
pub enum Action {
    MuteSource,
    PushToTalk,
    MuteOutput,
}

#[derive(Clone, Copy, PartialEq, Debug, Serialize, Deserialize)]
pub struct Shortcut {
    pub ctrl: bool,
    pub alt: bool,
    pub shift: bool,
    /// Windows virtual-key code. 0 means not set yet.
    pub key: u16,
    pub action: Action,
    pub target: usize,
}

/// Runs a shortcut when its key goes down or up.
#[cfg_attr(not(windows), allow(dead_code))]
pub fn press(sh: &Shared, s: &Shortcut, down: bool) {
    let mute = match s.action {
        Action::MuteOutput => sh.outs.get(s.target).map(|o| &o.mute),
        _ => sh.strips.get(s.target).map(|p| &p.mute),
    };
    match (mute, s.action) {
        (Some(m), Action::PushToTalk) => m.store(!down, Relaxed),
        (Some(m), _) if down => {
            m.fetch_xor(true, Relaxed);
        }
        _ => {}
    }
}

pub struct OutParams {
    pub gain_db: AtomicF32,
    pub mono: AtomicBool,
    pub delay_ms: AtomicF32,
    pub reverb: AtomicF32,
    pub echo: AtomicF32,
    pub eq: Mutex<[Band; BANDS]>,
    /// Goes up whenever `eq` changes, so the audio thread knows to look.
    pub eq_gen: AtomicU32,
    pub mute: AtomicBool,
    pub meter: [AtomicF32; 2],
}

impl Default for StripParams {
    fn default() -> Self {
        Self {
            gain_db: Default::default(),
            low: Default::default(),
            mid: Default::default(),
            high: Default::default(),
            gate: Default::default(),
            comp: Default::default(),
            pan: Default::default(),
            denoise: Default::default(),
            limit: Default::default(),
            reverb: Default::default(),
            echo: Default::default(),
            deess: Default::default(),
            warm: Default::default(),
            level: Default::default(),
            smart: Default::default(),
            talking: Default::default(),
            center: Default::default(),
            send_db: Default::default(),
            mono: Default::default(),
            mute: Default::default(),
            solo: Default::default(),
            wires: Default::default(),
            eq: Mutex::new(flat_eq()),
            fine: Default::default(),
            fine_gen: Default::default(),
            cleaner: Default::default(),
            blocked: Default::default(),
            meter: Default::default(),
        }
    }
}

impl Default for OutParams {
    fn default() -> Self {
        Self {
            gain_db: Default::default(),
            mono: Default::default(),
            delay_ms: Default::default(),
            reverb: Default::default(),
            echo: Default::default(),
            eq: Mutex::new(flat_eq()),
            eq_gen: Default::default(),
            mute: Default::default(),
            meter: Default::default(),
        }
    }
}

/// Buttons and clock for a source that plays a file. Times are in seconds.
#[derive(Default)]
pub struct Player {
    pub pause: AtomicBool,
    pub repeat: AtomicBool,
    pub at: AtomicF32,
    pub length: AtomicF32,
    /// Where to jump to, plus one. 0 means nobody asked.
    jump: AtomicF32,
}

impl Player {
    pub fn jump_to(&self, secs: f32) {
        self.jump.set(secs.max(0.0) + 1.0);
    }
    pub fn jump(&self) -> Option<f32> {
        let v = self.jump.take();
        (v >= 1.0).then_some(v - 1.0)
    }
    pub fn asked(&self) -> bool {
        self.jump.get() >= 1.0
    }
}

#[derive(Clone, Default, PartialEq, Debug, Serialize, Deserialize)]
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
    /// The window is drawing slowly because nothing moves.
    pub resting: AtomicBool,
    /// Draw the window now.
    pub wake: std::sync::OnceLock<Box<dyn Fn() + Send + Sync>>,
    pub shortcuts: Mutex<Vec<Shortcut>>,
    pub link: Mutex<Link>,
    /// Outputs first, then sources.
    pub recording: [AtomicBool; TAPES],
    pub players: [Player; STRIPS],
    /// One line for the window to show, such as where a recording went.
    pub message: Mutex<String>,
    /// Asks for a short test sound on the first output.
    pub chime: AtomicBool,
    pub scope: Scope,
    /// The channel to play without its EQ for a moment, numbered like `Scope::target`.
    pub eq_skip: AtomicU32,
    /// What other programs say they're playing, and buttons pressed for them.
    pub media: Mutex<Vec<crate::media::Media>>,
    pub media_asks: Mutex<Vec<crate::media::Ask>>,
    pub update: Mutex<crate::update::State>,
    pub no_updates: AtomicBool,
    /// Each program's own icon, by lowercase file name. None means it has none.
    pub icons: Mutex<std::collections::HashMap<String, Option<Arc<crate::media::Art>>>>,
    /// Only look for playing media while someone is looking.
    pub media_on: AtomicBool,
    pub tools: Mutex<[crate::ai::State; crate::ai::TOOLS]>,
    pub take: Take,
    /// Let the editor be heard.
    pub deck_on: AtomicBool,
    /// Another mixer is running that would fight over the devices.
    pub other_mixer: AtomicBool,
    pub devices: Mutex<Devices>,
    pub apps: Mutex<Vec<App>>,
    pub cmds: Mutex<Vec<Cmd>>,
}

/// Seconds of voice kept for tuning and for hearing yourself.
pub const TAKE_SECS: usize = 12;

/// A short recording of one mic. It plays back through that mic's own effects, over and over,
/// so every change can be heard. While it plays, only the first output gets that source.
pub struct Take {
    /// 0 is idle, 1 recording, 2 playing.
    pub state: AtomicU32,
    pub strip: AtomicU32,
    /// Skip the effects, to compare.
    pub raw: AtomicBool,
    pub at: AtomicU32,
    pub len: AtomicU32,
    sound: Box<[AtomicF32]>,
}

impl Default for Take {
    fn default() -> Self {
        let sound = (0..TAKE_SECS * 48_000).map(|_| AtomicF32::default()).collect();
        Self { state: Default::default(), strip: Default::default(), raw: Default::default(), at: Default::default(), len: Default::default(), sound }
    }
}

impl Take {
    pub fn record(&self, strip: usize) {
        self.state.store(0, Relaxed);
        self.strip.store(strip as u32, Relaxed);
        self.at.store(0, Relaxed);
        self.len.store(0, Relaxed);
        self.state.store(1, Relaxed);
    }
    pub fn play(&self) {
        if self.len.load(Relaxed) > 0 {
            self.at.store(0, Relaxed);
            self.state.store(2, Relaxed);
        }
    }
    pub fn stop(&self) {
        self.state.store(0, Relaxed);
    }
    pub fn copy(&self) -> Vec<f32> {
        self.sound[..self.len.load(Relaxed) as usize].iter().map(|v| v.get()).collect()
    }
    /// Runs on the audio thread. True while the recording stands in for the mic.
    fn run(&self, strip: usize, buf: &mut [[f32; 2]]) -> bool {
        let state = self.state.load(Relaxed);
        if state == 0 || self.strip.load(Relaxed) as usize != strip {
            return false;
        }
        let mut at = self.at.load(Relaxed) as usize;
        if state == 1 {
            for f in buf.iter() {
                if let Some(s) = self.sound.get(at) {
                    s.set((f[0] + f[1]) * 0.5);
                    at += 1;
                }
            }
            self.len.store(at as u32, Relaxed);
            if at >= self.sound.len() {
                self.state.store(0, Relaxed);
            }
        } else {
            let len = (self.len.load(Relaxed) as usize).max(1);
            for f in buf.iter_mut() {
                let v = self.sound[at % len].get();
                *f = [v, v];
                at = (at + 1) % len;
            }
        }
        self.at.store(at as u32, Relaxed);
        state == 2
    }
}

pub const SCOPE: usize = 4096;

/// The last moments of one channel after its EQ, for drawing its spectrum.
pub struct Scope {
    /// 0 is nobody, then sources, then outputs.
    pub target: AtomicU32,
    pub at: AtomicU32,
    ring: Box<[AtomicF32]>,
}

impl Default for Scope {
    fn default() -> Self {
        Self { target: Default::default(), at: Default::default(), ring: (0..SCOPE).map(|_| AtomicF32::default()).collect() }
    }
}

impl Scope {
    fn feed(&self, who: usize, buf: &[[f32; 2]]) {
        if self.target.load(Relaxed) as usize != who + 1 {
            return;
        }
        let at = self.at.load(Relaxed);
        for (k, f) in buf.iter().enumerate() {
            self.ring[(at as usize + k) % SCOPE].set((f[0] + f[1]) * 0.5);
        }
        self.at.store(at.wrapping_add(buf.len() as u32), Relaxed);
    }
    /// The newest samples, oldest first.
    pub fn read(&self, out: &mut [f32]) {
        let (at, n) = (self.at.load(Relaxed) as usize, out.len());
        for (k, v) in out.iter_mut().enumerate() {
            *v = self.ring[at.wrapping_sub(n).wrapping_add(k) % SCOPE].get();
        }
    }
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
    Record(usize, Option<Producer<[f32; 2]>>),
    Clean(usize, Box<nnnoiseless::DenoiseState<'static>>, Option<f32>),
    Ai(usize, Option<Box<crate::ai::Link>>),
    Deck(Option<Consumer<[f32; 2]>>),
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

    pub fn player(&self) -> &Player {
        &self.shared.players[self.index]
    }
    pub fn waiting(&self, why: &str) {
        self.shared.in_slots[self.index].set_status(Status::Waiting(why.into()));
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

struct StripFx {
    denoise: Denoise,
    reverb: Reverb,
    echo: Echo,
    limit: Limiter,
    eq: Eq,
    center: Center,
    ai: Option<Box<crate::ai::Link>>,
    deess: dsp::DeEss,
    level: dsp::AutoLevel,
}

impl StripFx {
    fn new(rate: f32) -> Self {
        Self {
            denoise: Denoise::new(rate),
            reverb: Reverb::new(rate),
            echo: Echo::new(rate),
            limit: Limiter::new(rate),
            eq: Eq::new(),
            center: Center::default(),
            ai: None,
            deess: Default::default(),
            level: Default::default(),
        }
    }
}

/// The six-band EQ, with the change counter it last acted on.
pub struct Eq {
    bands: [Biquad; BANDS],
    on: [bool; BANDS],
    seen: u32,
}

impl Eq {
    pub fn new() -> Self {
        Self { bands: Default::default(), on: [false; BANDS], seen: u32::MAX }
    }
    pub fn load(&mut self, rate: f32, bands: &[Band; BANDS]) {
        for (k, b) in bands.iter().enumerate() {
            self.bands[k].set(b.shape, rate, b.freq, b.q, b.gain);
            self.on[k] = b.on;
        }
    }
    pub fn run(&mut self, buf: &mut [[f32; 2]]) {
        for (f, _) in self.bands.iter_mut().zip(self.on).filter(|(_, on)| *on) {
            f.run(buf);
        }
    }
}

struct OutFx {
    delay: Delay,
    reverb: Reverb,
    echo: Echo,
    eq: Eq,
}

impl OutFx {
    fn new(rate: f32) -> Self {
        Self { delay: Delay::new(rate), reverb: Reverb::new(rate), echo: Echo::new(rate), eq: Eq::new() }
    }
}

pub struct Mixer {
    shared: Arc<Shared>,
    rx: Receiver<Plug>,
    trash: Sender<Plug>,
    rate: u32,
    inputs: [Option<Box<Reader>>; STRIPS],
    aux: [Option<Producer<[f32; 2]>>; OUTS],
    /// Recordings to files, then recordings for the editor.
    tape: [Option<Producer<[f32; 2]>>; TAPES * 2],
    /// How long each source and output has been silent, in frames.
    rest: [u32; STRIPS],
    out_rest: [u32; OUTS],
    /// The editor playing its project.
    deck: Option<Consumer<[f32; 2]>>,
    deck_gain: f32,
    fx: [StripFx; STRIPS],
    out_fx: [OutFx; OUTS],
    dsp: [StripDsp; STRIPS],
    limit: [Limiter; OUTS],
    sends: [[[f32; 4]; OUTS]; STRIPS],
    strip_gain: [f32; STRIPS],
    out_gain: [f32; OUTS],
    buses: [[[f32; 2]; BLOCK]; OUTS],
    /// Frames into the test sound, if it's playing.
    chime: Option<u32>,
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
            tape: Default::default(),
            rest: [0; STRIPS],
            out_rest: [0; OUTS],
            deck: None,
            deck_gain: 0.0,
            fx: std::array::from_fn(|_| StripFx::new(rate as f32)),
            out_fx: std::array::from_fn(|_| OutFx::new(rate as f32)),
            dsp: std::array::from_fn(|_| StripDsp::new(rate as f32)),
            limit: std::array::from_fn(|_| Limiter::new(rate as f32)),
            sends: [[[0.0; 4]; OUTS]; STRIPS],
            strip_gain: [0.0; STRIPS],
            out_gain: [0.0; OUTS],
            buses: [[[0.0; 2]; BLOCK]; OUTS],
            chime: None,
        }
    }

    #[cfg(test)]
    pub fn plug_deck(&mut self, d: Consumer<[f32; 2]>) {
        self.deck = Some(d);
    }

    /// Match the sample rate of the first output, so the main path is never resampled twice.
    pub fn set_rate(&mut self, rate: u32) {
        if rate != self.rate {
            self.rate = rate;
            self.dsp = std::array::from_fn(|_| StripDsp::new(rate as f32));
            self.limit = std::array::from_fn(|_| Limiter::new(rate as f32));
            self.inputs = Default::default();
            self.aux = Default::default();
            self.tape = Default::default();
            for fx in &mut self.fx {
                // Keep the noise model that was loaded for this strip.
                let old = std::mem::replace(fx, StripFx::new(rate as f32));
                fx.denoise = old.denoise;
                fx.denoise.set_rate(rate as f32);
                fx.ai = old.ai;
            }
            self.out_fx = std::array::from_fn(|_| OutFx::new(rate as f32));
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
                Plug::Record(i, w) => Plug::Record(i, std::mem::replace(&mut self.tape[i], w)),
                Plug::Deck(d) => Plug::Deck(std::mem::replace(&mut self.deck, d)),
                Plug::Ai(i, l) => Plug::Ai(i, std::mem::replace(&mut self.fx[i].ai, l)),
                Plug::Clean(i, m, hum) => Plug::Clean(i, self.fx[i].denoise.swap(m, hum), hum),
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
        let skip = shared.eq_skip.load(Relaxed) as usize;
        let any_solo = shared.strips.iter().any(|s| s.solo.load(Relaxed));
        let mut tmp = [[0f32; 2]; BLOCK];
        for (i, p) in shared.strips.iter().enumerate() {
            let Some(rd) = self.inputs[i].as_mut() else {
                self.sends[i] = [[0.0; 4]; OUTS];
                continue;
            };
            let buf = &mut tmp[..n];
            rd.pull(buf);
            let fx = &mut self.fx[i];
            let rehearsing = shared.take.run(i, buf);
            let plain = rehearsing && shared.take.raw.load(Relaxed);
            let before = tmp;
            let buf = &mut tmp[..n];
            // Nothing coming in and every tail has died away: effects would only turn zeros into zeros.
            let nothing = silent(buf);
            let asleep = nothing && self.rest[i] > self.rate * 4;
            if !asleep {
                match p.center.load(Relaxed) {
                    0 => {}
                    c => fx.center.run(buf, self.rate as f32, c == 2),
                }
                let clean = p.denoise.get();
                match &mut fx.ai {
                    Some(ai) => ai.run(buf),
                    None if clean > 0.0 => fx.denoise.run(buf, clean),
                    None => {}
                }
                self.dsp[i].run(
                    buf,
                    Tone { low: p.low.get(), mid: p.mid.get(), high: p.high.get(), gate: p.gate.get(), comp: p.comp.get(), pan: p.pan.get(), mono: p.mono.load(Relaxed) },
                );
                let gen = p.fine_gen.load(Relaxed);
                if gen != fx.eq.seen {
                    if let (Ok(bands), Ok(fine)) = (p.eq.try_lock(), p.fine.try_lock()) {
                        fx.eq.load(self.rate as f32, &bands);
                        self.dsp[i].fine = *fine;
                        fx.eq.seen = gen;
                    }
                }
                if skip != i + 1 {
                    fx.eq.run(buf);
                }
                let (deess, warm, even) = (p.deess.get(), p.warm.get(), p.level.get());
                if deess > 0.0 {
                    fx.deess.run(buf, self.rate as f32, deess);
                }
                if even > 0.0 {
                    fx.level.run(buf, self.rate as f32, even);
                }
                if warm > 0.0 {
                    dsp::warm(buf, warm);
                }
                shared.scope.feed(i, buf);
                let fine = self.dsp[i].fine;
                let (echo, reverb) = (p.echo.get(), p.reverb.get());
                if echo > 0.0 {
                    fx.echo.run(buf, echo, fine.echo_ms, fine.echo_repeat);
                }
                if reverb > 0.0 {
                    fx.reverb.run(buf, reverb, fine.reverb_size, fine.reverb_tone);
                }
                self.rest[i] = if nothing && silent(buf) { self.rest[i].saturating_add(n as u32) } else { 0 };
            }
            for k in [OUTS + i, TAPES + OUTS + i] {
                if let Some(w) = self.tape[k].as_mut() {
                    for f in buf.iter() {
                        let _ = w.push(*f);
                    }
                }
            }
            let g = level(p.gain_db.get());
            dsp::ramp(buf, self.strip_gain[i], g);
            self.strip_gain[i] = g;
            let limit = p.limit.get();
            if limit > 0.0 {
                fx.limit.run(buf, dsp::db(-40.0 * limit));
            }
            if plain {
                buf.copy_from_slice(&before[..n]);
            }
            let pk = dsp::peak2(buf);
            p.meter[0].raise(pk[0]);
            p.meter[1].raise(pk[1]);
            let on = !p.mute.load(Relaxed) && (!any_solo || p.solo.load(Relaxed));
            let (wires, blocked) = (p.wires.load(Relaxed), p.blocked.load(Relaxed));
            for o in 0..OUTS {
                let live = on && blocked >> o & 1 == 0;
                // Rehearsing is for your ears only.
                let (live, wires) = match (rehearsing, o) {
                    (true, 0) => (true, STRAIGHT),
                    (true, _) => (false, wires),
                    _ => (live, wires),
                };
                let lv = if live && wires >> (o * 4) & 15 != 0 { level(p.send_db[o].get()) } else { 0.0 };
                let g = std::array::from_fn(|k| if wires >> (o * 4 + k) & 1 == 1 { lv } else { 0.0 });
                dsp::add_wired(&mut self.buses[o][..n], buf, self.sends[i][o], g);
                self.sends[i][o] = g;
            }
        }
        for (o, p) in shared.outs.iter().enumerate() {
            let buf = &mut self.buses[o][..n];
            let fx = &mut self.out_fx[o];
            // The same for outputs, but waiting longer than the longest delay.
            let nothing = silent(buf);
            let asleep = nothing && self.out_rest[o] > self.rate * 3;
            if !asleep {
                if p.mono.load(Relaxed) {
                    for f in buf.iter_mut() {
                        *f = [(f[0] + f[1]) * 0.5; 2];
                    }
                }
                let (echo, reverb) = (p.echo.get(), p.reverb.get());
                if echo > 0.0 {
                    fx.echo.run(buf, echo, 320.0, 0.45);
                }
                if reverb > 0.0 {
                    fx.reverb.run(buf, reverb, 0.65, 0.5);
                }
                let gen = p.eq_gen.load(Relaxed);
                if gen != fx.eq.seen {
                    // If the window is mid-change, keep the old curve and look again next block.
                    if let Ok(bands) = p.eq.try_lock() {
                        fx.eq.load(self.rate as f32, &bands);
                        fx.eq.seen = gen;
                    }
                }
                if skip != STRIPS + o + 1 {
                    fx.eq.run(buf);
                }
                shared.scope.feed(STRIPS + o, buf);
                self.out_rest[o] = if nothing && silent(buf) { self.out_rest[o].saturating_add(n as u32) } else { 0 };
            }
            let g = if p.mute.load(Relaxed) { 0.0 } else { level(p.gain_db.get()) };
            dsp::ramp(buf, self.out_gain[o], g);
            self.out_gain[o] = g;
            self.limit[o].run(buf, 0.97);
            let pk = dsp::peak2(buf);
            p.meter[0].raise(pk[0]);
            p.meter[1].raise(pk[1]);
            for k in [o, TAPES + o] {
                if let Some(w) = self.tape[k].as_mut() {
                    for f in buf.iter() {
                        let _ = w.push(*f);
                    }
                }
            }
            // After the recording, so singing along to a project doesn't record it again.
            if o == 0 {
                if let Some(d) = self.deck.as_mut() {
                    let goal = if shared.deck_on.load(Relaxed) { g } else { 0.0 };
                    let mut play = [[0f32; 2]; BLOCK];
                    for f in &mut play[..n] {
                        *f = d.pop().unwrap_or_default();
                    }
                    dsp::ramp(&mut play[..n], self.deck_gain, goal);
                    self.deck_gain = goal;
                    let pk = dsp::peak2(&play[..n]);
                    p.meter[0].raise(pk[0]);
                    p.meter[1].raise(pk[1]);
                    for (b, d) in buf.iter_mut().zip(&play) {
                        *b = [(b[0] + d[0]).clamp(-1.0, 1.0), (b[1] + d[1]).clamp(-1.0, 1.0)];
                    }
                }
            }
            // Always running, so turning the delay up never plays old sound.
            if !asleep || o == 0 {
                fx.delay.run(buf, (p.delay_ms.get() * self.rate as f32 / 1000.0) as usize);
            }
            if let Some(w) = self.aux[o].as_mut() {
                for f in buf.iter() {
                    let _ = w.push(*f);
                }
            }
        }
        if shared.chime.swap(false, Relaxed) {
            self.chime = Some(0);
        }
        if let Some(at) = self.chime.as_mut() {
            for f in &mut self.buses[0][..n] {
                let t = *at as f32 / self.rate as f32;
                // Two soft notes, the second a little later.
                let note = |start: f32, hz: f32| {
                    let t = t - start;
                    if t < 0.0 {
                        0.0
                    } else {
                        (std::f32::consts::TAU * hz * t).sin() * (t * 200.0).min(1.0) * (-t * 6.0).exp() * 0.16
                    }
                };
                let s = note(0.0, 523.25) + note(0.16, 783.99);
                *f = [(f[0] + s).clamp(-1.0, 1.0), (f[1] + s).clamp(-1.0, 1.0)];
                *at += 1;
            }
            if *at > self.rate * 3 / 2 {
                self.chime = None;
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

/// Under -140 dB, which nothing can play.
fn silent(buf: &[[f32; 2]]) -> bool {
    buf.iter().all(|f| f[0].abs() < 1e-7 && f[1].abs() < 1e-7)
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
    tx: Sender<Plug>,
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
                        let r = match &want {
                            Source::File(p) => {
                                let r = crate::extra::play_file(p, &patch, &stop);
                                if r.is_ok() && !stop.now() {
                                    let _ = patch.tx.send(Plug::Input(i, None));
                                    patch.player().pause.store(true, Relaxed);
                                    slot.set_status(Status::Off);
                                    while !stop.now() && !patch.player().asked() && patch.player().pause.load(Relaxed) {
                                        std::thread::sleep(Duration::from_millis(30));
                                    }
                                }
                                r
                            }
                            Source::Net { stream, port } => {
                                patch.waiting("Waiting for sound from the network");
                                crate::extra::receive(stream, *port, &patch, &stop)
                            }
                            _ => crate::backend::run_input(&want, &patch, &stop),
                        };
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
                        let r = match &want {
                            Output::Net { host, port, stream } => crate::extra::send(host, *port, stream, &patch, &stop),
                            _ => crate::backend::run_output(&want, &patch, &stop),
                        };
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
                    let heard = |m: &[AtomicF32; 2]| m[0].get().max(m[1].get()) > 0.0015;
                    if sh.resting.load(Relaxed) && (sh.strips.iter().any(|s| heard(&s.meter)) || sh.outs.iter().any(|o| heard(&o.meter))) {
                        if let Some(w) = sh.wake.get() {
                            w();
                        }
                    }
                });
            }),
        );
        Self { shared, threads, tx }
    }

    /// Load the noise model a strip asks for. Runs on the caller's thread, then hands it over.
    pub fn load_cleaner(&self, i: usize) {
        let want = self.shared.strips[i].cleaner.lock().unwrap().clone();
        let sh = &self.shared;
        let clean = want == Cleaner::Studio && crate::ai::usable(sh, crate::ai::VOICE);
        let smart = sh.strips[i].smart.load(Relaxed) && crate::ai::usable(sh, crate::ai::GATE);
        // Loading takes a moment, so do it away from the window.
        let (tx, owner) = (self.tx.clone(), sh.clone());
        std::thread::spawn(move || {
            let link = if clean || smart { crate::ai::start(&owner, i, clean, smart) } else { Err(String::new()) };
            if let Err(e) = &link {
                if !e.is_empty() {
                    *owner.message.lock().unwrap() = e.clone();
                }
            }
            let _ = tx.send(Plug::Ai(i, link.ok()));
        });
        match want.build() {
            Ok(m) => {
                let _ = self.tx.send(Plug::Clean(i, m, want.hum()));
            }
            Err(e) => *self.shared.message.lock().unwrap() = e,
        }
    }

    /// Stop every copy the editor asked for.
    pub fn hush(&self) {
        (TAPES..TAPES * 2).for_each(|k| drop(self.tx.send(Plug::Record(k, None))));
    }

    /// Copies of everything some recording points hear, for the editor.
    pub fn tapper(&self) -> impl Fn(&[usize]) -> Vec<Consumer<[f32; 2]>> + Send + 'static {
        let (tx, rate) = (self.tx.clone(), self.shared.rate.load(Relaxed) as usize);
        move |points| {
            points
                .iter()
                .map(|p| {
                    let (w, r) = crate::resample::queue(rate * 4);
                    let _ = tx.send(Plug::Record(TAPES + p, Some(w)));
                    r
                })
                .collect()
        }
    }

    /// A way to plug the editor's player in from its own thread.
    pub fn deck(&self) -> impl Fn(Option<Consumer<[f32; 2]>>) + Send + 'static {
        let tx = self.tx.clone();
        move |d| drop(tx.send(Plug::Deck(d)))
    }

    /// Start or stop recording to a WAV file. Sources are numbered after the outputs.
    pub fn record(&mut self, o: usize, name: &str) {
        let sh = self.shared.clone();
        if sh.recording[o].fetch_xor(true, Relaxed) {
            return;
        }
        let rate = sh.rate.load(Relaxed);
        let (w, rx) = crate::resample::queue(rate as usize * 2);
        let _ = self.tx.send(Plug::Record(o, Some(w)));
        let (tx, name) = (self.tx.clone(), name.to_string());
        self.threads.retain(|t| !t.is_finished());
        self.threads.push(std::thread::spawn(move || {
            let done = crate::extra::record(&sh, o, &name, rate, rx);
            sh.recording[o].store(false, Relaxed);
            let _ = tx.send(Plug::Record(o, None));
            *sh.message.lock().unwrap() = match done {
                Ok(p) => format!("Saved {}", p.display()),
                Err(e) => format!("Recording stopped: {e}"),
            };
        }));
    }

    pub fn stop(&mut self) {
        self.shared.recording.iter().for_each(|r| r.store(false, Relaxed));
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
        Output::None | Output::Net { .. } => Device::default(),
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
pub fn same_cable(mic: &str, out: &str) -> bool {
    let tag = |s: &str| s.split_once('(').map(|(a, b)| (a.to_lowercase(), b.to_lowercase()));
    match (tag(mic), tag(out)) {
        (Some((ma, mb)), Some((oa, ob))) => mb == ob && (ma.contains("cable") && oa.contains("cable") || mb.contains("steam streaming microphone")),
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
        sh.strips[0].wires.store(straight(0b01), Relaxed);
        sh.strips[1].wires.store(straight(0b10), Relaxed);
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
        sh.strips[0].wires.store(straight(0b11), Relaxed);
        near(step(&sh), (0.25, 0.75));
        sh.strips[1].send_db[1].set(-6.0206);
        near(step(&sh), (0.25, 0.5));
        sh.strips[1].send_db[1].set(0.0);
        // Only the left side, sent to the right.
        let was = sh.strips[0].wires.swap(0b0010, Relaxed);
        near(step(&sh), (0.0, 0.5));
        sh.strips[0].wires.store(was, Relaxed);
        near(step(&sh), (0.25, 0.75));
        sh.strips[1].mute.store(true, Relaxed);
        near(step(&sh), (0.25, 0.25));
        sh.strips[1].mute.store(false, Relaxed);
        sh.strips[1].solo.store(true, Relaxed);
        near(step(&sh), (0.0, 0.5));
        sh.strips[1].blocked.store(0b10, Relaxed);
        near(step(&sh), (0.0, 0.0));
    }

    /// Every strip, every effect on, every route on.
    #[test]
    fn worst_case_cpu() {
        let sh = Arc::new(Shared::default());
        let (mut m, p) = test_mixer(sh.clone());
        let mut tx: Vec<_> = p.iter().map(|p| p.input(48000, 480, false)).collect();
        for s in &sh.strips {
            s.wires.store(straight(255), Relaxed);
            for v in [&s.low, &s.mid, &s.high] {
                v.set(4.0);
            }
            s.eq.lock().unwrap().iter_mut().for_each(|b| b.on = true);
            s.center.store(2, Relaxed);
            s.gate.set(0.3);
            s.comp.set(0.5);
            for v in [&s.denoise, &s.reverb, &s.echo, &s.limit] {
                v.set(0.3);
            }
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

    /// Resting while it's silent must never change what you hear, and must save work.
    #[test]
    fn resting_sounds_the_same() {
        // Noise removal goes alone: its rounding can tip a gate that sits right at its limit.
        for cleaning in [false, true] {
            let run = |rest: bool| {
                let sh = Arc::new(Shared::default());
                let (mut m, p) = test_mixer(sh.clone());
                let mut tx = p[0].input(48000, 480, false);
                let s = &sh.strips[0];
                s.wires.store(straight(1), Relaxed);
                for v in [&s.reverb, &s.echo, &s.comp, &s.level, &s.warm, &s.gate] {
                    v.set(if cleaning { 0.0 } else { 0.4 });
                }
                s.denoise.set(if cleaning { 0.4 } else { 0.0 });
                sh.outs[0].reverb.set(0.3);
                sh.outs[0].delay_ms.set(200.0);
                let (mut heard, mut spent) = (vec![], Duration::ZERO);
                for k in 0..4000 {
                    let on = k % 2000 < 100;
                    for i in 0..480 {
                        let v = if on { ((k * 480 + i) as f32 * 0.03).sin() * 0.3 } else { 0.0 };
                        tx.push([v; 2]).unwrap();
                    }
                    let mut out = [[0f32; 2]; 480];
                    if !rest {
                        (m.rest, m.out_rest) = ([0; STRIPS], [0; OUTS]);
                    }
                    let t = Instant::now();
                    m.process(&mut out);
                    if k % 2000 > 1900 {
                        spent += t.elapsed();
                    }
                    heard.extend(out);
                }
                (heard, spent)
            };
            let ((a, fast), (b, slow)) = (run(true), run(false));
            let worst = a.iter().zip(&b).map(|(a, b)| (a[0] - b[0]).abs().max((a[1] - b[1]).abs())).fold(0.0, f32::max);
            println!("silent second: {slow:?} before, {fast:?} resting. Biggest difference {worst:e}");
            assert!(worst < 1e-5, "{worst}");
            assert!(fast < slow);
        }
    }
}
