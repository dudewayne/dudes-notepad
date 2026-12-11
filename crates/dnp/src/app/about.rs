//! Help → About dnp.

use crate::i18n::tr;
use eframe::egui;

use super::DnpApp;

const ICON_PNG: &[u8] = include_bytes!("../../../../assets/dnp.png");
const ICON_SIZE: f32 = 96.0;

impl DnpApp {
    pub(super) fn about_dialog(&mut self, ctx: &egui::Context) {
        if !self.about_open {
            return;
        }
        let icon = self
            .about_icon
            .get_or_insert_with(|| load_icon(ctx))
            .clone();
        let mut close = false;
        let modal = egui::Modal::new(egui::Id::unique("about-dnp")).show(ctx, |ui| {
            ui.set_width(340.0);
            ui.vertical_centered(|ui| {
                if let Some(icon) = &icon {
                    ui.add(egui::Image::new((
                        icon.id(),
                        egui::vec2(ICON_SIZE, ICON_SIZE),
                    )));
                }
                ui.heading(crate::APP_TITLE);
                ui.label(
                    egui::RichText::new(tr!(
                        "Version {version}",
                        version = env!("CARGO_PKG_VERSION")
                    ))
                    .strong(),
                );
                ui.add_space(6.0);
                ui.label(tr!(
                    "Fast Notepad++-style text editor for Linux that opens huge files instantly"
                ));
                ui.add_space(6.0);
                ui.hyperlink_to(tr!("Source code on GitHub"), env!("CARGO_PKG_REPOSITORY"));
                ui.label(
                    egui::RichText::new(tr!(
                        "{license} license",
                        license = env!("CARGO_PKG_LICENSE")
                    ))
                    .weak(),
                );
                ui.add_space(8.0);
                close = ui.button(tr!("Close")).clicked();
            });
        });
        if close || modal.should_close() {
            self.about_open = false;
            self.tab().view.focus();
        }
    }
}

/// The app icon as a texture; `None` if the PNG cannot be decoded.
fn load_icon(ctx: &egui::Context) -> Option<egui::TextureHandle> {
    let icon = eframe::icon_data::from_png_bytes(ICON_PNG).ok()?;
    let image = egui::ColorImage::from_rgba_unmultiplied(
        [icon.width as usize, icon.height as usize],
        &icon.rgba,
    );
    Some(ctx.load_texture("dnp-icon", image, egui::TextureOptions::LINEAR))
}
