#![cfg_attr(windows, windows_subsystem = "windows")]
#[cfg_attr(windows, path = "backend_win.rs")]
#[cfg_attr(not(windows), path = "backend_sim.rs")]
mod backend;
mod config;
mod console;
mod dsp;
mod engine;
mod extra;
mod fx;
mod link;
mod resample;
mod settings;
mod shell;
mod theme;
mod ui;
mod wiring;

fn main() -> eframe::Result {
    if std::env::args().any(|a| a == "--quit") {
        shell::ask_to_quit();
        return Ok(());
    }
    // Opening it twice would fight over the same devices, so show the one already running.
    if shell::show() {
        return Ok(());
    }
    let (size, min) = ui::window_size(&config::Config::load(), false);
    let options = eframe::NativeOptions {
        viewport: eframe::egui::ViewportBuilder::default()
            .with_icon(eframe::icon_data::from_png_bytes(include_bytes!("../assets/icon.png")).unwrap())
            .with_title("OpenVB")
            .with_inner_size(size)
            .with_min_inner_size(min),
        ..Default::default()
    };
    eframe::run_native("OpenVB", options, Box::new(|cc| Ok(Box::new(ui::Window::new(cc)))))
}
