//! What other programs are playing, and the buttons to control them.
use crate::engine::{App, Shared};
use std::sync::Arc;
use std::time::Instant;

#[derive(Clone)]
pub struct Media {
    /// Windows' own name for the program.
    pub id: String,
    pub title: String,
    pub artist: String,
    pub playing: bool,
    /// Seconds in when last read, and the full length. A length of 0 means it has none.
    pub at: f32,
    pub length: f32,
    pub read: Instant,
    pub can_seek: bool,
    pub can_back: bool,
    pub can_next: bool,
    pub art: Option<Arc<Art>>,
}

pub struct Art {
    pub size: [usize; 2],
    pub rgba: Vec<u8>,
}

impl Media {
    /// Where it should be by now.
    pub fn now(&self) -> f32 {
        let run = if self.playing { self.read.elapsed().as_secs_f32() } else { 0.0 };
        if self.length > 0.0 {
            (self.at + run).clamp(0.0, self.length)
        } else {
            self.at + run
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum Ask {
    Toggle(String),
    Back(String),
    Next(String),
    Seek(String, f32),
}

/// Which program in the volume list this belongs to. Windows gives ids like "Spotify.exe",
/// "SpotifyAB.SpotifyMusic_zpdnekdrzrea0!Spotify" or, for Firefox, a bare number.
pub fn owner<'a>(id: &str, apps: &'a [App]) -> Option<&'a App> {
    let id = id.to_lowercase();
    let stem = |a: &App| a.exe.to_lowercase().trim_end_matches(".exe").to_string();
    let named = |n: &str| apps.iter().find(|a| stem(a) == n);
    if id == "308046b0af4a39cb" {
        return named("firefox");
    }
    named(id.trim_end_matches(".exe")).or_else(|| apps.iter().filter(|a| stem(a).len() > 2 && id.contains(&stem(a))).max_by_key(|a| a.exe.len()))
}

/// A readable name for the program.
pub fn program(id: &str, apps: &[App]) -> String {
    if let Some(a) = owner(id, apps) {
        let n = crate::ui::nice(&a.exe);
        let mut c = n.chars();
        return c.next().map(|f| f.to_uppercase().chain(c).collect()).unwrap_or_default();
    }
    if id.eq_ignore_ascii_case("308046b0af4a39cb") {
        return "Firefox".into();
    }
    let last = id.rsplit(['!', '\\', '/']).next().unwrap_or(id);
    let last = last.trim_end_matches(".exe");
    if last.is_empty() || last.len() > 40 {
        "Another program".into()
    } else {
        last.into()
    }
}

/// Watch and control in the background until OpenVB closes. A program that doesn't answer
/// can hold this thread up, so nothing else waits for it.
pub fn start(sh: Arc<Shared>) {
    std::thread::spawn(move || os::run(&sh));
}

#[cfg(windows)]
mod os {
    use super::*;
    use std::collections::HashMap;
    use std::sync::atomic::Ordering::Relaxed;
    use std::time::{Duration, SystemTime, UNIX_EPOCH};
    use windows::core::Result;
    use windows::Media::Control::{
        GlobalSystemMediaTransportControlsSession as Session, GlobalSystemMediaTransportControlsSessionManager as Manager,
        GlobalSystemMediaTransportControlsSessionPlaybackStatus as Playback,
    };
    use windows::Storage::Streams::{DataReader, IRandomAccessStreamReference};

    const TICKS: f64 = 1e7;
    type Kept = HashMap<String, (String, Option<Arc<Art>>, u32)>;

    pub fn run(sh: &Shared) {
        let _ = wasapi::initialize_mta();
        let mut manager = None;
        let mut kept = Kept::new();
        let mut looked = Instant::now() - Duration::from_secs(9);
        while !sh.quit.load(Relaxed) {
            std::thread::sleep(Duration::from_millis(60));
            if !sh.media_on.load(Relaxed) || !sh.visible.load(Relaxed) {
                continue;
            }
            if manager.is_none() {
                manager = Manager::RequestAsync().and_then(|a| a.join()).ok();
            }
            let Some(m) = &manager else {
                std::thread::sleep(Duration::from_secs(1));
                continue;
            };
            let asks = std::mem::take(&mut *sh.media_asks.lock().unwrap());
            if asks.is_empty() && looked.elapsed() < Duration::from_millis(500) {
                continue;
            }
            looked = Instant::now();
            let Ok(list) = m.GetSessions() else {
                manager = None;
                continue;
            };
            let all: Vec<(String, Session)> = list.into_iter().filter_map(|s| Some((s.SourceAppUserModelId().ok()?.to_string(), s))).collect();
            for a in &asks {
                let _ = act(a, &all);
            }
            if !asks.is_empty() {
                // Give the program a moment, so the button shows the new state.
                std::thread::sleep(Duration::from_millis(120));
            }
            let now = all.iter().filter_map(|(id, s)| read(id, s, &mut kept).ok()).collect();
            *sh.media.lock().unwrap() = now;
        }
    }

    fn act(a: &Ask, all: &[(String, Session)]) -> Result<()> {
        let (Ask::Toggle(id) | Ask::Back(id) | Ask::Next(id) | Ask::Seek(id, _)) = a;
        let Some((_, s)) = all.iter().find(|x| x.0 == *id) else { return Ok(()) };
        match a {
            Ask::Toggle(_) => s.TryTogglePlayPauseAsync()?,
            Ask::Back(_) => s.TrySkipPreviousAsync()?,
            Ask::Next(_) => s.TrySkipNextAsync()?,
            Ask::Seek(_, to) => {
                let start = s.GetTimelineProperties()?.StartTime()?.Duration;
                s.TryChangePlaybackPositionAsync(start + (*to as f64 * TICKS) as i64)?
            }
        }
        .join()?;
        Ok(())
    }

