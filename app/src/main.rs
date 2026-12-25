#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod animate;
mod app;
mod media;
mod pipe;
mod theme;
mod ui;

use app::SequenceFxApp;

fn main() -> eframe::Result {
    if std::env::args().any(|arg| arg == "--version") {
        println!("SequenceFX {}", env!("CARGO_PKG_VERSION"));
        return Ok(());
    }
    let options = eframe::NativeOptions {
        renderer: eframe::Renderer::Glow,
        viewport: eframe::egui::ViewportBuilder::default()
            .with_title("SequenceFX · 序列帧特效库")
            .with_inner_size([1280.0, 800.0])
            .with_min_inner_size([900.0, 620.0]),
        ..Default::default()
    };
    eframe::run_native(
        "SequenceFX",
        options,
        Box::new(|cc| Ok(Box::new(SequenceFxApp::new(cc)))),
    )
}
