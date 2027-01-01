//! Windows audio (WASAPI) streams, plus the watcher that tracks devices and programs.
use crate::engine::*;
use crate::media::Art;
use std::collections::HashMap;
use std::sync::atomic::Ordering::Relaxed;
use std::sync::Arc;
use std::time::{Duration, Instant};
use wasapi::{AudioClient, DeviceEnumerator, Direction, Handle, SampleType, StreamMode, TimingMode, WaveFormat};
use windows::core::{w, IUnknown, Interface, GUID, HRESULT, PCWSTR, PWSTR};
use windows::Win32::Foundation::CloseHandle;
use windows::Win32::Graphics::Gdi::{CreateCompatibleDC, DeleteDC, DeleteObject, GetDIBits, GetObjectW, BITMAP, BITMAPINFO, BITMAPINFOHEADER, BI_RGB, DIB_RGB_COLORS};
use windows::Win32::Media::Audio::Endpoints::IAudioMeterInformation;
use windows::Win32::Media::Audio::{AudioSessionStateExpired, IAudioSessionControl2, IAudioSessionManager2, ISimpleAudioVolume};
use windows::Win32::System::Com::{CoCreateInstance, CLSCTX_ALL};
use windows::Win32::System::Diagnostics::ToolHelp::{CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W, TH32CS_SNAPPROCESS};
use windows::Win32::System::Threading::{AvSetMmThreadCharacteristicsW, OpenProcess, QueryFullProcessImageNameW, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION};
use windows::Win32::UI::Input::KeyboardAndMouse::GetAsyncKeyState;
use windows::Win32::UI::Shell::SHDefExtractIconW;
use windows::Win32::UI::WindowsAndMessaging::{DestroyIcon, GetIconInfo, HICON, ICONINFO};

type Res<T> = Result<T, String>;

fn say(e: impl std::fmt::Display) -> String {
    let s = e.to_string();
    // Turn the two errors people actually hit into plain words.
    if s.contains("0x8889000A") {
        "Another program has exclusive use of this device".into()
    } else if s.contains("0x80070005") {
        "Windows is blocking access. Check microphone privacy settings".into()
    } else {
        s
    }
}

pub fn audio_thread_setup() {
    let _ = wasapi::initialize_mta();
    let mut i = 0;
    unsafe {
        let _ = AvSetMmThreadCharacteristicsW(w!("Pro Audio"), &mut i);
        // Treat vanishingly small numbers as zero; they are inaudible and very slow.
        #[cfg(target_arch = "x86_64")]
        std::arch::asm!("sub rsp, 8", "stmxcsr [rsp]", "or dword ptr [rsp], 0x8040", "ldmxcsr [rsp]", "add rsp, 8");
    }
}

struct Stream {
    client: AudioClient,
    event: Handle,
    rate: u32,
    channels: usize,
    period: usize,
}

/// Open a device in shared mode, using the shortest period the driver allows if asked.
fn open(dev: &wasapi::Device, loopback: bool, lat: Latency) -> Res<Stream> {
    let dir = if loopback { Direction::Capture } else { dev.get_direction() };
    let mut client = dev.get_iaudioclient().map_err(say)?;
    let mix = client.get_mixformat().map_err(say)?;
    let rate = mix.get_samplespersec();

    let float = matches!(mix.get_subformat(), Ok(SampleType::Float)) && mix.get_bitspersample() == 32;
    if !loopback && float && lat != Latency::Safe {
        if let Ok(p) = client.get_shared_mode_engine_period(&mix) {
            let floor = if lat == Latency::Lowest { p.min } else { p.min.max(rate / 200) };
            let step = p.fundamental.max(1);
            let period = floor.div_ceil(step) * step;
            if period > 0 && period < p.default && client.initialize_shared_audio_stream(&mix, TimingMode::Events, period).is_ok() {
                let event = client.set_get_eventhandle().map_err(say)?;
                return Ok(Stream { client, event, rate, channels: mix.get_nchannels() as usize, period: period as usize });
            }
            // A failed attempt can spoil the client, so take a fresh one.
            client = dev.get_iaudioclient().map_err(say)?;
        }
    }
    let fmt = WaveFormat::new(32, 32, SampleType::Float, rate as usize, 2, None);
    let (default, _) = client.get_device_period().map_err(say)?;
    let mode = StreamMode::EventsShared { autoconvert: true, buffer_duration_hns: if loopback { 400_000 } else { 0 } };
    client.initialize_client(&fmt, dir, mode, None).map_err(say)?;
    let event = client.set_get_eventhandle().map_err(say)?;
    Ok(Stream { client, event, rate, channels: 2, period: (default as u64 * rate as u64 / 10_000_000) as usize })
}

