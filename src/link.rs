//! Makes OpenVB the PC's own speakers and mic by way of virtual cables, and keeps it that
//! way when headsets come and go.
use crate::engine::*;
use serde::{Deserialize, Serialize};
use std::sync::atomic::Ordering::Relaxed;

#[derive(Clone, Default, PartialEq, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct Link {
    pub pc: bool,
    pub mic: bool,
    /// The real devices behind the cables, put back when OpenVB closes.
    pub real_out: Device,
    pub real_mic: Device,
}

/// Virtual cables on this PC, as (the end you play into, the end that acts as a mic).
pub fn cables(d: &Devices) -> Vec<(Device, Device)> {
    d.outs.iter().filter_map(|o| d.mics.iter().find(|m| same_cable(&m.name, &o.name)).map(|m| (o.clone(), m.clone()))).collect()
}

fn as_out(d: &Device) -> Output {
    Output::Device { id: d.id.clone(), name: d.name.clone() }
}
fn as_mic(d: &Device) -> Source {
    Source::Mic { id: d.id.clone(), name: d.name.clone() }
}

/// The real device to use: whatever Windows picked, else the last one, else any that exists.
fn real(now: &Device, kept: &Device, all: &[Device], is_cable: &dyn Fn(&str) -> bool) -> Device {
    if !now.id.is_empty() && !is_cable(&now.id) {
        return now.clone();
    }
    if all.iter().any(|d| d.id == kept.id) {
        return kept.clone();
    }
    all.iter().find(|d| !is_cable(&d.id)).unwrap_or(kept).clone()
}

/// Turn the connection on or off, and set the strips up to match. PC sound uses the first
/// cable and the mic uses the last, so doing both takes two.
pub fn connect(sh: &Shared, pc: bool, mic: bool, set_default: &dyn Fn(&str)) {
    let d = sh.devices.lock().unwrap().clone();
    let list = cables(&d);
    let is_cable = |id: &str| list.iter().any(|c| c.0.id == id || c.1.id == id);
    let mut link = sh.link.lock().unwrap();
    let old = link.clone();
    link.real_out = real(&d.default_out, &old.real_out, &d.outs, &is_cable);
    link.real_mic = real(&d.default_mic, &old.real_mic, &d.mics, &is_cable);
    link.pc = pc && !list.is_empty();
    link.mic = mic && list.len() > link.pc as usize;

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
    if link.pc && !old.pc {
        sh.out_slots[0].set(as_out(&link.real_out));
        take(as_mic(&list[0].1), 1);
    }
    if old.pc && !link.pc {
        sh.out_slots[0].set(Output::Default);
        for (s, p) in sh.in_slots.iter().zip(&sh.strips) {
            if list.iter().any(|c| s.get() == as_mic(&c.1)) {
                p.reset();
                s.set(Source::None);
            }
        }
        set_default(&link.real_out.id);
    }
    if link.mic && !old.mic {
        let src = as_mic(&link.real_mic);
        if let Some(i) = find(&Source::DefaultMic) {
            sh.in_slots[i].set(src.clone());
        }
        take(src, 1 << CHAT);
        sh.out_slots[CHAT].set(as_out(&list[list.len() - 1].0));
    }
    if old.mic && !link.mic {
        if let Some(i) = find(&as_mic(&old.real_mic)) {
            sh.in_slots[i].set(Source::DefaultMic);
        }
        sh.out_slots[CHAT].set(Output::None);
        set_default(&link.real_mic.id);
    }
}

