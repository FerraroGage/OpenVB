//! The parts of the app that touch the Windows desktop: tray icon, startup, file windows.
use std::path::PathBuf;
use std::sync::atomic::AtomicBool;
#[cfg(windows)]
use std::sync::atomic::Ordering::Relaxed;

/// Set when the tray menu asks to quit, so closing isn't mistaken for hiding.
pub static QUIT: AtomicBool = AtomicBool::new(false);
pub static HIDDEN: AtomicBool = AtomicBool::new(false);

#[cfg(windows)]
mod os {
    use super::*;
    use tray_icon::menu::{Menu, MenuEvent, MenuItem};
    use tray_icon::{Icon, MouseButton, TrayIcon, TrayIconBuilder, TrayIconEvent};
    use windows::core::{w, PCWSTR};
    use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
    use windows::Win32::System::Registry::{RegDeleteKeyValueW, RegGetValueW, RegSetKeyValueW, HKEY_CURRENT_USER, REG_SZ, RRF_RT_REG_SZ};
    use windows::Win32::UI::WindowsAndMessaging::{FindWindowW, IsIconic, PostMessageW, SetForegroundWindow, ShowWindow, SW_HIDE, SW_RESTORE, SW_SHOW, WM_CLOSE};

    const RUN: PCWSTR = w!(r"Software\Microsoft\Windows\CurrentVersion\Run");
    const NAME: PCWSTR = w!("OpenVB");

    fn window() -> Option<HWND> {
        // The class name keeps this from matching a folder window called OpenVB.
        unsafe { FindWindowW(w!("Window Class"), NAME).ok() }
    }

    pub fn hide() {
        if let Some(h) = window() {
            HIDDEN.store(true, Relaxed);
            unsafe {
                let _ = ShowWindow(h, SW_HIDE);
            }
        }
    }

    /// Bring the window back. Returns false if there isn't one.
    pub fn show() -> bool {
        let Some(h) = window() else { return false };
        HIDDEN.store(false, Relaxed);
        unsafe {
            let _ = ShowWindow(h, if IsIconic(h).as_bool() { SW_RESTORE } else { SW_SHOW });
            let _ = SetForegroundWindow(h);
        }
        true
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
        let (c, quit) = (ctx.clone(), quit.id().clone());
        MenuEvent::set_event_handler(Some(std::sync::Arc::new(move |e: MenuEvent| {
            show();
            if *e.id() == quit {
                QUIT.store(true, Relaxed);
                if let Some(h) = window() {
                    unsafe {
                        let _ = PostMessageW(Some(h), WM_CLOSE, WPARAM(0), LPARAM(0));
                    }
                }
            }
            c.request_repaint();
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
                let v: Vec<u16> = format!("\"{}\" --hidden", exe.display()).encode_utf16().chain([0]).collect();
                let _ = RegSetKeyValueW(HKEY_CURRENT_USER, RUN, NAME, REG_SZ.0, Some(v.as_ptr().cast()), v.len() as u32 * 2);
            }
        }
    }

    pub fn open_sound() -> Option<PathBuf> {
        rfd::FileDialog::new().add_filter("Sound", &["wav", "mp3", "m4a", "aac", "flac", "ogg", "aiff", "aif", "mp4"]).pick_file()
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
    pub fn open_folder(p: &std::path::Path) {
        let _ = std::fs::create_dir_all(p);
        let _ = std::process::Command::new("explorer").arg(p).spawn();
    }
}

#[cfg(not(windows))]
mod os {
    use super::*;
    pub fn hide() {}
    pub fn show() -> bool {
        false
    }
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
    pub fn open_model() -> Option<PathBuf> {
        None
    }
    pub fn open_preset() -> Option<PathBuf> {
        None
    }
    pub fn save_preset(_: &str) -> Option<PathBuf> {
        None
    }
    pub fn open_folder(_: &std::path::Path) {}
}

pub use os::*;
#[cfg(windows)]
pub type Tray = Option<tray_icon::TrayIcon>;
#[cfg(not(windows))]
pub type Tray = Option<()>;
