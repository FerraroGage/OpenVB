//! What an editing project holds, and every edit you can make to it. Edits only move pointers
//! into the recordings, so the sound files themselves never change.
use crate::engine::{BANDS, OUTS, STRIPS};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// Projects always work at this rate. Everything is converted on the way in and out.
pub const RATE: i64 = 48_000;

pub fn frames(secs: f32) -> i64 {
    (secs as f64 * RATE as f64).round() as i64
}
pub fn secs(frames: i64) -> f32 {
    (frames as f64 / RATE as f64) as f32
}

/// A piece of a recording, placed on a track. Times are in frames.
#[derive(Serialize, Deserialize, Clone, PartialEq, Debug)]
pub struct Clip {
    pub id: u32,
    pub sound: u32,
    pub name: String,
    /// Where it sits in the project.
    pub at: i64,
    /// Where it starts in the recording.
    pub from: i64,
    pub len: i64,
    pub gain: f32,
    pub fade_in: i64,
    pub fade_out: i64,
}

impl Clip {
    pub fn end(&self) -> i64 {
        self.at + self.len
    }
    /// Is `next` simply the rest of this one, as after a split?
    pub fn runs_into(&self, next: &Clip) -> bool {
        self.sound == next.sound && self.end() == next.at && self.from + self.len == next.from && self.gain == next.gain && self.fade_out == 0 && next.fade_in == 0
    }
    /// The part of it inside a range, if any.
    fn within(&self, from: i64, to: i64) -> Option<Clip> {
        let (a, b) = (self.at.max(from), self.end().min(to));
        if a >= b {
            return None;
        }
        let mut c = self.clone();
        c.from += a - self.at;
        (c.at, c.len) = (a, b - a);
        if a > self.at {
            c.fade_in = (self.fade_in - (a - self.at)).max(0);
        }
        if b < self.end() {
            c.fade_out = (self.fade_out - (self.end() - b)).max(0);
        }
        Some(c)
    }
}

/// What a track records.
#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Debug, Default)]
pub enum Tap {
    #[default]
    None,
    Source(usize),
    Output(usize),
}

impl Tap {
    /// Its number among the mixer's recording points.
    pub fn index(self) -> Option<usize> {
        match self {
            Tap::None => None,
            Tap::Output(o) => (o < OUTS).then_some(o),
            Tap::Source(i) => (i < STRIPS).then_some(OUTS + i),
        }
    }
}

#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Debug, Default)]
#[serde(default)]
pub struct Fx {
    pub noise: f32,
    pub even: f32,
    pub level: f32,
    pub deess: f32,
    pub warm: f32,
    pub reverb: f32,
    pub low: f32,
    pub mid: f32,
    pub high: f32,
    pub pan: f32,
    pub eq: [f32; BANDS],
}

#[derive(Serialize, Deserialize, Clone, PartialEq, Debug, Default)]
#[serde(default)]
pub struct Track {
    pub id: u32,
    pub name: String,
    /// Music gets quieter while someone talks, and pauses are never cut from it.
    pub music: bool,
    pub gain: f32,
    pub mute: bool,
    pub solo: bool,
    pub arm: bool,
    pub input: Tap,
    pub fx: Fx,
    /// In order, never overlapping.
    pub clips: Vec<Clip>,
}

impl Track {
    /// Clear a stretch, trimming whatever sticks into it.
    pub fn carve(&mut self, from: i64, to: i64, next: &mut u32) {
        if from >= to {
            return;
        }
        let mut out = vec![];
        for c in self.clips.drain(..) {
            let (left, right) = (c.within(i64::MIN, from), c.within(to, i64::MAX));
            let both = left.is_some() && right.is_some();
            out.extend(left);
            if let Some(mut r) = right {
                if both {
                    r.id = new_id(next);
                }
                out.push(r);
            }
        }
        self.clips = out;
    }
    /// Put a clip down on top of whatever is there.
    pub fn place(&mut self, c: Clip, next: &mut u32) {
        self.carve(c.at, c.end(), next);
        let k = self.clips.partition_point(|o| o.at < c.at);
        self.clips.insert(k, c);
    }
}

pub fn new_id(next: &mut u32) -> u32 {
    *next += 1;
    *next
}

#[derive(Serialize, Deserialize, Clone, PartialEq, Debug)]
pub struct Marker {
    pub at: i64,
    pub name: String,
}