fn find(id: &str, name: &str, dir: Direction) -> Res<wasapi::Device> {
    let e = DeviceEnumerator::new().map_err(say)?;
    if let Ok(d) = e.get_device(id) {
        if matches!(d.get_state(), Ok(wasapi::DeviceState::Active)) {
            return Ok(d);
        }
    }
    // Windows hands out a new id when a USB device moves ports, so fall back to its name.
    e.get_device_collection(dir).and_then(|c| c.get_device_with_name(name)).map_err(|_| format!("{name} isn't connected"))
}

pub fn run_input(src: &Source, patch: &Patch, stop: &Stop) -> Res<()> {
    let lat = patch.latency();
    let (s, bursty) = match src {
        Source::None | Source::File(_) | Source::Net { .. } => return Ok(()),
        Source::DefaultMic => {
            let d = DeviceEnumerator::new().and_then(|e| e.get_default_device(Direction::Capture)).map_err(|_| "No microphone found".to_string())?;
            (open(&d, false, lat)?, false)
        }
        Source::Mic { id, name } => (open(&find(id, name, Direction::Capture)?, false, lat)?, false),
        Source::Playing { id, name } => (open(&find(id, name, Direction::Render)?, true, lat)?, true),
        Source::AllPc => (open_process(std::process::id(), false)?, true),
        Source::App(exe) => {
            let pid = root_pid(&processes(), exe).ok_or_else(|| format!("{exe} isn't running"))?;
            (open_process(pid, true)?, true)
        }
    };
    let cap = s.client.get_audiocaptureclient().map_err(say)?;
    let mut raw = vec![0u8; s.rate as usize * s.channels * 4 / 2];
    let mut tx = patch.input(s.rate, s.period, bursty);
    s.client.start_stream().map_err(say)?;
    let mut heard = Instant::now();
    while !stop.now() {
        let _ = s.event.wait_for_event(100);
        while let Some(n) = cap.get_next_packet_size().map_err(say)?.filter(|n| *n > 0) {
            let bytes = n as usize * s.channels * 4;
            if raw.len() < bytes {
                raw.resize(bytes, 0);
            }
            let (got, _) = cap.read_from_device(&mut raw).map_err(say)?;
            for f in raw[..got as usize * s.channels * 4].chunks_exact(s.channels * 4) {
                let l = f32::from_le_bytes([f[0], f[1], f[2], f[3]]);
                let r = if s.channels > 1 { f32::from_le_bytes([f[4], f[5], f[6], f[7]]) } else { l };
                let _ = tx.push([l, r]);
            }
            heard = Instant::now();
        }
        if !bursty && heard.elapsed() > Duration::from_secs(3) {
            return Err("Device stopped sending audio".into());
        }
    }
    let _ = s.client.stop_stream();
    Ok(())
}

