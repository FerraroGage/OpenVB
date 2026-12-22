//! Joins two devices whose clocks never quite agree.
//!
//! Each sound device runs on its own crystal, so a "48 kHz" mic and a "48 kHz"
//! headset slowly drift apart. The reader below watches how full the queue is and
//! stretches time by a tiny, inaudible amount to hold it at a fixed level.

use rtrb::{Consumer, Producer, RingBuffer};
use std::sync::atomic::{AtomicU32, Ordering::Relaxed};
use std::sync::Arc;

const PHASES: usize = 256;

pub struct Reader {
    cons: Consumer<[f32; 2]>,
    taps: usize,
    table: Vec<f32>,
    coef: Vec<f32>,
    l: Vec<f32>,
    r: Vec<f32>,
    /// Read position inside `l`/`r`, in input frames.
    pos: f64,
    ratio: f64,
    in_rate: f64,
    target: f64,
    fill: f64,
    primed: bool,
    fade: usize,
    last: [f32; 2],
    /// Extra frames added after dropouts, up to `room`.
    room: f64,
    stats: Arc<Stats>,
}

#[derive(Default)]
pub struct Stats {
    pub dropouts: AtomicU32,
    /// Milliseconds of buffer the reader added by itself, times ten.
    pub extra: AtomicU32,
}

pub fn queue(frames: usize) -> (Producer<[f32; 2]>, Consumer<[f32; 2]>) {
    RingBuffer::new(frames)
}

fn bessel(x: f64) -> f64 {
    let (mut s, mut t, mut k) = (1.0, 1.0, 1.0);
    while t > 1e-12 * s {
        t *= (x / (2.0 * k)).powi(2);
        s += t;
        k += 1.0;
    }
    s
}

impl Reader {
    /// `target` is how many input frames to keep queued.
    pub fn new(cons: Consumer<[f32; 2]>, in_rate: u32, out_rate: u32, target: usize, tune: bool, stats: Arc<Stats>) -> Self {
        let ratio = in_rate as f64 / out_rate as f64;
        let taps = ((32.0 * ratio.max(1.0) / 8.0).ceil() as usize) * 8;
        let cut = 0.94 * (1.0 / ratio).min(1.0);
        let half = taps as f64 / 2.0;
        let mut table = Vec::with_capacity((PHASES + 1) * taps);
        for p in 0..=PHASES {
            let frac = p as f64 / PHASES as f64;
            let row: Vec<f64> = (0..taps)
                .map(|i| {
                    let x = i as f64 - (half - 1.0) - frac;
                    let w = 1.0 - (x / half).powi(2);
                    let win = if w <= 0.0 { 0.0 } else { bessel(8.0 * w.sqrt()) / bessel(8.0) };
                    let a = std::f64::consts::PI * x * cut;
                    win * if a.abs() < 1e-9 { 1.0 } else { a.sin() / a }
                })
                .collect();
            let sum: f64 = row.iter().sum();
            table.extend(row.iter().map(|v| (v / sum) as f32));
        }
        let cap = 65536;
        Self {
            cons,
            taps,
            table,
            coef: vec![0.0; taps],
            l: Vec::with_capacity(cap),
            r: Vec::with_capacity(cap),
            pos: 0.0,
            ratio,
            in_rate: in_rate as f64,
            target: (target + taps) as f64,
            fill: 0.0,
            primed: false,
            fade: 0,
            last: [0.0; 2],
            room: if tune { in_rate as f64 * 0.04 } else { 0.0 },
            stats,
        }
    }

    fn queued(&self) -> f64 {
        (self.l.len() + self.cons.slots()) as f64 - self.pos
    }

    fn take(&mut self, n: usize) {
        if let Ok(c) = self.cons.read_chunk(n) {
            let (a, b) = c.as_slices();
            for f in a.iter().chain(b) {
                self.l.push(f[0]);
                self.r.push(f[1]);
            }
            c.commit_all();
        }
    }

