//! Keyboard macros: record (Ctrl+Shift+R), play back (Ctrl+Shift+P), run
//! many times or to the end of the file.

use crate::i18n::tr;
use eframe::egui::{self, Event, Key, TextEdit};

use super::DnpApp;
use crate::editor;
use crate::shortcuts::Command;

/// Safety limit for "until the end of the file".
const MAX_RUNS: usize = 1_000_000;

#[derive(Default)]
pub struct Macros {
    /// Events recorded so far, while recording.
    pub recording: Option<Vec<Event>>,
    /// The last finished recording.
    last: Vec<Event>,
    /// The "Run a Macro Multiple Times" dialog, while open.
    dialog: Option<RunDialog>,
}

struct RunDialog {
    times: String,
    until_end: bool,
}

impl Macros {
    /// Restores the macro saved by [`Macros::saved`]; nothing if unreadable.
    pub fn from_saved(ron_text: &str) -> Self {
        Self {
            last: ron::from_str(ron_text).unwrap_or_default(),
            ..Self::default()
        }
    }

    /// The last macro as RON, for the settings file.
    pub fn saved(&self) -> String {
        ron::to_string(&self.last).unwrap_or_default()
    }

    pub fn is_recording(&self) -> bool {
        self.recording.is_some()
    }

    pub fn has_macro(&self) -> bool {
        !self.last.is_empty()
    }
}

impl DnpApp {
    pub(super) fn toggle_recording(&mut self) {
        match self.macros.recording.take() {
            Some(events) => {
                let n = events.len();
                if n > 0 {
                    self.macros.last = events;
                    self.settings.last_macro = self.macros.saved();
                }
                self.notify(tr!("Macro recorded ({n} steps)", n = n));
            }
            None => {
                self.macros.recording = Some(Vec::new());
                self.tab().view.focus();
            }
        }
    }

    /// Plays the last macro `times` times (until the end of the file if
    /// `None`) on the active tab.
    pub(super) fn play_macro(&mut self, ui: &egui::Ui, times: Option<usize>) {
        if self.macros.is_recording() {
            self.toggle_recording();
        }
        if self.macros.last.is_empty() {
            let text = self
                .settings
                .shortcuts
                .hint(tr!("No macro recorded yet"), Command::RecordMacro);
            return self.notify(text);
        }
        let events = self.macros.last.clone();
        let tab = &mut self.tabs[self.active];
        let (doc, view) = (&mut tab.doc, &mut tab.view);
        let mut runs = 0;
        while runs < times.unwrap_or(MAX_RUNS) {
            let before = (view.cursor, doc.state());
            if !editor::play(ui, doc, view, &events) {
                break;
            }
            runs += 1;
            // To the end: stop at the last position, or when a run changed nothing.
            if times.is_none() && (view.cursor >= doc.len() || (view.cursor, doc.state()) == before)
            {
                break;
            }
        }
        if times != Some(1) {
            self.notify(tr!("Macro ran {runs} times", runs = runs));
        }
    }

    pub(super) fn open_run_dialog(&mut self) {
        self.macros.dialog = Some(RunDialog {
            times: "1".into(),
            until_end: false,
        });
    }

    pub(super) fn run_dialog(&mut self, ui: &egui::Ui) {
        let Some(d) = &mut self.macros.dialog else {
            return;
        };
        let mut run = None;
        let modal = egui::Modal::new(egui::Id::unique("run-macro")).show(ui.ctx(), |ui| {
            ui.heading(tr!("Run a Macro Multiple Times"));
            ui.radio_value(&mut d.until_end, false, tr!("Run"));
            ui.horizontal(|ui| {
                ui.add_space(24.0);
                let r = ui.add_enabled(
                    !d.until_end,
                    TextEdit::singleline(&mut d.times).desired_width(80.0),
                );
                ui.label(tr!("times"));
                if r.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter)) {
                    run = Some(());
                }
            });
            ui.radio_value(&mut d.until_end, true, tr!("Run until the end of file"));
            ui.add_space(6.0);
            ui.horizontal(|ui| {
                if ui.button(tr!("Run")).clicked() {
                    run = Some(());
                }
                if ui.button(tr!("Cancel")).clicked() {
                    ui.close();
                }
            });
        });
        if run.is_some() {
            let times = if d.until_end {
                None
            } else {
                d.times.trim().parse::<usize>().ok().filter(|&n| n > 0)
            };
            if d.until_end || times.is_some() {
                self.macros.dialog = None;
                self.play_macro(ui, times);
            }
        } else if modal.should_close() {
            self.macros.dialog = None;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn macro_survives_a_restart() {
        let m = Macros {
            last: vec![
                Event::Text("é".into()),
                Event::Key {
                    key: Key::Enter,
                    physical_key: None,
                    pressed: true,
                    repeat: false,
                    modifiers: egui::Modifiers::SHIFT,
                },
            ],
            ..Macros::default()
        };
        assert_eq!(Macros::from_saved(&m.saved()).last, m.last);
        assert!(!Macros::from_saved("not ron").has_macro());
    }
}
