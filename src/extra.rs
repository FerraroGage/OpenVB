//! Sources and outputs that aren't sound devices: files, the network, and recordings.
use crate::engine::{Patch, Shared, Stop};
use rtrb::{Consumer, Producer};
use std::fs::File;
use std::io::{BufWriter, Seek, SeekFrom, Write};
use std::net::UdpSocket;
use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering::Relaxed;
use std::time::{Duration, Instant};
use symphonia::core::{
    audio::SampleBuffer,
    codecs::DecoderOptions,
    errors::Error,
    formats::{FormatOptions, SeekMode, SeekTo},
    io::MediaSourceStream,
    meta::MetadataOptions,
    probe::Hint,
    units::Time,
};

fn short(e: impl std::fmt::Display) -> String {
    e.to_string()
}

type Heard<'a> = &'a mut dyn FnMut(u32, usize, &[[f32; 2]], f32) -> Result<(), String>;

/// Read a whole sound file. `f` gets the rate, how many channels there were, the sound, and how far along it is.
pub fn decode(path: &Path, f: impl FnMut(u32, usize, &[[f32; 2]], f32) -> Result<(), String>) -> Result<(), String> {
    let mut f = f;
    let f: Heard = &mut f;
    let file = File::open(path).map_err(|_| "File not found".to_string())?;
    let mut hint = Hint::new();
    if let Some(e) = path.extension().and_then(|e| e.to_str()) {
        hint.with_extension(e);
    }
    let bad = |_| "Can't read this kind of file".to_string();
    let mut format = symphonia::default::get_probe()
        .format(&hint, MediaSourceStream::new(Box::new(file), Default::default()), &FormatOptions { enable_gapless: true, ..Default::default() }, &MetadataOptions::default())
        .map_err(bad)?
        .format;
    let track = format.tracks().iter().find(|t| t.codec_params.sample_rate.is_some()).ok_or("No sound in this file")?;
    let (id, rate, total) = (track.id, track.codec_params.sample_rate.unwrap_or(48000), track.codec_params.n_frames.unwrap_or(0));
    let mut decoder = symphonia::default::get_codecs().make(&track.codec_params, &DecoderOptions::default()).map_err(bad)?;
    let mut buf = vec![];
    let mut done = 0u64;
    while let Ok(packet) = format.next_packet() {
        if packet.track_id() != id {
            continue;
        }
        let audio = match decoder.decode(&packet) {
            Ok(a) => a,
            Err(Error::DecodeError(_)) => continue,
            Err(_) => break,
        };
        let spec = *audio.spec();
        let ch = spec.channels.count().max(1);
        let mut s = SampleBuffer::<f32>::new(audio.capacity() as u64, spec);
        s.copy_interleaved_ref(audio);
        buf.clear();
        buf.extend(s.samples().chunks_exact(ch).map(|f| [f[0], *f.get(1).unwrap_or(&f[0])]));
        done += buf.len() as u64;
        f(rate, ch, &buf, (done as f32 / total.max(done) as f32).min(1.0))?;
    }
    if done == 0 {
        return Err("No sound in this file".into());
    }
    Ok(())
}

