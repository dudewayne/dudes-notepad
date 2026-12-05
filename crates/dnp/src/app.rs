//! The egui application shell: menu, tabs, read-only viewer, status bar.

use std::path::PathBuf;
use std::time::Duration;

use dnp_core::Document;
use eframe::egui::{self, Color32, RichText, TextStyle};

/// Longest slice of a single line that gets rendered. Keeps one huge line
/// (minified JSON, binary junk) from freezing the frame.
const MAX_LINE_BYTES: usize = 4096;

pub struct DnpApp {
    docs: Vec<Document>,
    active: usize,
    error: Option<String>,
    /// Last title sent to the window; resending every frame forces repaints.
    title: String,
}

impl DnpApp {
    pub fn new(files: Vec<PathBuf>) -> Self {
        let mut app = Self {
            docs: Vec::new(),
            active: 0,
            error: None,
            title: String::new(),
        };
        for f in files {
            app.open(f);
        }
        if app.docs.is_empty() {
            app.docs.push(Document::new_empty());
        }
        app
    }

    fn open(&mut self, path: PathBuf) {
        match Document::open(&path) {
            Ok(doc) => {
                // Replace an untouched "new 1" tab, like Notepad++ does.
                if self.docs.len() == 1 && self.docs[0].path().is_none() && self.docs[0].is_empty()
                {
                    self.docs.clear();
                }
                self.docs.push(doc);
                self.active = self.docs.len() - 1;
            }
            Err(e) => self.error = Some(e.to_string()),
        }
    }

    fn open_dialog(&mut self) {
        // Blocking portal dialog; fine for now, move off the UI thread later.
        if let Some(paths) = rfd::FileDialog::new().pick_files() {
            for p in paths {
                self.open(p);
            }
        }
    }

    fn close(&mut self, i: usize) {
        self.docs.remove(i);
        if self.docs.is_empty() {
            self.docs.push(Document::new_empty());
        }
        self.active = self.active.min(self.docs.len() - 1);
    }

    fn menu_bar(&mut self, ui: &mut egui::Ui) {
        egui::MenuBar::new().ui(ui, |ui| {
            ui.menu_button("File", |ui| {
                if ui.button("New").clicked() {
                    self.docs.push(Document::new_empty());
                    self.active = self.docs.len() - 1;
                }
                if ui.button("Open…").clicked() {
                    self.open_dialog();
                }
                if ui.button("Close").clicked() {
                    self.close(self.active);
                }
                ui.separator();
                if ui.button("Exit").clicked() {
                    ui.ctx().send_viewport_cmd(egui::ViewportCommand::Close);
                }
            });
            ui.menu_button("Help", |ui| {
                ui.label(format!("dnp {}", env!("CARGO_PKG_VERSION")));
            });
        });
    }

    fn tab_bar(&mut self, ui: &mut egui::Ui) {
        let mut close = None;
        ui.horizontal_wrapped(|ui| {
            for (i, doc) in self.docs.iter().enumerate() {
                ui.selectable_value(&mut self.active, i, doc.display_name());
                if ui.small_button("×").on_hover_text("Close").clicked() {
                    close = Some(i);
                }
                ui.separator();
            }
        });
        if let Some(i) = close {
            self.close(i);
        }
    }

    fn status_bar(&self, ui: &mut egui::Ui) {
        let doc = &self.docs[self.active];
        let lines = doc.lines();
        ui.horizontal(|ui| {
            if let Some(err) = &self.error {
                ui.label(RichText::new(err).color(Color32::LIGHT_RED));
                ui.separator();
            }
            ui.label(
                doc.path()
                    .map_or("unsaved".into(), |p| p.display().to_string()),
            );
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.label(doc.encoding.label());
                ui.separator();
                ui.label(doc.line_ending.label());
                ui.separator();
                if lines.is_done() {
                    ui.label(format!("lines: {}", lines.line_count()));
                } else {
                    ui.label(format!(
                        "indexing… {:.0}% ({} lines)",
                        lines.progress() * 100.0,
                        lines.line_count()
                    ));
                }
                ui.separator();
                ui.label(format!("length: {}", human_size(doc.len())));
            });
        });
    }

    /// Read-only viewport: only the visible rows are fetched and drawn.
    /// TODO(step 2): replace with a custom editor widget. `show_rows` scrolls
    /// in f32 pixels, which loses precision past a few million lines.
    fn text_view(&self, ui: &mut egui::Ui) {
        let doc = &self.docs[self.active];
        let total = doc.lines().line_count();
        let row_h = ui.text_style_height(&TextStyle::Monospace);
        let gutter_digits = total.max(1).ilog10() as usize + 1;

        egui::ScrollArea::both()
            .auto_shrink(false)
            .id_salt(self.active)
            .show_rows(ui, row_h, total, |ui, rows| {
                ui.spacing_mut().item_spacing.x = 12.0;
                for i in rows {
                    let Some(bytes) = doc.line_bytes(i, MAX_LINE_BYTES) else {
                        break;
                    };
                    let text = String::from_utf8_lossy(&bytes).replace('\t', "    ");
                    ui.horizontal(|ui| {
                        ui.label(
                            RichText::new(format!("{:>gutter_digits$}", i + 1))
                                .monospace()
                                .color(Color32::GRAY),
                        );
                        ui.add(egui::Label::new(RichText::new(text).monospace()).extend());
                    });
                }
            });
    }
}

impl eframe::App for DnpApp {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let title = format!("{} - dnp", self.docs[self.active].display_name());
        if title != self.title {
            ui.ctx()
                .send_viewport_cmd(egui::ViewportCommand::Title(title.clone()));
            self.title = title;
        }

        egui::Panel::top("menu").show(ui, |ui| self.menu_bar(ui));
        egui::Panel::top("tabs").show(ui, |ui| self.tab_bar(ui));
        egui::Panel::bottom("status").show(ui, |ui| self.status_bar(ui));
        egui::CentralPanel::default().show(ui, |ui| self.text_view(ui));

        if !self.docs[self.active].lines().is_done() {
            ui.ctx().request_repaint_after(Duration::from_millis(100));
        }
    }
}

fn human_size(bytes: usize) -> String {
    const UNITS: [&str; 5] = ["B", "KiB", "MiB", "GiB", "TiB"];
    let mut v = bytes as f64;
    let mut u = 0;
    while v >= 1024.0 && u < UNITS.len() - 1 {
        v /= 1024.0;
        u += 1;
    }
    if u == 0 {
        format!("{bytes} B")
    } else {
        format!("{v:.1} {}", UNITS[u])
    }
}
