//! The Shortcuts page of Preferences: every command with its keys. Click
//! the keys, then press others.

use eframe::egui;

use super::{DnpApp, prefs};
use crate::i18n::tr;
use crate::shortcuts::{self, Chord, Command, Refusal, Shortcuts};

#[derive(Default)]
pub(super) struct KeysPage {
    /// The command waiting for its new keys.
    capture: Option<Command>,
    note: Option<Note>,
    filter: String,
}

/// What came of the last keys pressed.
enum Note {
    /// They belong to `by`: asks before taking them.
    Taken {
        cmd: Command,
        keys: Chord,
        by: Command,
    },
    /// A reset left the command without keys: `by` still has them.
    StillUsed {
        keys: Chord,
        by: Command,
    },
    Refused(Chord, Refusal),
}

/// The menu entry without the dots of those that open a window.
fn name(cmd: Command) -> &'static str {
    cmd.label().trim_end_matches('…')
}

impl DnpApp {
    /// While a shortcut is being chosen, the keyboard does only that.
    pub(super) fn capture_shortcut(&mut self, ui: &mut egui::Ui) {
        let page = &mut self.keys_page;
        if !self.prefs_open || self.prefs_page != prefs::Page::Shortcuts {
            page.capture = None;
            page.note = None;
            return;
        }
        let Some(cmd) = page.capture else { return };
        // A click anywhere gives up (on another shortcut, it goes on there).
        if ui.input(|i| i.pointer.any_pressed()) {
            page.capture = None;
            return;
        }
        let Some(keys) = ui.input_mut(|i| shortcuts::capture(&mut i.events)) else {
            return;
        };
        page.capture = None;
        page.pressed(&mut self.settings.shortcuts, cmd, keys);
    }
}

impl KeysPage {
    fn pressed(&mut self, s: &mut Shortcuts, cmd: Command, keys: Chord) {
        self.note = None;
        if keys.key == egui::Key::Escape && keys.check() == Err(Refusal::NeedsModifier) {
            return;
        }
        if let Err(why) = keys.check() {
            self.note = Some(Note::Refused(keys, why));
            return;
        }
        match s.user_of(keys) {
            Some(by) if by == cmd => {}
            Some(by) => self.note = Some(Note::Taken { cmd, keys, by }),
            None => s.set(cmd, keys),
        }
    }

    pub(super) fn show(&mut self, ui: &mut egui::Ui, s: &mut Shortcuts) {
        ui.label(tr!(
            "Click a shortcut, then press the new keys. Esc cancels."
        ));
        ui.add_space(4.0);
        ui.horizontal(|ui| {
            ui.add(
                egui::TextEdit::singleline(&mut self.filter)
                    .hint_text(tr!("Type to search"))
                    .desired_width(200.0),
            );
            if ui
                .add_enabled(
                    s.changed() > 0,
                    egui::Button::new(tr!("Reset All Shortcuts")),
                )
                .clicked()
            {
                s.reset_all();
                self.note = None;
            }
        });
        // Always there, so that the list does not move under the pointer.
        let row = egui::vec2(ui.available_width(), 26.0);
        let (rect, _) = ui.allocate_exact_size(row, egui::Sense::hover());
        let mut row = ui.new_child(
            egui::UiBuilder::new()
                .max_rect(rect)
                .layout(egui::Layout::left_to_right(egui::Align::Center)),
        );
        self.show_note(&mut row, s);
        egui::ScrollArea::vertical()
            .auto_shrink(false)
            .show(ui, |ui| {
                egui::Grid::new("prefs-shortcuts")
                    .num_columns(4)
                    .min_col_width(0.0)
                    .spacing([8.0, 4.0])
                    .show(ui, |ui| self.rows(ui, s));
            });
    }

    fn show_note(&mut self, ui: &mut egui::Ui, s: &mut Shortcuts) {
        let mut take = None;
        match &self.note {
            None => {}
            Some(Note::Taken { cmd, keys, by }) => {
                ui.label(tr!(
                    "{keys} is used by \"{command}\".",
                    keys = keys.shown(),
                    command = name(*by)
                ));
                if ui.button(tr!("Use It Here")).clicked() {
                    take = Some((*cmd, *keys));
                }
            }
            Some(Note::StillUsed { keys, by }) => {
                ui.label(tr!(
                    "{keys} is used by \"{command}\".",
                    keys = keys.shown(),
                    command = name(*by)
                ));
            }
            Some(Note::Refused(keys, why)) => {
                let text = match why {
                    Refusal::NeedsModifier => {
                        tr!(
                            "{keys} needs Ctrl or Alt, unless it is a function key.",
                            keys = keys.shown()
                        )
                    }
                    Refusal::Fixed => {
                        tr!("{keys} cannot be changed.", keys = keys.shown())
                    }
                };
                ui.colored_label(super::error_color(ui.visuals()), text);
            }
        }
        if let Some((cmd, keys)) = take {
            s.set(cmd, keys);
            self.note = None;
        }
    }

    fn rows(&mut self, ui: &mut egui::Ui, s: &mut Shortcuts) {
        let filter = self.filter.trim().to_lowercase();
        let mut menu = "";
        for &cmd in Command::ALL {
            let shown: Vec<String> = s.chords(cmd).iter().map(|c| c.shown()).collect();
            let shown = shown.join(", ");
            let found = [cmd.label(), cmd.menu(), &shown]
                .iter()
                .any(|t| t.to_lowercase().contains(&filter));
            if !found {
                continue;
            }
            if menu != cmd.menu() {
                menu = cmd.menu();
                ui.strong(menu);
                ui.end_row();
            }
            ui.horizontal(|ui| {
                // The same width whatever the filter leaves.
                ui.set_min_width(190.0);
                ui.label(name(cmd));
            });
            let waiting = self.capture == Some(cmd);
            let text = match () {
                _ if waiting => tr!("Press the keys…").to_owned(),
                _ if shown.is_empty() => tr!("None").to_owned(),
                _ => shown.clone(),
            };
            let button = egui::Button::selectable(waiting, text)
                .frame_when_inactive(true)
                .min_size(egui::vec2(150.0, 0.0));
            if ui.add(button).clicked() {
                self.capture = Some(cmd);
                self.note = None;
            }
            if ui
                .add_enabled(!shown.is_empty(), egui::Button::new("×").small())
                .on_hover_text(tr!("Remove the shortcut"))
                .clicked()
            {
                s.remove(cmd);
                self.note = None;
            }
            if ui
                .add_enabled(s.is_changed(cmd), egui::Button::new("⟲").small())
                .on_hover_text(tr!("Back to the default shortcut"))
                .clicked()
            {
                s.reset(cmd);
                self.note = cmd
                    .defaults()
                    .iter()
                    .find_map(|&keys| Some((keys, s.user_of(keys)?)))
                    .filter(|&(_, by)| by != cmd)
                    .map(|(keys, by)| Note::StillUsed { keys, by });
            }
            ui.end_row();
        }
    }
}
