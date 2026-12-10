//! dnp — Dude's NotePad.

mod app;
mod appearance;
mod backup;
mod editor;
mod settings;
mod wayland_dnd;

use std::path::PathBuf;

/// Shown in the title bar and the About dialog.
pub const APP_TITLE: &str = "dnp - Dude's Notepad";

fn main() -> anyhow::Result<()> {
    env_logger::init();

    let files: Vec<PathBuf> = std::env::args_os().skip(1).map(PathBuf::from).collect();

    let options = eframe::NativeOptions {
        viewport: eframe::egui::ViewportBuilder::default()
            .with_title(APP_TITLE)
            .with_app_id("dnp")
            .with_inner_size([1100.0, 750.0])
            .with_icon(
                eframe::icon_data::from_png_bytes(include_bytes!("../../../assets/dnp.png"))
                    .expect("built-in icon is a valid PNG"),
            ),
        ..Default::default()
    };

    eframe::run_native(
        "dnp",
        options,
        Box::new(move |cc| Ok(Box::new(app::DnpApp::new(cc, files)))),
    )
    .map_err(|e| anyhow::anyhow!("failed to start dnp: {e}"))
}
