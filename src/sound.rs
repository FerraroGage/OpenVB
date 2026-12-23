//! The sound side of the editor: recordings on disk, mixing a project, measuring and exporting.
//! Playing and exporting run the same mix, so a file sounds like what you heard.
use crate::dsp::{self, AutoLevel, DeEss, Limiter, StripDsp, Tone};
use crate::engine::{AtomicF32, Eq, Shared, BANDS};
use crate::fx::{Denoise, Reverb};
use crate::studio::*;
use rtrb::Consumer;
use std::collections::HashMap;
use std::fs::File;
use std::io::{BufWriter, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicI64, Ordering::Relaxed};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

type Frame = [f32; 2];
const HEAD: usize = 44;
/// Frames behind each point of the drawn wave, near and far.
pub const NEAR: usize = 256;
pub const FAR: usize = NEAR * 32;

fn oops(e: impl std::fmt::Display) -> String {
    e.to_string()
}

/// A finished recording. The file is mapped, so even hours of sound take no memory.
pub struct Sound {
    map: memmap2::Mmap,
    ch: usize,
    pub frames: usize,
    waves: OnceLock<[Vec<[f32; 2]>; 2]>,
}

impl Sound {
    pub fn open(p: &Path) -> Result<Arc<Self>, String> {
        let f = File::open(p).map_err(|_| "A recording is missing".to_string())?;
        // Safe as long as nobody else writes to the file. Recordings are only ever added.
        let map = unsafe { memmap2::Mmap::map(&f) }.map_err(oops)?;
        if map.len() < HEAD || &map[..4] != b"RIFF" || map[20] != 3 {
            return Err("A recording is damaged".into());
        }
        let ch = (map[22] as usize).clamp(1, 2);
        // Counted from the real size, because a crash can leave the header behind.
        let frames = (map.len() - HEAD) / (4 * ch);
        let s = Arc::new(Self { map, ch, frames, waves: OnceLock::new() });
        let own = s.clone();
        std::thread::spawn(move || drop(own.waves.set(own.look())));
        Ok(s)
    }

    fn at(&self, i: usize) -> f32 {
        let k = HEAD + i * 4;
        let v = f32::from_le_bytes(self.map[k..k + 4].try_into().unwrap());
        if v.is_finite() {
            v
        } else {
            0.0
        }
    }
    pub fn get(&self, i: i64) -> Frame {
        if i < 0 || i as usize >= self.frames {
            return [0.0; 2];
        }
        let i = i as usize * self.ch;
        let l = self.at(i);
        [l, if self.ch == 2 { self.at(i + 1) } else { l }]
    }

    fn look(&self) -> [Vec<[f32; 2]>; 2] {
        let near: Vec<[f32; 2]> = (0..self.frames.div_ceil(NEAR)).map(|k| self.extent(k * NEAR, (k + 1) * NEAR)).collect();
        let far = near.chunks(FAR / NEAR).map(join).collect();
        [near, far]
    }
    fn extent(&self, a: usize, b: usize) -> [f32; 2] {
        (a..b.min(self.frames)).map(|i| self.get(i as i64)).fold([0.0; 2], |e: [f32; 2], f| {
            let m = (f[0] + f[1]) * 0.5;
            [e[0].min(m), e[1].max(m)]
        })
    }
    /// Lowest and highest point between two frames, for drawing.
    pub fn wave(&self, a: i64, b: i64) -> [f32; 2] {
        let (a, b) = (a.max(0) as usize, (b.max(0) as usize).min(self.frames));
        if a >= b {
            return [0.0; 2];
        }
        let Some(w) = self.waves.get() else { return [0.0; 2] };
        match b - a {
            n if n < NEAR * 2 => self.extent(a, b),
            n if n < FAR * 2 => join(&w[0][a / NEAR..(b / NEAR).max(a / NEAR + 1).min(w[0].len())]),
            _ => join(&w[1][a / FAR..(b / FAR).max(a / FAR + 1).min(w[1].len())]),
        }
    }
    pub fn drawn(&self) -> bool {
        self.waves.get().is_some()
    }
}

fn join(w: &[[f32; 2]]) -> [f32; 2] {
    w.iter().fold([0.0; 2], |e, p| [e[0].min(p[0]), e[1].max(p[1])])
}

/// Writes a recording as it happens, as 32-bit WAV that never clips.
pub struct Writer {
    file: BufWriter<File>,
    ch: usize,
    pub frames: usize,
}

impl Writer {
    pub fn new(p: &Path, ch: usize) -> Result<Self, String> {
        if let Some(d) = p.parent() {
            std::fs::create_dir_all(d).map_err(oops)?;
        }
        let mut file = BufWriter::with_capacity(1 << 16, File::create(p).map_err(oops)?);
        file.write_all(&head(ch, 0)).map_err(oops)?;
        Ok(Self { file, ch, frames: 0 })
    }
    pub fn push(&mut self, buf: &[Frame]) -> Result<(), String> {
        for f in buf {
            if self.ch == 2 {
                self.file.write_all(&f[0].to_le_bytes()).map_err(oops)?;
                self.file.write_all(&f[1].to_le_bytes()).map_err(oops)?;
            } else {
                self.file.write_all(&((f[0] + f[1]) * 0.5).to_le_bytes()).map_err(oops)?;
            }
        }
        self.frames += buf.len();
        Ok(())
    }
    pub fn finish(mut self) -> Result<usize, String> {
        let bytes = (self.frames * self.ch * 4).min(u32::MAX as usize - 64) as u32;
        self.file.seek(SeekFrom::Start(0)).map_err(oops)?;
        self.file.write_all(&head(self.ch, bytes)).map_err(oops)?;
        self.file.flush().map_err(oops)?;
        Ok(self.frames)
    }
}

