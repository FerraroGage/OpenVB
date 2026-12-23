//! The installer and uninstaller. They live inside the app itself: a copy whose file name
//! contains "setup" installs, and `openvb --uninstall` removes.
use crate::frame;
use crate::theme::{self, th};
use crate::ui::{bold, plain, toggle};
use eframe::egui::{self, pos2, vec2, Color32, Rect, Sense, Ui};
use std::sync::{Arc, Mutex};

#[derive(Clone, Copy, PartialEq)]
pub enum Job {
    Install,
    Uninstall,
}

#[derive(Clone, Copy)]
pub struct Options {
    pub desktop: bool,
    pub startup: bool,
    pub settings: bool,
}

#[derive(Default)]
struct Progress {
    at: f32,
    now: String,
    end: Option<Result<(), String>>,
}

type Report<'a> = &'a dyn Fn(f32, &str);

/// What to do, judging by how this copy was started.
pub fn wanted() -> Option<Job> {
    if std::env::args().any(|a| a == "--uninstall") {
        return Some(Job::Uninstall);
    }
    let exe = std::env::current_exe().ok()?;
    let name = exe.file_stem()?.to_str()?.to_lowercase();
    (name.contains("setup") || std::env::args().any(|a| a == "--install")).then_some(Job::Install)
}

/// Is this the installed copy, rather than one run from a zip or a download?
pub fn is_installed_copy() -> bool {
    os::is_installed_copy()
}

fn work(job: Job, o: Options, say: Report) -> Result<(), String> {
    match job {
        Job::Install => os::install(o, say),
        Job::Uninstall => os::uninstall(o, say),
    }
}

pub fn run(job: Job) -> eframe::Result {
    if job == Job::Uninstall && os::moved_aside() {
        return Ok(());
    }
    if std::env::args().any(|a| a == "--silent") {
        // An update keeps things as they are: no new desktop shortcut if it was thrown away.
        let update = std::env::args().any(|a| a == "--reopen");
        let ok = work(job, Options { desktop: !update, startup: !update, settings: false }, &|_, _| {}).is_ok();
        if update {
            os::open();
        }
        std::process::exit(if ok { 0 } else { 1 });
    }
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_icon(eframe::icon_data::from_png_bytes(include_bytes!("../assets/icon.png")).unwrap())
            .with_title("OpenVB Setup")
            .with_decorations(false)
            .with_resizable(false)
            .with_maximize_button(false)
            .with_inner_size([760.0, 460.0]),
        centered: true,
        ..Default::default()
    };
    eframe::run_native("OpenVB Setup", options, Box::new(move |cc| Ok(Box::new(Setup::new(cc, job)))))
}

struct Setup {
    job: Job,
    options: Options,
    config: crate::config::Config,
    theme: theme::Theme,
    logo: egui::TextureHandle,
    progress: Arc<Mutex<Progress>>,
    started: bool,
    /// The bar glides toward the real progress, so quick steps don't just flash past.
    shown: f32,
}

impl Setup {
    fn new(cc: &eframe::CreationContext, job: Job) -> Self {
        crate::ui::style(&cc.egui_ctx);
        let config = crate::config::Config::load();
        let theme = config.theme(cc.egui_ctx.system_theme() == Some(egui::Theme::Light));
        theme::apply(&cc.egui_ctx, theme, theme::BLUE);
        Self {
            job,
            options: Options { desktop: true, startup: true, settings: false },
            config,
            theme,
            logo: frame::logo(&cc.egui_ctx),
            progress: Default::default(),
            started: false,
            shown: 0.0,
        }
    }

    fn go(&mut self, ctx: &egui::Context) {
        self.started = true;
        self.shown = 0.0;
        *self.progress.lock().unwrap() = Progress::default();
        let (p, ctx, job, o) = (self.progress.clone(), ctx.clone(), self.job, self.options);
        std::thread::spawn(move || {
            let say = |at: f32, now: &str| {
                let mut p = p.lock().unwrap();
                (p.at, p.now) = (at, now.into());
                ctx.request_repaint();
            };
            let end = work(job, o, &say);
            let mut p = p.lock().unwrap();
            p.at = 1.0;
            p.end = Some(end);
            ctx.request_repaint();
        });
    }

