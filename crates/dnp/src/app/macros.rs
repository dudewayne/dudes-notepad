//! Keyboard macros: record (Ctrl+Shift+R), play back (Ctrl+Shift+P), run
//! many times or to the end of the file.

use eframe::egui::{self, Event, Key, TextEdit};

use super::DnpApp;
use crate::editor;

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
                }
                self.notify(format!("Macro recorded ({n} steps)"));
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
            return self.notify("No macro recorded yet (Ctrl+Shift+R)");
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
            self.notify(format!("Macro ran {runs} times"));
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
            ui.heading("Run a Macro Multiple Times");
            ui.radio_value(&mut d.until_end, false, "Run");
            ui.horizontal(|ui| {
                ui.add_space(24.0);
                let r = ui.add_enabled(
                    !d.until_end,
                    TextEdit::singleline(&mut d.times).desired_width(80.0),
                );
                ui.label("times");
                if r.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter)) {
                    run = Some(());
                }
            });
            ui.radio_value(&mut d.until_end, true, "Run until the end of file");
            ui.add_space(6.0);
            ui.horizontal(|ui| {
                if ui.button("Run").clicked() {
                    run = Some(());
                }
                if ui.button("Cancel").clicked() {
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
