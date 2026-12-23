//! Effects that need memory: noise removal, reverb, echo and plain delay.
use crate::dsp::{Biquad, Shape};
use nnnoiseless::{DenoiseState, RnnModel};
use serde::{Deserialize, Serialize};

const FRAME: usize = DenoiseState::FRAME_SIZE;

/// Which kind of noise removal a source uses.
#[derive(Clone, PartialEq, Debug, Default, Serialize, Deserialize)]
pub enum Cleaner {
    #[default]
    Standard,
    Laughter,
    Everything,
    MicSpeech,
    MicVoice,
    MicAny,
    Hum60,
    Hum50,
    /// The downloaded AI tool. Until it's there, the built-in one stands in.
    Studio,
    /// A model file of the user's own.
    File(String),
}

impl Cleaner {
    pub const ALL: [(Cleaner, &'static str, &'static str); 9] = [
        (Cleaner::Studio, "Studio AI", "The best one. Get it once from AI tools"),
        (Cleaner::Standard, "Speech", "The all-rounder. Keeps talking, removes the rest"),
        (Cleaner::Laughter, "Speech and laughter", "Lets laughs, shouts and singing through"),
        (Cleaner::Everything, "Any sound", "Gentle. Keeps instruments and effects too"),
        (Cleaner::MicSpeech, "Mic hiss, speech", "For steady hiss and fans behind someone talking"),
        (Cleaner::MicVoice, "Mic hiss, voice", "The same, but keeps laughs and singing"),
        (Cleaner::MicAny, "Mic hiss, any sound", "Removes hiss from an instrument or a room mic"),
        (Cleaner::Hum60, "Power hum, 60 Hz", "Removes electrical buzz. North America. No added delay"),
        (Cleaner::Hum50, "Power hum, 50 Hz", "Removes electrical buzz. Most other places. No added delay"),
    ];

    /// The frequency to notch out, if this is a hum remover.
    pub fn hum(&self) -> Option<f32> {
        match self {
            Cleaner::Hum60 => Some(60.0),
            Cleaner::Hum50 => Some(50.0),
            _ => None,
        }
    }

    /// Load the model. Slow enough that it must not happen on the audio thread.
    pub fn build(&self) -> Result<Box<DenoiseState<'static>>, String> {
        let bytes: &'static [u8] = match self {
            Cleaner::Standard | Cleaner::Studio | Cleaner::Hum60 | Cleaner::Hum50 => return Ok(DenoiseState::new()),
            Cleaner::Laughter => include_bytes!("../assets/noise/lq.rnn"),
            Cleaner::Everything => include_bytes!("../assets/noise/mp.rnn"),
            Cleaner::MicSpeech => include_bytes!("../assets/noise/sh.rnn"),
            Cleaner::MicVoice => include_bytes!("../assets/noise/bd.rnn"),
            Cleaner::MicAny => include_bytes!("../assets/noise/cb.rnn"),
            Cleaner::File(p) => return read_model(p).map(DenoiseState::from_model),
        };
        RnnModel::from_static_bytes(bytes).map(DenoiseState::from_model).ok_or_else(|| "Broken noise model".into())
    }
}

/// Reads both RNNoise's text format and the binary one.
fn read_model(path: &str) -> Result<RnnModel, String> {
    let bad = || "That isn't an RNNoise model".to_string();
    if std::fs::metadata(path).map_err(|_| "Noise model file not found".to_string())?.len() > 4_000_000 {
        return Err(bad());
    }
    let raw = std::fs::read(path).map_err(|_| "Noise model file not found".to_string())?;
    let bytes = match std::str::from_utf8(&raw).ok().and_then(|t| t.strip_prefix("rnnoise-nu model file version 1")) {
        Some(t) => t.split_whitespace().map(|n| n.parse::<i16>().map(|v| v as u8)).collect::<Result<Vec<u8>, _>>().map_err(|_| bad())?,
        None => raw,
    };
    RnnModel::from_bytes(&bytes).ok_or_else(bad)
}