fn head(ch: usize, bytes: u32) -> [u8; HEAD] {
    let mut h = [0u8; HEAD];
    let (rate, step) = (RATE as u32, ch as u32 * 4);
    h[..4].copy_from_slice(b"RIFF");
    h[4..8].copy_from_slice(&(bytes + 36).to_le_bytes());
    h[8..16].copy_from_slice(b"WAVEfmt ");
    h[16] = 16;
    h[20] = 3;
    h[22] = ch as u8;
    h[24..28].copy_from_slice(&rate.to_le_bytes());
    h[28..32].copy_from_slice(&(rate * step).to_le_bytes());
    h[32] = step as u8;
    h[34] = 32;
    h[36..40].copy_from_slice(b"data");
    h[40..].copy_from_slice(&bytes.to_le_bytes());
    h
}

/// Changes the sample rate, a piece at a time.
pub struct Convert {
    step: f64,
    taps: usize,
    table: Vec<f32>,
    held: Vec<Frame>,
    pos: f64,
}

const PHASES: usize = 512;

impl Convert {
    pub fn new(from: u32, to: u32) -> Self {
        let step = from as f64 / to as f64;
        let taps = ((48.0 * step.max(1.0) / 2.0).ceil() as usize) * 2;
        let (half, cut) = (taps as f64 / 2.0, 0.95 / step.max(1.0));
        let mut table = Vec::new();
        for p in 0..=PHASES {
            let row: Vec<f64> = (0..taps)
                .map(|i| {
                    let x = i as f64 - (half - 1.0) - p as f64 / PHASES as f64;
                    let (a, w) = (std::f64::consts::PI * x * cut, (x / half).clamp(-1.0, 1.0) * std::f64::consts::PI);
                    // Blackman window
                    let win = 0.42 + 0.5 * w.cos() + 0.08 * (2.0 * w).cos();
                    win * if a.abs() < 1e-9 { 1.0 } else { a.sin() / a }
                })
                .collect();
            let sum: f64 = row.iter().sum();
            table.extend(row.iter().map(|v| (v / sum) as f32));
        }
        Self { step, taps, table, held: vec![[0.0; 2]; taps / 2 - 1], pos: 0.0 }
    }
    pub fn push(&mut self, input: &[Frame], out: &mut Vec<Frame>) {
        if self.step == 1.0 {
            out.extend(input);
            return;
        }
        self.held.extend(input);
        while self.pos as usize + self.taps <= self.held.len() {
            let i = self.pos as usize;
            let ph = (self.pos - i as f64) * PHASES as f64;
            let (p, k) = (ph as usize, ph.fract() as f32);
            let (a, b) = (&self.table[p * self.taps..], &self.table[(p + 1) * self.taps..]);
            let mut o = [0f32; 2];
            for (n, f) in self.held[i..i + self.taps].iter().enumerate() {
                let c = a[n] + (b[n] - a[n]) * k;
                o[0] += f[0] * c;
                o[1] += f[1] * c;
            }
            out.push(o);
            self.pos += self.step;
        }
        let used = (self.pos as usize).min(self.held.len());
        self.held.drain(..used);
        self.pos -= used as f64;
    }
    pub fn finish(&mut self, out: &mut Vec<Frame>) {
        self.push(&vec![[0.0; 2]; self.taps / 2], out);
    }
}

/// Read any sound file into the project.
pub fn import(from: &Path, to: &Path, how: &Progress) -> Result<(), String> {
    let mut w: Option<Writer> = None;
    let mut conv: Option<(u32, Convert)> = None;
    let mut out = vec![];
    crate::extra::decode(from, |rate, ch, buf, share| {
        how.at.set(share);
        let c = &mut conv.get_or_insert_with(|| (rate, Convert::new(rate, RATE as u32))).1;
        if w.is_none() {
            w = Some(Writer::new(to, ch.min(2))?);
        }
        out.clear();
        c.push(buf, &mut out);
        w.as_mut().unwrap().push(&out)?;
        if how.stop.load(Relaxed) {
            return Err("Stopped".into());
        }
        Ok(())
    })?;
    let (Some(mut w), Some((_, mut c))) = (w, conv) else { return Err("No sound in this file".into()) };
    out.clear();
    c.finish(&mut out);
    w.push(&out)?;
    w.finish()?;
    Ok(())
}

pub type Bank = HashMap<u32, Arc<Sound>>;

/// The noise model hands sound back this many frames late.
const LATE: i64 = 960;
/// How much is run through the effects before the first frame that counts.
const WARMUP: i64 = 14_400;
const BLOCK: usize = 256;

struct Chain {
    denoise: Denoise,
    dsp: StripDsp,
    eq: Eq,
    seen: Option<[f32; BANDS]>,
    deess: DeEss,
    level: AutoLevel,
    reverb: Reverb,
    gain: Option<f32>,
}

impl Chain {
    fn new() -> Self {
        let r = RATE as f32;
        Self {
            denoise: Denoise::new(r),
            dsp: StripDsp::new(r),
            eq: Eq::new(),
            seen: None,
            deess: Default::default(),
            level: Default::default(),
            reverb: Reverb::new(r),
            gain: None,
        }
    }
    fn run(&mut self, buf: &mut [Frame], fx: &Fx) {
        let r = RATE as f32;
        if fx.noise > 0.0 {
            self.denoise.run(buf, fx.noise);
        }
        self.dsp.run(buf, Tone { low: fx.low, mid: fx.mid, high: fx.high, gate: 0.0, comp: fx.even, pan: fx.pan, mono: false });
        if fx.eq.iter().any(|g| *g != 0.0) {
            if self.seen != Some(fx.eq) {
                self.eq.load(r, &crate::voice::chain(fx.eq));
                self.seen = Some(fx.eq);
            }
            self.eq.run(buf);
        }
        if fx.deess > 0.0 {
            self.deess.run(buf, r, fx.deess);
        }
        if fx.level > 0.0 {
            self.level.run(buf, r, fx.level);
        }
        if fx.warm > 0.0 {
            dsp::warm(buf, fx.warm);
        }
        if fx.reverb > 0.0 {
            self.reverb.run(buf, fx.reverb, 0.65, 0.5);
        }
    }
}