/// Capture one program (`only`), or everything except this one. Needs Windows 10 2004 or newer.
fn open_process(pid: u32, only: bool) -> Res<Stream> {
    let need = |_| "Capturing programs needs Windows 10 version 2004 or newer".to_string();
    let mut client = AudioClient::new_application_loopback_client(pid, only).map_err(need)?;
    let rate = 48000;
    let fmt = WaveFormat::new(32, 32, SampleType::Float, rate, 2, None);
    let mode = StreamMode::EventsShared { autoconvert: true, buffer_duration_hns: 0 };
    client.initialize_client(&fmt, Direction::Capture, mode, None).map_err(say)?;
    let event = client.set_get_eventhandle().map_err(say)?;
    Ok(Stream { client, event, rate: rate as u32, channels: 2, period: 480 })
}

fn open_out(want: &Output, lat: Latency) -> Res<Stream> {
    let d = match want {
        Output::Device { id, name } => find(id, name, Direction::Render)?,
        _ => DeviceEnumerator::new().and_then(|e| e.get_default_device(Direction::Render)).map_err(|_| "No output device found".to_string())?,
    };
    open(&d, false, lat)
}

/// Shared playback loop. `fill` is asked for exactly as many frames as the device wants.
fn play(s: Stream, stop: &Stop, mut fill: impl FnMut(&mut [[f32; 2]])) -> Res<()> {
    let render = s.client.get_audiorenderclient().map_err(say)?;
    let size = s.client.get_buffer_size().map_err(say)? as usize;
    // Never queue more than two periods, however large a buffer Windows gave us.
    let depth = (s.period * 2).min(size);
    let mut mix = vec![[0f32; 2]; size];
    let mut raw = vec![0u8; size * s.channels * 4];
    let mut started = false;
    let mut late = 0;
    while !stop.now() {
        if started && s.event.wait_for_event(200).is_err() {
            late += 1;
            if late > 10 {
                return Err("Device stopped asking for audio".into());
            }
            // Fall through: asking for the queue length reports an unplugged device.
        } else {
            late = 0;
        }
        let queued = s.client.get_current_padding().map_err(say)? as usize;
        let n = depth.saturating_sub(queued);
        if n > 0 {
            fill(&mut mix[..n]);
            let bytes = &mut raw[..n * s.channels * 4];
            for (o, f) in bytes.chunks_exact_mut(s.channels * 4).zip(&mix[..n]) {
                if s.channels == 1 {
                    o.copy_from_slice(&((f[0] + f[1]) * 0.5).to_le_bytes());
                } else {
                    o[..4].copy_from_slice(&f[0].to_le_bytes());
                    o[4..8].copy_from_slice(&f[1].to_le_bytes());
                }
            }
            render.write_to_device(bytes, None).map_err(say)?;
        }
        if !started {
            s.client.start_stream().map_err(say)?;
            started = true;
        }
    }
    let _ = s.client.stop_stream();
    Ok(())
}

pub fn run_output(want: &Output, patch: &Patch, stop: &Stop) -> Res<()> {
    let s = open_out(want, patch.latency())?;
    let mut rd = patch.output(s.rate, s.period);
    play(s, stop, |b| {
        rd.pull(b);
    })
}

pub fn run_main(want: &Output, lat: Latency, m: &mut Mixer, slot: &Slot<Output>, stop: &Stop) -> Res<()> {
    let s = open_out(want, lat)?;
    m.set_rate(s.rate);
    slot.set_status(Status::Live { rate: s.rate, period_ms: s.period as f32 * 2000.0 / s.rate as f32 });
    play(s, stop, |b| m.process(b))
}

