//! Per-channel signal processing. Nothing in here allocates or locks.

pub const SUB: usize = 16; // envelope followers update once per 16 samples

pub fn db(v: f32) -> f32 {
    10f32.powf(v / 20.0)
}

#[derive(Clone, Copy, Default)]
pub struct Biquad {
    b0: f32,
    b1: f32,
    b2: f32,
    a1: f32,
    a2: f32,
    z: [[f32; 2]; 2],
}

#[derive(Clone, Copy, PartialEq, Debug, serde::Serialize, serde::Deserialize)]
pub enum Shape {
    LowShelf,
    Peak,
    HighShelf,
    LowCut,
    HighCut,
}

impl Shape {
    pub const ALL: [(Shape, &'static str); 5] =
        [(Shape::Peak, "Bell"), (Shape::LowShelf, "Low shelf"), (Shape::HighShelf, "High shelf"), (Shape::LowCut, "Low cut"), (Shape::HighCut, "High cut")];
    pub fn cuts(self) -> bool {
        matches!(self, Shape::LowCut | Shape::HighCut)
    }
}

impl Biquad {
    pub fn set(&mut self, shape: Shape, rate: f32, freq: f32, q: f32, gain_db: f32) {
        let a = 10f32.powf(gain_db / 40.0);
        let w = std::f32::consts::TAU * (freq / rate).min(0.45);
        let (s, c) = w.sin_cos();
        let al = s / (2.0 * q);
        let r = 2.0 * a.sqrt() * al;
        let (b0, b1, b2, a0, a1, a2) = match shape {
            Shape::LowCut => ((1.0 + c) / 2.0, -(1.0 + c), (1.0 + c) / 2.0, 1.0 + al, -2.0 * c, 1.0 - al),
            Shape::HighCut => ((1.0 - c) / 2.0, 1.0 - c, (1.0 - c) / 2.0, 1.0 + al, -2.0 * c, 1.0 - al),
            Shape::Peak => (1.0 + al * a, -2.0 * c, 1.0 - al * a, 1.0 + al / a, -2.0 * c, 1.0 - al / a),
            Shape::LowShelf => (
                a * ((a + 1.0) - (a - 1.0) * c + r),
                2.0 * a * ((a - 1.0) - (a + 1.0) * c),
                a * ((a + 1.0) - (a - 1.0) * c - r),
                (a + 1.0) + (a - 1.0) * c + r,
                -2.0 * ((a - 1.0) + (a + 1.0) * c),
                (a + 1.0) + (a - 1.0) * c - r,
            ),
            Shape::HighShelf => (
                a * ((a + 1.0) + (a - 1.0) * c + r),
                -2.0 * a * ((a - 1.0) + (a + 1.0) * c),
                a * ((a + 1.0) + (a - 1.0) * c - r),
                (a + 1.0) - (a - 1.0) * c + r,
                2.0 * ((a - 1.0) - (a + 1.0) * c),
                (a + 1.0) - (a - 1.0) * c - r,
            ),
        };
        self.b0 = b0 / a0;
        self.b1 = b1 / a0;
        self.b2 = b2 / a0;
        self.a1 = a1 / a0;
        self.a2 = a2 / a0;
    }

    /// How much this filter changes one frequency, in dB.
    pub fn response(&self, rate: f32, freq: f32) -> f32 {
        let w = std::f32::consts::TAU * freq / rate;
        let part = |a: f32, b: f32, c: f32| {
            let re = a + b * w.cos() + c * (2.0 * w).cos();
            let im = b * w.sin() + c * (2.0 * w).sin();
            re * re + im * im
        };
        10.0 * (part(self.b0, self.b1, self.b2) / part(1.0, self.a1, self.a2)).max(1e-9).log10()
    }

    pub fn run(&mut self, buf: &mut [[f32; 2]]) {
        let Biquad { b0, b1, b2, a1, a2, mut z } = *self;
        for f in buf.iter_mut() {
            for ch in 0..2 {
                let x = f[ch];
                let y = b0 * x + z[ch][0];
                z[ch][0] = b1 * x - a1 * y + z[ch][1];
                z[ch][1] = b2 * x - a2 * y;
                f[ch] = y;
            }
        }
        self.z = z;
    }
}

/// Mix with separate gains for left to left, left to right, right to left and right to right.
pub fn add_wired(out: &mut [[f32; 2]], src: &[[f32; 2]], from: [f32; 4], to: [f32; 4]) {
    if from == [0.0; 4] && to == [0.0; 4] {
        return;
    }
    let n = out.len() as f32;
    for (i, (o, s)) in out.iter_mut().zip(src).enumerate() {
        let k = (i + 1) as f32 / n;
        let g = |w: usize| from[w] + (to[w] - from[w]) * k;
        o[0] += s[0] * g(0) + s[1] * g(2);
        o[1] += s[0] * g(1) + s[1] * g(3);
    }
}

/// Turns down only the sharp part of S and T sounds, only while they happen.
#[derive(Clone, Copy, Default)]
pub struct DeEss {
    split: Biquad,
    shelf: Biquad,
    rate: f32,
    high: f32,
    all: f32,
    /// In dB.
    gain: f32,
}

impl DeEss {
    pub fn run(&mut self, buf: &mut [[f32; 2]], rate: f32, amount: f32) {
        if rate != self.rate {
            *self = Self { rate, ..Default::default() };
            self.split.set(Shape::LowCut, rate, 5200.0, 0.7, 0.0);
        }
        for c in buf.chunks_mut(SUB) {
            let mut top = [[0f32; 2]; SUB];
            top[..c.len()].copy_from_slice(c);
            let top = &mut top[..c.len()];
            self.split.run(top);
            let power = |b: &[[f32; 2]]| b.iter().map(|f| f[0] * f[0] + f[1] * f[1]).sum::<f32>() / (b.len() * 2) as f32;
            self.high += (power(top) - self.high) * 0.25;
            self.all += (power(c) - self.all) * 0.25;
            // In an S nearly everything is up high. In a vowel almost nothing is.
            let share = self.high / (self.all + 1e-9);
            let over = if self.all > 1e-7 { ((share - 0.12) / 0.5).clamp(0.0, 1.0) } else { 0.0 };
            let goal = -14.0 * amount * over;
            self.gain += (goal - self.gain) * if goal < self.gain { 0.4 } else { 0.05 };
            self.shelf.set(Shape::HighShelf, rate, 4800.0, 0.7, self.gain);
            self.shelf.run(c);
        }
    }
}

/// Gentle overtones, like a tube preamp. Loudness stays about the same.
pub fn warm(buf: &mut [[f32; 2]], amount: f32) {
    let drive = 1.0 + 3.0 * amount;
    // The small offset makes even overtones, the pleasant kind.
    let lean = 0.06 * amount;
    let rest = (lean * drive).tanh();
    let scale = 1.0 / (drive * (1.0 - rest * rest));
    for s in buf.iter_mut().flatten() {
        let y = (((*s + lean) * drive).tanh() - rest) * scale;
        *s += (y - *s) * (0.35 + 0.65 * amount);
    }
}

/// Rides the volume so talking always lands at the same loudness.
#[derive(Clone, Copy, Default)]
pub struct AutoLevel {
    power: f32,
    /// In dB.
    pub gain: f32,
    seen: f32,
}

impl AutoLevel {
    pub fn run(&mut self, buf: &mut [[f32; 2]], rate: f32, amount: f32) {
        let secs = buf.len() as f32 / rate;
        let p = buf.iter().map(|f| f[0] * f[0] + f[1] * f[1]).sum::<f32>() / (buf.len() * 2) as f32;
        self.power += (p - self.power) * (secs / 0.25).min(1.0);
        let now = 10.0 * (self.power + 1e-10).log10();
        // Only listen to talking. Raising the volume in a pause would just raise the noise.
        let from = self.gain;
        if now > -48.0 {
            self.seen = (self.seen + secs).min(1.0);
            let goal = (-20.0 - now).clamp(-15.0, 15.0) * amount;
            let speed = if goal < self.gain { 14.0 } else { 5.0 };
            self.gain += (goal - self.gain).clamp(-speed * secs, speed * secs);
        }
        ramp(buf, db(from), db(self.gain));
    }
}

/// Settings for one strip, copied out of the atomics once per block.
#[derive(Clone, Copy, Default, PartialEq)]
pub struct Tone {
    pub low: f32,
    pub mid: f32,
    pub high: f32,
    pub gate: f32,
    pub comp: f32,
    pub pan: f32,
    pub mono: bool,
}

/// Timing and ranges most people never need to touch.
#[derive(Clone, Copy, PartialEq, Debug, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct Fine {
    pub gate_hold: f32,
    pub gate_close: f32,
    pub even_ratio: f32,
    pub even_attack: f32,
    pub even_release: f32,
    pub reverb_size: f32,
    pub reverb_tone: f32,
    pub echo_ms: f32,
    pub echo_repeat: f32,
}

impl Default for Fine {
    fn default() -> Self {
        Self {
            gate_hold: 120.0,
            gate_close: 60.0,
            even_ratio: 6.0,
            even_attack: 5.0,
            even_release: 120.0,
            reverb_size: 0.65,
            reverb_tone: 0.5,
            echo_ms: 320.0,
            echo_repeat: 0.45,
        }
    }
}

pub struct StripDsp {
    pub fine: Fine,
    rate: f32,
    tone: Tone,
    eq: [Biquad; 3],
    gate_env: f32,
    gate_gain: f32,
    gate_hold: f32,
    comp_env: f32,
    comp_gain: f32,
}

impl StripDsp {
    pub fn new(rate: f32) -> Self {
        Self {
            fine: Fine::default(),
            rate,
            tone: Tone::default(),
            eq: [Biquad::default(); 3],
            gate_env: 0.0,
            gate_gain: 1.0,
            gate_hold: 0.0,
            comp_env: 0.0,
            comp_gain: 1.0,
        }
    }

