//! The parts of the app that touch the Windows desktop: tray icon, startup, file windows.
use std::path::PathBuf;
use std::sync::atomic::AtomicBool;
#[cfg(windows)]
use std::sync::atomic::Ordering::Relaxed;

/// Set when the tray menu asks to quit, so closing isn't mistaken for hiding.
pub static QUIT: AtomicBool = AtomicBool::new(false);

#[cfg(windows)]
mod os {
    use super::*;
    use tray_icon::menu::{Menu, MenuEvent, MenuItem};
    use tray_icon::{Icon, MouseButton, TrayIcon, TrayIconBuilder, TrayIconEvent};
    use windows::core::{w, PCWSTR};
    use windows::Win32::Foundation::{CloseHandle, HWND, LPARAM, WPARAM};
    use windows::Win32::System::Registry::{RegDeleteKeyValueW, RegGetValueW, RegSetKeyValueW, HKEY_CURRENT_USER, REG_SZ, RRF_RT_REG_SZ};
    use windows::Win32::System::Threading::{CreateEventW, OpenEventW, SetEvent, WaitForSingleObject, EVENT_MODIFY_STATE, INFINITE};
    use windows::Win32::UI::WindowsAndMessaging::{
        FindWindowW, IsIconic, IsWindowVisible, PostMessageW, SetForegroundWindow, ShowWindow, SW_HIDE, SW_RESTORE, SW_SHOW, WM_CLOSE,
    };

    const RUN: PCWSTR = w!(r"Software\Microsoft\Windows\CurrentVersion\Run");
    const NAME: PCWSTR = w!("OpenVB");
    const QUIT_EVENT: PCWSTR = w!("Local\\OpenVB.Quit");

    fn window() -> Option<HWND> {
        // The class name keeps this from matching a folder window called OpenVB.
        unsafe { FindWindowW(w!("Window Class"), NAME).ok() }
    }

    pub fn hide() {
        if let Some(h) = window() {
            unsafe {
                let _ = ShowWindow(h, SW_HIDE);
            }
        }
    }

    /// Ask Windows itself, since another copy starting up can bring this window back.
    pub fn hidden() -> bool {
        window().is_some_and(|h| unsafe { !IsWindowVisible(h).as_bool() })
    }

    /// Bring the window back. Returns false if there isn't one.
    pub fn show() -> bool {
        let Some(h) = window() else { return false };
        unsafe {
            let _ = ShowWindow(h, if IsIconic(h).as_bool() { SW_RESTORE } else { SW_SHOW });
            let _ = SetForegroundWindow(h);
        }
        true
    }

    /// Close for real, even if closing normally hides to the tray.
    fn quit(ctx: &eframe::egui::Context) {
        QUIT.store(true, Relaxed);
        show();
        if let Some(h) = window() {
            unsafe {
                let _ = PostMessageW(Some(h), WM_CLOSE, WPARAM(0), LPARAM(0));
            }
        }
        ctx.request_repaint();
    }

    /// Let `openvb --quit` close this copy, which the installer uses before replacing it.
    pub fn listen_for_quit(ctx: &eframe::egui::Context) {
        let ctx = ctx.clone();
        std::thread::spawn(move || unsafe {
            if let Ok(e) = CreateEventW(None, false, false, QUIT_EVENT) {
                WaitForSingleObject(e, INFINITE);
                // The handle stays open on purpose: it vanishes when this process is gone.
                quit(&ctx);
            }
        });
    }

    /// Ask a running copy to quit, and wait until it has put the Windows devices back.
    pub fn ask_to_quit() {
        for k in 0..100 {
            unsafe {
                let Ok(e) = OpenEventW(EVENT_MODIFY_STATE, false, QUIT_EVENT) else { return };
                if k == 0 {
                    let _ = SetEvent(e);
                }
                let _ = CloseHandle(e);
            }
            std::thread::sleep(std::time::Duration::from_millis(100));
        }
    }

    pub fn tray(ctx: &eframe::egui::Context) -> Option<TrayIcon> {
        let img = eframe::icon_data::from_png_bytes(include_bytes!("../assets/icon.png")).ok()?;
        let menu = Menu::new();
        let (open, quit) = (MenuItem::new("Open OpenVB", true, None), MenuItem::new("Quit", true, None));
        menu.append(&open).ok()?;
        menu.append(&quit).ok()?;
        let icon = TrayIconBuilder::new()
            .with_icon(Icon::from_rgba(img.rgba, img.width, img.height).ok()?)
            .with_tooltip("OpenVB")
            .with_menu(Box::new(menu))
            .with_menu_on_left_click(false)
            .build()
            .ok()?;
        let c = ctx.clone();
        TrayIconEvent::set_event_handler(Some(move |e| {
            if matches!(e, TrayIconEvent::Click { button: MouseButton::Left, .. }) {
                show();
                c.request_repaint();
            }
        }));
        let (c, quit_id) = (ctx.clone(), quit.id().clone());
        MenuEvent::set_event_handler(Some(std::sync::Arc::new(move |e: MenuEvent| {
            if *e.id() == quit_id {
                self::quit(&c);
            } else {
                show();
                c.request_repaint();
            }
        })));
        Some(icon)
    }