#[derive(Clone, Copy, PartialEq)]
pub enum Only {
    All,
    Voices,
    Track(usize),
}

/// Turns a project into sound.
pub struct Render {
    doc: Arc<Doc>,
    bank: Arc<Bank>,
    pub at: i64,
    only: Only,
    chains: HashMap<u32, Chain>,
    /// Smoothed loudness of the voices, and how long since anyone talked.
    talk: f32,
    quiet: f32,
    duck: f32,
}

impl Render {
    pub fn new(doc: Arc<Doc>, bank: Arc<Bank>, at: i64, only: Only) -> Self {
        let mut r = Self { doc, bank, at: at - WARMUP, only, chains: HashMap::new(), talk: 0.0, quiet: 9.0, duck: 0.0 };
        // Effects remember the past, so give them some.
        let mut skip = [[0f32; 2]; BLOCK];
        while r.at < at {
            let n = ((at - r.at) as usize).min(BLOCK);
            r.fill(&mut skip[..n]);
        }
        r
    }
    pub fn update(&mut self, doc: Arc<Doc>, bank: Arc<Bank>) {
        (self.doc, self.bank) = (doc, bank);
    }

    pub fn fill(&mut self, out: &mut [Frame]) {
        for c in out.chunks_mut(BLOCK) {
            self.block(c);
        }
    }

    fn block(&mut self, out: &mut [Frame]) {
        let n = out.len();
        out.fill([0.0; 2]);
        let doc = self.doc.clone();
        let solo = doc.tracks.iter().any(|t| t.solo);
        let mut voices = [[0f32; 2]; BLOCK];
        for music in [false, true] {
            for (k, t) in doc.tracks.iter().enumerate().filter(|t| t.1.music == music) {
                let on = match self.only {
                    Only::All => !t.mute && (!solo || t.solo),
                    Only::Voices => !t.mute && !music,
                    Only::Track(only) => only == k,
                };
                // The other voices still need to be heard to know when the music should drop.
                let listen = matches!(self.only, Only::Track(o) if doc.tracks[o].music) && !music && !t.mute && doc.duck > 0.0;
                if !on && !listen {
                    self.chains.remove(&t.id);
                    continue;
                }
                let mut tmp = [[0f32; 2]; BLOCK];
                let buf = &mut tmp[..n];
                let from = self.at + if t.fx.noise > 0.0 { LATE } else { 0 };
                pour(t, &self.bank, from, buf);
                let c = self.chains.entry(t.id).or_insert_with(Chain::new);
                c.run(buf, &t.fx);
                let mut g = if t.gain <= -59.9 { 0.0 } else { dsp::db(t.gain) };
                if music {
                    g *= dsp::db(self.duck);
                }
                dsp::ramp(buf, c.gain.unwrap_or(g), g);
                c.gain = Some(g);
                if !music {
                    voices[..n].iter_mut().zip(&*buf).for_each(|(v, b)| (v[0], v[1]) = (v[0] + b[0], v[1] + b[1]));
                }
                if on {
                    out.iter_mut().zip(&*buf).for_each(|(v, b)| (v[0], v[1]) = (v[0] + b[0], v[1] + b[1]));
                }
            }
            if !music {
                self.listen(&voices[..n], doc.duck);
            }
        }
        self.at += n as i64;
    }

    /// Lower the music while someone talks.
    fn listen(&mut self, v: &[Frame], amount: f32) {
        let secs = v.len() as f32 / RATE as f32;
        let p = v.iter().map(|f| f[0] * f[0] + f[1] * f[1]).sum::<f32>() / (v.len() * 2) as f32;
        self.talk += (p - self.talk) * (secs / 0.03).min(1.0);
        self.quiet = if self.talk > 1e-4 { 0.0 } else { self.quiet + secs };
        let goal = if self.quiet < 0.6 { -20.0 * amount } else { 0.0 };
        let tau = if goal < self.duck { 0.12 } else { 0.5 };
        self.duck += (goal - self.duck) * (1.0 - (-secs / tau).exp());
    }
}

/// Add a track's clips to `buf`, which starts at frame `at` of the project.
fn pour(t: &Track, bank: &Bank, at: i64, buf: &mut [Frame]) {
    // Just enough to stop a cut in the middle of a wave from clicking.
    const SOFT: i64 = 96;
    let end = at + buf.len() as i64;
    let first = t.clips.partition_point(|c| c.end() <= at);
    for (k, c) in t.clips.iter().enumerate().skip(first).take_while(|c| c.1.at < end) {
        let Some(s) = bank.get(&c.sound) else { continue };
        let joined = |a: Option<&Clip>, b: Option<&Clip>| matches!((a, b), (Some(a), Some(b)) if a.runs_into(b));
        let (before, after) = (joined(k.checked_sub(1).map(|k| &t.clips[k]), Some(c)), joined(Some(c), t.clips.get(k + 1)));
        let soft = SOFT.min(c.len / 2).max(1);
        let fin = if before { 0 } else { c.fade_in.max(soft) };
        let fout = if after { 0 } else { c.fade_out.max(soft) };
        let g = dsp::db(c.gain);
        for i in at.max(c.at)..end.min(c.end()) {
            let (a, b) = (i - c.at, c.end() - 1 - i);
            let mut v = g;
            if a < fin {
                v *= ease(a as f32 / fin as f32);
            }
            if b < fout {
                v *= ease(b as f32 / fout as f32);
            }
            let f = s.get(c.from + a);
            let o = &mut buf[(i - at) as usize];
            o[0] += f[0] * v;
            o[1] += f[1] * v;
        }
    }
}

