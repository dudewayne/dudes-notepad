//! Settings → Preferences: every setting in one window. Changes apply at
//! once and are saved with the other settings.

use eframe::egui;

use super::DnpApp;
use crate::editor::Palette;
use crate::settings::{ColorItem, ThemeChoice, ZOOM_DEFAULT, ZOOM_MAX, ZOOM_MIN};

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
                ui.horizontal_top(|ui| {
                ui.vertical(|ui| {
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
                });
                // A vertical separator would stretch the window to the screen's height.
                    ui.add_space(24.0);
                ui.vertical(|ui| colors(ui, s));
                });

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

/// The Colors column: each editor colour with a picker and a Reset button.
/// Dark and light themes keep their own choices; this edits the one in use.
fn colors(ui: &mut egui::Ui, s: &mut crate::settings::Settings) {
    let dark = ui.visuals().dark_mode;
    ui.heading(if dark {
        "Colors (dark theme)"
    } else {
        "Colors (light theme)"
    });
    ui.label(egui::RichText::new("Dark and light themes keep their own colours.").weak());
    ui.add_space(4.0);
    let chosen = if dark {
        &mut s.colors_dark
    } else {
        &mut s.colors_light
    };
    let pal = Palette::new(ui.visuals(), chosen);
    egui::Grid::new("prefs-colors")
        .num_columns(3)
        .spacing([12.0, 6.0])
        .show(ui, |ui| {
            for item in ColorItem::ALL {
                ui.label(item.label()).on_hover_text(item.help());
                let mut c = pal.get(item);
                let picker = egui::color_picker::color_edit_button_srgba(
                    ui,
                    &mut c,
                    egui::color_picker::Alpha::OnlyBlend,
                );
                if picker.changed() {
                    chosen.insert(item.key().to_owned(), c.to_srgba_unmultiplied());
                }
                let changed = chosen.contains_key(item.key());
                if ui
                    .add_enabled(changed, egui::Button::new("Reset").small())
                    .on_hover_text("Back to the theme's colour")
                    .clicked()
                {
                    chosen.remove(item.key());
                }
                ui.end_row();
            }
        });
    ui.add_space(4.0);
    if ui
        .add_enabled(!chosen.is_empty(), egui::Button::new("Reset All Colors"))
        .clicked()
    {
        chosen.clear();
    }
}
