//! Optional AI tools. Nothing here ships with the app: each tool is downloaded when asked for,
//! checked against a known fingerprint, and runs on this PC only.
use crate::engine::Shared;
use ort::session::Session;
use ort::value::TensorRef;
use rtrb::{Consumer, Producer, RingBuffer};
use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering::Relaxed;
use std::sync::{Arc, OnceLock};
use std::time::Duration;

pub const TOOLS: usize = 2;
pub const VOICE: usize = 0;
pub const GATE: usize = 1;

#[derive(Clone, Default, PartialEq, Debug)]
pub enum State {
    #[default]
    Missing,
    Getting(f32),
    Ready,
    Failed(String),
}

pub struct Tool {
    pub name: &'static str,
    pub about: &'static str,
    pub credit: &'static str,
    pub page: &'static str,
    file: File,
}

struct File {
    name: &'static str,
    url: &'static str,
    size: usize,
    sha256: &'static str,
}

pub static LIST: [Tool; TOOLS] = [
    Tool {
        name: "Studio noise removal",
        about: "Takes out keyboards, fans, traffic and other people while keeping your voice full and natural. The best choice for a mic. Adds about 30 ms.",
        credit: "DPDFNet by Ceva, Apache 2.0",
        page: "https://github.com/ceva-ip/DPDFNet",
        file: File {
            name: "dpdfnet2_48khz_hr.onnx",
            url: "https://github.com/k2-fsa/sherpa-onnx/releases/download/speech-enhancement-models/dpdfnet2_48khz_hr.onnx",
            size: 10_596_848,
            sha256: "0b399f8a58dc4d70d8cd97541f5c39869406145193b957d00a03b66070944928",
        },
    },
    Tool {
        name: "Smart gate",
        about: "Knows talking from other noise, so your mic only opens when you speak. Loud typing stays out. Adds about 50 ms.",
        credit: "Silero VAD, MIT",
        page: "https://github.com/snakers4/silero-vad",
        file: File {
            name: "silero_vad.onnx",
            url: "https://raw.githubusercontent.com/snakers4/silero-vad/v5.1.2/src/silero_vad/data/silero_vad.onnx",
            size: 2_327_524,
            sha256: "2623a2953f6ff3d2c1e61740c6cdb7168133479b267dfef114a4a3cc5bdd788f",
        },
    },
];

/// Microsoft's ONNX Runtime, which runs the tools. It comes inside a Python package (a zip).
const RUNTIME: File = File {
    name: "onnxruntime.dll",
    url: "https://files.pythonhosted.org/packages/dd/80/76979e0b744307d488c79e41051117634b956612cc731f1028eb17ee7294/onnxruntime-1.20.1-cp312-cp312-win_amd64.whl",
    size: 11_331_482,
    sha256: "19c2d843eb074f385e8bbb753a40df780511061a63f9def1b216bf53860223fb",
};
const INSIDE: &str = "onnxruntime/capi/onnxruntime.dll";

pub fn folder() -> PathBuf {
    crate::config::folder().unwrap_or_else(std::env::temp_dir).join("ai")
}

fn runtime_path() -> PathBuf {
    // Away from Windows there's nothing to download; point at a copy to test with.
    std::env::var_os("OPENVB_RUNTIME").filter(|_| !cfg!(windows)).map(PathBuf::from).unwrap_or_else(|| folder().join(RUNTIME.name))
}

/// What still has to be downloaded for a tool, in bytes.
pub fn size(tool: usize) -> usize {
    LIST[tool].file.size + if runtime_path().exists() { 0 } else { RUNTIME.size }
}

/// Note which tools are already here.
pub fn look(sh: &Shared) {
    let mut s = sh.tools.lock().unwrap();
    for (k, t) in LIST.iter().enumerate() {
        if !matches!(s[k], State::Getting(_)) {
            s[k] = if folder().join(t.file.name).exists() && runtime_path().exists() { State::Ready } else { State::Missing };
        }
    }
}

pub fn ready(sh: &Shared, tool: usize) -> bool {
    sh.tools.lock().unwrap()[tool] == State::Ready
}

/// Ready, and the mixer runs at a rate the tools understand.
pub fn usable(sh: &Shared, tool: usize) -> bool {
    ready(sh, tool) && (44_000..=48_000).contains(&sh.rate.load(Relaxed))
}

fn save(path: &Path, bytes: &[u8]) -> Result<(), String> {
    let part = path.with_extension("part");
    std::fs::write(&part, bytes).and_then(|_| std::fs::rename(&part, path)).map_err(|_| "Can't save the download. Is the disk full?".to_string())
}

