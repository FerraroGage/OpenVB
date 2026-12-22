//! Makes OpenVB the PC's own speakers and mic by way of virtual devices already on the PC,
//! and keeps it that way when headsets come and go.
use crate::engine::*;
use serde::{Deserialize, Serialize};
use std::sync::atomic::Ordering::Relaxed;

#[derive(Clone, Default, PartialEq, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct Link {
    pub pc: bool,
    pub mic: bool,
    /// The real devices, put back when OpenVB closes.
    pub real_out: Device,
    pub real_mic: Device,
    /// The virtual device Windows plays into, and where OpenVB picks that sound up.
    pub pc_out: Device,
    pub pc_src: Source,
    /// The virtual device OpenVB plays the mic into, and the end other programs listen to.
    pub mic_out: Device,
    pub mic_in: Device,
}

fn as_out(d: &Device) -> Output {
    Output::Device { id: d.id.clone(), name: d.name.clone() }
}
fn as_mic(d: &Device) -> Source {
    Source::Mic { id: d.id.clone(), name: d.name.clone() }
}

fn is_steam(name: &str) -> bool {
    name.to_lowercase().contains("steam streaming")
}

/// Devices that only exist in software, so never the ones to listen on or talk into.
fn is_virtual(name: &str) -> bool {
    let n = name.to_lowercase();
    is_steam(name) || ["cable", "voicemeeter", "vb-audio", "virtual"].iter().any(|v| n.contains(v))
}

/// Pairs that carry sound from an output to a mic. Real cables come before Steam's.
fn pairs(d: &Devices) -> Vec<(Device, Device)> {
    let mut v: Vec<_> = d.outs.iter().filter_map(|o| d.mics.iter().find(|m| same_cable(&m.name, &o.name)).map(|m| (o.clone(), m.clone()))).collect();
    v.sort_by_key(|p| is_steam(&p.0.name));
    v
}

type Carrier = (Device, Source);

/// Decide what carries PC sound and what carries the mic. Steam's virtual speakers can be
/// listened to directly, which leaves a cable free for the mic.
fn plan(d: &Devices, pc: bool, mic: bool) -> (Option<Carrier>, Option<(Device, Device)>) {
    let mut left = pairs(d);
    let cables = left.iter().filter(|p| !is_steam(&p.0.name)).count();
    let sink = d.outs.iter().find(|o| o.name.to_lowercase().contains("steam streaming speakers"));
    let carrier = match sink {
        _ if !pc => None,
        Some(s) if cables < 2 => Some((s.clone(), Source::Playing { id: s.id.clone(), name: s.name.clone() })),
        _ if !left.is_empty() => {
            let (o, m) = left.remove(0);
            Some((o, as_mic(&m)))
        }
        _ => None,
    };
    // The last real cable, so two cables always split the same way.
    let best = left.iter().rposition(|p| !is_steam(&p.0.name)).unwrap_or(0);
    let pair = if mic && !left.is_empty() { Some(left.remove(best)) } else { None };
    (carrier, pair)
}

/// What this PC can do right now: (PC sound, mic, both together).
pub fn abilities(d: &Devices) -> (bool, bool, bool) {
    let (a, b) = plan(d, true, true);
    (plan(d, true, false).0.is_some(), plan(d, false, true).1.is_some(), a.is_some() && b.is_some())
}

/// Real devices to offer for listening and talking, likeliest first.
pub fn real_devices(all: &[Device]) -> Vec<Device> {
    let mut v: Vec<Device> = all.iter().filter(|d| !is_virtual(&d.name)).cloned().collect();
    v.sort_by_key(|d| {
        let n = d.name.to_lowercase();
        ["headset", "headphone", "earphone", "speakers", "microphone"].iter().position(|w| n.contains(w)).unwrap_or(9)
    });
    v
}

/// The real device to use: whatever Windows picked, else the last one, else the likeliest.
pub fn real(now: &Device, kept: &Device, all: &[Device]) -> Device {
    if !now.id.is_empty() && !is_virtual(&now.name) {
        return now.clone();
    }
    all.iter().find(|d| d.id == kept.id).or(real_devices(all).first()).unwrap_or(kept).clone()
}