    fn page(&mut self, ui: &mut Ui) {
        let install = self.job == Job::Install;
        let head = |ui: &mut Ui, a: &str, b: &str| {
            ui.label(egui::RichText::new(a).font(bold(24.0)));
            ui.add_space(4.0);
            ui.label(egui::RichText::new(b).color(th().dim).size(15.0));
            ui.add_space(20.0);
        };
        let close = |ui: &Ui| ui.ctx().send_viewport_cmd(egui::ViewportCommand::Close);
        if !self.started {
            let updating = install && os::installed();
            match (install, updating) {
                (true, false) => head(ui, "Install OpenVB", "It takes a few seconds and doesn't need an admin password."),
                (true, true) => head(ui, "Update OpenVB", "Your settings and presets stay as they are."),
                _ => head(ui, "Remove OpenVB?", "Windows gets its own speakers and mic back. Recordings are always kept."),
            }
            if install {
                check(ui, &mut self.options.desktop, "Add a desktop shortcut");
                if !updating {
                    check(ui, &mut self.options.startup, "Start with Windows");
                }
                ui.add_space(10.0);
                ui.label(egui::RichText::new(format!("Version {}", env!("CARGO_PKG_VERSION"))).color(th().dim).size(13.0));
            } else {
                check(ui, &mut self.options.settings, "Delete my settings and presets too");
            }
            buttons(ui, |ui| {
                let (name, color) = match (install, updating) {
                    (true, false) => ("Install", th().accent),
                    (true, true) => ("Update", th().accent),
                    _ => ("Remove", th().hot),
                };
                if toggle(ui, vec2(140.0, 38.0), name, true, color).clicked() {
                    self.go(ui.ctx());
                }
                if toggle(ui, vec2(90.0, 38.0), "Cancel", false, color).clicked() {
                    close(ui);
                }
            });
            return;
        }
        let (at, now, end) = {
            let p = self.progress.lock().unwrap();
            (p.at, p.now.clone(), p.end.clone())
        };
        let dt = ui.input(|i| i.stable_dt).min(0.1);
        self.shown = (self.shown + dt * 1.1).min(at);
        match end {
            Some(Err(e)) => {
                head(ui, "That didn't work", &e);
                buttons(ui, |ui| {
                    if toggle(ui, vec2(140.0, 38.0), "Try again", true, th().accent).clicked() {
                        self.go(ui.ctx());
                    }
                    if toggle(ui, vec2(90.0, 38.0), "Close", false, th().accent).clicked() {
                        close(ui);
                    }
                });
            }
            Some(Ok(())) if self.shown >= 0.999 => {
                if install {
                    head(ui, "OpenVB is ready", "Find it any time in the Start menu. The first time it opens, it walks you through setting up your headset and mic.");
                } else {
                    head(ui, "OpenVB is removed", "Thanks for trying it.");
                }
                buttons(ui, |ui| {
                    if install && toggle(ui, vec2(140.0, 38.0), "Open OpenVB", true, th().accent).clicked() {
                        os::open();
                        close(ui);
                    }
                    if toggle(ui, vec2(90.0, 38.0), "Close", !install, th().accent).clicked() {
                        close(ui);
                    }
                });
            }
            _ => {
                head(ui, if install { "Installing" } else { "Removing" }, &now);
                let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 8.0), Sense::hover());
                ui.painter().rect_filled(r, 4.0, th().unlit);
                ui.painter().rect_filled(r.with_max_x(r.left() + r.width() * self.shown.max(0.03)), 4.0, th().accent);
                ui.ctx().request_repaint();
            }
        }
    }
}

fn check(ui: &mut Ui, v: &mut bool, name: &str) {
    crate::settings::switch_line(ui, v, name);
}