fn get(f: &File, got: &mut dyn FnMut(usize)) -> Result<Vec<u8>, String> {
    let b = crate::update::fetch(f.url, f.size, got)?;
    if b.len() != f.size || crate::update::sha256(&b)? != f.sha256 {
        return Err("The download didn't match what was expected, so it wasn't kept. Try again.".into());
    }
    Ok(b)
}

pub fn install(sh: &Arc<Shared>, tool: usize) {
    let sh = sh.clone();
    let set = move |sh: &Shared, s: State| sh.tools.lock().unwrap()[tool] = s;
    if matches!(sh.tools.lock().unwrap()[tool], State::Getting(_) | State::Ready) {
        return;
    }
    set(&sh, State::Getting(0.0));
    std::thread::spawn(move || {
        let all = size(tool) as f32;
        let run = || -> Result<(), String> {
            std::fs::create_dir_all(folder()).map_err(|_| "Can't make a folder for the tools")?;
            let mut done = 0;
            if !runtime_path().exists() {
                let zip = get(&RUNTIME, &mut |n| set(&sh, State::Getting(n as f32 / all)))?;
                done = RUNTIME.size;
                save(&runtime_path(), &unzip(&zip, INSIDE).ok_or("The download was damaged")?)?;
            }
            let model = get(&LIST[tool].file, &mut |n| set(&sh, State::Getting((done + n) as f32 / all)))?;
            save(&folder().join(LIST[tool].file.name), &model)
        };
        match run() {
            Ok(()) => set(&sh, State::Ready),
            Err(e) => set(&sh, State::Failed(e)),
        }
    });
}

/// The model goes now. The runtime may be in use, so it stays for the next tool.
pub fn remove(sh: &Shared, tool: usize) {
    let _ = std::fs::remove_file(folder().join(LIST[tool].file.name));
    sh.tools.lock().unwrap()[tool] = State::Missing;
}

/// Take one file out of a zip.
fn unzip(zip: &[u8], name: &str) -> Option<Vec<u8>> {
    let u16_at = |p: usize| Some(u16::from_le_bytes(zip.get(p..p + 2)?.try_into().ok()?) as usize);
    let u32_at = |p: usize| Some(u32::from_le_bytes(zip.get(p..p + 4)?.try_into().ok()?) as usize);
    // The list of files is found from the end.
    let end = zip.windows(4).rposition(|w| w == b"PK\x05\x06")?;
    let (count, mut at) = (u16_at(end + 10)?, u32_at(end + 16)?);
    for _ in 0..count {
        if zip.get(at..at + 4)? != b"PK\x01\x02" {
            return None;
        }
        let (how, packed, full) = (u16_at(at + 10)?, u32_at(at + 20)?, u32_at(at + 24)?);
        let (n, extra, note, start) = (u16_at(at + 28)?, u16_at(at + 30)?, u16_at(at + 32)?, u32_at(at + 42)?);
        if zip.get(at + 46..at + 46 + n)? == name.as_bytes() {
            let from = start + 30 + u16_at(start + 26)? + u16_at(start + 28)?;
            let data = zip.get(from..from + packed)?;
            let out = match how {
                0 => data.to_vec(),
                8 => miniz_oxide::inflate::decompress_to_vec_with_limit(data, 100_000_000).ok()?,
                _ => return None,
            };
            return (out.len() == full).then_some(out);
        }
        at += 46 + n + extra + note;
    }
    None
}

fn runtime() -> Result<&'static ort::environment::Environment, String> {
    static ENV: OnceLock<Result<ort::environment::Environment, String>> = OnceLock::new();
    ENV.get_or_init(|| {
        let bad = "The AI runtime won't start. Installing Microsoft's Visual C++ Redistributable usually fixes it.";
        let b = ort::environment::init_from(runtime_path()).map_err(|_| bad.to_string())?;
        b.with_name("OpenVB").with_telemetry(false).build().map_err(|_| bad.to_string())
    })
    .as_ref()
    .map_err(|e| e.clone())
}

fn open(tool: usize) -> Result<Session, String> {
    let bad = |_| "The AI tool won't load. Remove it and get it again.".to_string();
    let mut b = Session::builder(runtime()?).map_err(bad)?.with_intra_threads(1).map_err(|_| "The AI tool won't load".to_string())?;
    b.commit_from_file(folder().join(LIST[tool].file.name)).map_err(|_| "The AI tool won't load. Remove it and get it again.".to_string())
}

const HOP: usize = 480;
const WIN: usize = 960;
const BINS: usize = WIN / 2 + 1;

