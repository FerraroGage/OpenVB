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
mod scenes;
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
mod widgets;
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
    // Sound first. Opening the window takes far longer, and nobody should have to wait for it to be heard.
    let shared = std::sync::Arc::new(engine::Shared::default());
    shared.visible.store(true, std::sync::atomic::Ordering::Relaxed);
    config.apply(&shared);
    ai::look(&shared);
    let engine = engine::Engine::start(shared);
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
    eframe::run_native("OpenVB", options, Box::new(|cc| Ok(Box::new(ui::Window::new(cc, engine, config)))))
}