    fn read(id: &str, s: &Session, kept: &mut Kept) -> Result<Media> {
        let p = s.TryGetMediaPropertiesAsync()?.join()?;
        let info = s.GetPlaybackInfo()?;
        let can = info.Controls()?;
        let playing = info.PlaybackStatus()? == Playback::Playing;
        let (title, artist) = (p.Title()?.to_string(), p.Artist()?.to_string());
        let (mut at, mut length) = (0.0, 0.0);
        if let Ok(t) = s.GetTimelineProperties() {
            let start = t.StartTime()?.Duration;
            length = (t.EndTime()?.Duration - start) as f64 / TICKS;
            at = (t.Position()?.Duration - start) as f64 / TICKS;
            // Programs only report now and then, so add the time since. Windows counts from 1601.
            let told = t.LastUpdatedTime()?.UniversalTime as f64 / TICKS - 11_644_473_600.0;
            let now = SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs_f64()).unwrap_or(0.0);
            if playing && told > 0.0 {
                at += (now - told).max(0.0);
            }
        }
        // The picture often arrives a little after the title, so try a few times.
        let key = format!("{title}\n{artist}");
        let k = kept.entry(id.to_string()).or_default();
        if k.0 != key {
            *k = (key, None, 0);
        }
        if k.2 < 6 {
            k.2 += 1;
            if let Some(a) = p.Thumbnail().ok().and_then(|t| art(&t).ok()).flatten() {
                k.1 = Some(Arc::new(a));
            }
        }
        Ok(Media {
            id: id.into(),
            title,
            artist,
            playing,
            at: at.max(0.0) as f32,
            length: length.max(0.0) as f32,
            read: Instant::now(),
            can_seek: can.IsPlaybackPositionEnabled().unwrap_or(false) && length > 0.0,
            can_back: can.IsPreviousEnabled().unwrap_or(false),
            can_next: can.IsNextEnabled().unwrap_or(false),
            art: k.1.clone(),
        })
    }

    fn art(t: &IRandomAccessStreamReference) -> Result<Option<Art>> {
        let s = t.OpenReadAsync()?.join()?;
        let n = s.Size()?;
        if n == 0 || n > 12_000_000 {
            return Ok(None);
        }
        let r = DataReader::CreateDataReader(&s)?;
        let got = r.LoadAsync(n as u32)?.join()?;
        let mut bytes = vec![0u8; got as usize];
        r.ReadBytes(&mut bytes)?;
        Ok(image::load_from_memory(&bytes).ok().map(|i| {
            let i = i.thumbnail(192, 192).into_rgba8();
            Art { size: [i.width() as usize, i.height() as usize], rgba: i.into_raw() }
        }))
    }
}

#[cfg(not(windows))]
mod os {
    use super::*;
    use std::sync::atomic::Ordering::Relaxed;

    /// Two made-up songs, for working on the window away from Windows.
    pub fn run(sh: &Shared) {
        let one = |id: &str, title: &str, artist: &str, playing, at, length| Media {
            id: id.into(),
            title: title.into(),
            artist: artist.into(),
            playing,
            at,
            length,
            read: Instant::now(),
            can_seek: length > 0.0,
            can_back: length > 0.0,
            can_next: length > 0.0,
            art: None,
        };
        *sh.media.lock().unwrap() =
            vec![one("Spotify.exe", "Paper Lanterns", "The Test Tones", true, 74.0, 212.0), one("chrome.exe", "How to tune a mixer in ten minutes", "", false, 0.0, 0.0)];
        while !sh.quit.load(Relaxed) {
            for a in sh.media_asks.lock().unwrap().drain(..) {
                for m in sh.media.lock().unwrap().iter_mut() {
                    let at = m.now();
                    match &a {
                        Ask::Toggle(id) if *id == m.id => (m.at, m.read, m.playing) = (at, Instant::now(), !m.playing),
                        Ask::Seek(id, to) if *id == m.id => (m.at, m.read) = (*to, Instant::now()),
                        Ask::Back(id) if *id == m.id => (m.at, m.read) = (0.0, Instant::now()),
                        _ => {}
                    }
                }
            }
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn programs_are_matched_to_their_volume() {
        let apps: Vec<App> = ["firefox.exe", "Spotify.exe", "chrome.exe", "msedge.exe"].iter().map(|e| App { exe: e.to_string(), ..Default::default() }).collect();
        let who = |id| owner(id, &apps).map(|a| a.exe.as_str());
        assert_eq!(who("Spotify.exe"), Some("Spotify.exe"));
        assert_eq!(who("SpotifyAB.SpotifyMusic_zpdnekdrzrea0!Spotify"), Some("Spotify.exe"));
        assert_eq!(who("308046B0AF4A39CB"), Some("firefox.exe"));
        assert_eq!(who("Chrome"), Some("chrome.exe"));
        assert_eq!(who("Microsoft.ZuneMusic_8wekyb3d8bbwe!Microsoft.ZuneMusic"), None);
        assert_eq!(program("Microsoft.ZuneMusic_8wekyb3d8bbwe!Microsoft.ZuneMusic", &apps), "Microsoft.ZuneMusic");
        assert_eq!(program("308046B0AF4A39CB", &apps), "Firefox");
    }
}