    /// Fill `out`. Gives silence, never a wait, when the source has nothing ready.
    /// Returns false if the source is idle.
    pub fn pull(&mut self, out: &mut [[f32; 2]]) -> bool {
        let q = self.queued();
        if !self.primed {
            if q < self.target {
                self.tail(out);
                return false;
            }
            // Start exactly on target: throw away anything older.
            self.skip(q - self.target);
            self.primed = true;
            self.fill = self.target;
            self.fade = 0;
        } else if q > self.target * 2.0 + self.in_rate * 0.03 {
            // The PC stalled and a backlog built up. Jump back to "now".
            self.skip(q - self.target);
            self.fill = self.target;
            self.stats.dropouts.fetch_add(1, Relaxed);
        }
        let q = self.queued();
        let k = (out.len() as f64 / (self.in_rate / self.ratio)).min(1.0);
        self.fill += (q - self.fill) * k;
        let adj = ((self.fill - self.target) / (self.in_rate * 8.0)).clamp(-0.004, 0.004);
        let step = self.ratio * (1.0 + adj);

        let need = (self.pos + step * out.len() as f64).ceil() as usize + self.taps;
        let have = self.l.len();
        if need > have {
            if self.cons.slots() < need - have {
                self.primed = false;
                self.stats.dropouts.fetch_add(1, Relaxed);
                // Too little buffer for this device: grow a bit so it doesn't keep happening.
                let more = (self.in_rate * 0.004).min(self.room);
                if more > 0.0 {
                    self.room -= more;
                    self.target += more;
                    self.stats.extra.fetch_add((more / self.in_rate * 10_000.0) as u32, Relaxed);
                }
                self.tail(out);
                return false;
            }
            self.take(need - have);
        }
        let taps = self.taps;
        for o in out.iter_mut() {
            let i = self.pos as usize;
            let f = (self.pos - i as f64) * PHASES as f64;
            let p = f as usize;
            let t = (f - p as f64) as f32;
            let (a, b) = (&self.table[p * taps..(p + 1) * taps], &self.table[(p + 1) * taps..(p + 2) * taps]);
            for ((c, a), b) in self.coef.iter_mut().zip(a).zip(b) {
                *c = a + (b - a) * t;
            }
            *o = [dot(&self.coef, &self.l[i..i + taps]), dot(&self.coef, &self.r[i..i + taps])];
            self.pos += step;
        }
        let used = self.pos as usize;
        self.l.drain(..used);
        self.r.drain(..used);
        self.pos -= used as f64;
        if self.fade < 128 {
            for o in out.iter_mut() {
                let g = (self.fade as f32 / 128.0).min(1.0);
                o[0] *= g;
                o[1] *= g;
                self.fade += 1;
            }
        }
        self.last = out[out.len() - 1];
        true
    }

    fn skip(&mut self, frames: f64) {
        let mut n = frames.max(0.0) as usize;
        let buffered = self.l.len();
        if n >= buffered {
            self.l.clear();
            self.r.clear();
            self.pos = 0.0;
            n -= buffered;
            if let Ok(c) = self.cons.read_chunk(n.min(self.cons.slots())) {
                c.commit_all();
            }
        } else {
            self.l.drain(..n);
            self.r.drain(..n);
        }
    }

    /// Glide to silence instead of cutting off with a click.
    fn tail(&mut self, out: &mut [[f32; 2]]) {
        for (i, o) in out.iter_mut().enumerate() {
            let g = (1.0 - (i + 1) as f32 / 64.0).max(0.0);
            *o = [self.last[0] * g, self.last[1] * g];
        }
        self.last = [0.0; 2];
    }
}

