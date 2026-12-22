#![cfg_attr(windows, windows_subsystem = "windows")]
#[cfg_attr(windows, path = "backend_win.rs")]
#[cfg_attr(not(windows), path = "backend_sim.rs")]
mod backend;
mod config;
mod console;
mod dsp;
mod engine;
mod eq;
mod extra;
mod frame;
mod fx;
mod icons;
mod link;
mod media;
mod panes;
mod playing;
mod resample;
mod settings;
mod setup;
mod shell;
mod theme;
mod ui;
mod update;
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
    let (size, min) = ui::window_size(&config, false, &panes::docked(&config));
    let options = eframe::NativeOptions {
        viewport: eframe::egui::ViewportBuilder::default()
            .with_icon(eframe::icon_data::from_png_bytes(include_bytes!("../assets/icon.png")).unwrap())
            .with_title("OpenVB")
            // The app draws its own title bar.
            .with_decorations(false)
            .with_inner_size(size)
            .with_min_inner_size(min),
        // Several windows would each wait their turn for the screen. The app paces itself instead.
        glow_options: eframe::egui_glow::GlowConfiguration { vsync: false, ..Default::default() },
        ..Default::default()
    };
    eframe::run_native("OpenVB", options, Box::new(|cc| Ok(Box::new(ui::Window::new(cc)))))
}