#[derive(Serialize, Deserialize, Clone, PartialEq, Debug, Default)]
#[serde(default)]
pub struct Doc {
    pub tracks: Vec<Track>,
    pub markers: Vec<Marker>,
    /// How far music drops under voices, 0 to 1.
    pub duck: f32,
    pub next: u32,
}

/// Clips lifted out of a project, with their track counted from the topmost one.
pub type Lifted = Vec<(usize, Clip)>;

impl Doc {
    pub fn end(&self) -> i64 {
        self.tracks.iter().flat_map(|t| t.clips.last()).map(|c| c.end()).max().unwrap_or(0)
    }
    pub fn id(&mut self) -> u32 {
        new_id(&mut self.next)
    }
    pub fn find(&self, id: u32) -> Option<(usize, &Clip)> {
        self.tracks.iter().enumerate().find_map(|(t, k)| k.clips.iter().find(|c| c.id == id).map(|c| (t, c)))
    }
    pub fn clip_mut(&mut self, id: u32) -> Option<&mut Clip> {
        self.tracks.iter_mut().flat_map(|t| &mut t.clips).find(|c| c.id == id)
    }
    pub fn add_track(&mut self, name: &str, music: bool) -> usize {
        let id = self.id();
        self.tracks.push(Track { id, name: name.into(), music, ..Default::default() });
        self.tracks.len() - 1
    }

    pub fn split(&mut self, t: usize, at: i64) {
        let Some(track) = self.tracks.get_mut(t) else { return };
        let Some(k) = track.clips.iter().position(|c| c.at < at && at < c.end()) else { return };
        let c = track.clips[k].clone();
        let (Some(a), Some(mut b)) = (c.within(i64::MIN, at), c.within(at, i64::MAX)) else { return };
        b.id = new_id(&mut self.next);
        track.clips.splice(k..=k, [a, b]);
    }

    /// Remove a stretch and leave a gap.
    pub fn clear(&mut self, tracks: impl Iterator<Item = usize>, from: i64, to: i64) {
        for t in tracks {
            if let Some(k) = self.tracks.get_mut(t) {
                k.carve(from, to, &mut self.next);
            }
        }
    }

    /// Remove a stretch and pull everything after it back.
    pub fn cut_out(&mut self, tracks: &[usize], from: i64, to: i64) {
        self.clear(tracks.iter().copied(), from, to);
        for &t in tracks {
            for c in self.tracks[t].clips.iter_mut().filter(|c| c.at >= to) {
                c.at -= to - from;
            }
        }
        for m in &mut self.markers {
            m.at = if m.at >= to { m.at - (to - from) } else { m.at.min(from) };
        }
    }

    pub fn remove(&mut self, ids: &[u32]) {
        self.tracks.iter_mut().for_each(|t| t.clips.retain(|c| !ids.contains(&c.id)));
    }

    /// Copy whole clips, or just the part inside a range.
    pub fn lift(&self, ids: &[u32], range: Option<(i64, i64, usize, usize)>) -> Lifted {
        let mut out: Lifted = vec![];
        for (t, k) in self.tracks.iter().enumerate() {
            for c in &k.clips {
                match range {
                    Some((a, b, lo, hi)) if (lo..=hi).contains(&t) => out.extend(c.within(a, b).map(|c| (t, c))),
                    None if ids.contains(&c.id) => out.push((t, c.clone())),
                    _ => {}
                }
            }
        }
        let first = range.map(|r| r.0).or(out.iter().map(|c| c.1.at).min()).unwrap_or(0);
        let top = out.iter().map(|c| c.0).min().unwrap_or(0);
        for (t, c) in &mut out {
            *t -= top;
            c.at -= first;
        }
        out
    }

    /// Put copied clips down. Returns their new ids.
    pub fn paste(&mut self, what: &Lifted, track: usize, at: i64) -> Vec<u32> {
        let mut ids = vec![];
        for (t, c) in what {
            let Some(k) = self.tracks.get_mut(track + t) else { continue };
            let mut c = c.clone();
            c.id = new_id(&mut self.next);
            c.at += at;
            ids.push(c.id);
            k.place(c, &mut self.next);
        }
        ids
    }

