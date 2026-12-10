//! The Encoding menu: reading a file in another encoding, and choosing the
//! encoding the next save writes.

use dnp_core::encoding::{CHOICES, TextEncoding};
use eframe::egui::{self, RichText};

use super::DnpApp;

/// The Unicode forms offered under Convert to, with and without a BOM.
const UNICODE: &[(&str, bool, &str)] = &[
    ("UTF-8", false, "UTF-8"),
    ("UTF-8", true, "UTF-8 with BOM"),
    ("UTF-16LE", true, "UTF-16 LE with BOM"),
    ("UTF-16BE", true, "UTF-16 BE with BOM"),
    ("UTF-16LE", false, "UTF-16 LE"),
    ("UTF-16BE", false, "UTF-16 BE"),
];

impl DnpApp {
    pub(super) fn encoding_menu(&mut self, ui: &mut egui::Ui) {
        let i = self.active;
        let doc = &self.tabs[i].doc;
        let current = doc.encoding;
        ui.label(RichText::new(format!("Saving as {}", current.label())).weak());
        ui.separator();

        let can_reopen = doc.path().is_some() && !doc.is_modified() && doc.is_ready();
        let mut reopen = None;
        ui.add_enabled_ui(can_reopen, |ui| {
            ui.menu_button("Reopen with Encoding", |ui| {
                for (group, names) in CHOICES {
                    ui.menu_button(*group, |ui| {
                        for name in *names {
                            let e = TextEncoding::by_name(name, false).expect("known label");
                            let on = doc.file_encoding().encoding == e.encoding;
                            if ui.selectable_label(on, *name).clicked() {
                                reopen = Some(e);
                                ui.close();
                            }
                        }
                    });
                }
            })
            .response
            .on_disabled_hover_text("Save or undo your changes first");
        });

        let mut convert = None;
        ui.menu_button("Convert to", |ui| {
            for &(name, bom, label) in UNICODE {
                let e = TextEncoding::by_name(name, bom).expect("known label");
                if ui.selectable_label(current == e, label).clicked() {
                    convert = Some(e);
                    ui.close();
                }
            }
            ui.separator();
            for (group, names) in &CHOICES[1..] {
                ui.menu_button(*group, |ui| {
                    for name in *names {
                        let e = TextEncoding::by_name(name, false).expect("known label");
                        if ui.selectable_label(current == e, *name).clicked() {
                            convert = Some(e);
                            ui.close();
                        }
                    }
                });
            }
        })
        .response
        .on_hover_text("The text stays as it is; the next save writes it in this encoding");

        if let Some(e) = reopen {
            self.reload_as(i, e);
        }
        if let Some(e) = convert {
            self.tabs[i].doc.encoding = e;
            self.notify(format!("Saving converts the file to {}", e.label()));
        }
    }

    /// Tells about bytes that did not decode, right after opening.
    pub(super) fn report_decoding(&mut self, i: usize) {
        let doc = &self.tabs[i].doc;
        if doc.decoded_lossy() {
            let msg = format!(
                "Some bytes of {} are not valid {} and show as �; try Encoding → Reopen with Encoding",
                doc.display_name(),
                doc.file_encoding().encoding.name()
            );
            self.notify(msg);
        }
    }
}