fn buttons(ui: &mut Ui, add: impl FnOnce(&mut Ui)) {
    let r = ui.max_rect();
    let foot = Rect::from_min_max(pos2(r.left(), r.bottom() - 40.0), r.max);
    let mut b = ui.new_child(egui::UiBuilder::new().id_salt("foot").max_rect(foot));
    b.with_layout(egui::Layout::right_to_left(egui::Align::Center), add);
}

impl eframe::App for Setup {
    fn ui(&mut self, ui: &mut Ui, _: &mut eframe::Frame) {
        // Windows only says whether it's light or dark once the window is up.
        let now = self.config.theme(ui.ctx().system_theme() == Some(egui::Theme::Light));
        if now != self.theme {
            self.theme = now;
            theme::apply(ui.ctx(), now, theme::BLUE);
        }
        let r = ui.max_rect();
        let side = r.with_max_x(r.left() + 250.0);
        let blue = Color32::from_rgb(0x1f, 0x6f, 0xd1);
        ui.painter().rect_filled(r, 0.0, th().bg);
        ui.painter().rect_filled(side, 0.0, blue);
        frame::drag_area(ui);
        // The panel is the logo's own blue, so the faders stand on it with no box around them.
        egui::Image::new(&self.logo).paint_at(ui, Rect::from_center_size(side.center() - vec2(0.0, 28.0), vec2(150.0, 150.0)));
        ui.painter().text(side.center() + vec2(0.0, 72.0), egui::Align2::CENTER_CENTER, "OpenVB", bold(28.0), Color32::WHITE);
        ui.painter().text(side.center() + vec2(0.0, 98.0), egui::Align2::CENTER_CENTER, "Audio mixer", plain(15.0), Color32::from_rgb(0xdb, 0xe9, 0xf9));
        let bar = Rect::from_min_max(pos2(side.right(), r.top()), pos2(r.right(), r.top() + 48.0));
        let mut top = ui.new_child(egui::UiBuilder::new().id_salt("bar").max_rect(bar));
        top.with_layout(egui::Layout::right_to_left(egui::Align::Center), frame::close_button);
        let mut page =
            ui.new_child(egui::UiBuilder::new().id_salt("page").max_rect(Rect::from_min_max(pos2(side.right() + 36.0, r.top() + 72.0), r.max - vec2(32.0, 28.0))));
        self.page(&mut page);
        frame::outline(ui.ctx());
    }
}

#[cfg(windows)]
mod os {
    use super::{Options, Report};
    use crate::shell;
    use std::path::{Path, PathBuf};
    use windows::core::{Interface, GUID, HSTRING, PCWSTR};
    use windows::Win32::System::Com::{CoCreateInstance, CoTaskMemFree, IPersistFile, CLSCTX_INPROC_SERVER};
    use windows::Win32::System::Registry::{RegDeleteTreeW, RegSetKeyValueW, HKEY_CURRENT_USER, REG_DWORD, REG_SZ};
    use windows::Win32::UI::Shell::{
        FOLDERID_Desktop, FOLDERID_LocalAppData, FOLDERID_Programs, FOLDERID_RoamingAppData, IShellLinkW, SHGetKnownFolderPath, ShellLink, KF_FLAG_DEFAULT,
    };

    const ENTRY: &str = r"Software\Microsoft\Windows\CurrentVersion\Uninstall\OpenVB";
    const FILES: [(&str, &str); 4] = [
        ("LICENSE", include_str!("../LICENSE")),
        ("README.md", include_str!("../README.md")),
        ("FONT-LICENSE.txt", include_str!("../assets/FONT-LICENSE.txt")),
        ("NOISE-MODELS.txt", include_str!("../assets/noise/README.txt")),
    ];

