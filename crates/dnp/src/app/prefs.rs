//! Settings → Preferences: every setting in one window. Changes apply at
//! once and are saved with the other settings.

use crate::i18n::{UiLang, tr};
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
        let shown = egui::Window::new(tr!("Preferences"))
            .id(egui::Id::unique("preferences-window"))
            .open(&mut open)
            .collapsible(false)
            .resizable(false)
            .default_pos(ctx.content_rect().center() - egui::vec2(200.0, 180.0))
            .show(ctx, |ui| {
                let s = &mut self.settings;
                ui.horizontal_top(|ui| {
                ui.vertical(|ui| {
                ui.heading(tr!("Appearance"));
                egui::Grid::new("prefs-appearance")
                    .num_columns(2)
                    .spacing([16.0, 8.0])
                    .show(ui, |ui| {
                        ui.label(tr!("Language:"));
                        let system = UiLang::of_system();
                        let auto = tr!("Desktop language ({name})", name = system.name());
                        let shown = match UiLang::from_code(&s.ui_language) {
                            Some(l) => l.name().to_owned(),
                            None => auto.clone(),
                        };
                        egui::ComboBox::from_id_salt("ui-language")
                            .selected_text(shown)
                            .show_ui(ui, |ui| {
                                ui.selectable_value(&mut s.ui_language, String::new(), auto);
                                for l in UiLang::ALL {
                                    ui.selectable_value(&mut s.ui_language, l.code().to_owned(), l.name());
                                }
                            });
                        ui.end_row();

                        ui.label(tr!("Theme:"));
                        ui.horizontal(|ui| {
                            ui.radio_value(&mut s.theme, ThemeChoice::System, tr!("Follow desktop"))
                                .on_hover_text(tr!("Light or dark as the desktop prefers"));
                            ui.radio_value(&mut s.theme, ThemeChoice::Light, tr!("Light"));
                            ui.radio_value(&mut s.theme, ThemeChoice::Dark, tr!("Dark"));
                            ui.radio_value(&mut s.theme, ThemeChoice::DarkLight, tr!("Dark Light"))
                                .on_hover_text(tr!("Dark with lighter greys"));
                        });
                        ui.end_row();

                        ui.label(tr!("Text zoom:"));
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
                                .add_enabled(s.zoom != ZOOM_DEFAULT, egui::Button::new(tr!("Reset")))
                                .clicked()
                            {
                                s.zoom = ZOOM_DEFAULT;
                            }
                        });
                        ui.end_row();
                    });
                ui.label(
                    egui::RichText::new(tr!("Zoom also with Ctrl+mouse wheel or Ctrl+Plus/Minus."))
                        .weak(),
                );

                ui.add_space(8.0);
                ui.heading(tr!("Editing"));
                ui.checkbox(&mut s.column_mode, tr!("Column selection mode"))
                    .on_hover_text(tr!("Plain drags and Shift+arrows select columns"));
                ui.checkbox(&mut s.word_wrap, tr!("Word wrap"))
                    .on_hover_text(tr!("Wrap long lines at the window edge (View → Word Wrap, Alt+Z)"));
                ui.checkbox(&mut s.smart_highlight, tr!("Highlight other occurrences of a selected word"))
                    .on_hover_text(tr!("Whole words, ignoring case, in the visible lines"));
                ui.checkbox(&mut s.auto_complete, tr!("Suggest words while typing"))
                    .on_hover_text(
                        tr!("After 3 letters, words from the open files and the language's \
                         keywords. Tab or Enter takes one, Esc closes the list. \
                         Ctrl+Space shows the list sooner"),
                    );

                ui.add_space(8.0);
                ui.heading(tr!("Startup"));
                ui.checkbox(&mut s.allow_multiple_instances, tr!("Allow more than one dnp window"))
                    .on_hover_text(
                        tr!("When off, opening a file while dnp runs adds it as a tab to the \
                         running window. dnp --new-instance always opens a new window."),
                    );

                ui.add_space(8.0);
                ui.heading(tr!("Files"));
                let mut keep = !s.ask_to_save_on_exit;
                if ui
                    .checkbox(&mut keep, tr!("Keep unsaved changes on exit"))
                    .on_hover_text(
                        tr!("Exit without asking to save: unsaved tabs come back unsaved on the next start"),
                    )
                    .changed()
                {
                    s.ask_to_save_on_exit = !keep;
                }
                ui.checkbox(&mut s.auto_reload, tr!("Reload files changed on disk without asking"))
                    .on_hover_text(tr!("Only files without unsaved changes"));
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
                    |ui| close = ui.button(tr!("Close")).clicked(),
                );
            });
        self.prefs_layer = shown.map(|r| r.response.layer_id);
        if !open || close {
            self.prefs_open = false;
            self.tab().view.focus();
        }
    }
}

/// The Colors column: each editor colour with a picker and a Reset button.
/// Each theme keeps its own choices; this edits the one in use.
fn colors(ui: &mut egui::Ui, s: &mut crate::settings::Settings) {
    use crate::appearance::Shade;
    let shade = Shade::of(s.theme, ui.visuals().dark_mode);
    ui.heading(match shade {
        Shade::Light => tr!("Colors (light theme)"),
        Shade::Dark => tr!("Colors (dark theme)"),
        Shade::DarkLight => tr!("Colors (Dark Light theme)"),
    });
    ui.label(egui::RichText::new(tr!("Each theme keeps its own colours.")).weak());
    ui.add_space(4.0);
    let chosen = s.colors_of_mut(shade);
    let pal = Palette::new(ui.visuals(), chosen, shade);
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
                    .add_enabled(changed, egui::Button::new(tr!("Reset")).small())
                    .on_hover_text(tr!("Back to the theme's colour"))
                    .clicked()
                {
                    chosen.remove(item.key());
                }
                ui.end_row();
            }
        });
    ui.add_space(4.0);
    if ui
        .add_enabled(
            !chosen.is_empty(),
            egui::Button::new(tr!("Reset All Colors")),
        )
        .clicked()
    {
        chosen.clear();
    }
}