/// Studio noise removal, 10 ms of 48 kHz mono at a time.
pub struct Voice {
    net: Session,
    state: Vec<f32>,
    start: Vec<f32>,
    window: Vec<f32>,
    ahead: Vec<f32>,
    tail: [f32; HOP],
    fwd: Arc<dyn realfft::RealToComplex<f32>>,
    inv: Arc<dyn realfft::ComplexToReal<f32>>,
    spec: Vec<f32>,
}

impl Voice {
    pub fn new() -> Result<Self, String> {
        let net = open(VOICE)?;
        let start = {
            let m = net.metadata().map_err(|_| "Unknown AI model")?;
            let list = |k: &str| -> Option<Vec<f32>> { m.custom(k)?.split(',').map(|v| v.trim().parse().ok()).collect() };
            let n: usize = m.custom("state_size").and_then(|v| v.parse().ok()).filter(|n| *n < 10_000_000).ok_or("Unknown AI model")?;
            let (a, b) = (list("erb_norm_init").ok_or("Unknown AI model")?, list("spec_norm_init").ok_or("Unknown AI model")?);
            if a.len() + b.len() > n {
                return Err("Unknown AI model".into());
            }
            let mut s = vec![0.0; n];
            s[..a.len()].copy_from_slice(&a);
            s[a.len()..a.len() + b.len()].copy_from_slice(&b);
            s
        };
        let half = std::f32::consts::FRAC_PI_2;
        let window = (0..WIN).map(|i| (half * (half * 2.0 * (i as f32 + 0.5) / WIN as f32).sin().powi(2)).sin()).collect();
        let mut plan = realfft::RealFftPlanner::<f32>::new();
        Ok(Self {
            net,
            state: start.clone(),
            start,
            window,
            ahead: vec![0.0; WIN],
            tail: [0.0; HOP],
            fwd: plan.plan_fft_forward(WIN),
            inv: plan.plan_fft_inverse(WIN),
            spec: vec![0.0; BINS * 2],
        })
    }

    /// Clean one hop. `out` is 10 ms behind `input`; `dry` is the untouched sound to match it.
    pub fn hop(&mut self, input: &[f32], out: &mut [f32], dry: &mut [f32]) -> Result<(), String> {
        let bad = "The AI tool stopped working";
        self.ahead.copy_within(HOP.., 0);
        self.ahead[HOP..].copy_from_slice(input);
        dry.copy_from_slice(&self.ahead[..HOP]);
        let mut t: Vec<f32> = self.ahead.iter().zip(&self.window).map(|(a, w)| a * w).collect();
        let mut f = self.fwd.make_output_vec();
        self.fwd.process(&mut t, &mut f).map_err(|_| bad)?;
        for (s, c) in self.spec.chunks_exact_mut(2).zip(&f) {
            (s[0], s[1]) = (c.re, c.im);
        }
        {
            let spec = TensorRef::from_array_view(([1usize, 1, BINS, 2], &self.spec[..])).map_err(|_| bad)?;
            let state = TensorRef::from_array_view(([self.state.len()], &self.state[..])).map_err(|_| bad)?;
            let got = self.net.run(ort::inputs!["spec" => spec, "state_in" => state]).map_err(|_| bad)?;
            let (_, s) = got["spec_e"].try_extract_tensor::<f32>().map_err(|_| bad)?;
            for (c, s) in f.iter_mut().zip(s.chunks_exact(2)) {
                (c.re, c.im) = (s[0], s[1]);
            }
            let (_, s) = got["state_out"].try_extract_tensor::<f32>().map_err(|_| bad)?;
            next_state(&mut self.state, s);
        }
        if self.state.iter().take(BINS).any(|v| !v.is_finite()) {
            self.state.copy_from_slice(&self.start);
        }
        // A real signal has no imaginary part at either end.
        (f[0].im, f[BINS - 1].im) = (0.0, 0.0);
        self.inv.process(&mut f, &mut t).map_err(|_| bad)?;
        for i in 0..HOP {
            out[i] = self.tail[i] + t[i] * self.window[i] / WIN as f32;
            self.tail[i] = t[HOP + i] * self.window[HOP + i] / WIN as f32;
        }
        Ok(())
    }
}

fn next_state(to: &mut [f32], from: &[f32]) {
    if to.len() == from.len() {
        to.copy_from_slice(from);
    }
}

const STEP: usize = 512;
const CONTEXT: usize = 64;

/// Says how likely it is that someone is talking, every 32 ms.
pub struct Talk {
    net: Session,
    state: Vec<f32>,
    buf: Vec<f32>,
    low: [f32; 2],
    phase: usize,
    pub chance: f32,
}