    /// Move clips by some time and some tracks, landing on top of what's there.
    pub fn shift(&mut self, ids: &[u32], by: i64, down: isize) {
        let mut moving = vec![];
        for (t, k) in self.tracks.iter_mut().enumerate() {
            let (go, stay) = k.clips.drain(..).partition(|c| ids.contains(&c.id));
            k.clips = stay;
            moving.extend(Vec::into_iter(go).map(|c: Clip| (t, c)));
        }
        let first = moving.iter().map(|c| c.1.at).min().unwrap_or(0);
        let (lo, hi) = (moving.iter().map(|c| c.0).min().unwrap_or(0) as isize, moving.iter().map(|c| c.0).max().unwrap_or(0) as isize);
        let (by, down) = (by.max(-first), down.clamp(-lo, self.tracks.len() as isize - 1 - hi));
        for (t, mut c) in moving {
            c.at += by;
            self.tracks[(t as isize + down) as usize].place(c, &mut self.next);
        }
    }

    /// Tracks where talking happens.
    pub fn voices(&self) -> Vec<usize> {
        (0..self.tracks.len()).filter(|&t| !self.tracks[t].music).collect()
    }
}

/// The project as saved on disk.
#[derive(Serialize, Deserialize, Clone, Default)]
#[serde(default)]
pub struct Saved {
    pub name: String,
    pub files: BTreeMap<u32, String>,
    pub doc: Doc,
}

/// What a ready-made track wants to record, matched to the mixer's sources when a project starts.
#[derive(Clone, Copy, PartialEq)]
pub enum Want {
    Mic,
    Chat,
    Game,
    Nothing,
}

pub struct Template {
    pub name: &'static str,
    pub about: &'static str,
    pub duck: f32,
    /// Name, music or not, what it records.
    pub tracks: &'static [(&'static str, bool, Want)],
    pub marks: &'static [&'static str],
}

pub const TEMPLATES: [Template; 6] = [
    Template { name: "Quick recording", about: "One track for your mic. Press record and talk.", duck: 0.0, tracks: &[("Voice", false, Want::Mic)], marks: &[] },
    Template {
        name: "Podcast, just you",
        about: "Your voice, with music that gets quieter while you talk.",
        duck: 0.7,
        tracks: &[("Voice", false, Want::Mic), ("Music", true, Want::Nothing), ("Effects", true, Want::Nothing)],
        marks: &["Intro"],
    },
    Template {
        name: "Podcast with a guest",
        about: "You and a Discord guest on separate tracks, plus music.",
        duck: 0.7,
        tracks: &[("You", false, Want::Mic), ("Guest", false, Want::Chat), ("Music", true, Want::Nothing)],
        marks: &["Intro"],
    },
    Template { name: "Voice-over", about: "Your voice, with the video's own sound under it.", duck: 0.6, tracks: &[("Voice", false, Want::Mic), ("Video sound", true, Want::Nothing)], marks: &[] },
    Template {
        name: "Gameplay",
        about: "Your mic, the game and voice chat, all recorded at once.",
        duck: 0.35,
        tracks: &[("Mic", false, Want::Mic), ("Chat", false, Want::Chat), ("Game", true, Want::Game)],
        marks: &[],
    },
    Template {
        name: "Singing",
        about: "Sing over a backing track. Add as many takes as you like.",
        duck: 0.0,
        tracks: &[("Lead", false, Want::Mic), ("Harmony", false, Want::Nothing), ("Backing track", true, Want::Nothing)],
        marks: &[],
    },
];

