#![cfg_attr(windows, windows_subsystem = "windows")]
mod ai;
#[cfg_attr(windows, path = "backend_win.rs")]
#[cfg_attr(not(windows), path = "backend_sim.rs")]
mod backend;
mod config;
mod console;
mod dock;
mod dsp;
mod editor;
mod engine;
mod eq;
mod extra;
mod frame;
mod fx;
mod icons;
mod link;
mod media;
mod playing;
mod resample;
mod settings;
mod setup;
mod shell;
mod sound;
mod studio;
mod theme;
mod ui;
mod update;
mod voice;
mod welcome;
mod wiring;

fn main() -> eframe::Result {
    if std::env::args().any(|a| a == "--quit") {
        shell::ask_to_quit();
        return Ok(());
    }
    if let Some(job) = setup::wanted() {
        return setup::run(job);
    }
    // Opening it twice would fight over the same devices, so show the one already running.
    if shell::show() {
        return Ok(());
    }
    let config = config::Config::load();
    let (size, min) = ui::window_size(&config);
    let options = eframe::NativeOptions {
        viewport: eframe::egui::ViewportBuilder::default()
            .with_icon(eframe::icon_data::from_png_bytes(include_bytes!("../assets/icon.png")).unwrap())
            .with_title("OpenVB")
            // The app draws its own title bar.
            .with_decorations(false)
            .with_inner_size(size)
            .with_min_inner_size(min),
        ..Default::default()
    };
    eframe::run_native("OpenVB", options, Box::new(|cc| Ok(Box::new(ui::Window::new(cc)))))
}