impl Talk {
    pub fn new() -> Result<Self, String> {
        Ok(Self { net: open(GATE)?, state: vec![0.0; 256], buf: vec![0.0; CONTEXT], low: [0.0; 2], phase: 0, chance: 0.0 })
    }

    pub fn feed(&mut self, input: &[f32]) -> Result<(), String> {
        for x in input {
            // Down to 16 kHz: soften the top, then keep every third sample.
            self.low[0] += 0.5 * (x - self.low[0]);
            self.low[1] += 0.5 * (self.low[0] - self.low[1]);
            self.phase += 1;
            if self.phase == 3 {
                self.phase = 0;
                self.buf.push(self.low[1]);
            }
        }
        if self.buf.len() >= CONTEXT + STEP {
            let bad = "The smart gate stopped working";
            let rate = [16000i64];
            let sound = TensorRef::from_array_view(([1usize, CONTEXT + STEP], &self.buf[..CONTEXT + STEP])).map_err(|_| bad)?;
            let state = TensorRef::from_array_view(([2usize, 1, 128], &self.state[..])).map_err(|_| bad)?;
            let sr = TensorRef::from_array_view(([0usize; 0], &rate[..])).map_err(|_| bad)?;
            let got = self.net.run(ort::inputs!["input" => sound, "state" => state, "sr" => sr]).map_err(|_| bad)?;
            self.chance = got["output"].try_extract_tensor::<f32>().map_err(|_| bad)?.1.first().copied().unwrap_or(0.0);
            next_state(&mut self.state, got["stateN"].try_extract_tensor::<f32>().map_err(|_| bad)?.1);
            drop(got);
            self.buf.drain(..STEP);
        }
        Ok(())
    }
}

/// The mixer's end of a worker thread: sound goes over, comes back clean a little later.
pub struct Link {
    to: Producer<f32>,
    from: Consumer<f32>,
    wake: std::thread::Thread,
    /// Samples that came back too late and must be skipped, so the delay never grows.
    owed: usize,
}

/// Room for the worker to be late by, on top of what the tools themselves need.
const SLACK: usize = 960;

impl Link {
    pub fn run(&mut self, buf: &mut [[f32; 2]]) {
        for f in buf.iter() {
            let _ = self.to.push((f[0] + f[1]) * 0.5);
        }
        self.wake.unpark();
        while self.owed > 0 && self.from.pop().is_ok() {
            self.owed -= 1;
        }
        for f in buf.iter_mut() {
            let v = self.from.pop().unwrap_or_else(|_| {
                self.owed += 1;
                0.0
            });
            *f = [v, v];
        }
    }
}