/// Change which device Windows uses by default. There is no official call for this; every
/// audio switcher uses the same one the Sound settings window does.
pub fn set_default(id: &str) {
    if id.is_empty() {
        return;
    }
    const CLASS: GUID = GUID::from_u128(0x870af99c_171d_4f9e_af0d_e63df40c2bc9);
    const POLICY: GUID = GUID::from_u128(0xf8679f50_850a_41cf_9c72_430f290290c8);
    // Three IUnknown calls and ten others come before SetDefaultEndpoint.
    const SLOT: usize = 13;
    type Set = unsafe extern "system" fn(*mut std::ffi::c_void, PCWSTR, i32) -> HRESULT;
    let wide: Vec<u16> = id.encode_utf16().chain([0]).collect();
    unsafe {
        let Ok(unk) = CoCreateInstance::<_, IUnknown>(&CLASS, None, CLSCTX_ALL) else { return };
        let mut raw = std::ptr::null_mut();
        if unk.query(&POLICY, &mut raw).is_err() || raw.is_null() {
            return;
        }
        let policy = IUnknown::from_raw(raw);
        let table = *(raw as *const *const *const std::ffi::c_void);
        let set: Set = std::mem::transmute(*table.add(SLOT));
        for role in 0..3 {
            let _ = set(raw, PCWSTR(wide.as_ptr()), role);
        }
        drop(policy);
    }
}

struct Proc {
    pid: u32,
    parent: u32,
    exe: String,
}

fn processes() -> Vec<Proc> {
    let mut v = vec![];
    unsafe {
        let Ok(h) = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) else { return v };
        let mut e = PROCESSENTRY32W { dwSize: size_of::<PROCESSENTRY32W>() as u32, ..Default::default() };
        let mut ok = Process32FirstW(h, &mut e).is_ok();
        while ok {
            let exe = PWSTR(e.szExeFile.as_mut_ptr()).to_string().unwrap_or_default();
            v.push(Proc { pid: e.th32ProcessID, parent: e.th32ParentProcessID, exe });
            ok = Process32NextW(h, &mut e).is_ok();
        }
        let _ = CloseHandle(h);
    }
    v
}

/// Browsers and chat apps play sound from a helper process, so start from the top one.
fn root_pid(ps: &[Proc], exe: &str) -> Option<u32> {
    let same = |p: &&Proc| p.exe.eq_ignore_ascii_case(exe);
    ps.iter().filter(same).find(|p| !ps.iter().filter(same).any(|q| q.pid == p.parent && q.pid != p.pid)).map(|p| p.pid)
}

struct Session {
    exe: String,
    vol: ISimpleAudioVolume,
    meter: IAudioMeterInformation,
}

fn sessions(ps: &[Proc]) -> Vec<Session> {
    let names: HashMap<u32, &str> = ps.iter().map(|p| (p.pid, p.exe.as_str())).collect();
    let mut v = vec![];
    let Ok(col) = DeviceEnumerator::new().and_then(|e| e.get_device_collection(Direction::Render)) else { return v };
    for i in 0..col.get_nbr_devices().unwrap_or(0) {
        let Ok(d) = col.get_device_at_index(i) else { continue };
        unsafe {
            let Ok(mgr) = d.as_immdevice().Activate::<IAudioSessionManager2>(CLSCTX_ALL, None) else { continue };
            let Ok(list) = mgr.GetSessionEnumerator() else { continue };
            for k in 0..list.GetCount().unwrap_or(0) {
                let Ok(c) = list.GetSession(k).and_then(|s| s.cast::<IAudioSessionControl2>()) else { continue };
                let pid = c.GetProcessId().unwrap_or(0);
                if pid == 0 || pid == std::process::id() || c.GetState().is_ok_and(|s| s == AudioSessionStateExpired) {
                    continue;
                }
                if let (Some(exe), Ok(vol), Ok(meter)) = (names.get(&pid), c.cast(), c.cast()) {
                    v.push(Session { exe: exe.to_string(), vol, meter });
                }
            }
        }
    }
    v
}

