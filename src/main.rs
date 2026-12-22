#![cfg_attr(windows, windows_subsystem = "windows")]
#[cfg_attr(windows, path = "backend_win.rs")]
#[cfg_attr(not(windows), path = "backend_sim.rs")]
mod backend;
mod config;
mod console;
mod dsp;
mod engine;
mod resample;
mod ui;

fn main() -> eframe::Result {
    let (size, min) = ui::window_size(&config::Config::load());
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