/// Start the tools a source asked for. Slow, so never call it from the audio thread.
pub fn start(sh: &Arc<Shared>, i: usize, clean: bool, smart: bool) -> Result<Box<Link>, String> {
    let mut voice = if clean { Some(Voice::new()?) } else { None };
    let mut talk = if smart { Some(Talk::new()?) } else { None };
    let (to, mut input) = RingBuffer::new(48_000 / 2);
    let (mut output, from) = RingBuffer::new(48_000 / 2);
    for _ in 0..SLACK {
        let _ = output.push(0.0);
    }
    let sh = sh.clone();
    let worker = std::thread::Builder::new()
        .name(format!("ai {}", i + 1))
        .spawn(move || {
            crate::backend::audio_thread_setup();
            let (mut hop, mut out, mut dry) = ([0f32; HOP], [0f32; HOP], [0f32; HOP]);
            // Deciding takes a moment, so hold the sound back that long or first words get clipped.
            let mut held = std::collections::VecDeque::from(vec![0f32; if smart { 1536 } else { 0 }]);
            let (mut open, mut left) = (0f32, 0usize);
            while !input.is_abandoned() && !sh.quit.load(Relaxed) {
                if input.slots() < HOP {
                    std::thread::park_timeout(Duration::from_millis(5));
                    continue;
                }
                for v in &mut hop {
                    *v = input.pop().unwrap_or(0.0);
                }
                let done = (|| {
                    if let Some(t) = &mut talk {
                        t.feed(&hop)?;
                    }
                    match &mut voice {
                        Some(v) => v.hop(&hop, &mut out, &mut dry),
                        None => {
                            out = hop;
                            dry = hop;
                            Ok(())
                        }
                    }
                })();
                if let Err(e) = done {
                    *sh.message.lock().unwrap() = e;
                    (out, dry) = (hop, hop);
                    (voice, talk) = (None, None);
                }
                let amount = if voice.is_some() { sh.strips[i].denoise.get() } else { 0.0 };
                for (o, d) in out.iter().zip(&dry) {
                    held.push_back(d * (1.0 - amount) + o * amount);
                }
                if let Some(t) = &talk {
                    sh.strips[i].talking.set(t.chance);
                    // Stay open through short pauses between words.
                    left = if t.chance > 0.45 { 48_000 * 35 / 100 } else { left.saturating_sub(HOP) };
                }
                let goal = if talk.is_none() || left > 0 { 1.0 } else { 0.0 };
                for _ in 0..HOP {
                    // Open in 5 ms, close in 120.
                    open += (goal - open) * if goal > open { 0.01 } else { 0.0005 };
                    let _ = output.push(held.pop_front().unwrap_or(0.0) * open);
                }
            }
        })
        .map_err(|_| "Can't start the AI tool".to_string())?;
    Ok(Box::new(Link { to, from, wake: worker.thread().clone(), owed: 0 }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unzip_finds_its_file_and_survives_junk() {
        // A tiny zip with one stored file called "a/b" holding "hello".
        let mut z = vec![];
        z.extend(b"PK\x03\x04\x14\0\0\0\0\0\0\0\0\0\0\0\0\0\x05\0\0\0\x05\0\0\0\x03\0\0\0a/bhello");
        let dir = z.len() as u32;
        z.extend(b"PK\x01\x02\x14\0\x14\0\0\0\0\0\0\0\0\0\0\0\0\0\x05\0\0\0\x05\0\0\0\x03\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0a/b");
        let len = z.len() as u32 - dir;
        z.extend(b"PK\x05\x06\0\0\0\0\x01\0\x01\0");
        z.extend(len.to_le_bytes());
        z.extend(dir.to_le_bytes());
        z.extend([0, 0]);
        assert_eq!(unzip(&z, "a/b").unwrap(), b"hello");
        assert!(unzip(&z, "nope").is_none());
        for cut in 0..z.len() {
            let _ = unzip(&z[..cut], "a/b");
            let mut bad = z.clone();
            bad[cut] ^= 0xff;
            let _ = unzip(&bad, "a/b");
        }
    }

    #[test]
    #[ignore]
    fn real_runtime_unpacks() {
        let dll = unzip(&std::fs::read("/tmp/ai/ort.whl").unwrap(), INSIDE).unwrap();
        assert!(dll.len() == 13_557_792 && dll.starts_with(b"MZ"));
    }

    /// Needs the models, so it only runs when pointed at them:
    /// OPENVB_DIR=... OPENVB_RUNTIME=libonnxruntime.so cargo test --release real_models -- --ignored --nocapture
    #[test]
    #[ignore]
    fn real_models() {
        let read = |p: &str| -> Vec<f32> { std::fs::read(p).unwrap().chunks_exact(4).map(|b| f32::from_le_bytes(b.try_into().unwrap())).collect() };
        let (noisy, want) = (read("/tmp/ai/noisy.f32"), read("/tmp/ai/want.f32"));
        let mut v = Voice::new().unwrap();
        let (mut out, mut dry) = ([0f32; HOP], [0f32; HOP]);
        let mut all = vec![];
        let t = std::time::Instant::now();
        for h in noisy.chunks_exact(HOP) {
            v.hop(h, &mut out, &mut dry).unwrap();
            all.extend(out);
        }
        println!("{:.2} ms per hop", t.elapsed().as_secs_f64() * 1000.0 / (noisy.len() / HOP) as f64);
        // This starts one hop earlier than the reference, from silence.
        let (a, b) = (&all[HOP..], &want[..]);
        let n = a.len().min(b.len());
        let (mut d, mut p) = (0f64, 0f64);
        for i in 48_000 / 2..n {
            d += (a[i] - b[i]).powi(2) as f64;
            p += b[i].powi(2) as f64;
        }
        println!("difference from the reference: {:.1} dB", 10.0 * (d / p).log10());
        assert!(d / p < 0.01);
        let mut t = Talk::new().unwrap();
        let mut talk = |s: &[f32]| s.chunks_exact(HOP).map(|h| t.feed(h).map(|_| t.chance).unwrap()).fold(0f32, f32::max);
        let hiss: Vec<f32> = (0..48_000u32).map(|i| ((i.wrapping_mul(2654435761) >> 16) as f32 / 65536.0 - 0.5) * 0.1).collect();
        let (quiet, loud) = (talk(&hiss), talk(&want));
        println!("talking: noise {quiet:.2}, voice {loud:.2}");
        assert!(quiet < 0.4 && loud > 0.8);
    }
}