    fn folder(id: &GUID) -> Result<PathBuf, String> {
        unsafe {
            let p = SHGetKnownFolderPath(id, KF_FLAG_DEFAULT, None).map_err(|e| e.message())?;
            let s = p.to_string().unwrap_or_default();
            CoTaskMemFree(Some(p.0.cast()));
            Ok(s.into())
        }
    }
    fn home() -> Result<PathBuf, String> {
        Ok(folder(&FOLDERID_LocalAppData)?.join("Programs").join("OpenVB"))
    }
    fn exe() -> Result<PathBuf, String> {
        Ok(home()?.join("openvb.exe"))
    }
    fn links() -> Result<[PathBuf; 2], String> {
        Ok([folder(&FOLDERID_Programs)?.join("OpenVB.lnk"), folder(&FOLDERID_Desktop)?.join("OpenVB.lnk")])
    }

    pub fn installed() -> bool {
        exe().is_ok_and(|e| e.exists())
    }

    pub fn is_installed_copy() -> bool {
        match (std::env::current_exe(), exe()) {
            (Ok(me), Ok(e)) => me.to_string_lossy().to_lowercase() == e.to_string_lossy().to_lowercase(),
            _ => false,
        }
    }
    pub fn open() {
        if let Ok(e) = exe() {
            let _ = std::process::Command::new(e).spawn();
        }
    }