/// Turn the connection on or off, and set the strips up to match.
pub fn connect(sh: &Shared, pc: bool, mic: bool, set_default: &dyn Fn(&str)) {
    let d = sh.devices.lock().unwrap().clone();
    let (carrier, pair) = plan(&d, pc, mic);
    let mut link = sh.link.lock().unwrap();
    let old = link.clone();
    link.real_out = real(&d.default_out, &old.real_out, &d.outs);
    link.real_mic = real(&d.default_mic, &old.real_mic, &d.mics);
    if !old.mic {
        // A mic already in the mixer is the one to use, even if Windows prefers another.
        let here = |s: &Slot<Source>| d.mics.iter().find(|m| !is_virtual(&m.name) && s.get() == as_mic(m)).cloned();
        if let Some(m) = sh.in_slots.iter().find_map(here) {
            link.real_mic = m;
        }
    }
    (link.pc, link.mic) = (carrier.is_some(), pair.is_some());
    (link.pc_out, link.pc_src) = carrier.unwrap_or_default();
    (link.mic_out, link.mic_in) = pair.unwrap_or_default();

    let find = |want: &Source| sh.in_slots.iter().position(|s| s.get() == *want);
    let take = |src: Source, route: u32| {
        if let Some(i) = find(&src).or_else(|| find(&Source::None)) {
            if sh.in_slots[i].get() != src {
                sh.strips[i].reset();
                sh.in_slots[i].set(src);
            }
            sh.strips[i].wires.fetch_or(straight(route), Relaxed);
        }
    };
    // Versions before 0.3 didn't note the carrier; back then it was always a cable's mic end.
    let list = pairs(&d);
    let was_carrier = |s: &Source| if old.pc_src == Source::None { list.iter().any(|c| *s == as_mic(&c.1)) } else { *s == old.pc_src };
    if old.pc {
        for (s, p) in sh.in_slots.iter().zip(&sh.strips) {
            let src = s.get();
            if src != Source::None && was_carrier(&src) && src != link.pc_src {
                p.reset();
                s.set(Source::None);
            }
        }
    }
    if link.pc {
        sh.out_slots[0].set(as_out(&link.real_out));
        take(link.pc_src.clone(), 1);
        // Right away, so the old default isn't mistaken for a headset that was just plugged in.
        set_default(&link.pc_out.id);
    } else if old.pc {
        sh.out_slots[0].set(Output::Default);
        set_default(&link.real_out.id);
    }
    if link.mic {
        let src = as_mic(&link.real_mic);
        if let Some(i) = find(&Source::DefaultMic).or_else(|| find(&as_mic(&old.real_mic)).filter(|_| old.mic)) {
            if find(&src).is_none() {
                sh.in_slots[i].set(src.clone());
            }
        }
        take(src, 1 << CHAT);
        sh.out_slots[CHAT].set(as_out(&link.mic_out));
        set_default(&link.mic_in.id);
    } else if old.mic {
        if let Some(i) = find(&as_mic(&old.real_mic)) {
            sh.in_slots[i].set(Source::DefaultMic);
        }
        sh.out_slots[CHAT].set(Output::None);
        set_default(&link.real_mic.id);
    }
}

/// Listen on a different device while connected.
pub fn listen_on(sh: &Shared, d: &Device) {
    let mut link = sh.link.lock().unwrap();
    link.real_out = d.clone();
    if link.pc {
        sh.out_slots[0].set(as_out(d));
    }
}

/// Talk into a different mic while connected.
pub fn talk_into(sh: &Shared, d: &Device) {
    let mut link = sh.link.lock().unwrap();
    if link.mic {
        let old = as_mic(&link.real_mic);
        sh.in_slots.iter().filter(|s| s.get() == old).for_each(|s| s.set(as_mic(d)));
    }
    link.real_mic = d.clone();
}