    pub fn run(&mut self, buf: &mut [[f32; 2]], t: Tone) {
        if t != self.tone {
            self.eq[0].set(Shape::LowShelf, self.rate, 120.0, 0.7, t.low);
            self.eq[1].set(Shape::Peak, self.rate, 1200.0, 0.7, t.mid);
            self.eq[2].set(Shape::HighShelf, self.rate, 6000.0, 0.7, t.high);
            self.tone = t;
        }
        if t.mono {
            for f in buf.iter_mut() {
                let m = (f[0] + f[1]) * 0.5;
                *f = [m, m];
            }
        }
        if t.gate > 0.0 {
            self.gate(buf, t.gate);
        }
        for (b, g) in self.eq.iter_mut().zip([t.low, t.mid, t.high]) {
            if g.abs() > 0.05 {
                b.run(buf);
            }
        }
        if t.comp > 0.0 {
            self.comp(buf, t.comp);
        }
        if t.pan != 0.0 {
            let l = (1.0 - t.pan).min(1.0);
            let r = (1.0 + t.pan).min(1.0);
            for f in buf.iter_mut() {
                f[0] *= l;
                f[1] *= r;
            }
        }
    }

    fn gate(&mut self, buf: &mut [[f32; 2]], amount: f32) {
        let thr = db(-65.0 + 45.0 * amount);
        let step = SUB as f32 / self.rate;
        for c in buf.chunks_mut(SUB) {
            let p = peak(c);
            self.gate_env = p.max(self.gate_env * (-step / 0.02).exp());
            if self.gate_env >= thr {
                self.gate_hold = self.fine.gate_hold / 1000.0;
            } else {
                self.gate_hold -= step;
            }
            let (goal, tau) = if self.gate_hold > 0.0 { (1.0, 0.001) } else { (0.0, self.fine.gate_close.max(1.0) / 1000.0) };
            let g = goal + (self.gate_gain - goal) * (-step / tau).exp();
            ramp(c, self.gate_gain, g);
            self.gate_gain = g;
        }
    }

