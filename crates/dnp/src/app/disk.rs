//! Noticing files changed by other programs, and reloading them.

use std::time::{Duration, Instant};

use dnp_core::{DiskState, Document};
use eframe::egui::{self, RichText};

use super::DnpApp;

/// How often open files are checked (one `stat` per file).
pub const DISK_CHECK: Duration = Duration::from_secs(2);

impl DnpApp {
    /// Checks every open file now and then; reloads or flags changed ones.
    pub(super) fn check_disk(&mut self, ctx: &egui::Context) {
        if self.last_disk_check.elapsed() < DISK_CHECK {
            ctx.request_repaint_after(DISK_CHECK.saturating_sub(self.last_disk_check.elapsed()));
            return;
        }
        self.last_disk_check = Instant::now();
        ctx.request_repaint_after(DISK_CHECK);
        for i in 0..self.tabs.len() {
            let tab = &mut self.tabs[i];
            if tab.disk_notice.is_some() {
                continue;
            }
            match tab.doc.disk_state() {
                DiskState::Same => {}
                DiskState::Changed if self.settings.auto_reload && !tab.doc.is_modified() => {
                    self.reload(i)
                }
                state => tab.disk_notice = Some(state),
            }
        }
    }

    /// Re-reads tab `i` from disk, keeping the view (and following the end
    /// of the file if the cursor was there, like `tail -f`).
    pub(super) fn reload(&mut self, i: usize) {
        let repaint = self.repaint_fn();
        let tab = &mut self.tabs[i];
        let Some(path) = tab.doc.path().map(ToOwned::to_owned) else {
            return;
        };
        match Document::open_with_notify(&path, repaint) {
            Ok(doc) => {
                let at_end = tab.view.cursor == tab.doc.len() && !tab.doc.is_empty();
                let (cursor, top) = (tab.view.cursor, tab.view.top_line());
                tab.doc = doc;
                tab.syntax = None; // rebuilt for the new text
                tab.disk_notice = None;
                tab.view.restore(cursor.min(tab.doc.len()), top);
                if at_end {
                    let end = tab.doc.len();
                    tab.view.select(end..end);
                }
                let name = tab.doc.display_name();
                self.notify(format!("Reloaded {name}"));
            }
            Err(e) => {
                tab.disk_notice = None;
                tab.doc.accept_disk_state();
                self.notify(e.to_string());
            }
        }
    }

    /// The bar above the editor asking what to do about a changed file.
    pub(super) fn disk_bar(&mut self, ui: &mut egui::Ui) {
        let i = self.active;
        let Some(state) = self.tabs[i].disk_notice else {
            return;
        };
        let name = self.tabs[i].doc.display_name();
        let modified = self.tabs[i].doc.is_modified();
        let mut action = None;
        egui::Panel::top("disk-notice").show(ui, |ui| {
            ui.horizontal(|ui| {
                let warn = egui::Color32::from_rgb(230, 160, 60);
                match state {
                    DiskState::Changed => {
                        let mut text = format!("\"{name}\" was changed by another program.");
                        if modified {
                            text.push_str(" Reloading discards your unsaved changes.");
                        }
                        ui.label(RichText::new(text).color(warn));
                        if ui.button("Reload").clicked() {
                            action = Some("reload");
                        }
                        if ui.button("Keep mine").clicked() {
                            action = Some("keep");
                        }
                        ui.checkbox(&mut self.settings.auto_reload, "Always reload unmodified files")
                            .on_hover_text("Reload silently when there are no unsaved changes; follows the end of the file if the cursor is there");
                    }
                    DiskState::Missing | DiskState::Same => {
                        ui.label(RichText::new(format!("\"{name}\" no longer exists on disk.")).color(warn));
                        if ui.button("Keep open").on_hover_text("Saving writes it again").clicked() {
                            action = Some("keep");
                        }
                        if ui.button("Close").clicked() {
                            action = Some("close");
                        }
                    }
                }
            });
        });
        match action {
            Some("reload") => self.reload(i),
            Some("keep") => {
                let tab = &mut self.tabs[i];
                tab.disk_notice = None;
                tab.doc.accept_disk_state();
            }
            Some("close") => {
                self.tabs[i].disk_notice = None;
                self.tabs[i].doc.accept_disk_state();
                self.request_close(i);
            }
            _ => {}
        }
    }
}