/// The shape of a fade: slow at both ends.
pub fn ease(x: f32) -> f32 {
    let x = x.clamp(0.0, 1.0);
    x * x * (3.0 - 2.0 * x)
}

/// Loudness the way streaming services measure it (ITU BS.1770), in LUFS.
pub struct Loud {
    shelf: [Biquad770; 2],
    cut: [Biquad770; 2],
    sum: f64,
    count: usize,
    /// Energy of each 100 ms.
    steps: Vec<f64>,
}

#[derive(Clone, Copy)]
struct Biquad770([f64; 5], [f64; 2]);
impl Biquad770 {
    fn run(&mut self, x: f64) -> f64 {
        let ([b0, b1, b2, a1, a2], z) = (self.0, &mut self.1);
        let y = b0 * x + z[0];
        z[0] = b1 * x - a1 * y + z[1];
        z[1] = b2 * x - a2 * y;
        y
    }
}

impl Loud {
    pub fn new() -> Self {
        let shelf = Biquad770([1.53512485958697, -2.69169618940638, 1.19839281085285, -1.69065929318241, 0.73248077421585], [0.0; 2]);
        let cut = Biquad770([1.0, -2.0, 1.0, -1.99004745483398, 0.99007225036621], [0.0; 2]);
        Self { shelf: [shelf; 2], cut: [cut; 2], sum: 0.0, count: 0, steps: vec![] }
    }
    pub fn push(&mut self, buf: &[Frame]) {
        for f in buf {
            for c in 0..2 {
                let y = self.cut[c].run(self.shelf[c].run(f[c] as f64));
                self.sum += y * y;
            }
            self.count += 1;
            if self.count == RATE as usize / 10 {
                self.steps.push(self.sum / self.count as f64);
                (self.sum, self.count) = (0.0, 0);
            }
        }
    }
    /// None when there's nothing to hear.
    pub fn value(&self) -> Option<f32> {
        let lufs = |e: f64| -0.691 + 10.0 * e.log10();
        let mean = |v: &[f64]| v.iter().sum::<f64>() / v.len() as f64;
        let all: Vec<f64> = if self.steps.len() >= 4 {
            self.steps.windows(4).map(mean).collect()
        } else {
            let n = self.steps.len() as f64 * RATE as f64 / 10.0;
            vec![(self.steps.iter().sum::<f64>() * RATE as f64 / 10.0 + self.sum) / (n + self.count as f64).max(1.0)]
        };
        let loud: Vec<f64> = all.into_iter().filter(|e| *e > 0.0 && lufs(*e) > -70.0).collect();
        if loud.is_empty() {
            return None;
        }
        let gate = lufs(mean(&loud)) - 10.0;
        let kept: Vec<f64> = loud.into_iter().filter(|e| lufs(*e) > gate).collect();
        Some(lufs(mean(&kept)) as f32)
    }
}

/// How far a long job is, and a way to stop it.
#[derive(Default)]
pub struct Progress {
    pub at: AtomicF32,
    pub stop: AtomicBool,
}

/// The gain that brings each clip to one loudness.
pub fn match_loudness(clips: &[Clip], bank: &Bank, target: f32, how: &Progress) -> Vec<(u32, f32)> {
    let mut out = vec![];
    for (k, c) in clips.iter().enumerate() {
        how.at.set(k as f32 / clips.len() as f32);
        let Some(s) = bank.get(&c.sound) else { continue };
        let (mut l, mut buf) = (Loud::new(), vec![]);
        for a in (0..c.len).step_by(4800) {
            buf.clear();
            buf.extend((a..(a + 4800).min(c.len)).map(|i| s.get(c.from + i)));
            l.push(&buf);
            if how.stop.load(Relaxed) {
                return vec![];
            }
        }
        if let Some(now) = l.value() {
            out.push((c.id, (target - now).clamp(-24.0, 24.0)));
        }
    }
    out
}

/// Stretches with nobody talking that last longer than `longest`, leaving `keep` seconds of each.
pub fn pauses(doc: Arc<Doc>, bank: Arc<Bank>, longest: f32, keep: f32, how: &Progress) -> Vec<(i64, i64)> {
    const STEP: usize = 480;
    let end = doc.end();
    let mut r = Render::new(doc, bank, 0, Only::Voices);
    let mut lv = vec![];
    let mut buf = [[0f32; 2]; STEP];
    while r.at < end && !how.stop.load(Relaxed) {
        how.at.set(r.at as f32 / end as f32);
        r.fill(&mut buf);
        let p = buf.iter().map(|f| f[0] * f[0] + f[1] * f[1]).sum::<f32>() / (STEP * 2) as f32;
        lv.push(10.0 * (p + 1e-9).log10());
    }
    find_pauses(&lv, longest, keep).into_iter().map(|(a, b)| ((a * STEP) as i64, (b * STEP) as i64)).collect()
}

fn find_pauses(lv: &[f32], longest: f32, keep: f32) -> Vec<(usize, usize)> {
    let mut sorted = lv.to_vec();
    sorted.sort_by(f32::total_cmp);
    let at = |k: f32| sorted.get((sorted.len() as f32 * k) as usize).copied().unwrap_or(-90.0);
    let (floor, loud) = (at(0.05), at(0.95));
    // All one level: either nobody pauses, or nobody talks.
    if lv.len() < 50 || loud - floor < 12.0 || loud < -55.0 {
        return vec![];
    }
    // Quiet word endings sit just above the room, so stay close to it.
    let line = (floor + (loud - floor) * 0.3).min(loud - 18.0).max(floor + 4.0);
    let (longest, keep) = ((longest * 100.0) as usize, (keep.min(longest) * 100.0) as usize);
    let mut out = vec![];
    let mut k = 0;
    while k < lv.len() {
        let start = k;
        while k < lv.len() && lv[k] < line {
            k += 1;
        }
        if k - start > longest.max(keep + 5) {
            // Keep more after the last word than before the next one.
            let (mut a, mut b) = (start + keep * 3 / 5, k - (keep - keep * 3 / 5));
            // Before the first word and after the last there's nothing to separate.
            if start == 0 {
                a = 0;
            } else if k == lv.len() {
                b = k;
            }
            out.push((a, b));
        }
        k += 1;
    }
    out
}

