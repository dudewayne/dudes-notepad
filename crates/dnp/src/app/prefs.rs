//! Edit → Preferences: every setting in one window, a page at a time.
//! Changes apply at once and are saved with the other settings.

use crate::i18n::{UiLang, tr};
use eframe::egui;

use super::DnpApp;
use crate::editor::Palette;
use crate::settings::{ColorItem, Settings, ThemeChoice, ZOOM_DEFAULT, ZOOM_MAX, ZOOM_MIN};
use crate::shortcuts::Command;

/// The pages in the window's sidebar.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum Page {
    #[default]
    General,
    Editing,
    Files,
    Privacy,
    Shortcuts,
    Colors,
}

impl Page {
    const ALL: [Page; 6] = [
        Page::General,
        Page::Editing,
        Page::Files,
        Page::Privacy,
        Page::Shortcuts,
        Page::Colors,
    ];

    fn label(self) -> &'static str {
        match self {
            Page::General => tr!("General"),
            Page::Editing => tr!("Editing"),
            Page::Files => tr!("Files"),
            Page::Privacy => tr!("Privacy"),
            Page::Shortcuts => tr!("Shortcuts"),
            Page::Colors => tr!("Colors"),
        }
    }
}

/// The page area's size: the Colors page, the tallest, fits without
/// scrolling, and the window keeps its size from page to page.
const PAGE_SIZE: egui::Vec2 = egui::vec2(470.0, 470.0);
const SIDEBAR_WIDTH: f32 = 120.0;

impl DnpApp {
    pub(super) fn open_preferences(&mut self) {
        self.prefs_open = true;
        self.esc_window = Some(super::ToolWindow::Prefs);
    }