/// Play an audio file, obeying the player buttons. Returns when it reaches the end.
pub fn play_file(path: &str, patch: &Patch, stop: &Stop) -> Result<(), String> {
    let file = File::open(path).map_err(|_| "File not found".to_string())?;
    let mut hint = Hint::new();
    if let Some(e) = Path::new(path).extension().and_then(|e| e.to_str()) {
        hint.with_extension(e);
    }
    let bad = |_| "Can't read this kind of file".to_string();
    let probed = symphonia::default::get_probe()
        .format(&hint, MediaSourceStream::new(Box::new(file), Default::default()), &FormatOptions::default(), &MetadataOptions::default())
        .map_err(bad)?;
    let mut format = probed.format;
    let track = format.tracks().iter().find(|t| t.codec_params.sample_rate.is_some()).ok_or("No sound in this file")?;
    let (id, rate) = (track.id, track.codec_params.sample_rate.unwrap_or(48000));
    let frames = track.codec_params.n_frames.unwrap_or(0);
    let mut decoder = symphonia::default::get_codecs().make(&track.codec_params, &DecoderOptions::default()).map_err(bad)?;
    let period = rate as usize / 100;
    let mut tx = patch.input(rate, period, true);
    let ahead = period * 6;
    let size = tx.buffer().capacity();
    let mut samples: Option<SampleBuffer<f32>> = None;
    let player = patch.player();
    player.length.set(frames as f32 / rate as f32);
    let (mut base, mut sent) = (0f32, 0u64);
    'packets: while !stop.now() {
        if let Some(to) = player.jump() {
            // Jumping past the end just means the end.
            let time = Time::from(to.min((player.length.get() - 0.1).max(0.0)) as f64);
            if format.seek(SeekMode::Accurate, SeekTo::Time { time, track_id: Some(id) }).is_ok() {
                (base, sent) = (to, 0);
            }
            decoder.reset();
        }
        let packet = match format.next_packet() {
            Ok(p) if p.track_id() == id => p,
            Ok(_) => continue,
            Err(_) if player.repeat.load(Relaxed) && sent > 0 => {
                player.jump_to(0.0);
                continue;
            }
            Err(_) => break,
        };
        let audio = match decoder.decode(&packet) {
            Ok(a) => a,
            Err(Error::DecodeError(_)) => continue,
            Err(_) => break,
        };
        let spec = *audio.spec();
        let need = audio.capacity() * spec.channels.count();
        if samples.as_ref().is_none_or(|s| s.capacity() < need) {
            samples = Some(SampleBuffer::new(audio.capacity() as u64, spec));
        }
        let s = samples.as_mut().unwrap();
        s.copy_interleaved_ref(audio);
        for f in s.samples().chunks_exact(spec.channels.count()) {
            // Stay a little ahead of the mixer, no more.
            while size - tx.slots() > ahead || player.pause.load(Relaxed) {
                if stop.now() {
                    return Ok(());
                }
                if player.asked() {
                    continue 'packets;
                }
                std::thread::sleep(Duration::from_millis(2));
            }
            let _ = tx.push([f[0], *f.get(1).unwrap_or(&f[0])]);
            sent += 1;
        }
        player.at.set(base + sent as f32 / rate as f32);
    }
    // Let the end play out before the queue is dropped.
    let end = Instant::now() + Duration::from_millis(200);
    while !stop.now() && Instant::now() < end {
        std::thread::sleep(Duration::from_millis(10));
    }
    Ok(())
}

pub const PORT: u16 = 6980;
const RATES: [u32; 21] =
    [6000, 12000, 24000, 48000, 96000, 192000, 384000, 8000, 16000, 32000, 64000, 128000, 256000, 512000, 11025, 22050, 44100, 88200, 176400, 352800, 705600];
const HEAD: usize = 28;

fn net_head(rate: u32, frames: usize, name: &str, count: u32) -> Option<[u8; HEAD]> {
    let mut h = [0u8; HEAD];
    h[..4].copy_from_slice(b"VBAN");
    h[4] = RATES.iter().position(|r| *r == rate)? as u8;
    h[5] = (frames - 1) as u8;
    h[6] = 1; // two channels
    h[7] = 1; // 16-bit
    for (d, s) in h[8..23].iter_mut().zip(name.bytes()) {
        *d = s;
    }
    h[24..].copy_from_slice(&count.to_le_bytes());
    Some(h)
}

struct NetPacket<'a> {
    rate: u32,
    channels: usize,
    width: usize,
    format: u8,
    data: &'a [u8],
}

/// Check everything: these bytes come from the network.
fn net_parse<'a>(p: &'a [u8], name: &str) -> Option<NetPacket<'a>> {
    if p.len() < HEAD || &p[..4] != b"VBAN" || p[4] >> 5 != 0 || p[7] >> 4 != 0 {
        return None;
    }
    let who = p[8..24].split(|b| *b == 0).next()?;
    if !name.is_empty() && who != name.as_bytes() {
        return None;
    }
    let (channels, format) = (p[6] as usize + 1, p[7] & 7);
    let width = [1, 2, 3, 4, 4][..].get(format as usize).copied()?;
    let len = (p[5] as usize + 1) * channels * width;
    Some(NetPacket { rate: *RATES.get((p[4] & 31) as usize)?, channels, width, format, data: p[HEAD..].get(..len)? })
}

fn net_sample(format: u8, b: &[u8]) -> f32 {
    let v = match format {
        0 => (b[0] as f32 - 128.0) / 128.0,
        1 => i16::from_le_bytes([b[0], b[1]]) as f32 / 32768.0,
        2 => i32::from_le_bytes([0, b[0], b[1], b[2]]) as f32 / 2147483648.0,
        3 => i32::from_le_bytes([b[0], b[1], b[2], b[3]]) as f32 / 2147483648.0,
        _ => f32::from_le_bytes([b[0], b[1], b[2], b[3]]),
    };
    if v.is_finite() {
        v.clamp(-4.0, 4.0)
    } else {
        0.0
    }
}

