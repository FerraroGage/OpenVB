//! Looks for a newer release on GitHub and installs it when asked.
use crate::engine::Shared;
use serde::Deserialize;
use std::sync::atomic::Ordering::Relaxed;
use std::sync::Arc;
use std::time::{Duration, Instant};

const PAGE: &str = "https://github.com/FerraroGage/OpenVB/releases/latest";
/// Set while building to test against a local server instead of GitHub.
const TEST: Option<&str> = option_env!("OPENVB_TEST_FEED");

#[derive(Clone, Default, PartialEq, Debug)]
pub enum State {
    #[default]
    Idle,
    Checking,
    Current,
    Ready(Release),
    /// How much has been downloaded, from 0 to 1.
    Getting(f32),
    Failed(String),
}

#[derive(Clone, PartialEq, Debug)]
pub struct Release {
    pub version: String,
    url: String,
    sha256: String,
    size: usize,
}

#[derive(Deserialize)]
struct Reply {
    tag_name: String,
    assets: Vec<Asset>,
}

#[derive(Deserialize)]
struct Asset {
    name: String,
    size: usize,
    digest: Option<String>,
    browser_download_url: String,
}

fn numbers(v: &str) -> Option<[u32; 3]> {
    let mut n = v.trim_start_matches('v').split('-').next()?.split('.').map(|p| p.parse().ok());
    let v = [n.next()??, n.next()??, n.next()??];
    n.next().is_none().then_some(v)
}

/// The release in GitHub's answer, if it's newer than this version and safe to use.
fn newer(json: &[u8], now: &str) -> Result<Option<Release>, String> {
    let r: Reply = serde_json::from_slice(json).map_err(|_| "GitHub sent an answer OpenVB can't read")?;
    let (Some(new), Some(old)) = (numbers(&r.tag_name), numbers(now)) else { return Ok(None) };
    if new <= old {
        return Ok(None);
    }
    let a = r.assets.into_iter().find(|a| a.name.ends_with("-setup.exe")).ok_or("The new version has no setup file yet")?;
    let sha256 = a.digest.as_deref().and_then(|d| d.strip_prefix("sha256:")).filter(|d| d.len() == 64).ok_or("The new version can't be verified")?.to_lowercase();
    let home = TEST.unwrap_or("https://github.com/FerraroGage/OpenVB/releases/download/");
    if !a.browser_download_url.starts_with(home) || a.size > 200_000_000 {
        return Err("The new version comes from somewhere unexpected".into());
    }
    Ok(Some(Release { version: r.tag_name.trim_start_matches('v').into(), url: a.browser_download_url, sha256, size: a.size }))
}

fn set(sh: &Shared, s: State) {
    *sh.update.lock().unwrap() = s;
}

/// Look now, in the background.
pub fn check(sh: &Arc<Shared>) {
    let sh = sh.clone();
    {
        let mut s = sh.update.lock().unwrap();
        if matches!(*s, State::Checking | State::Getting(_)) {
            return;
        }
        *s = State::Checking;
    }
    std::thread::spawn(move || {
        let feed = TEST.map(|t| format!("{t}latest")).unwrap_or("https://api.github.com/repos/FerraroGage/OpenVB/releases/latest".into());
        let found = os::fetch(&feed, 2_000_000, &mut |_| {}).and_then(|b| newer(&b, env!("CARGO_PKG_VERSION")));
        set(
            &sh,
            match found {
                Ok(Some(r)) => State::Ready(r),
                Ok(None) => State::Current,
                Err(e) => State::Failed(e),
            },
        );
    });
}

/// Check soon after opening, then a few times a day.
pub fn start(sh: Arc<Shared>) {
    std::thread::spawn(move || {
        let mut next = Instant::now() + Duration::from_secs(4);
        while !sh.quit.load(Relaxed) {
            std::thread::sleep(Duration::from_millis(500));
            if Instant::now() >= next && !sh.no_updates.load(Relaxed) {
                next = Instant::now() + Duration::from_secs(6 * 3600);
                if !matches!(*sh.update.lock().unwrap(), State::Ready(_)) {
                    check(&sh);
                }
            }
        }
    });
}

/// Download, verify and run the setup, which closes this copy and opens the new one.
pub fn install(sh: &Arc<Shared>, r: Release) {
    if !crate::setup::is_installed_copy() {
        // Running from a zip: there's nothing installed to replace.
        return crate::shell::open_page(PAGE);
    }
    let sh = sh.clone();
    set(&sh, State::Getting(0.0));
    std::thread::spawn(move || {
        let run = || -> Result<(), String> {
            let size = r.size;
            let bytes = os::fetch(&r.url, size, &mut |n| set(&sh, State::Getting(n as f32 / size.max(1) as f32)))?;
            if bytes.len() != size || os::sha256(&bytes)? != r.sha256 {
                return Err("The download was damaged. Try again.".into());
            }
            let dir = std::env::temp_dir().join("OpenVB-update");
            std::fs::create_dir_all(&dir).map_err(|_| "Can't save the download")?;
            let file = dir.join("OpenVB-setup.exe");
            std::fs::write(&file, bytes).map_err(|_| "Can't save the download")?;
            std::process::Command::new(&file).args(["--silent", "--reopen"]).spawn().map_err(|_| "Can't start the setup")?;
            Ok(())
        };
        match run() {
            // If the setup couldn't replace this copy, let the button work again.
            Ok(()) => {
                std::thread::sleep(Duration::from_secs(30));
                set(&sh, State::Ready(r));
            }
            Err(e) => set(&sh, State::Failed(e)),
        }
    });
}

pub use os::{fetch, sha256};