/// Eight lanes at a time, which the compiler turns into SIMD.
fn dot(a: &[f32], b: &[f32]) -> f32 {
    let mut s = [0f32; 8];
    for (x, y) in a.chunks_exact(8).zip(b.chunks_exact(8)) {
        for i in 0..8 {
            s[i] += x[i] * y[i];
        }
    }
    s.iter().sum()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Play a sine through two simulated devices with mismatched clocks.
    /// Returns (dropouts, residual noise relative to the tone in dB, queue error in frames).
    fn drift(in_rate: u32, out_rate: u32, ppm: f64, secs: f64) -> (u32, f64, f64) {
        let (pi, po) = ((in_rate / 100) as usize, 256usize);
        let (mut tx, rx) = queue(32768);
        let d = Arc::new(Stats::default());
        let ratio = in_rate as f64 / out_rate as f64;
        let mut rd = Reader::new(rx, in_rate, out_rate, pi + (po as f64 * ratio) as usize + 64, false, d.clone());
        let real_in = in_rate as f64 * (1.0 + ppm * 1e-6);
        let (mut ti, mut to, mut n) = (0.0, 0.0, 0u64);
        let mut got = vec![];
        let mut buf = vec![[0f32; 2]; po];
        while to < secs {
            if ti <= to {
                for _ in 0..pi {
                    let s = (std::f64::consts::TAU * 1000.0 * n as f64 / in_rate as f64).sin() as f32 * 0.5;
                    tx.push([s, s]).unwrap();
                    n += 1;
                }
                ti += pi as f64 / real_in;
            } else {
                rd.pull(&mut buf);
                if to > secs - 1.0 {
                    got.extend(buf.iter().map(|f| f[0] as f64));
                }
                to += po as f64 / out_rate as f64;
            }
        }
        // Remove the best-fit sine; what is left is noise and distortion.
        let w0 = std::f64::consts::TAU * 1000.0 / out_rate as f64;
        let x = &got[..4096];
        let residual = |w: f64| {
            let (mut a, mut b, mut c, mut p, mut q) = (0.0, 0.0, 0.0, 0.0, 0.0);
            for (i, v) in x.iter().enumerate() {
                let (sn, cs) = (w * i as f64).sin_cos();
                a += sn * sn;
                b += sn * cs;
                c += cs * cs;
                p += v * sn;
                q += v * cs;
            }
            let det = a * c - b * b;
            let (u, v2) = ((p * c - q * b) / det, (q * a - p * b) / det);
            x.iter().enumerate().map(|(i, v)| (v - u * (w * i as f64).sin() - v2 * (w * i as f64).cos()).powi(2)).sum::<f64>()
        };
        let (mut lo, mut hi) = (w0 * 0.9985, w0 * 1.0015);
        for _ in 0..60 {
            let (m1, m2) = (lo + (hi - lo) * 0.382, lo + (hi - lo) * 0.618);
            if residual(m1) < residual(m2) {
                hi = m2
            } else {
                lo = m1
            }
        }
        let best = residual((lo + hi) / 2.0);
        let sig: f64 = x.iter().map(|v| v * v).sum();
        (d.dropouts.load(Relaxed), 10.0 * (best / sig).log10(), rd.fill - rd.target)
    }

    #[test]
    fn survives_clock_drift_without_dropouts() {
        for (i, o, ppm) in [(48000, 48000, 0.0), (48000, 48000, 300.0), (48000, 48000, -300.0), (44100, 48000, 120.0), (96000, 48000, -120.0), (48000, 44100, 50.0)] {
            let (d, noise, err) = drift(i, o, ppm, 90.0);
            println!("{i} -> {o} at {ppm:+} ppm: {d} dropouts, noise {noise:.0} dB, queue off by {err:.0} frames");
            assert_eq!(d, 0);
            assert!(noise < -70.0, "{noise}");
        }
    }

    #[test]
    fn learns_to_handle_a_lumpy_device() {
        let (mut tx, rx) = queue(32768);
        let d = Arc::new(Stats::default());
        let mut rd = Reader::new(rx, 48000, 48000, 480 + 256 + 192, true, d.clone());
        let mut buf = vec![[0f32; 2]; 480];
        let mut late = 0;
        for k in 0..6000 {
            // Delivers 30 ms at a time while claiming 10 ms.
            if k % 3 == 0 {
                for _ in 0..1440 {
                    tx.push([0.1; 2]).unwrap();
                }
            }
            rd.pull(&mut buf);
            if k == 3000 {
                late = d.dropouts.load(Relaxed);
            }
        }
        println!("lumpy: {late} dropouts while learning");
        assert!(late < 15);
        assert_eq!(late, d.dropouts.load(Relaxed));
    }
}