    pub fn starts_with_windows() -> bool {
        unsafe { RegGetValueW(HKEY_CURRENT_USER, RUN, NAME, RRF_RT_REG_SZ, None, None, None).is_ok() }
    }

    pub fn start_with_windows(on: bool) {
        unsafe {
            if !on {
                let _ = RegDeleteKeyValueW(HKEY_CURRENT_USER, RUN, NAME);
            } else if let Ok(exe) = std::env::current_exe() {
                start_with_windows_from(&exe);
            }
        }
    }

    pub fn start_with_windows_from(exe: &std::path::Path) {
        unsafe {
            {
                let v: Vec<u16> = format!("\"{}\" --hidden", exe.display()).encode_utf16().chain([0]).collect();
                let _ = RegSetKeyValueW(HKEY_CURRENT_USER, RUN, NAME, REG_SZ.0, Some(v.as_ptr().cast()), v.len() as u32 * 2);
            }
        }
    }

    pub fn open_sound() -> Option<PathBuf> {
        rfd::FileDialog::new().add_filter("Sound", &["wav", "mp3", "m4a", "aac", "flac", "ogg", "aiff", "aif", "mp4"]).pick_file()
    }
    pub fn open_sounds() -> Vec<PathBuf> {
        rfd::FileDialog::new().add_filter("Sound", &["wav", "mp3", "m4a", "aac", "flac", "ogg", "aiff", "aif", "mp4"]).pick_files().unwrap_or_default()
    }
    pub fn save_sound(name: &str, ext: &str) -> Option<PathBuf> {
        rfd::FileDialog::new().add_filter(ext.to_uppercase(), &[ext]).set_directory(crate::extra::recordings()).set_file_name(format!("{name}.{ext}")).save_file()
    }
    pub fn open_model() -> Option<PathBuf> {
        rfd::FileDialog::new().add_filter("RNNoise model", &["rnn", "rnnn"]).pick_file()
    }
    pub fn open_preset() -> Option<PathBuf> {
        rfd::FileDialog::new().add_filter("OpenVB preset", &["json"]).pick_file()
    }
    pub fn save_preset(name: &str) -> Option<PathBuf> {
        rfd::FileDialog::new().add_filter("OpenVB preset", &["json"]).set_file_name(format!("{name}.json")).save_file()
    }
    pub fn open_page(url: &str) {
        let _ = std::process::Command::new("explorer").arg(url).spawn();
    }
    pub fn open_folder(p: &std::path::Path) {
        let _ = std::fs::create_dir_all(p);
        let _ = std::process::Command::new("explorer").arg(p).spawn();
    }
}

#[cfg(not(windows))]
mod os {
    use super::*;
    pub fn hide() {}
    pub fn hidden() -> bool {
        false
    }
    pub fn show() -> bool {
        false
    }
    pub fn listen_for_quit(_: &eframe::egui::Context) {}
    pub fn ask_to_quit() {}
    pub fn tray(_: &eframe::egui::Context) -> Option<()> {
        None
    }
    pub fn starts_with_windows() -> bool {
        false
    }
    pub fn start_with_windows(_: bool) {}
    pub fn open_sound() -> Option<PathBuf> {
        None
    }
    pub fn open_sounds() -> Vec<PathBuf> {
        std::env::var_os("OPENVB_PICK").map(PathBuf::from).into_iter().collect()
    }
    pub fn save_sound(name: &str, ext: &str) -> Option<PathBuf> {
        Some(crate::extra::recordings().join(format!("{name}.{ext}")))
    }
    pub fn open_model() -> Option<PathBuf> {
        None
    }
    pub fn open_preset() -> Option<PathBuf> {
        None
    }
    pub fn save_preset(_: &str) -> Option<PathBuf> {
        None
    }
    pub fn open_page(_: &str) {}
    pub fn open_folder(_: &std::path::Path) {}
}

pub use os::*;
#[cfg(windows)]
pub type Tray = Option<tray_icon::TrayIcon>;
#[cfg(not(windows))]
pub type Tray = Option<()>;