    fn comp(&mut self, buf: &mut [[f32; 2]], amount: f32) {
        let thr = -8.0 - 22.0 * amount;
        let ratio = 1.0 + (self.fine.even_ratio - 1.0).max(0.0) * amount;
        let makeup = 9.0 * amount;
        let step = SUB as f32 / self.rate;
        for c in buf.chunks_mut(SUB) {
            let p = peak(c);
            let tau = if p > self.comp_env { self.fine.even_attack.max(0.1) / 1000.0 } else { self.fine.even_release.max(1.0) / 1000.0 };
            self.comp_env = p + (self.comp_env - p) * (-step / tau).exp();
            let over = (20.0 * self.comp_env.max(1e-6).log10() - thr).max(0.0);
            let g = db(makeup - over * (1.0 - 1.0 / ratio));
            ramp(c, self.comp_gain, g);
            self.comp_gain = g;
        }
    }
}

/// Stereo-linked peak limiter: keeps an output from clipping when sources add up.
pub struct Limiter {
    gain: f32,
    release: f32,
}

impl Limiter {
    pub fn new(rate: f32) -> Self {
        Self { gain: 1.0, release: 1.0 - (-1.0 / (0.08 * rate)).exp() }
    }
    pub fn run(&mut self, buf: &mut [[f32; 2]], ceil: f32) {
        if self.gain > 0.9999 && peak(buf) <= ceil {
            self.gain = 1.0;
            return;
        }
        for f in buf.iter_mut() {
            self.gain += (1.0 - self.gain) * self.release;
            let p = f[0].abs().max(f[1].abs());
            if p * self.gain > ceil {
                self.gain = ceil / p;
            }
            f[0] *= self.gain;
            f[1] *= self.gain;
        }
    }
}

pub fn peak2(buf: &[[f32; 2]]) -> [f32; 2] {
    buf.iter().fold([0.0; 2], |a, f| [a[0].max(f[0].abs()), a[1].max(f[1].abs())])
}

pub fn peak(buf: &[[f32; 2]]) -> f32 {
    let p = peak2(buf);
    p[0].max(p[1])
}

/// Multiply by a gain that moves in a straight line, so level changes never click.
pub fn ramp(buf: &mut [[f32; 2]], from: f32, to: f32) {
    if from == 1.0 && to == 1.0 {
        return;
    }
    let d = (to - from) / buf.len() as f32;
    for (i, f) in buf.iter_mut().enumerate() {
        let g = from + d * (i + 1) as f32;
        f[0] *= g;
        f[1] *= g;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sine(freq: f32, amp: f32, n: usize) -> Vec<[f32; 2]> {
        (0..n)
            .map(|i| {
                let s = (std::f32::consts::TAU * freq * i as f32 / 48000.0).sin() * amp;
                [s, s]
            })
            .collect()
    }
    fn run(t: Tone, mut b: Vec<[f32; 2]>) -> f32 {
        let mut d = StripDsp::new(48000.0);
        for c in b.chunks_mut(256) {
            d.run(c, t);
        }
        let n = b.len();
        peak(&b[n - 9600..])
    }

    #[test]
    fn flat_strip_is_bit_exact() {
        let a = sine(440.0, 0.5, 4096);
        let mut b = a.clone();
        StripDsp::new(48000.0).run(&mut b, Tone::default());
        assert_eq!(a, b);
    }
    #[test]
    fn eq_bands_hit_their_gain() {
        let up = run(Tone { low: 12.0, ..Default::default() }, sine(30.0, 0.1, 96000));
        assert!((20.0 * (up / 0.1).log10() - 12.0).abs() < 0.6, "{up}");
        let mid = run(Tone { mid: -12.0, ..Default::default() }, sine(1200.0, 0.1, 96000));
        assert!((20.0 * (mid / 0.1).log10() + 12.0).abs() < 0.3, "{mid}");
        let hi = run(Tone { high: 6.0, ..Default::default() }, sine(18000.0, 0.1, 96000));
        assert!((20.0 * (hi / 0.1).log10() - 6.0).abs() < 0.6, "{hi}");
    }
    #[test]
    fn gate_closes_on_noise_and_opens_on_voice() {
        let g = Tone { gate: 0.5, ..Default::default() };
        assert!(run(g, sine(300.0, 0.001, 96000)) < 0.0001);
        assert!(run(g, sine(300.0, 0.3, 96000)) > 0.29);
    }
    #[test]
    fn comp_narrows_the_gap() {
        let c = Tone { comp: 0.8, ..Default::default() };
        let loud = run(c, sine(300.0, 0.9, 96000));
        let quiet = run(c, sine(300.0, 0.03, 96000));
        assert!(loud / quiet < 12.0, "{}", loud / quiet);
    }
    #[test]
    fn deesser_tames_an_s_and_leaves_a_vowel() {
        let run = |f: f32| {
            let mut b = sine(f, 0.3, 48000);
            DeEss::default().run(&mut b, 48000.0, 1.0);
            20.0 * (peak(&b[24000..]) / 0.3).log10()
        };
        assert!(run(300.0).abs() < 0.3, "{}", run(300.0));
        assert!(run(8000.0) < -8.0, "{}", run(8000.0));
    }

    #[test]
    fn warmth_keeps_the_loudness_and_adds_overtones() {
        for a in [0.2, 1.0] {
            let mut b = sine(200.0, 0.2, 48000);
            warm(&mut b, a);
            let p = peak(&b);
            assert!((0.12..0.26).contains(&p), "{p}");
            assert!(b.iter().all(|f| f[0].is_finite()));
        }
    }

    #[test]
    fn auto_level_meets_in_the_middle_and_ignores_silence() {
        let run = |amp: f32| {
            let mut b = sine(200.0, amp, 48000 * 6);
            let mut l = AutoLevel::default();
            b.chunks_mut(256).for_each(|c| l.run(c, 48000.0, 1.0));
            (20.0 * peak(&b[48000 * 5..]).log10(), l.gain)
        };
        let ((quiet, _), (loud, _)) = (run(0.04), run(0.6));
        assert!((quiet - loud).abs() < 2.0, "{quiet} {loud}");
        assert_eq!(run(0.001).1, 0.0);
    }

    #[test]
    fn limiter_never_clips() {
        let mut b = sine(200.0, 4.0, 48000);
        let mut l = Limiter::new(48000.0);
        for c in b.chunks_mut(256) {
            l.run(c, 0.97);
        }
        assert!(peak(&b) <= 0.971);
    }
}