/// Called about once a second. When a headset is plugged in, Windows makes it the default;
/// take that as "use this one", then make the virtual device the default again.
#[cfg_attr(not(windows), allow(dead_code))]
pub fn keep(sh: &Shared, set_default: &dyn Fn(&str)) {
    let d = sh.devices.lock().unwrap().clone();
    if d.outs.is_empty() {
        return;
    }
    let link = sh.link.lock().unwrap().clone();
    if (link.pc && link.pc_out.id.is_empty()) || (link.mic && link.mic_in.id.is_empty()) {
        connect(sh, link.pc, link.mic, set_default);
        return;
    }
    if link.pc && d.outs.iter().any(|o| o.id == link.pc_out.id) {
        let next = real(&d.default_out, &link.real_out, &d.outs);
        if next != link.real_out {
            listen_on(sh, &next);
        }
        if d.default_out.id != link.pc_out.id {
            set_default(&link.pc_out.id);
        }
    }
    if link.mic && d.mics.iter().any(|m| m.id == link.mic_in.id) {
        let next = real(&d.default_mic, &link.real_mic, &d.mics);
        if next != link.real_mic {
            talk_into(sh, &next);
        }
        if d.default_mic.id != link.mic_in.id {
            set_default(&link.mic_in.id);
        }
    }
}