/// Receive a VBAN stream from another PC or phone.
pub fn receive(name: &str, port: u16, patch: &Patch, stop: &Stop) -> Result<(), String> {
    let sock = UdpSocket::bind(("0.0.0.0", port)).map_err(|_| format!("Port {port} is already in use"))?;
    sock.set_read_timeout(Some(Duration::from_millis(100))).map_err(short)?;
    let mut buf = [0u8; 2048];
    let mut tx: Option<(u32, Producer<[f32; 2]>)> = None;
    let mut heard = Instant::now();
    while !stop.now() {
        let Ok((n, _)) = sock.recv_from(&mut buf) else {
            if heard.elapsed() > Duration::from_secs(2) {
                patch.waiting("Waiting for sound from the network");
                tx = None;
                heard = Instant::now();
            }
            continue;
        };
        let Some(p) = net_parse(&buf[..n], name) else { continue };
        heard = Instant::now();
        if tx.as_ref().is_none_or(|t| t.0 != p.rate) {
            // Wi-Fi delivers in clumps, so ask for a roomier queue.
            tx = Some((p.rate, patch.input(p.rate, p.rate as usize / 40, true)));
        }
        let q = &mut tx.as_mut().unwrap().1;
        for f in p.data.chunks_exact(p.channels * p.width) {
            let l = net_sample(p.format, f);
            let r = if p.channels > 1 { net_sample(p.format, &f[p.width..]) } else { l };
            let _ = q.push([l, r]);
        }
    }
    Ok(())
}

/// Send an output to another PC or phone as a VBAN stream.
pub fn send(host: &str, port: u16, name: &str, patch: &Patch, stop: &Stop) -> Result<(), String> {
    const N: usize = 256;
    let sock = UdpSocket::bind(("0.0.0.0", 0)).map_err(short)?;
    sock.connect((host, port)).map_err(|_| format!("Can't reach {host}"))?;
    let rate = 48000;
    let mut rd = patch.output(rate, N);
    let mut buf = [[0f32; 2]; N];
    let (start, mut count) = (Instant::now(), 0u32);
    let mut sent = 0u64;
    while !stop.now() {
        let due = (start.elapsed().as_secs_f64() * rate as f64) as u64;
        if due > sent + rate as u64 / 5 {
            sent = due;
        }
        while sent < due {
            rd.pull(&mut buf);
            let mut p = net_head(rate, N, name, count).unwrap().to_vec();
            for v in buf.iter().flatten() {
                p.extend(((v.clamp(-1.0, 1.0) * 32767.0) as i16).to_le_bytes());
            }
            // Nobody listening is not an error worth stopping for.
            let _ = sock.send(&p);
            count = count.wrapping_add(1);
            sent += N as u64;
        }
        std::thread::sleep(Duration::from_millis(1));
    }
    Ok(())
}

pub fn recordings() -> PathBuf {
    let home = std::env::var_os("USERPROFILE").or_else(|| std::env::var_os("HOME")).unwrap_or_default();
    std::env::var_os("OPENVB_DIR").map(PathBuf::from).unwrap_or_else(|| PathBuf::from(home).join("Music").join("OpenVB"))
}

/// Create the next free "Main 1.wav", "Main 2.wav" and so on.
fn next_file(name: &str) -> Result<(PathBuf, File), String> {
    let dir = recordings();
    std::fs::create_dir_all(&dir).map_err(short)?;
    let clean: String = name.chars().filter(|c| c.is_alphanumeric() || *c == ' ' || *c == '-').collect();
    let clean = if clean.trim().is_empty() { "Output" } else { clean.trim() };
    for n in 1..10000 {
        let p = dir.join(format!("{clean} {n}.wav"));
        if let Ok(f) = File::options().write(true).create_new(true).open(&p) {
            return Ok((p, f));
        }
    }
    Err("Can't create a file in the recordings folder".into())
}

pub fn wav_head(rate: u32, bytes: u32) -> [u8; 44] {
    let mut h = [0u8; 44];
    h[..4].copy_from_slice(b"RIFF");
    h[4..8].copy_from_slice(&(bytes + 36).to_le_bytes());
    h[8..16].copy_from_slice(b"WAVEfmt ");
    h[16] = 16;
    h[20] = 1;
    h[22] = 2;
    h[24..28].copy_from_slice(&rate.to_le_bytes());
    h[28..32].copy_from_slice(&(rate * 6).to_le_bytes());
    h[32] = 6;
    h[34] = 24;
    h[36..40].copy_from_slice(b"data");
    h[40..].copy_from_slice(&bytes.to_le_bytes());
    h
}