#[derive(Clone, Copy, PartialEq, Default)]
pub enum Kind {
    #[default]
    Mp3,
    Wav,
}

#[derive(Clone)]
pub struct Export {
    pub kind: Kind,
    /// Aim for this loudness, or leave the volume alone.
    pub loud: Option<f32>,
    pub from: i64,
    pub to: i64,
    pub only: Only,
    pub title: String,
}

enum Out {
    Wav(BufWriter<File>, u32),
    Mp3(BufWriter<File>, Box<mp3lame_encoder::Encoder>, Vec<u8>),
}

/// Write a project, or part of it, to a file.
pub fn export(doc: Arc<Doc>, bank: Arc<Bank>, job: &Export, path: &Path, how: &Progress) -> Result<(), String> {
    let part = path.with_extension("part");
    let r = write_out(doc, bank, job, &part, how).and_then(|_| std::fs::rename(&part, path).map_err(oops));
    if r.is_err() {
        let _ = std::fs::remove_file(&part);
    }
    r
}

fn write_out(doc: Arc<Doc>, bank: Arc<Bank>, job: &Export, path: &Path, how: &Progress) -> Result<(), String> {
    let total = (job.to - job.from).max(1);
    if job.kind == Kind::Wav && total * 6 > u32::MAX as i64 - 100 {
        return Err("Too long for a WAV file. Use MP3, or export it in parts".into());
    }
    let passes = if job.loud.is_some() { 2.0 } else { 1.0 };
    let each = |pass: f32, f: &mut dyn FnMut(&mut [Frame]) -> Result<(), String>| -> Result<(), String> {
        let mut r = Render::new(doc.clone(), bank.clone(), job.from, job.only);
        let mut buf = [[0f32; 2]; 1152];
        while r.at < job.to {
            if how.stop.load(Relaxed) {
                return Err("Stopped".into());
            }
            let n = ((job.to - r.at) as usize).min(buf.len());
            how.at.set((pass + (r.at - job.from) as f32 / total as f32) / passes);
            r.fill(&mut buf[..n]);
            f(&mut buf[..n])?;
        }
        Ok(())
    };
    let mut gain = 1.0;
    if let Some(target) = job.loud {
        let mut l = Loud::new();
        each(0.0, &mut |b| {
            l.push(b);
            Ok(())
        })?;
        gain = l.value().map_or(1.0, |now| dsp::db((target - now).clamp(-30.0, 30.0)));
    }
    let file = BufWriter::with_capacity(1 << 16, File::create(path).map_err(oops)?);
    let mut out = match job.kind {
        Kind::Wav => {
            let mut f = file;
            f.write_all(&crate::extra::wav_head(RATE as u32, 0)).map_err(oops)?;
            Out::Wav(f, 0)
        }
        Kind::Mp3 => {
            use mp3lame_encoder::*;
            let bad = |_| "Couldn't start the MP3 encoder".to_string();
            let mut b = Builder::new().ok_or("Couldn't start the MP3 encoder")?;
            b.set_num_channels(2).map_err(bad)?;
            b.set_sample_rate(RATE as u32).map_err(bad)?;
            b.set_brate(Bitrate::Kbps192).map_err(bad)?;
            b.set_quality(Quality::VeryNice).map_err(bad)?;
            let _ = b.set_id3_tag(Id3Tag { title: job.title.as_bytes(), artist: b"", album: b"", album_art: b"", year: b"", comment: b"" });
            Out::Mp3(file, Box::new(b.build().map_err(bad)?), vec![])
        }
    };
    let mut limit = Limiter::new(RATE as f32);
    each(passes - 1.0, &mut |buf| {
        buf.iter_mut().flatten().for_each(|v| *v *= gain);
        limit.run(buf, 0.891);
        match &mut out {
            Out::Wav(f, bytes) => {
                for v in buf.iter().flatten() {
                    f.write_all(&((v.clamp(-1.0, 1.0) * 8388607.0) as i32).to_le_bytes()[..3]).map_err(oops)?;
                }
                *bytes += buf.len() as u32 * 6;
            }
            Out::Mp3(f, enc, bytes) => {
                let (l, r): (Vec<f32>, Vec<f32>) = buf.iter().map(|f| (f[0], f[1])).unzip();
                bytes.clear();
                bytes.reserve(mp3lame_encoder::max_required_buffer_size(buf.len()));
                enc.encode_to_vec(mp3lame_encoder::DualPcm { left: &l[..], right: &r[..] }, bytes).map_err(|_| "The MP3 encoder stopped".to_string())?;
                f.write_all(bytes).map_err(oops)?;
            }
        }
        Ok(())
    })?;
    match out {
        Out::Wav(mut f, bytes) => {
            f.seek(SeekFrom::Start(0)).map_err(oops)?;
            f.write_all(&crate::extra::wav_head(RATE as u32, bytes)).map_err(oops)?;
            f.flush().map_err(oops)
        }
        Out::Mp3(mut f, mut enc, mut bytes) => {
            bytes.clear();
            bytes.reserve(7200);
            enc.flush_to_vec::<mp3lame_encoder::FlushNoGap>(&mut bytes).map_err(|_| "The MP3 encoder stopped".to_string())?;
            f.write_all(&bytes).map_err(oops)?;
            f.flush().map_err(oops)
        }
    }
}