    pub(super) fn preferences(&mut self, ctx: &egui::Context) {
        if !self.prefs_open {
            return;
        }
        let mut open = true;
        let mut close = false;
        let private = self.private;
        let page = &mut self.prefs_page;
        let keys_page = &mut self.keys_page;
        let s = &mut self.settings;
        let shown = egui::Window::new(tr!("Preferences"))
            .id(egui::Id::unique("preferences-pages"))
            .open(&mut open)
            .collapsible(false)
            .resizable(false)
            .default_pos(ctx.content_rect().center() - egui::vec2(300.0, 260.0))
            .show(ctx, |ui| {
                // The separator and Close row would otherwise widen the
                // window to the screen's width.
                ui.set_max_width(SIDEBAR_WIDTH + 12.0 + PAGE_SIZE.x);
                ui.horizontal_top(|ui| {
                    sidebar(ui, page);
                    ui.add_space(12.0);
                    let (rect, _) = ui.allocate_exact_size(PAGE_SIZE, egui::Sense::hover());
                    ui.scope_builder(
                        egui::UiBuilder::new()
                            .max_rect(rect)
                            .layout(egui::Layout::top_down(egui::Align::Min)),
                        |ui| {
                            ui.heading(page.label());
                            ui.add_space(6.0);
                            match page {
                                Page::General => general(ui, s),
                                Page::Editing => editing(ui, s),
                                Page::Files => files(ui, s, private),
                                Page::Privacy => privacy(ui, s, private),
                                Page::Shortcuts => keys_page.show(ui, &mut s.shortcuts),
                                Page::Colors => colors(ui, s),
                            }
                        },
                    );
                });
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

/// The list of pages, with a line to its right.
fn sidebar(ui: &mut egui::Ui, page: &mut Page) {
    let (rect, _) =
        ui.allocate_exact_size(egui::vec2(SIDEBAR_WIDTH, PAGE_SIZE.y), egui::Sense::hover());
    ui.scope_builder(
        egui::UiBuilder::new()
            .max_rect(rect)
            .layout(egui::Layout::top_down(egui::Align::Min)),
        |ui| {
            for p in Page::ALL {
                let r = ui.add_sized(
                    [SIDEBAR_WIDTH - 8.0, 26.0],
                    egui::Button::selectable(*page == p, p.label()),
                );
                if r.clicked() {
                    *page = p;
                }
            }
        },
    );
    let x = rect.right() + 4.0;
    ui.painter().vline(
        x,
        rect.y_range(),
        ui.visuals().widgets.noninteractive.bg_stroke,
    );
}

fn general(ui: &mut egui::Ui, s: &mut Settings) {
    egui::Grid::new("prefs-general")
        .num_columns(2)
        .spacing([16.0, 10.0])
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
                .width(220.0)
                .show_ui(ui, |ui| {
                    ui.selectable_value(&mut s.ui_language, String::new(), auto);
                    for l in UiLang::ALL {
                        ui.selectable_value(&mut s.ui_language, l.code().to_owned(), l.name());
                    }
                });
            ui.end_row();

            ui.label(tr!("Theme:"));
            ui.vertical(|ui| {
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
    ui.label(egui::RichText::new(tr!("Zoom also with Ctrl+mouse wheel.")).weak());

    ui.add_space(12.0);
    ui.checkbox(&mut s.show_toolbar, tr!("Show the toolbar"));
    ui.checkbox(&mut s.show_quick_search, tr!("Show the quick search bar"))
        .on_hover_text(s.shortcuts.hint(
            tr!("A bar under the text that finds as you type"),
            Command::QuickSearch,
        ));
    ui.checkbox(
        &mut s.allow_multiple_instances,
        tr!("Allow more than one dnp window"),
    )
    .on_hover_text(tr!(
        "When off, opening a file while dnp runs adds it as a tab to the \
             running window. dnp --new-instance always opens a new window."
    ));
}

fn editing(ui: &mut egui::Ui, s: &mut Settings) {
    ui.checkbox(&mut s.word_wrap, tr!("Word wrap"))
        .on_hover_text(
            s.shortcuts
                .hint(tr!("Wrap long lines at the window edge"), Command::WordWrap),
        );
    ui.checkbox(&mut s.column_mode, tr!("Column selection mode"))
        .on_hover_text(tr!("Plain drags and Shift+arrows select columns"));
    ui.checkbox(
        &mut s.smart_highlight,
        tr!("Highlight other occurrences of a selected word"),
    )
    .on_hover_text(tr!("Whole words, ignoring case, in the visible lines"));
    ui.checkbox(&mut s.auto_complete, tr!("Suggest words while typing"))
        .on_hover_text(tr!(
            "After 3 letters, words from the open files and the language's \
             keywords. Tab or Enter takes one, Esc closes the list. The \
             \"Complete Word\" shortcut shows the list sooner"
        ));
    ui.add_space(12.0);
    ui.checkbox(&mut s.show_whitespace, tr!("Show spaces and tabs"))
        .on_hover_text(tr!("Spaces as dots, tabs as arrows"));
    ui.checkbox(&mut s.show_eol, tr!("Show line endings"))
        .on_hover_text(tr!("Line endings as CR and LF marks"));
}

fn files(ui: &mut egui::Ui, s: &mut Settings, private: bool) {
    let mut keep = !s.ask_to_save_on_exit;
    if ui
        .add_enabled(
            !private,
            egui::Checkbox::new(&mut keep, tr!("Keep unsaved changes on exit")),
        )
        .on_hover_text(tr!(
            "Exit without asking to save: unsaved tabs come back unsaved on the next start"
        ))
        .changed()
    {
        s.ask_to_save_on_exit = !keep;
    }
    ui.checkbox(
        &mut s.auto_reload,
        tr!("Reload files changed on disk without asking"),
    )
    .on_hover_text(tr!("Only files without unsaved changes"));
}

fn privacy(ui: &mut egui::Ui, s: &mut Settings, private: bool) {
    if private {
        ui.label(tr!(
            "This is a private window: it saves no recent files, session, \
             backups or settings. Changes made in Preferences last until it closes."
        ));
        return;
    }
    let mut remember = s.remember_recent;
    if ui
        .checkbox(&mut remember, tr!("Remember recently opened files"))
        .on_hover_text(tr!("Turning this off also clears the list"))
        .changed()
    {
        s.set_remember_recent(remember);
    }
    let mut reopen = s.reopen_session;
    if ui
        .checkbox(&mut reopen, tr!("Reopen the last session's files on start"))
        .changed()
    {
        s.set_reopen_session(reopen);
    }
    ui.label(
        egui::RichText::new(tr!(
            "Unsaved text still comes back, as long as keeping unsaved changes \
             on exit (Files page) is on."
        ))
        .weak(),
    );
    ui.add_space(6.0);
    if ui
        .add_enabled(
            !s.recent.is_empty(),
            egui::Button::new(tr!("Clear Recent Files")),
        )
        .clicked()
    {
        s.recent.clear();
    }
}

/// Each editor colour with a picker and a Reset button. Each theme keeps
/// its own choices; this edits the one in use.
fn colors(ui: &mut egui::Ui, s: &mut Settings) {
    use crate::appearance::Shade;
    let shade = Shade::of(s.theme, ui.visuals().dark_mode);
    ui.label(match shade {
        Shade::Light => tr!("For the light theme."),
        Shade::Dark => tr!("For the dark theme."),
        Shade::DarkLight => tr!("For the Dark Light theme."),
    });
    ui.label(egui::RichText::new(tr!("Each theme keeps its own colours.")).weak());
    ui.add_space(4.0);
    let chosen = s.colors_of_mut(shade);
    let pal = Palette::new(ui.visuals(), chosen, shade);
    egui::Grid::new("prefs-colors")
        .num_columns(3)
        .spacing([12.0, 4.0])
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
    ui.add_space(6.0);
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
