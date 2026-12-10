//! dnp — Dude's Notepad.

mod app;
mod appearance;
mod backup;
mod desktop;
mod editor;
mod instance;
mod settings;
mod wayland_dnd;

use std::path::PathBuf;

/// Shown in the title bar and the About dialog.
pub const APP_TITLE: &str = "dnp - Dude's Notepad";

fn main() -> anyhow::Result<()> {
    env_logger::init();

    let mut new_instance = false;
    let mut files: Vec<PathBuf> = Vec::new();
    let mut options_done = false;
    for arg in std::env::args_os().skip(1) {
        match arg.to_str() {
            Some("--new-instance") if !options_done => new_instance = true,
            Some("--") if !options_done => options_done = true,
            _ => files.push(PathBuf::from(arg)),
        }
    }

    // A running dnp on this display opens the files instead, unless its
    // settings allow more than one window (then it declines).
    let socket = instance::socket_path();
    if !new_instance
        && let Some(socket) = &socket
        && instance::hand_over(socket, &files)
    {
        return Ok(());
    }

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
        Box::new(move |cc| Ok(Box::new(app::DnpApp::new(cc, files, socket)))),
    )
    .map_err(|e| anyhow::anyhow!("failed to start dnp: {e}"))
}