    fn shortcut(at: &Path, to: &Path) -> Result<(), String> {
        unsafe {
            let link: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER).map_err(|e| e.message())?;
            link.SetPath(&HSTRING::from(to)).map_err(|e| e.message())?;
            link.SetDescription(&HSTRING::from("OpenVB audio mixer")).map_err(|e| e.message())?;
            link.cast::<IPersistFile>().and_then(|f| f.Save(&HSTRING::from(at), true)).map_err(|e| e.message())
        }
    }

    fn entry(name: &str, value: &str) {
        let v: Vec<u16> = value.encode_utf16().chain([0]).collect();
        unsafe {
            let _ = RegSetKeyValueW(HKEY_CURRENT_USER, &HSTRING::from(ENTRY), &HSTRING::from(name), REG_SZ.0, Some(v.as_ptr().cast()), v.len() as u32 * 2);
        }
    }
    fn entry_number(name: &str, v: u32) {
        unsafe {
            let _ = RegSetKeyValueW(HKEY_CURRENT_USER, &HSTRING::from(ENTRY), &HSTRING::from(name), REG_DWORD.0, Some((&v as *const u32).cast()), 4);
        }
    }

    pub fn install(o: Options, say: Report) -> Result<(), String> {
        let _ = wasapi::initialize_mta();
        // Closing the polite way hands the speakers and mic back to Windows first.
        say(0.2, "Closing OpenVB if it's open");
        shell::ask_to_quit();
        say(0.5, "Copying files");
        let (dir, to) = (home()?, exe()?);
        std::fs::create_dir_all(&dir).map_err(|e| format!("Couldn't create the folder. {e}"))?;
        let me = std::env::current_exe().map_err(|e| e.to_string())?;
        if me != to {
            // Copy beside it, then swap, so a failed copy never leaves half an app.
            let new = dir.join("openvb.new");
            std::fs::copy(&me, &new).map_err(|e| format!("Couldn't copy the app. {e}"))?;
            std::fs::rename(&new, &to).map_err(|_| "OpenVB is still open. Quit it from the icon next to the clock, then try again.".to_string())?;
        }
        for (name, text) in FILES {
            let _ = std::fs::write(dir.join(name), text);
        }
        // Left over from the older installer.
        let _ = std::fs::remove_file(dir.join("uninstall.exe"));
        say(0.75, "Adding shortcuts");
        let [start, desktop] = links()?;
        shortcut(&start, &to)?;
        if o.desktop {
            let _ = shortcut(&desktop, &to);
        }
        say(0.9, "Finishing up");
        let path = to.display().to_string();
        entry("DisplayName", "OpenVB");
        entry("DisplayVersion", env!("CARGO_PKG_VERSION"));
        entry("DisplayIcon", &path);
        entry("Publisher", "FerraroGage");
        entry("URLInfoAbout", "https://github.com/FerraroGage/OpenVB");
        entry("InstallLocation", &dir.display().to_string());
        entry("UninstallString", &format!("\"{path}\" --uninstall"));
        entry("QuietUninstallString", &format!("\"{path}\" --uninstall --silent"));
        entry_number("NoModify", 1);
        entry_number("NoRepair", 1);
        entry_number("EstimatedSize", (std::fs::metadata(&to).map(|m| m.len()).unwrap_or(0) / 1024) as u32);
        // If it already starts with Windows from somewhere else, start this copy instead.
        if o.startup || shell::starts_with_windows() {
            shell::start_with_windows_from(&to);
        }
        Ok(())
    }

    /// Windows won't delete a program that's running, so carry on from a copy in the temp folder.
    pub fn moved_aside() -> bool {
        let (Ok(me), Ok(dir)) = (std::env::current_exe(), home()) else { return false };
        if !me.starts_with(&dir) {
            return false;
        }
        let aside = std::env::temp_dir().join("OpenVB-remove.exe");
        if std::fs::copy(&me, &aside).is_err() {
            return false;
        }
        let mut c = std::process::Command::new(&aside);
        c.args(std::env::args().skip(1));
        // Don't wait for it: it can't delete this file until this copy has closed.
        c.spawn().is_ok()
    }

    pub fn uninstall(o: Options, say: Report) -> Result<(), String> {
        let _ = wasapi::initialize_mta();
        say(0.3, "Closing OpenVB if it's open");
        shell::ask_to_quit();
        say(0.6, "Removing files");
        let (dir, app) = (home()?, exe()?);
        if app.exists() {
            // The copy that started this one may still be closing.
            let gone = (0..50).any(|_| {
                std::fs::remove_file(&app).is_ok() || {
                    std::thread::sleep(std::time::Duration::from_millis(100));
                    false
                }
            });
            if !gone {
                return Err("OpenVB is still open. Quit it from the icon next to the clock, then try again.".into());
            }
        }
        for (name, _) in FILES {
            let _ = std::fs::remove_file(dir.join(name));
        }
        let _ = std::fs::remove_file(dir.join("uninstall.exe"));
        // Only goes if it's empty.
        let _ = std::fs::remove_dir(&dir);
        say(0.85, "Removing shortcuts");
        for l in links()? {
            let _ = std::fs::remove_file(l);
        }
        shell::start_with_windows(false);
        unsafe {
            let _ = RegDeleteTreeW(HKEY_CURRENT_USER, PCWSTR(HSTRING::from(ENTRY).as_ptr()));
        }
        if o.settings {
            let data = folder(&FOLDERID_RoamingAppData)?.join("OpenVB");
            for f in ["settings.json", "settings.tmp"] {
                let _ = std::fs::remove_file(data.join(f));
            }
            for e in std::fs::read_dir(data.join("presets")).into_iter().flatten().flatten() {
                if e.path().extension().is_some_and(|x| x == "json") {
                    let _ = std::fs::remove_file(e.path());
                }
            }
            let _ = std::fs::remove_dir(data.join("presets"));
            let _ = std::fs::remove_dir(data);
        }
        Ok(())
    }
}

#[cfg(not(windows))]
mod os {
    use super::{Options, Report};
    pub fn installed() -> bool {
        std::env::args().any(|a| a == "--update")
    }
    pub fn is_installed_copy() -> bool {
        true
    }
    pub fn open() {}
    pub fn moved_aside() -> bool {
        false
    }
    pub fn install(_: Options, say: Report) -> Result<(), String> {
        for (at, n) in [(0.2, "Closing OpenVB if it's open"), (0.5, "Copying files"), (0.75, "Adding shortcuts"), (0.9, "Finishing up")] {
            say(at, n);
            std::thread::sleep(std::time::Duration::from_millis(500));
        }
        Ok(())
    }
    pub fn uninstall(o: Options, say: Report) -> Result<(), String> {
        install(o, say)
    }
}