/// Voice cleanup with an RNNoise model. Works in mono, 10 ms at a time, and adds 20 ms.
pub struct Denoise {
    state: Box<DenoiseState<'static>>,
    input: [f32; FRAME],
    /// The model's output lags one frame, so the dry signal is kept back to match.
    before: [f32; FRAME],
    ready: [f32; FRAME],
    dry: [f32; FRAME],
    at: usize,
    rate: f32,
    hum: Option<f32>,
    notches: [Biquad; 6],
    depth: f32,
}

impl Denoise {
    pub fn new(rate: f32) -> Self {
        let z = [0.0; FRAME];
        Self { state: DenoiseState::new(), input: z, before: z, ready: z, dry: z, at: 0, rate, hum: None, notches: Default::default(), depth: 0.0 }
    }

    pub fn set_rate(&mut self, rate: f32) {
        self.rate = rate;
        self.depth = 0.0;
    }

    /// Swap in a model built elsewhere, handing back the old one to be freed elsewhere too.
    pub fn swap(&mut self, state: Box<DenoiseState<'static>>, hum: Option<f32>) -> Box<DenoiseState<'static>> {
        self.hum = hum;
        self.depth = 0.0;
        std::mem::replace(&mut self.state, state)
    }

    pub fn run(&mut self, buf: &mut [[f32; 2]], amount: f32) {
        if let Some(f) = self.hum {
            if self.depth != amount {
                self.depth = amount;
                for (k, n) in self.notches.iter_mut().enumerate() {
                    let f = f * (k + 1) as f32;
                    // About 4 Hz wide at every multiple.
                    let gain = -36.0 * amount;
                    // A deep cut spreads wider than its Q says, so narrow it by the same amount.
                    n.set(Shape::Peak, self.rate, f, f / 4.0 / 10f32.powf(gain / 40.0), gain);
                }
            }
            self.notches.iter_mut().for_each(|n| n.run(buf));
            return;
        }
        // The models only know sound at about 48 kHz.
        if !(44_000.0..=48_000.0).contains(&self.rate) {
            return;
        }
        for f in buf {
            // The model was trained on 16-bit sample values.
            self.input[self.at] = (f[0] + f[1]) * 0.5 * 32768.0;
            let v = (self.dry[self.at] * (1.0 - amount) + self.ready[self.at] * amount) / 32768.0;
            *f = [v, v];
            self.at += 1;
            if self.at == FRAME {
                self.at = 0;
                self.state.process_frame(&mut self.ready, &self.input);
                self.dry = self.before;
                self.before = self.input;
            }
        }
    }
}

struct Line {
    buf: Vec<f32>,
    at: usize,
}

impl Line {
    fn new(n: usize) -> Self {
        Self { buf: vec![0.0; n.max(1)], at: 0 }
    }
    fn read(&self) -> f32 {
        self.buf[self.at]
    }
    fn write(&mut self, v: f32) {
        self.buf[self.at] = v;
        self.at = (self.at + 1) % self.buf.len();
    }
}

/// Takes the middle out of a stereo song, which is usually where the singer is.
#[derive(Default)]
pub struct Center {
    low: [f32; 2],
}

impl Center {
    /// `keep_bass` puts the low end back, since bass and drums sit in the middle too.
    pub fn run(&mut self, buf: &mut [[f32; 2]], rate: f32, keep_bass: bool) {
        let a = 1.0 - (-std::f32::consts::TAU * 180.0 / rate).exp();
        for f in buf {
            let (mid, side) = ((f[0] + f[1]) * 0.5, (f[0] - f[1]) * 0.7);
            self.low[0] += (mid - self.low[0]) * a;
            self.low[1] += (self.low[0] - self.low[1]) * a;
            let bass = if keep_bass { self.low[1] } else { 0.0 };
            *f = [side + bass, bass - side];
        }
    }
}

/// Eight delay lines that feed each other, which smears a sound into a room.
pub struct Reverb {
    lines: [Line; 8],
    low: [f32; 8],
}

impl Reverb {
    pub fn new(rate: f32) -> Self {
        let ms = [29.7, 34.3, 39.1, 43.7, 49.9, 56.3, 61.1, 67.9];
        Self { lines: ms.map(|m| Line::new((m * rate / 1000.0) as usize)), low: [0.0; 8] }
    }