/// Give Windows its own devices back when closing, or the PC would go silent.
#[cfg_attr(not(windows), allow(dead_code))]
pub fn release(sh: &Shared, set_default: &dyn Fn(&str)) {
    let link = sh.link.lock().unwrap();
    if link.pc {
        set_default(&link.real_out.id);
    }
    if link.mic {
        set_default(&link.real_mic.id);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;

    const CI: &str = "CABLE Input (VB-Audio Virtual Cable)";
    const CO: &str = "CABLE Output (VB-Audio Virtual Cable)";
    const SS: &str = "Speakers (Steam Streaming Speakers)";
    const SMO: &str = "Speakers (Steam Streaming Microphone)";
    const SMI: &str = "Microphone (Steam Streaming Microphone)";

    fn dev(n: &str) -> Device {
        Device { id: n.into(), name: n.into() }
    }
    fn pc(outs: &[&str], mics: &[&str]) -> Shared {
        let sh = Shared::default();
        let list = |v: &[&str]| v.iter().map(|n| dev(n)).collect::<Vec<_>>();
        *sh.devices.lock().unwrap() = Devices { default_out: dev(outs[0]), default_mic: dev(mics[0]), outs: list(outs), mics: list(mics) };
        sh.in_slots[0].set(Source::DefaultMic);
        sh
    }

    #[test]
    fn steam_alone_is_enough_for_both() {
        let sh = pc(&["Speakers (Realtek)", SS, SMO], &["Mic (USB)", SMI]);
        assert_eq!(abilities(&sh.devices.lock().unwrap()), (true, true, true));
        connect(&sh, true, true, &|_| {});
        assert!(sh.in_slots[1].get() == Source::Playing { id: SS.into(), name: SS.into() });
        assert!(sh.strips[1].goes_to(0) && sh.strips[0].goes_to(CHAT));
        assert!(sh.out_slots[0].get() == as_out(&dev("Speakers (Realtek)")) && sh.out_slots[CHAT].get() == as_out(&dev(SMO)));
        let asked = RefCell::new(vec![]);
        keep(&sh, &|id: &str| asked.borrow_mut().push(id.to_string()));
        assert_eq!(*asked.borrow(), vec![SS.to_string(), SMI.to_string()]);
    }

    #[test]
    fn nothing_virtual_means_nothing_changes() {
        let sh = pc(&["Speakers (Realtek)"], &["Mic (USB)"]);
        assert_eq!(abilities(&sh.devices.lock().unwrap()), (false, false, false));
        connect(&sh, true, true, &|_| panic!("must not touch Windows"));
        keep(&sh, &|_| panic!("must not touch Windows"));
        assert!(sh.out_slots[0].get() == Output::None && sh.in_slots[0].get() == Source::DefaultMic);
    }

    #[test]
    fn a_cable_goes_to_the_mic_when_steam_can_take_pc_sound() {
        let sh = pc(&["Spk", SS, SMO, CI], &["Mic", SMI, CO]);
        connect(&sh, true, true, &|_| {});
        let l = sh.link.lock().unwrap().clone();
        assert!(l.pc_out == dev(SS) && l.mic_in == dev(CO));
    }

    #[test]
    fn voicemeeter_as_default_is_not_taken_for_a_real_device() {
        let sh = pc(
            &["Voicemeeter Input (VB-Audio Voicemeeter VAIO)", "Sceptre (NVIDIA)", "Headset Earphone (Astro A50 Voice)", SS],
            &["Voicemeeter Out B1 (VB-Audio Voicemeeter VAIO)", "Headset Microphone (Astro A50 Voice)"],
        );
        connect(&sh, true, false, &|_| {});
        assert!(sh.out_slots[0].get() == as_out(&dev("Headset Earphone (Astro A50 Voice)")));
    }

    #[test]
    fn follows_a_new_headset_and_back() {
        for (virt, src) in [(CI, as_mic(&dev(CO))), (SS, Source::Playing { id: SS.into(), name: SS.into() })] {
            let sh = pc(&["Speakers (Realtek)", virt], if virt == CI { &["Mic (USB)", CO] } else { &["Mic (USB)"] });
            sh.in_slots[0].set(Source::None);
            let (spk, usb) = (dev("Speakers (Realtek)"), dev("Headset (USB)"));
            let asked = RefCell::new(vec![]);
            let set = |id: &str| asked.borrow_mut().push(id.to_string());
            connect(&sh, true, false, &set);
            assert_eq!(asked.take(), vec![virt.to_string()]);
            assert!(sh.out_slots[0].get() == as_out(&spk) && sh.in_slots[0].get() == src);
            keep(&sh, &set);
            sh.devices.lock().unwrap().default_out = dev(virt);
            keep(&sh, &set);
            assert_eq!(*asked.borrow(), vec![virt.to_string()]);

            sh.devices.lock().unwrap().outs.push(usb.clone());
            sh.devices.lock().unwrap().default_out = usb.clone();
            keep(&sh, &set);
            assert!(sh.out_slots[0].get() == as_out(&usb) && asked.borrow().len() == 2);

            sh.devices.lock().unwrap().outs.pop();
            sh.devices.lock().unwrap().default_out = dev(virt);
            keep(&sh, &set);
            assert!(sh.out_slots[0].get() == as_out(&spk));
            release(&sh, &set);
            assert_eq!(asked.borrow().last().unwrap(), &spk.id);
            connect(&sh, false, false, &set);
            assert!(sh.out_slots[0].get() == Output::Default && sh.in_slots[0].get() == Source::None);
        }
    }

    #[test]
    fn the_mic_you_picked_is_used_once() {
        let sh = pc(&["Spk", SS, SMO], &["Mic (USB)", "Headset Microphone (Astro)", SMI]);
        let picked = as_mic(&dev("Headset Microphone (Astro)"));
        sh.in_slots[0].set(picked.clone());
        connect(&sh, true, true, &|_| {});
        let mics = sh.in_slots.iter().filter(|s| matches!(s.get(), Source::Mic { .. })).count();
        assert!(mics == 1 && sh.in_slots[0].get() == picked && sh.strips[0].goes_to(CHAT));
        assert!(sh.link.lock().unwrap().real_mic.name.starts_with("Headset"));
    }

    #[test]
    fn two_cables_do_both_jobs() {
        let (ai, ao) = ("CABLE-A Input (VB-Audio Cable A)", "CABLE-A Output (VB-Audio Cable A)");
        let sh = pc(&["Spk", CI, ai], &["Mic", CO, ao]);
        connect(&sh, true, true, &|_| {});
        assert!(sh.in_slots[0].get() == as_mic(&dev("Mic")) && sh.in_slots[1].get() == as_mic(&dev(CO)));
        assert!(sh.out_slots[0].get() == as_out(&dev("Spk")) && sh.out_slots[CHAT].get() == as_out(&dev(ai)));
    }
}
