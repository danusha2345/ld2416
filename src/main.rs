//! LD2416 GUI — приборная панель для радара присутствия HLK-LD2416.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod app;
mod protocol;
mod serial;

fn main() -> eframe::Result<()> {
    let opts = eframe::NativeOptions {
        viewport: eframe::egui::ViewportBuilder::default()
            .with_inner_size([980.0, 720.0])
            .with_min_inner_size([720.0, 520.0])
            .with_title("LD2416 — радар присутствия"),
        ..Default::default()
    };
    eframe::run_native(
        "LD2416",
        opts,
        Box::new(|_cc| Ok(Box::<app::App>::default())),
    )
}
