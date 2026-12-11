//! Noticing files changed by other programs, and reloading them.

use crate::i18n::tr;
use std::time::{Duration, Instant};

use dnp_core::encoding::TextEncoding;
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
            // Text that was cut off only shows as lost once it is read, which
            // can be after "Keep mine": say so once more.
            if !tab.lost_warned && tab.doc.lost_text() {
                tab.lost_warned = true;
                if self.settings.auto_reload && !tab.doc.is_modified() {
                    self.reload(i);
                } else {
                    tab.disk_notice = Some(DiskState::Changed);
                }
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
        let encoding = self.tabs[i].doc.file_encoding();
        self.reload_as(i, encoding);
    }

    /// Re-reads tab `i` as `encoding`.
    pub(super) fn reload_as(&mut self, i: usize, encoding: TextEncoding) {
        let repaint = self.repaint_fn();
        let tab = &mut self.tabs[i];
        let Some(path) = tab.doc.path().map(ToOwned::to_owned) else {
            return;
        };
        match Document::open_as(&path, Some(encoding), repaint) {
            Ok(doc) => {
                let at_end = tab.view.cursor == tab.doc.len() && !tab.doc.is_empty();
                let (cursor, top) = (tab.view.cursor, tab.view.top_line());
                let marks = tab.doc.bookmarks().clone();
                tab.doc = doc;
                tab.doc.set_bookmarks(marks);
                tab.syntax = None; // rebuilt for the new text
                tab.disk_notice = None;
                tab.lost_warned = false;
                tab.view.restore(cursor.min(tab.doc.len()), top);
                if at_end {
                    let end = tab.doc.len();
                    tab.view.select(end..end);
                }
                let name = tab.doc.display_name();
                self.notify(tr!("Reloaded {name}", name = name));
                self.report_decoding(i);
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
        let lost = self.tabs[i].doc.lost_text();
        let mut action = None;
        egui::Panel::top("disk-notice").show(ui, |ui| {
            ui.horizontal(|ui| {
                let warn = super::warn_color(ui.visuals());
                match state {
                    DiskState::Changed => {
                        let mut text =
                            tr!("\"{name}\" was changed by another program.", name = name);
                        if lost {
                            text = tr!(
                                "\"{name}\" was cut short by another program: text past its new end now shows as NUL characters, and saving would write them.",
                                name = name
                            );
                        }
                        if modified {
                            text.push(' ');
                            text.push_str(tr!("Reloading discards your unsaved changes."));
                        }
                        ui.label(RichText::new(text).color(warn));
                        if ui.button(tr!("Reload")).clicked() {
                            action = Some("reload");
                        }
                        if ui.button(tr!("Keep mine")).clicked() {
                            action = Some("keep");
                        }
                        ui.checkbox(&mut self.settings.auto_reload, tr!("Always reload unmodified files"))
                            .on_hover_text(tr!("Reload silently when there are no unsaved changes; follows the end of the file if the cursor is there"));
                    }
                    DiskState::Missing | DiskState::Same => {
                        ui.label(
                            RichText::new(tr!("\"{name}\" no longer exists on disk.", name = name))
                                .color(warn),
                        );
                        if ui.button(tr!("Keep open")).on_hover_text(tr!("Saving writes it again")).clicked() {
                            action = Some("keep");
                        }
                        if ui.button(tr!("Close")).clicked() {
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