impl Template {
    pub fn doc(&self, find: impl Fn(Want) -> Tap) -> Doc {
        let mut d = Doc { duck: self.duck, ..Default::default() };
        for (name, music, want) in self.tracks {
            let t = d.add_track(name, *music);
            d.tracks[t].input = find(*want);
            d.tracks[t].arm = d.tracks[t].input != Tap::None;
        }
        if self.name == "Singing" {
            d.tracks[0].fx = Fx { even: 0.35, deess: 0.3, reverb: 0.18, ..Default::default() };
            d.tracks[1].fx = Fx { even: 0.4, reverb: 0.25, ..Default::default() };
        }
        d.markers = self.marks.iter().map(|m| Marker { at: 0, name: m.to_string() }).collect();
        d
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn clip(d: &mut Doc, t: usize, at: i64, len: i64) -> u32 {
        let id = d.id();
        d.tracks[t].place(Clip { id, sound: 1, name: "a".into(), at, from: 1000, len, gain: 0.0, fade_in: 0, fade_out: 0 }, &mut d.next);
        id
    }
    fn spans(d: &Doc, t: usize) -> Vec<(i64, i64, i64)> {
        d.tracks[t].clips.iter().map(|c| (c.at, c.end(), c.from)).collect()
    }

    #[test]
    fn edits_keep_the_right_sound() {
        let mut d = Doc::default();
        d.add_track("a", false);
        d.add_track("b", true);
        let a = clip(&mut d, 0, 0, 100);
        clip(&mut d, 1, 0, 300);
        d.split(0, 40);
        assert_eq!(spans(&d, 0), [(0, 40, 1000), (40, 100, 1040)]);
        assert!(d.tracks[0].clips[0].runs_into(&d.tracks[0].clips[1]));
        d.split(0, 40);
        assert_eq!(d.tracks[0].clips.len(), 2, "splitting on an edge does nothing");
        d.markers = [10, 30, 90].map(|at| Marker { at, name: String::new() }).to_vec();
        d.cut_out(&[0], 20, 60);
        assert_eq!(spans(&d, 0), [(0, 20, 1000), (20, 60, 1060)]);
        assert_eq!(spans(&d, 1), [(0, 300, 1000)], "music stays");
        assert_eq!(d.markers.iter().map(|m| m.at).collect::<Vec<_>>(), [10, 20, 50]);
        d.clear(0..=1, 10, 30);
        assert_eq!(spans(&d, 0), [(0, 10, 1000), (30, 60, 1070)]);
        assert_eq!(spans(&d, 1), [(0, 10, 1000), (30, 300, 1030)]);
        // Moving lands on top and never goes before the start or off the last track.
        d.shift(&[a], -500, 5);
        assert_eq!(spans(&d, 1), [(0, 10, 1000), (30, 300, 1030)]);
        assert_eq!(d.tracks[1].clips[0].id, a);
        let ids: Vec<u32> = d.tracks.iter().flat_map(|t| &t.clips).map(|c| c.id).collect();
        assert_eq!(ids.iter().collect::<std::collections::BTreeSet<_>>().len(), ids.len());
    }

    #[test]
    fn copy_and_paste() {
        let mut d = Doc::default();
        d.add_track("a", false);
        d.add_track("b", false);
        clip(&mut d, 0, 100, 100);
        clip(&mut d, 1, 150, 100);
        let l = d.lift(&[], Some((120, 180, 0, 1)));
        assert_eq!(l.iter().map(|c| (c.0, c.1.at, c.1.len)).collect::<Vec<_>>(), [(0, 0, 60), (1, 30, 30)]);
        d.paste(&l, 0, 1000);
        assert_eq!(spans(&d, 0)[1], (1000, 1060, 1020));
        assert_eq!(spans(&d, 1)[1], (1030, 1060, 1000));
        d.paste(&l, 1, 0);
        assert_eq!(d.tracks[1].clips.len(), 3, "parts below the last track are left out");
    }

    /// Thousands of random edits must never overlap clips, repeat an id or go negative.
    #[test]
    fn random_edits_stay_tidy() {
        let mut d = Doc::default();
        for k in 0..3 {
            d.add_track(&k.to_string(), k == 2);
        }
        let mut seed = 7u64;
        let mut r = |n: i64| {
            seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
            ((seed >> 33) as i64) % n
        };
        for _ in 0..4000 {
            let (t, a, b) = (r(3) as usize, r(5000), 1 + r(400));
            let ids: Vec<u32> = d.tracks.iter().flat_map(|t| &t.clips).map(|c| c.id).filter(|i| i % 3 == 0).take(4).collect();
            match r(7) {
                0 | 1 => drop(clip(&mut d, t, a, b)),
                2 => d.split(t, a),
                3 => d.cut_out(&[0, t.max(1)], a, a + b),
                4 => d.clear(0..=t, a, a + b),
                5 => d.shift(&ids, r(800) - 400, r(5) as isize - 2),
                _ => {
                    let l = d.lift(&ids, None);
                    d.paste(&l, t, a);
                }
            }
            for t in &d.tracks {
                assert!(t.clips.iter().all(|c| c.at >= 0 && c.len > 0));
                assert!(t.clips.windows(2).all(|w| w[0].end() <= w[1].at));
            }
            let mut ids: Vec<u32> = d.tracks.iter().flat_map(|t| &t.clips).map(|c| c.id).collect();
            let n = ids.len();
            ids.sort();
            ids.dedup();
            assert_eq!(n, ids.len());
            if n > 60 {
                d.tracks.iter_mut().for_each(|t| t.clips.truncate(5));
            }
        }
    }
}