/// Plays a project through the mixer's first output.
pub struct Deck {
    stop: Arc<AtomicBool>,
    /// The frame being heard right now.
    at: Arc<AtomicI64>,
    pub done: Arc<AtomicBool>,
    view: Arc<Mutex<Option<(Arc<Doc>, Arc<Bank>)>>>,
}

pub struct Start {
    pub doc: Arc<Doc>,
    pub bank: Arc<Bank>,
    pub at: i64,
    /// Go around this stretch until stopped.
    pub around: Option<(i64, i64)>,
    pub until: i64,
}

impl Deck {
    /// `go` gets the queue once it's filled, and connects it.
    pub fn play(sh: Arc<Shared>, s: Start, go: impl FnOnce(Consumer<Frame>) + Send + 'static) -> Self {
        let me = Self { stop: Default::default(), at: Arc::new(AtomicI64::new(s.at)), done: Default::default(), view: Default::default() };
        let (stop, at, done, view) = (me.stop.clone(), me.at.clone(), me.done.clone(), me.view.clone());
        std::thread::spawn(move || {
            let mut rate = sh.rate.load(Relaxed).max(8000);
            let (mut tx, rx) = crate::resample::queue(rate as usize);
            let (size, mut go, mut rx) = (tx.buffer().capacity(), Some(go), Some(rx));
            let mut r = Render::new(s.doc, s.bank, s.at, Only::All);
            let mut conv = Convert::new(RATE as u32, rate);
            let (mut limit, mut out) = (Limiter::new(RATE as f32), vec![]);
            let mut buf = [[0f32; 2]; 480];
            loop {
                let queued = size - tx.slots();
                let ahead = (queued as f64 / rate as f64 * RATE as f64) as i64;
                at.store(r.at - ahead, Relaxed);
                if stop.load(Relaxed) || sh.quit.load(Relaxed) || (r.at - ahead >= s.until && s.around.is_none()) || tx.is_abandoned() {
                    break;
                }
                // Enough to ride out a busy moment, little enough that edits are heard right away.
                if queued > rate as usize / 12 {
                    if let (Some(go), Some(rx)) = (go.take(), rx.take()) {
                        go(rx);
                    }
                    std::thread::sleep(Duration::from_millis(4));
                    continue;
                }
                if let Some((d, b)) = view.lock().unwrap().take() {
                    r.update(d, b);
                }
                if let Some((a, b)) = s.around {
                    if r.at >= b {
                        r = Render::new(r.doc.clone(), r.bank.clone(), a, Only::All);
                    }
                }
                let now = sh.rate.load(Relaxed).max(8000);
                if now != rate {
                    rate = now;
                    conv = Convert::new(RATE as u32, rate);
                }
                r.fill(&mut buf);
                limit.run(&mut buf, 0.97);
                out.clear();
                conv.push(&buf, &mut out);
                for f in &out {
                    let _ = tx.push(*f);
                }
            }
            done.store(true, Relaxed);
        });
        me
    }
    pub fn at(&self) -> i64 {
        self.at.load(Relaxed)
    }
    pub fn update(&self, doc: Arc<Doc>, bank: Arc<Bank>) {
        *self.view.lock().unwrap() = Some((doc, bank));
    }
    pub fn stop(&self) {
        self.stop.store(true, Relaxed);
    }
}

/// One track being recorded.
pub struct Lane {
    pub track: u32,
    pub path: PathBuf,
    pub mono: bool,
    pub frames: AtomicI64,
    /// The wave so far, one point per `NEAR` frames.
    pub wave: Mutex<Vec<[f32; 2]>>,
}

pub struct Tape {
    pub lanes: Vec<Arc<Lane>>,
    stop: Arc<AtomicBool>,
    thread: Option<std::thread::JoinHandle<Result<(), String>>>,
}

impl Tape {
    pub fn start(rate: u32, lanes: Vec<(Lane, Consumer<Frame>)>) -> Result<Self, String> {
        let stop = Arc::new(AtomicBool::new(false));
        let mut work = vec![];
        for (l, rx) in lanes {
            let w = Writer::new(&l.path, if l.mono { 1 } else { 2 })?;
            work.push((Arc::new(l), rx, w, Convert::new(rate, RATE as u32), [0f32; 2], 0usize));
        }
        let (lanes, end) = (work.iter().map(|w| w.0.clone()).collect(), stop.clone());
        let thread = std::thread::spawn(move || {
            let (mut raw, mut out) = (vec![], vec![]);
            loop {
                let last = end.load(Relaxed);
                for (lane, rx, w, conv, e, n) in &mut work {
                    raw.clear();
                    out.clear();
                    while let Ok(f) = rx.pop() {
                        raw.push(f);
                    }
                    conv.push(&raw, &mut out);
                    w.push(&out)?;
                    let mut wave = lane.wave.lock().unwrap();
                    for f in &out {
                        let m = (f[0] + f[1]) * 0.5;
                        *e = [e[0].min(m), e[1].max(m)];
                        *n += 1;
                        if *n == NEAR {
                            wave.push(*e);
                            (*e, *n) = ([0.0; 2], 0);
                        }
                    }
                    lane.frames.store(w.frames as i64, Relaxed);
                    // Out of the program's hands right away, so a crash loses almost nothing.
                    w.file.flush().map_err(|_| "The disk is full, so recording stopped".to_string())?;
                }
                if last {
                    break;
                }
                std::thread::sleep(Duration::from_millis(40));
            }
            for w in work {
                w.2.finish()?;
            }
            Ok(())
        });
        Ok(Self { lanes, stop, thread: Some(thread) })
    }
    pub fn failed(&self) -> bool {
        self.thread.as_ref().is_some_and(|t| t.is_finished())
    }
    pub fn finish(mut self) -> (Vec<Arc<Lane>>, Result<(), String>) {
        self.stop.store(true, Relaxed);
        let r = self.thread.take().map_or(Ok(()), |t| t.join().unwrap_or_else(|_| Err("Recording stopped".into())));
        (std::mem::take(&mut self.lanes), r)
    }
}