#[cfg(windows)]
mod os {
    use windows::core::{w, HSTRING, PCWSTR};
    use windows::Win32::Networking::WinHttp::*;
    use windows::Win32::Security::Cryptography::{BCryptHash, BCRYPT_SHA256_ALG_HANDLE};

    struct Handle(*mut std::ffi::c_void);
    impl Handle {
        fn new(p: *mut std::ffi::c_void) -> Result<Self, String> {
            if p.is_null() {
                Err("Can't reach GitHub".into())
            } else {
                Ok(Self(p))
            }
        }
    }
    impl Drop for Handle {
        fn drop(&mut self) {
            unsafe {
                let _ = WinHttpCloseHandle(self.0);
            }
        }
    }

    /// Read a web address with Windows' own web client, which checks certificates and
    /// won't follow a secure address to an insecure one.
    pub fn fetch(url: &str, most: usize, got: &mut dyn FnMut(usize)) -> Result<Vec<u8>, String> {
        let (secure, rest) = match url.strip_prefix("https://") {
            Some(r) => (true, r),
            None if super::TEST.is_some() => (false, url.trim_start_matches("http://")),
            None => return Err("Not a secure address".into()),
        };
        let (host, path) = rest.split_once('/').ok_or("Bad address")?;
        let (host, port) = match host.split_once(':') {
            Some((h, p)) => (h, p.parse().map_err(|_| "Bad address")?),
            None => (host, 443),
        };
        let off = |_| "Can't reach the internet. Check the connection.".to_string();
        unsafe {
            let agent = w!("OpenVB");
            let session = Handle::new(WinHttpOpen(agent, WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY, PCWSTR::null(), PCWSTR::null(), 0))?;
            WinHttpSetTimeouts(session.0, 10_000, 10_000, 15_000, 20_000).map_err(off)?;
            let server = Handle::new(WinHttpConnect(session.0, &HSTRING::from(host), port, 0))?;
            let flags = if secure { WINHTTP_FLAG_SECURE } else { WINHTTP_OPEN_REQUEST_FLAGS(0) };
            let ask = Handle::new(WinHttpOpenRequest(server.0, w!("GET"), &HSTRING::from(format!("/{path}")), PCWSTR::null(), PCWSTR::null(), std::ptr::null(), flags))?;
            WinHttpSendRequest(ask.0, None, None, 0, 0, 0).map_err(off)?;
            WinHttpReceiveResponse(ask.0, std::ptr::null_mut()).map_err(off)?;
            let (mut code, mut n) = (0u32, 4u32);
            WinHttpQueryHeaders(
                ask.0,
                WINHTTP_QUERY_STATUS_CODE | WINHTTP_QUERY_FLAG_NUMBER,
                PCWSTR::null(),
                Some((&mut code as *mut u32).cast()),
                &mut n,
                std::ptr::null_mut(),
            )
            .map_err(off)?;
            if code != 200 {
                return Err(format!("The download site answered with error {code}. Try again later."));
            }
            let mut all = vec![];
            let mut buf = vec![0u8; 64 * 1024];
            loop {
                let mut n = 0u32;
                WinHttpReadData(ask.0, buf.as_mut_ptr().cast(), buf.len() as u32, &mut n).map_err(off)?;
                if n == 0 {
                    return Ok(all);
                }
                all.extend_from_slice(&buf[..n as usize]);
                if all.len() > most {
                    return Err("The download is bigger than it should be".into());
                }
                got(all.len());
            }
        }
    }

    pub fn sha256(b: &[u8]) -> Result<String, String> {
        let mut out = [0u8; 32];
        unsafe { BCryptHash(BCRYPT_SHA256_ALG_HANDLE, None, b, &mut out) }.ok().map_err(|_| "Can't verify the download")?;
        Ok(out.iter().map(|b| format!("{b:02x}")).collect())
    }
}

#[cfg(not(windows))]
mod os {
    pub fn fetch(_: &str, _: usize, _: &mut dyn FnMut(usize)) -> Result<Vec<u8>, String> {
        // A pretend release, for looking at the button away from Windows.
        std::env::var("OPENVB_DEMO_UPDATE").map(String::into_bytes).map_err(|_| "Updates only work on Windows".into())
    }
    pub fn sha256(_: &[u8]) -> Result<String, String> {
        Err("Updates only work on Windows".into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn reply(tag: &str, url: &str, digest: &str) -> Vec<u8> {
        format!(r#"{{"tag_name":"{tag}","assets":[{{"name":"x-windows.zip","size":1,"digest":null,"browser_download_url":"z"}},{{"name":"OpenVB-9-setup.exe","size":5,"digest":{digest},"browser_download_url":"{url}"}}]}}"#).into_bytes()
    }

    #[test]
    fn only_newer_verified_releases_from_the_right_place() {
        let home = "https://github.com/FerraroGage/OpenVB/releases/download/v9/OpenVB-9-setup.exe";
        let sum = format!("\"sha256:{}\"", "a".repeat(64));
        let ok = |tag, now| newer(&reply(tag, home, &sum), now).unwrap().map(|r| r.version);
        assert_eq!(ok("v0.5.1", "0.5.0"), Some("0.5.1".into()));
        assert_eq!(ok("v0.10.0", "0.9.9"), Some("0.10.0".into()));
        assert_eq!(ok("v0.5.0", "0.5.0"), None);
        assert_eq!(ok("v0.4.9", "0.5.0"), None);
        assert_eq!(ok("nonsense", "0.5.0"), None);
        assert!(newer(&reply("v1.0.0", "https://example.com/OpenVB-9-setup.exe", &sum), "0.5.0").is_err());
        assert!(newer(&reply("v1.0.0", home, "null"), "0.5.0").is_err());
        assert!(newer(b"<html>", "0.5.0").is_err());
    }
}