    /// `size` is how long it rings, `tone` how bright it stays.
    pub fn run(&mut self, buf: &mut [[f32; 2]], amount: f32, size: f32, tone: f32) {
        let (keep, soft) = (0.6 + 0.37 * size.clamp(0.0, 1.0), 0.15 + 0.8 * tone.clamp(0.0, 1.0));
        for f in buf {
            let x = (f[0] + f[1]) * 0.25;
            let mut v = [0f32; 8];
            for ((v, l), low) in v.iter_mut().zip(&self.lines).zip(&mut self.low) {
                // Highs fade first, like in a real room.
                *low += (l.read() - *low) * soft;
                *v = *low;
            }
            let wet = [v[0] - v[2] + v[4] - v[6], v[1] - v[3] + v[5] - v[7]];
            let mix = v.iter().sum::<f32>() * 0.25;
            for (l, v) in self.lines.iter_mut().zip(v) {
                l.write(x + (v - mix) * keep);
            }
            f[0] += wet[0] * amount;
            f[1] += wet[1] * amount;
        }
    }
}

/// Repeats that swap sides each time.
pub struct Echo {
    buf: Vec<[f32; 2]>,
    at: usize,
    rate: f32,
}

impl Echo {
    pub fn new(rate: f32) -> Self {
        Self { buf: vec![[0.0; 2]; rate as usize + 1], at: 0, rate }
    }
    pub fn run(&mut self, buf: &mut [[f32; 2]], amount: f32, ms: f32, repeat: f32) {
        let n = self.buf.len();
        let gap = ((ms * self.rate / 1000.0) as usize).clamp(1, n - 1);
        let again = repeat.clamp(0.0, 0.9);
        for f in buf {
            let [l, r] = self.buf[(self.at + n - gap) % n];
            self.buf[self.at] = [(f[0] + f[1]) * 0.5 + r * again, l * again.max(0.3)];
            self.at = (self.at + 1) % n;
            f[0] += l * amount * 0.7;
            f[1] += r * amount * 0.7;
        }
    }
}

/// Holds an output back so it lines up with a slower one, up to half a second.
pub struct Delay {
    buf: Vec<[f32; 2]>,
    at: usize,
}

impl Delay {
    pub fn new(rate: f32) -> Self {
        Self { buf: vec![[0.0; 2]; (rate * 0.5) as usize + 1], at: 0 }
    }
    pub fn run(&mut self, buf: &mut [[f32; 2]], frames: usize) {
        let n = self.buf.len();
        let d = frames.min(n - 1);
        for f in buf {
            self.buf[self.at] = *f;
            *f = self.buf[(self.at + n - d) % n];
            self.at = (self.at + 1) % n;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rms(b: &[[f32; 2]]) -> f32 {
        (b.iter().map(|f| f[0] * f[0]).sum::<f32>() / b.len() as f32).sqrt()
    }
    fn noise(n: usize) -> Vec<[f32; 2]> {
        let mut s = 1u32;
        (0..n)
            .map(|_| {
                s = s.wrapping_mul(1664525).wrapping_add(1013904223);
                let v = (s >> 8) as f32 / 8388608.0 - 1.0;
                [v * 0.02, v * 0.02]
            })
            .collect()
    }

    #[test]
    fn denoise_removes_hiss() {
        // Real rooms rumble more than they sizzle, so soften the static first.
        let mut b = noise(48000 * 4);
        let mut low = 0.0;
        for f in &mut b {
            low += (f[0] - low) * 0.1;
            *f = [low * 3.0; 2];
        }
        let before = rms(&b[144000..]);
        let mut d = Denoise::new(48000.0);
        b.chunks_mut(256).for_each(|c| d.run(c, 1.0));
        let after = rms(&b[144000..]);
        println!("hiss cut by {:.0} dB", 20.0 * (before / after.max(1e-9)).log10());
        assert!(after < before * 0.2);
    }

    #[test]
    fn every_model_loads_and_quiets_a_room() {
        for (c, name, _) in Cleaner::ALL.iter().filter(|c| c.0.hum().is_none()) {
            let mut b = noise(48000 * 4);
            let mut low = 0.0;
            for f in &mut b {
                low += (f[0] - low) * 0.1;
                *f = [low * 3.0; 2];
            }
            let before = rms(&b[144000..]);
            let mut d = Denoise::new(48000.0);
            d.swap(c.build().unwrap(), None);
            b.chunks_mut(256).for_each(|c| d.run(c, 1.0));
            let cut = 20.0 * (before / rms(&b[144000..]).max(1e-9)).log10();
            println!("{name}: noise cut by {cut:.0} dB");
            assert!(cut > 3.0);
        }
    }

    #[test]
    fn hum_goes_and_voice_stays() {
        let tone = |f: f32| {
            let mut b: Vec<[f32; 2]> = (0..96000).map(|i| [(std::f32::consts::TAU * f * i as f32 / 48000.0).sin() * 0.3; 2]).collect();
            let mut d = Denoise::new(48000.0);
            d.swap(DenoiseState::new(), Some(60.0));
            b.chunks_mut(256).for_each(|c| d.run(c, 1.0));
            rms(&b[72000..]) / 0.212
        };
        assert!(tone(60.0) < 0.05 && tone(180.0) < 0.05);
        assert!(tone(90.0) > 0.9 && tone(1000.0) > 0.99);
    }

    #[test]
    fn dry_path_is_the_input_two_frames_late() {
        let a = noise(9600);
        let mut b = a.clone();
        Denoise::new(48000.0).run(&mut b, 0.0);
        for i in 960..9600 {
            assert!((b[i][0] - a[i - 960][0]).abs() < 1e-5);
        }
    }

    #[test]
    fn center_cut_drops_the_singer_and_keeps_the_rest() {
        let tone = |f: f32, right: f32, keep: bool| {
            let mut b: Vec<[f32; 2]> = (0..48000).map(|i| (std::f32::consts::TAU * f * i as f32 / 48000.0).sin() * 0.3).map(|v| [v, v * right]).collect();
            Center::default().run(&mut b, 48000.0, keep);
            rms(&b[24000..]) / 0.212
        };
        assert!(tone(1000.0, 1.0, false) < 0.001);
        assert!(tone(1000.0, 1.0, true) < 0.05);
        assert!(tone(50.0, 1.0, true) > 0.8);
        assert!(tone(1000.0, 0.0, false) > 0.6);
    }

    #[test]
    fn delay_is_exact() {
        let a = noise(4800);
        let mut b = a.clone();
        Delay::new(48000.0).run(&mut b, 480);
        assert_eq!(a[..4320], b[480..]);
    }

    #[test]
    fn reverb_and_echo_ring_then_die_away() {
        for k in 0..2 {
            let mut b = vec![[0f32; 2]; 48000 * 12];
            b[0] = [1.0, 1.0];
            if k == 0 {
                Reverb::new(48000.0).run(&mut b, 1.0, 0.6, 0.5)
            } else {
                Echo::new(48000.0).run(&mut b, 1.0, 320.0, 0.45)
            }
            assert!(crate::dsp::peak(&b[2000..48000]) > 0.01);
            assert!(crate::dsp::peak(&b[48000 * 10..]) < 0.001);
        }
    }
}