/// Called about once a second. When a headset is plugged in, Windows makes it the default;
/// take that as "use this one", then make the cable the default again.
#[cfg_attr(not(windows), allow(dead_code))]
pub fn keep(sh: &Shared, set_default: &dyn Fn(&str)) {
    let d = sh.devices.lock().unwrap().clone();
    let list = cables(&d);
    let is_cable = |id: &str| list.iter().any(|c| c.0.id == id || c.1.id == id);
    let mut link = sh.link.lock().unwrap();
    if link.pc && !list.is_empty() {
        let next = real(&d.default_out, &link.real_out, &d.outs, &is_cable);
        if next != link.real_out {
            sh.out_slots[0].set(as_out(&next));
            link.real_out = next;
        }
        if d.default_out.id != list[0].0.id {
            set_default(&list[0].0.id);
        }
    }
    if link.mic && list.len() > link.pc as usize {
        let next = real(&d.default_mic, &link.real_mic, &d.mics, &is_cable);
        if next != link.real_mic {
            let old = as_mic(&link.real_mic);
            sh.in_slots.iter().filter(|s| s.get() == old).for_each(|s| s.set(as_mic(&next)));
            link.real_mic = next;
        }
        let end = &list[list.len() - 1].1.id;
        if d.default_mic.id != *end {
            set_default(end);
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

    fn dev(n: &str) -> Device {
        Device { id: n.into(), name: n.into() }
    }

    #[test]
    fn follows_a_new_headset_and_back() {
        let sh = Shared::default();
        let (ci, co) = (dev("CABLE Input (VB-Audio Virtual Cable)"), dev("CABLE Output (VB-Audio Virtual Cable)"));
        let (spk, usb) = (dev("Speakers (Realtek)"), dev("Headset (USB)"));
        *sh.devices.lock().unwrap() =
            Devices { mics: vec![dev("Mic (USB)"), co.clone()], outs: vec![spk.clone(), ci.clone()], default_mic: dev("Mic (USB)"), default_out: spk.clone() };
        let asked = RefCell::new(vec![]);
        let set = |id: &str| asked.borrow_mut().push(id.to_string());
        connect(&sh, true, true, &set);
        // One cable can only do one job.
        assert!(sh.link.lock().unwrap().pc && !sh.link.lock().unwrap().mic);
        assert!(sh.out_slots[0].get() == as_out(&spk) && sh.in_slots[0].get() == as_mic(&co));
        assert!(sh.strips[0].goes_to(0) && !sh.strips[0].goes_to(1));
        keep(&sh, &set);
        sh.devices.lock().unwrap().default_out = ci.clone();
        keep(&sh, &set);
        assert_eq!(*asked.borrow(), vec![ci.id.clone()]);

        sh.devices.lock().unwrap().outs.push(usb.clone());
        sh.devices.lock().unwrap().default_out = usb.clone();
        keep(&sh, &set);
        assert!(sh.out_slots[0].get() == as_out(&usb) && asked.borrow().len() == 2);

        sh.devices.lock().unwrap().outs.pop();
        sh.devices.lock().unwrap().default_out = ci.clone();
        keep(&sh, &set);
        assert!(sh.out_slots[0].get() == as_out(&spk));
        release(&sh, &set);
        assert_eq!(asked.borrow().last().unwrap(), &spk.id);
        connect(&sh, false, false, &set);
        assert!(sh.out_slots[0].get() == Output::Default && sh.in_slots[0].get() == Source::None);
    }

    #[test]
    fn two_cables_do_both_jobs() {
        let sh = Shared::default();
        let a = (dev("CABLE Input (VB-Audio Virtual Cable)"), dev("CABLE Output (VB-Audio Virtual Cable)"));
        let b = (dev("CABLE-A Input (VB-Audio Cable A)"), dev("CABLE-A Output (VB-Audio Cable A)"));
        *sh.devices.lock().unwrap() = Devices {
            mics: vec![dev("Mic"), a.1.clone(), b.1.clone()],
            outs: vec![dev("Spk"), a.0.clone(), b.0.clone()],
            default_mic: dev("Mic"),
            default_out: dev("Spk"),
        };
        sh.in_slots[0].set(Source::DefaultMic);
        connect(&sh, true, true, &|_| {});
        assert!(sh.in_slots[0].get() == as_mic(&dev("Mic")) && sh.in_slots[1].get() == as_mic(&a.1));
        assert!(sh.out_slots[0].get() == as_out(&dev("Spk")) && sh.out_slots[CHAT].get() == as_out(&b.0));
    }
}
