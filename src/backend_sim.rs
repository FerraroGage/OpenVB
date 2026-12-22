//! Stand-in devices for building and testing away from Windows.
use crate::engine::*;
use std::sync::atomic::Ordering::Relaxed;
use std::time::{Duration, Instant};

pub fn audio_thread_setup() {}

pub fn set_default(_: &str) {}

fn pace(rate: f64, n: usize, stop: &Stop, mut f: impl FnMut()) {
    let t0 = Instant::now();
    let mut k = 0u64;
    while !stop.now() {
        while t0.elapsed().as_secs_f64() * rate >= (k * n as u64) as f64 {
            f();
            k += 1;
        }
        std::thread::sleep(Duration::from_millis(1));
    }
}

pub fn run_input(src: &Source, patch: &Patch, stop: &Stop) -> Result<(), String> {
    let (f, a) = match src {
        Source::App(e) if e == "Discord.exe" => return Err("Discord.exe isn't running".into()),
        Source::DefaultMic => (190.0, 0.12),
        Source::App(_) => (330.0, 0.35),
        _ => (90.0, 0.6),
    };
    let mut tx = patch.input(48000, 480, false);
    let mut n = 0u64;
    pace(48010.0, 480, stop, || {
        for _ in 0..480 {
            let t = n as f32 / 48000.0;
            let env = 0.55 + 0.45 * (t * 5.0).sin() * (t * 1.7).cos();
            let s = (t * f * std::f32::consts::TAU).sin() * a * env;
            let _ = tx.push([s, s * 0.85]);
            n += 1;
        }
    });
    Ok(())
}

pub fn run_output(_: &Output, patch: &Patch, stop: &Stop) -> Result<(), String> {
    let mut rd = patch.output(48000, 480);
    let mut b = [[0f32; 2]; 480];
    pace(47990.0, 480, stop, || {
        rd.pull(&mut b);
    });
    Ok(())
}

pub fn run_main(_: &Output, _: Latency, m: &mut Mixer, slot: &Slot<Output>, stop: &Stop) -> Result<(), String> {
    m.set_rate(48000);
    slot.set_status(Status::Live { rate: 48000, period_ms: 5.0 });
    let mut b = [[0f32; 2]; 240];
    pace(48000.0, 240, stop, || m.process(&mut b));
    Ok(())
}

pub fn watch(sh: &Shared, tick: &mut dyn FnMut()) {
    let d = |n: &str| Device { id: n.into(), name: n.into() };
    *sh.devices.lock().unwrap() = Devices {
        mics: vec![d("Microphone (USB Audio)"), d("Microphone (Steam Streaming Microphone)"), d("CABLE Output (VB-Audio Virtual Cable)")],
        outs: vec![
            d("Speakers (Realtek High Definition Audio)"),
            d("Headphones (USB Audio)"),
            d("Speakers (Steam Streaming Speakers)"),
            d("Speakers (Steam Streaming Microphone)"),
            d("CABLE Input (VB-Audio Virtual Cable)"),
        ],
        default_mic: d("Microphone (USB Audio)"),
        default_out: d("Speakers (Realtek High Definition Audio)"),
    };
    let app = |e: &str, volume, peak| App { exe: e.into(), volume, mute: false, peak };
    *sh.apps.lock().unwrap() = vec![app("Discord.exe", 0.8, 0.1), app("javaw.exe", 0.55, 0.4), app("Spotify.exe", 0.3, 0.2), app("chrome.exe", 1.0, 0.0)];
    while !sh.quit.load(Relaxed) {
        for c in sh.cmds.lock().unwrap().drain(..) {
            for a in sh.apps.lock().unwrap().iter_mut() {
                match &c {
                    Cmd::AppVolume(e, v) if *e == a.exe => a.volume = *v,
                    Cmd::AppMute(e, m) if *e == a.exe => a.mute = *m,
                    _ => {}
                }
            }
        }
        tick();
        std::thread::sleep(Duration::from_millis(100));
    }
}
