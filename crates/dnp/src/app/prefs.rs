//! Settings → Preferences: every setting in one window. Changes apply at
//! once and are saved with the other settings.

use eframe::egui;

use super::DnpApp;
use crate::settings::{ThemeChoice, ZOOM_DEFAULT, ZOOM_MAX, ZOOM_MIN};

impl DnpApp {
    pub(super) fn preferences(&mut self, ctx: &egui::Context) {
        if !self.prefs_open {
            return;
        }
        let mut open = true;
        let mut close = false;
        egui::Window::new("Preferences")
            .open(&mut open)
            .collapsible(false)
            .resizable(false)
            .default_pos(ctx.content_rect().center() - egui::vec2(200.0, 180.0))
            .show(ctx, |ui| {
                let s = &mut self.settings;
                ui.heading("Appearance");
                egui::Grid::new("prefs-appearance")
                    .num_columns(2)
                    .spacing([16.0, 8.0])
                    .show(ui, |ui| {
                        ui.label("Theme:");
                        ui.horizontal(|ui| {
                            ui.radio_value(&mut s.theme, ThemeChoice::System, "Follow desktop")
                                .on_hover_text("Light or dark as the desktop prefers");
                            ui.radio_value(&mut s.theme, ThemeChoice::Light, "Light");
                            ui.radio_value(&mut s.theme, ThemeChoice::Dark, "Dark");
                        });
                        ui.end_row();

                        ui.label("Text zoom:");
                        ui.horizontal(|ui| {
                            let mut z = s.zoom;
                            let r = ui.add(
                                egui::Slider::new(&mut z, ZOOM_MIN..=ZOOM_MAX)
                                    .suffix("%")
                                    .step_by(1.0),
                            );
                            if r.changed() {
                                s.set_zoom(z.into());
                            }
                            if ui
                                .add_enabled(s.zoom != ZOOM_DEFAULT, egui::Button::new("Reset"))
                                .clicked()
                            {
                                s.zoom = ZOOM_DEFAULT;
                            }
                        });
                        ui.end_row();
                    });
                ui.label(
                    egui::RichText::new("Zoom also with Ctrl+mouse wheel or Ctrl+Plus/Minus.")
                        .weak(),
                );

                ui.add_space(8.0);
                ui.heading("Editing");
                ui.checkbox(&mut s.column_mode, "Column selection mode")
                    .on_hover_text("Plain drags and Shift+arrows select columns");
                ui.checkbox(&mut s.word_wrap, "Word wrap")
                    .on_hover_text("Wrap long lines at the window edge (View → Word Wrap, Alt+Z)");
                ui.checkbox(&mut s.smart_highlight, "Highlight other occurrences of a selected word")
                    .on_hover_text("Whole words, ignoring case, in the visible lines");

                ui.add_space(8.0);
                ui.heading("Startup");
                ui.checkbox(&mut s.allow_multiple_instances, "Allow more than one dnp window")
                    .on_hover_text(
                        "When off, opening a file while dnp runs adds it as a tab to the \
                         running window. dnp --new-instance always opens a new window.",
                    );

                ui.add_space(8.0);
                ui.heading("Files");
                let mut keep = !s.ask_to_save_on_exit;
                if ui
                    .checkbox(&mut keep, "Keep unsaved changes on exit")
                    .on_hover_text(
                        "Exit without asking to save: unsaved tabs come back unsaved on the next start",
                    )
                    .changed()
                {
                    s.ask_to_save_on_exit = !keep;
                }
                ui.checkbox(&mut s.auto_reload, "Reload files changed on disk without asking")
                    .on_hover_text("Only files without unsaved changes");

                ui.add_space(8.0);
                ui.separator();
                // Right-aligned, one row high (a bare right_to_left layout
                // would take the rest of the window's height).
                ui.allocate_ui_with_layout(
                    egui::vec2(ui.available_width(), 0.0),
                    egui::Layout::right_to_left(egui::Align::Center),
                    |ui| close = ui.button("Close").clicked(),
                );
            });
        if !open || close {
            self.prefs_open = false;
            self.tab().view.focus();
        }
    }
}