/// Read the icon of every program with sound that hasn't been seen before.
fn find_icons(sh: &Shared, ps: &[Proc], live: &[Session]) {
    let mut want: Vec<String> = live.iter().map(|s| s.exe.to_lowercase()).collect();
    want.extend(sh.in_slots.iter().filter_map(|s| if let Source::App(e) = s.get() { Some(e.to_lowercase()) } else { None }));
    want.sort();
    want.dedup();
    want.retain(|e| !sh.icons.lock().unwrap().contains_key(e));
    for e in want {
        // Not running yet: look again next time.
        let Some(p) = ps.iter().find(|p| p.exe.to_lowercase() == e) else { continue };
        let art = icon(p.pid).map(Arc::new);
        sh.icons.lock().unwrap().insert(e, art);
    }
}

fn icon(pid: u32) -> Option<Art> {
    unsafe {
        let h = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).ok()?;
        let mut path = [0u16; 1024];
        let mut n = path.len() as u32;
        let ok = QueryFullProcessImageNameW(h, PROCESS_NAME_WIN32, PWSTR(path.as_mut_ptr()), &mut n).is_ok();
        let _ = CloseHandle(h);
        if !ok {
            return None;
        }
        icon_of(PCWSTR(path.as_ptr()))
    }
}

unsafe fn icon_of(path: PCWSTR) -> Option<Art> {
    let mut icon = HICON::default();
    if SHDefExtractIconW(path, 0, 0, Some(&mut icon), None, 64).is_err() || icon.is_invalid() {
        return None;
    }
    let mut info = ICONINFO::default();
    let got = GetIconInfo(icon, &mut info).is_ok();
    let mut art = None;
    if got {
        let dc = CreateCompatibleDC(None);
        let mut bm = BITMAP::default();
        let size = GetObjectW(info.hbmColor.into(), size_of::<BITMAP>() as i32, Some((&mut bm as *mut BITMAP).cast()));
        let (w, h) = (bm.bmWidth, bm.bmHeight);
        if size > 0 && (1..=256).contains(&w) && (1..=256).contains(&h) {
            let mut head = BITMAPINFO::default();
            // A negative height asks for the top row first.
            head.bmiHeader = BITMAPINFOHEADER {
                biSize: size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: w,
                biHeight: -h,
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            };
            let mut px = vec![0u8; (w * h * 4) as usize];
            if GetDIBits(dc, info.hbmColor, 0, h as u32, Some(px.as_mut_ptr().cast()), &mut head, DIB_RGB_COLORS) > 0 {
                // Very old icons carry no transparency of their own.
                let solid = px.chunks_exact(4).all(|p| p[3] == 0);
                for p in px.chunks_exact_mut(4) {
                    p.swap(0, 2);
                    if solid {
                        p[3] = 255;
                    }
                }
                art = Some(Art { size: [w as usize, h as usize], rgba: px });
            }
        }
        let _ = DeleteDC(dc);
        let _ = DeleteObject(info.hbmColor.into());
        let _ = DeleteObject(info.hbmMask.into());
    }
    let _ = DestroyIcon(icon);
    art
}

/// Asking for a device's name is slow, so each is only asked once in a while.
fn list(e: &DeviceEnumerator, dir: Direction, names: &mut HashMap<String, String>) -> (Vec<Device>, Device) {
    let mut info = |d: &wasapi::Device| {
        let id = d.get_id().ok()?;
        let name = match names.get(&id) {
            Some(n) => n.clone(),
            None => names.entry(id.clone()).or_insert(d.get_friendlyname().ok()?).clone(),
        };
        Some(Device { id, name })
    };
    let all =
        e.get_device_collection(dir).map(|c| (0..c.get_nbr_devices().unwrap_or(0)).filter_map(|i| info(&c.get_device_at_index(i).ok()?)).collect()).unwrap_or_default();
    (all, e.get_default_device(dir).ok().and_then(|d| info(&d)).unwrap_or_default())
}