/// Write one output to a 24-bit WAV until recording is switched off.
pub fn record(sh: &Shared, o: usize, name: &str, rate: u32, mut rx: Consumer<[f32; 2]>) -> Result<PathBuf, String> {
    let (path, file) = next_file(name)?;
    let mut w = BufWriter::with_capacity(1 << 16, file);
    w.write_all(&wav_head(rate, 0)).map_err(short)?;
    let mut bytes = 0u32;
    let mut saved = Instant::now();
    loop {
        let last = !sh.recording[o].load(Relaxed) || rx.is_abandoned();
        while let Ok(f) = rx.pop() {
            for v in f {
                let s = (v.clamp(-1.0, 1.0) * 8388607.0) as i32;
                w.write_all(&s.to_le_bytes()[..3]).map_err(short)?;
            }
            bytes += 6;
        }
        // Keep the header current, so a crash still leaves a playable file.
        if last || saved.elapsed() > Duration::from_secs(2) {
            saved = Instant::now();
            w.seek(SeekFrom::Start(0)).map_err(short)?;
            w.write_all(&wav_head(rate, bytes)).map_err(short)?;
            w.seek(SeekFrom::End(0)).map_err(short)?;
            w.flush().map_err(short)?;
        }
        if last || bytes > u32::MAX - 100_000_000 {
            return Ok(path);
        }
        std::thread::sleep(Duration::from_millis(20));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn network_packets_round_trip_and_reject_junk() {
        let mut p = net_head(48000, 256, "Stream1", 7).unwrap().to_vec();
        assert!(net_parse(&p, "Stream1").is_none(), "no samples yet");
        for _ in 0..512 {
            p.extend(16384i16.to_le_bytes());
        }
        let q = net_parse(&p, "Stream1").unwrap();
        assert_eq!((q.rate, q.channels, q.width, q.data.len()), (48000, 2, 2, 1024));
        assert_eq!(net_sample(q.format, q.data), 0.5);
        assert!(net_parse(&p, "Other").is_none());
        assert!(net_parse(&p[..20], "").is_none());
        for i in 0..2000u32 {
            let junk: Vec<u8> = (0..60).map(|k| (i.wrapping_mul(2654435761).rotate_left(k) & 255) as u8).collect();
            let mut j = p[..28].to_vec();
            j[4..8].copy_from_slice(&junk[..4]);
            j.extend(&junk);
            let _ = net_parse(&j, "");
        }
    }

    #[test]
    fn player_plays_pauses_jumps_and_stops() {
        use crate::engine::*;
        use std::sync::Arc;
        let path = std::env::temp_dir().join("openvb_player_test.wav");
        let mut bytes = wav_head(48000, 48000 * 6 * 3).to_vec();
        for i in 0..48000 * 3 {
            // The level says which second is playing.
            let s = ((0.1 + (i / 48000) as f32 * 0.2) * 8388607.0) as i32;
            for _ in 0..2 {
                bytes.extend(&s.to_le_bytes()[..3]);
            }
        }
        std::fs::write(&path, bytes).unwrap();
        let sh = Arc::new(Shared::default());
        sh.strips[0].wires.store(straight(1), Relaxed);
        sh.players[0].pause.store(true, Relaxed);
        sh.in_slots[0].set(Source::File(path.display().to_string()));
        let mut e = Engine::start(sh.clone());
        let nap = |ms| std::thread::sleep(Duration::from_millis(ms));
        let p = &sh.players[0];
        nap(400);
        assert!(p.at.get() < 0.01 && (p.length.get() - 3.0).abs() < 0.01, "starts paused");
        p.pause.store(false, Relaxed);
        nap(500);
        assert!(p.at.get() > 0.2);
        p.jump_to(2.2);
        nap(300);
        sh.strips[0].meter[0].take();
        nap(150);
        let level = sh.strips[0].meter[0].take();
        assert!((level - 0.5).abs() < 0.02, "{level}");
        nap(1500);
        assert!(p.pause.load(Relaxed), "stops at the end");
        p.jump_to(0.0);
        p.pause.store(false, Relaxed);
        nap(400);
        assert!(p.at.get() > 0.1 && p.at.get() < 1.0, "plays again");
        e.stop();
        let _ = std::fs::remove_file(path);
    }
}