/// The censor beep: one second of tone that clips cut to length.
pub fn beep(p: &Path, secs: f32) -> Result<(), String> {
    let mut w = Writer::new(p, 1)?;
    let buf: Vec<Frame> = (0..frames(secs)).map(|i| [(std::f32::consts::TAU * 1000.0 * i as f32 / RATE as f32).sin() * 0.16; 2]).collect();
    w.push(&buf)?;
    w.finish().map(drop)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::process::Command;

    fn dir(n: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("openvb_sound_{n}_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }
    fn write(p: &Path, ch: usize, n: usize, f: impl Fn(usize) -> f32) -> Arc<Sound> {
        let mut w = Writer::new(p, ch).unwrap();
        w.push(&(0..n).map(|i| [f(i); 2]).collect::<Vec<_>>()).unwrap();
        w.finish().unwrap();
        Sound::open(p).unwrap()
    }
    fn tone(hz: f32, a: f32) -> impl Fn(usize) -> f32 {
        move |i| (std::f32::consts::TAU * hz * i as f32 / 48000.0).sin() * a
    }
    fn one(t: &mut Doc, k: usize, sound: u32, at: i64, len: i64) {
        let id = t.id();
        t.tracks[k].place(Clip { id, sound, name: String::new(), at, from: 0, len, gain: 0.0, fade_in: 0, fade_out: 0 }, &mut t.next);
    }
    fn all(d: &Doc, b: &Bank, at: i64, n: usize) -> Vec<Frame> {
        let mut r = Render::new(Arc::new(d.clone()), Arc::new(b.clone()), at, Only::All);
        let mut v = vec![[0.0; 2]; n];
        r.fill(&mut v);
        v
    }

    #[test]
    fn mix_is_exact_and_starts_anywhere() {
        let p = dir("mix");
        let b: Bank = [(1, write(&p.join("a.wav"), 1, 48000, tone(440.0, 0.5)))].into();
        let mut d = Doc::default();
        d.add_track("v", false);
        one(&mut d, 0, 1, 4800, 48000);
        let v = all(&d, &b, 0, 60000);
        assert!(v[..4800].iter().all(|f| f[0] == 0.0));
        for i in 5000..52000 {
            assert!((v[i][0] - tone(440.0, 0.5)(i - 4800)).abs() < 1e-6);
        }
        // A split changes nothing, and starting in the middle gives the same sound.
        d.split(0, 20011);
        assert_eq!(all(&d, &b, 0, 60000), v);
        assert_eq!(all(&d, &b, 30000, 1000), v[30000..31000]);
        // Effects too, including the ones that arrive late.
        d.tracks[0].fx = Fx { noise: 1.0, even: 0.5, warm: 0.4, ..Default::default() };
        let v = all(&d, &b, 0, 60000);
        let on = |v: &[Frame]| v.iter().map(|f| f[0].abs()).fold(0.0, f32::max);
        assert!(on(&v[..4300]) < 0.02, "noise removal lines up again: {}", on(&v[..4300]));
        // No click at a hard cut.
        d.tracks[0].fx = Fx::default();
        d.clear([0].into_iter(), 10000, 10057);
        let v = all(&d, &b, 0, 60000);
        assert!(v.windows(2).all(|w| (w[1][0] - w[0][0]).abs() < 0.05));
    }

    #[test]
    fn music_drops_under_voices() {
        let p = dir("duck");
        let b: Bank = [(1, write(&p.join("v.wav"), 1, 96000, tone(300.0, 0.2))), (2, write(&p.join("m.wav"), 2, 480000, |_| 0.1))].into();
        let mut d = Doc { duck: 0.5, ..Default::default() };
        d.add_track("m", true);
        d.add_track("v", false);
        one(&mut d, 0, 2, 0, 480000);
        one(&mut d, 1, 1, 96000, 96000);
        let mut r = Render::new(Arc::new(d), Arc::new(b), 0, Only::Track(0));
        let mut v = vec![[0f32; 2]; 480000];
        r.fill(&mut v);
        let db = |i: usize| 20.0 * (v[i][0] / 0.1).log10();
        assert!(db(90000).abs() < 0.1 && (db(180000) + 10.0).abs() < 0.3 && db(400000).abs() < 0.2, "{} {} {}", db(90000), db(180000), db(400000));
    }

    #[test]
    fn rate_changes_are_clean() {
        for (from, to) in [(44100u32, 48000u32), (48000, 44100), (16000, 48000), (96000, 48000)] {
            let hz = 1000.0;
            let sine = |i: usize, r: u32| (std::f64::consts::TAU * hz * i as f64 / r as f64).sin() as f32 * 0.5;
            let input: Vec<Frame> = (0..from as usize).map(|i| [sine(i, from); 2]).collect();
            let (mut c, mut out) = (Convert::new(from, to), vec![]);
            input.chunks(331).for_each(|b| c.push(b, &mut out));
            c.finish(&mut out);
            assert!((out.len() as i64 - to as i64).abs() < 40, "{from} {to} {}", out.len());
            let worst = (500..to as usize - 500).map(|i| (out[i][0] - sine(i, to)).abs()).fold(0.0, f32::max);
            assert!(worst < 3e-4, "{from} to {to}: {worst}");
        }
    }

    #[test]
    fn pauses_are_found() {
        let mut lv = vec![];
        for (n, v) in [(80, -70.0), (300, -20.0), (30, -68.0), (200, -24.0), (250, -69.0), (100, -22.0)] {
            lv.extend((0..n).map(|i| v + (i % 5) as f32));
        }
        // The short breath stays. The long gaps shrink to 0.4 seconds.
        assert_eq!(find_pauses(&lv, 0.7, 0.4), [(0, 64), (634, 844)]);
        assert!(find_pauses(&vec![-20.0; 900], 0.7, 0.4).is_empty());
        assert!(find_pauses(&vec![-80.0; 900], 0.7, 0.4).is_empty());
        assert!(find_pauses(&[], 0.7, 0.4).is_empty());
    }

    /// Everything the editor writes and reads, checked by ffmpeg.
    #[test]
    fn files_agree_with_ffmpeg() {
        if Command::new("ffmpeg").arg("-version").output().is_err() {
            return;
        }
        let p = dir("ff");
        let ff = |a: &[&str]| {
            let o = Command::new("ffmpeg").args(["-hide_banner", "-y"]).args(a).current_dir(&p).output().unwrap();
            String::from_utf8_lossy(&o.stderr).into_owned()
        };
        let measured = |f: &str| -> f32 {
            let t = ff(&["-i", f, "-af", "ebur128", "-f", "null", "-"]);
            t[t.rfind("I:").unwrap()..].split_whitespace().nth(1).unwrap().parse().unwrap()
        };
        // Loud and quiet parts, so the gate matters.
        let s = write(&p.join("a.wav"), 2, 48000 * 12, |i| tone(if i % 9000 < 4000 { 220.0 } else { 1800.0 }, if i < 240000 { 0.3 } else { 0.05 })(i));
        let mut l = Loud::new();
        l.push(&(0..s.frames as i64).map(|i| s.get(i)).collect::<Vec<_>>());
        let (ours, theirs) = (l.value().unwrap(), measured("a.wav"));
        assert!((ours - theirs).abs() < 0.15, "{ours} {theirs}");

        let b: Arc<Bank> = Arc::new([(1, s)].into());
        let mut d = Doc::default();
        d.add_track("v", false);
        one(&mut d, 0, 1, 0, 48000 * 12);
        let d = Arc::new(d);
        for (kind, name) in [(Kind::Mp3, "o.mp3"), (Kind::Wav, "o.wav")] {
            for want in [-16.0, -23.0] {
                let e = Export { kind, loud: Some(want), from: 0, to: 48000 * 12, only: Only::All, title: "Test".into() };
                export(d.clone(), b.clone(), &e, &p.join(name), &Progress::default()).unwrap();
                let got = measured(name);
                assert!((got - want).abs() < 0.4, "{name} {got} {want}");
            }
        }
        assert!(ff(&["-i", "o.mp3"]).contains("Duration: 00:00:12.0"));
        // Bring other people's files in.
        for (name, more) in [("i.mp3", vec!["-ar", "44100"]), ("i.flac", vec!["-ar", "96000"]), ("i.m4a", vec!["-c:a", "aac"]), ("i.ogg", vec!["-c:a", "libvorbis"]), ("i16.wav", vec!["-ar", "22050"])] {
            let mut a = vec!["-i", "a.wav"];
            a.extend(more);
            a.push(name);
            let log = ff(&a);
            assert!(p.join(name).exists(), "{log}");
            import(&p.join(name), &p.join("in.wav"), &Progress::default()).unwrap_or_else(|e| panic!("{name}: {e}"));
            let s = Sound::open(&p.join("in.wav")).unwrap();
            assert!((s.frames as f32 / 48000.0 - 12.0).abs() < 0.08, "{name} {}", s.frames);
            assert!((measured("in.wav") - theirs).abs() < 0.6, "{name}");
        }
        std::fs::write(p.join("junk.mp3"), b"not a sound").unwrap();
        assert!(import(&p.join("junk.mp3"), &p.join("in2.wav"), &Progress::default()).is_err());
    }

    #[test]
    fn a_cut_off_recording_still_opens() {
        let p = dir("crash").join("a.wav");
        let mut w = Writer::new(&p, 1).unwrap();
        w.push(&vec![[0.25; 2]; 10000]).unwrap();
        w.file.flush().unwrap();
        // No finish: the header still says it's empty.
        let s = Sound::open(&p).unwrap();
        assert_eq!((s.frames, s.get(9999)), (10000, [0.25; 2]));
        assert_eq!(s.get(10000), [0.0; 2]);
        std::mem::forget(w);
    }

    #[test]
    fn deck_and_take_line_up() {
        use crate::engine::*;
        let p = dir("deck");
        let sh = Arc::new(Shared::default());
        let (mut m, patches) = test_mixer(sh.clone());
        let b: Arc<Bank> = Arc::new([(1, write(&p.join("a.wav"), 1, 96000, tone(500.0, 0.4)))].into());
        let mut d = Doc::default();
        d.add_track("v", false);
        one(&mut d, 0, 1, 0, 96000);
        let _ = &patches;
        let (tx, rx) = std::sync::mpsc::channel();
        let deck = Deck::play(sh.clone(), Start { doc: Arc::new(d), bank: b, at: 24000, around: None, until: 96000 }, move |c| tx.send(c).unwrap());
        sh.deck_on.store(true, Relaxed);
        m.plug_deck(rx.recv().unwrap());
        let mut heard = vec![];
        let mut out = [[0f32; 2]; 480];
        for _ in 0..100 {
            m.process(&mut out);
            heard.extend(out);
            std::thread::sleep(Duration::from_millis(5));
        }
        let want = tone(500.0, 0.4);
        for i in 1000..40000 {
            assert!((heard[i][0] - want(24000 + i)).abs() < 1e-4, "{i} {} {}", heard[i][0], want(24000 + i));
        }
        assert!((deck.at() - 24000 - 48000).abs() < 1500, "{}", deck.at());
        deck.stop();
    }
}