pub fn watch(sh: &Shared, tick: &mut dyn FnMut()) {
    let _ = wasapi::initialize_mta();
    let mut live: Vec<Session> = vec![];
    let mut roots: HashMap<String, Option<u32>> = HashMap::new();
    let mut slow = Instant::now().checked_sub(Duration::from_secs(60)).unwrap_or_else(Instant::now);
    let (mut names, mut asked) = (HashMap::new(), Instant::now());
    let mut held: Vec<bool> = vec![];
    while !sh.quit.load(Relaxed) {
        let visible = sh.visible.load(Relaxed);
        if slow.elapsed() > Duration::from_millis(if visible { 1000 } else { 3000 }) {
            slow = Instant::now();
            // Names can change in Windows settings.
            if asked.elapsed() > Duration::from_secs(30) {
                names.clear();
                asked = Instant::now();
            }
            if let Ok(e) = DeviceEnumerator::new() {
                let (mics, default_mic) = list(&e, Direction::Capture, &mut names);
                let (outs, default_out) = list(&e, Direction::Render, &mut names);
                let new = Devices { mics, outs, default_mic, default_out };
                let old = std::mem::replace(&mut *sh.devices.lock().unwrap(), new.clone());
                if !old.default_mic.id.is_empty() && old.default_mic != new.default_mic {
                    sh.in_slots.iter().filter(|s| s.get() == Source::DefaultMic).for_each(|s| s.reopen());
                }
                if !old.default_out.id.is_empty() && old.default_out != new.default_out {
                    sh.out_slots.iter().filter(|s| s.get() == Output::Default).for_each(|s| s.reopen());
                }
            }
            crate::link::keep(sh, &set_default);
            let ps = processes();
            sh.other_mixer.store(ps.iter().any(|p| p.exe.to_lowercase().starts_with("voicemeeter")), Relaxed);
            // Reattach when a captured program closes and starts again.
            for s in &sh.in_slots {
                if let Source::App(exe) = s.get() {
                    let now = root_pid(&ps, &exe);
                    let before = roots.insert(exe, now);
                    if before.is_some_and(|b| b != now) {
                        s.reopen();
                    }
                }
            }
            if visible {
                live = sessions(&ps);
                find_icons(sh, &ps, &live);
            }
        }
        for c in std::mem::take(&mut *sh.cmds.lock().unwrap()) {
            for s in &live {
                unsafe {
                    let _ = match &c {
                        Cmd::AppVolume(e, v) if *e == s.exe => s.vol.SetMasterVolume(v.clamp(0.0, 1.0), std::ptr::null()),
                        Cmd::AppMute(e, m) if *e == s.exe => s.vol.SetMute(*m, std::ptr::null()),
                        _ => Ok(()),
                    };
                }
            }
        }
        if visible {
            let mut apps: Vec<App> = vec![];
            for s in &live {
                let (v, m, p) = unsafe { (s.vol.GetMasterVolume().unwrap_or(1.0), s.vol.GetMute().is_ok_and(|b| b.as_bool()), s.meter.GetPeakValue().unwrap_or(0.0)) };
                match apps.iter_mut().find(|a| a.exe == s.exe) {
                    Some(a) => a.peak = a.peak.max(p),
                    None => apps.push(App { exe: s.exe.clone(), volume: v, mute: m, peak: p }),
                }
            }
            apps.sort_by_key(|a| a.exe.to_lowercase());
            *sh.apps.lock().unwrap() = apps;
        }
        let keys = sh.shortcuts.lock().unwrap().clone();
        held.resize(keys.len(), false);
        for (k, was) in keys.iter().zip(&mut held) {
            let down = |vk: u16| unsafe { GetAsyncKeyState(vk as i32) as u16 & 0x8000 != 0 };
            // Once it's down, only letting go of the key itself ends it.
            let now = k.key != 0 && down(k.key) && (*was || (down(0x11) == k.ctrl && down(0x12) == k.alt && down(0x10) == k.shift));
            if now != *was {
                *was = now;
                press(sh, k, now);
            }
        }
        tick();
        std::thread::sleep(Duration::from_millis(if held.is_empty() { 60 } else { 12 }));
    }
    crate::link::release(sh, &set_default);
}
