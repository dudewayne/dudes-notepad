//! The egui application shell: menu, tabs, editor, status bar, dialogs.

use std::path::PathBuf;
use std::time::{Duration, Instant};

use dnp_core::Document;
use eframe::egui::{self, Color32, Key, KeyboardShortcut, Modifiers, RichText};

use crate::editor::{self, EditorState};

/// How long status-bar messages stay visible.
const MESSAGE_TTL: Duration = Duration::from_secs(6);

struct Tab {
    doc: Document,
    view: EditorState,
}

impl Tab {
    fn new(doc: Document) -> Self {
        Self {
            doc,
            view: EditorState::default(),
        }
    }

    fn label(&self) -> String {
        let star = if self.doc.is_modified() { "*" } else { "" };
        format!("{}{star}", self.doc.display_name())
    }
}

pub struct DnpApp {
    ctx: egui::Context,
    tabs: Vec<Tab>,
    active: usize,
    message: Option<(String, Instant)>,
    /// Last title sent to the window; resending every frame forces repaints.
    title: String,
    /// Tab whose unsaved changes we are asking about.
    prompt: Option<usize>,
    /// Working through unsaved tabs before quitting.
    exiting: bool,
    allow_close: bool,
}

impl DnpApp {
    pub fn new(ctx: egui::Context, files: Vec<PathBuf>) -> Self {
        let mut app = Self {
            ctx,
            tabs: vec![Tab::new(Document::new_empty())],
            active: 0,
            message: None,
            title: String::new(),
            prompt: None,
            exiting: false,
            allow_close: false,
        };
        for f in files {
            app.open(f);
        }
        app
    }

    fn tab(&mut self) -> &mut Tab {
        &mut self.tabs[self.active]
    }

    fn notify(&mut self, msg: impl Into<String>) {
        self.message = Some((msg.into(), Instant::now()));
    }

    fn new_tab(&mut self) {
        self.tabs.push(Tab::new(Document::new_empty()));
        self.active = self.tabs.len() - 1;
    }

    fn open(&mut self, path: PathBuf) {
        if let Some(i) = self
            .tabs
            .iter()
            .position(|t| t.doc.path() == Some(path.as_path()))
        {
            self.active = i;
            return;
        }
        let ctx = self.ctx.clone();
        match Document::open_with_notify(&path, move || ctx.request_repaint()) {
            Ok(doc) => {
                // Replace an untouched empty tab, like Notepad++ does.
                let t = &self.tabs[self.active];
                if t.doc.path().is_none() && t.doc.is_empty() && !t.doc.is_modified() {
                    self.tabs[self.active] = Tab::new(doc);
                } else {
                    self.tabs.push(Tab::new(doc));
                    self.active = self.tabs.len() - 1;
                }
            }
            Err(e) => self.notify(e.to_string()),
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

    /// Returns true if the tab was saved.
    fn save(&mut self, i: usize) -> bool {
        if self.tabs[i].doc.path().is_none() {
            return self.save_as(i);
        }
        let result = self.tabs[i].doc.save();
        self.report_save(i, result)
    }

    fn save_as(&mut self, i: usize) -> bool {
        let name = self.tabs[i].doc.display_name();
        let Some(path) = rfd::FileDialog::new().set_file_name(name).save_file() else {
            return false;
        };
        let result = self.tabs[i].doc.save_as(&path);
        self.report_save(i, result)
    }

    fn report_save(&mut self, i: usize, result: dnp_core::Result<()>) -> bool {
        match result {
            Ok(()) => {
                let name = self.tabs[i].doc.display_name();
                self.notify(format!("Saved {name}"));
                true
            }
            Err(e) => {
                self.notify(e.to_string());
                false
            }
        }
    }

    /// Closes tab `i`, asking first if it has unsaved changes.
    fn request_close(&mut self, i: usize) {
        if self.tabs[i].doc.is_modified() {
            self.active = i;
            self.prompt = Some(i);
        } else {
            self.close(i);
        }
    }

    fn close(&mut self, i: usize) {
        self.tabs.remove(i);
        if self.tabs.is_empty() {
            self.tabs.push(Tab::new(Document::new_empty()));
        }
        if self.active > i {
            self.active -= 1;
        }
        self.active = self.active.min(self.tabs.len() - 1);
        self.tab().view.focus();
    }

    fn handle_shortcuts(&mut self, ui: &mut egui::Ui) {
        let cmd = |key| KeyboardShortcut::new(Modifiers::COMMAND, key);
        let cmd_shift = |key| KeyboardShortcut::new(Modifiers::COMMAND | Modifiers::SHIFT, key);
        let pressed = |s: KeyboardShortcut| ui.input_mut(|i| i.consume_shortcut(&s));

        if pressed(cmd_shift(Key::S)) {
            self.save_as(self.active);
        }
        if pressed(cmd(Key::S)) {
            self.save(self.active);
        }
        if pressed(cmd(Key::N)) {
            self.new_tab();
        }
        if pressed(cmd(Key::O)) {
            self.open_dialog();
        }
        if pressed(cmd(Key::W)) {
            self.request_close(self.active);
        }
        if pressed(cmd_shift(Key::Tab)) {
            self.active = (self.active + self.tabs.len() - 1) % self.tabs.len();
        }
        if pressed(cmd(Key::Tab)) {
            self.active = (self.active + 1) % self.tabs.len();
        }
    }

    fn menu_bar(&mut self, ui: &mut egui::Ui) {
        egui::MenuBar::new().ui(ui, |ui| {
            ui.menu_button("File", |ui| {
                if ui
                    .add(egui::Button::new("New").shortcut_text("Ctrl+N"))
                    .clicked()
                {
                    self.new_tab();
                }
                if ui
                    .add(egui::Button::new("Open…").shortcut_text("Ctrl+O"))
                    .clicked()
                {
                    self.open_dialog();
                }
                ui.separator();
                if ui
                    .add(egui::Button::new("Save").shortcut_text("Ctrl+S"))
                    .clicked()
                {
                    self.save(self.active);
                }
                if ui
                    .add(egui::Button::new("Save As…").shortcut_text("Ctrl+Shift+S"))
                    .clicked()
                {
                    self.save_as(self.active);
                }
                ui.separator();
                if ui
                    .add(egui::Button::new("Close").shortcut_text("Ctrl+W"))
                    .clicked()
                {
                    self.request_close(self.active);
                }
                if ui.button("Exit").clicked() {
                    ui.ctx().send_viewport_cmd(egui::ViewportCommand::Close);
                }
            });
            ui.menu_button("Edit", |ui| {
                let tab = &mut self.tabs[self.active];
                if ui
                    .add(egui::Button::new("Undo").shortcut_text("Ctrl+Z"))
                    .clicked()
                {
                    editor::undo(&mut tab.doc, &mut tab.view);
                }
                if ui
                    .add(egui::Button::new("Redo").shortcut_text("Ctrl+Y"))
                    .clicked()
                {
                    editor::redo(&mut tab.doc, &mut tab.view);
                }
                ui.separator();
                if ui
                    .add(egui::Button::new("Select All").shortcut_text("Ctrl+A"))
                    .clicked()
                {
                    tab.view.anchor = 0;
                    tab.view.cursor = tab.doc.len();
                }
                ui.label(RichText::new("Cut / Copy / Paste: Ctrl+X / C / V").weak());
                ui.label(RichText::new("Duplicate line: Ctrl+D").weak());
            });
            ui.menu_button("Help", |ui| {
                ui.label(format!("dnp {}", env!("CARGO_PKG_VERSION")));
            });
        });
    }

    fn tab_bar(&mut self, ui: &mut egui::Ui) {
        let mut close = None;
        let mut select = None;
        ui.horizontal_wrapped(|ui| {
            for (i, tab) in self.tabs.iter().enumerate() {
                let r = ui.selectable_label(i == self.active, tab.label());
                if r.clicked() {
                    select = Some(i);
                }
                if r.middle_clicked() || ui.small_button("×").on_hover_text("Close").clicked() {
                    close = Some(i);
                }
                ui.separator();
            }
        });
        if let Some(i) = select {
            self.active = i;
            self.tab().view.focus();
        }
        if let Some(i) = close {
            self.request_close(i);
        }
    }

    fn status_bar(&mut self, ui: &mut egui::Ui) {
        if self
            .message
            .as_ref()
            .is_some_and(|(_, t)| t.elapsed() > MESSAGE_TTL)
        {
            self.message = None;
        }
        let Tab { doc, view } = &self.tabs[self.active];
        ui.horizontal(|ui| {
            match &self.message {
                Some((msg, _)) => {
                    ui.label(RichText::new(msg).color(Color32::from_rgb(230, 160, 60)))
                }
                None => ui.label(
                    doc.path()
                        .map_or("unsaved".into(), |p| p.display().to_string()),
                ),
            };
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.label(if doc.is_editable() {
                    "INS"
                } else {
                    "Read-only"
                });
                ui.separator();
                ui.label(doc.encoding.label());
                ui.separator();
                ui.label(doc.line_ending.label());
                ui.separator();
                if doc.is_ready() {
                    let line = doc.line_of_offset(view.cursor);
                    let sel = view.selection();
                    let sel_lines = if sel.is_empty() {
                        0
                    } else {
                        doc.line_of_offset(sel.end) - doc.line_of_offset(sel.start) + 1
                    };
                    ui.label(format!(
                        "Ln {}, Col {}  Sel {} | {}",
                        line + 1,
                        editor::display_column(doc, view.cursor),
                        human_size(sel.len()),
                        sel_lines
                    ));
                    ui.separator();
                    ui.label(format!("lines: {}", doc.line_count()));
                } else {
                    ui.label(format!(
                        "indexing… {:.0}% ({} lines)",
                        doc.index_progress() * 100.0,
                        doc.line_count()
                    ));
                }
                ui.separator();
                ui.label(format!("length: {}", human_size(doc.len())));
            });
        });
    }

    fn unsaved_prompt(&mut self, ui: &mut egui::Ui) {
        let Some(i) = self.prompt else { return };
        let name = self.tabs[i].doc.display_name();
        enum Choice {
            Save,
            Discard,
            Cancel,
        }
        let mut choice = None;
        let modal = egui::Modal::new(egui::Id::unique("unsaved-prompt")).show(ui.ctx(), |ui| {
            ui.heading("Unsaved changes");
            ui.label(format!("Save changes to \"{name}\"?"));
            ui.add_space(8.0);
            ui.horizontal(|ui| {
                if ui.button("Save").clicked() {
                    choice = Some(Choice::Save);
                }
                if ui.button("Don't Save").clicked() {
                    choice = Some(Choice::Discard);
                }
                if ui.button("Cancel").clicked() {
                    choice = Some(Choice::Cancel);
                }
            });
        });
        if modal.should_close() && choice.is_none() {
            choice = Some(Choice::Cancel);
        }
        match choice {
            Some(Choice::Save) => {
                self.prompt = None;
                if self.save(i) {
                    self.close(i);
                } else {
                    self.exiting = false;
                }
            }
            Some(Choice::Discard) => {
                self.prompt = None;
                self.close(i);
            }
            Some(Choice::Cancel) => {
                self.prompt = None;
                self.exiting = false;
            }
            None => {}
        }
    }

    /// Intercepts window close to ask about unsaved tabs one by one.
    fn handle_exit(&mut self, ui: &mut egui::Ui) {
        if ui.input(|i| i.viewport().close_requested()) && !self.allow_close {
            ui.ctx()
                .send_viewport_cmd(egui::ViewportCommand::CancelClose);
            self.exiting = true;
        }
        if self.exiting && self.prompt.is_none() {
            match self.tabs.iter().position(|t| t.doc.is_modified()) {
                Some(i) => {
                    self.active = i;
                    self.prompt = Some(i);
                }
                None => {
                    self.allow_close = true;
                    ui.ctx().send_viewport_cmd(egui::ViewportCommand::Close);
                }
            }
        }
    }
}

impl eframe::App for DnpApp {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        for tab in &mut self.tabs {
            tab.doc.poll();
        }
        let dropped: Vec<PathBuf> = ui.input(|i| {
            i.raw
                .dropped_files
                .iter()
                .map(|f| f.path().to_owned())
                .collect()
        });
        for p in dropped {
            self.open(p);
        }

        self.handle_exit(ui);
        if self.prompt.is_none() {
            self.handle_shortcuts(ui);
        }

        let tab = &self.tabs[self.active];
        let star = if tab.doc.is_modified() { "*" } else { "" };
        let title = format!("{star}{} - dnp", tab.doc.display_name());
        if title != self.title {
            ui.ctx()
                .send_viewport_cmd(egui::ViewportCommand::Title(title.clone()));
            self.title = title;
        }

        egui::Panel::top("menu").show(ui, |ui| self.menu_bar(ui));
        egui::Panel::top("tabs").show(ui, |ui| self.tab_bar(ui));
        egui::Panel::bottom("status").show(ui, |ui| self.status_bar(ui));
        egui::CentralPanel::default()
            .frame(egui::Frame::NONE)
            .show(ui, |ui| {
                let tab = &mut self.tabs[self.active];
                editor::show(ui, &mut tab.doc, &mut tab.view);
            });
        if let Some(n) = self.tab().view.notice.take() {
            self.notify(n);
        }
        self.unsaved_prompt(ui);

        if !self.tabs[self.active].doc.is_ready() {
            ui.ctx().request_repaint_after(Duration::from_millis(100));
        }
        if let Some((_, t)) = &self.message {
            ui.ctx()
                .request_repaint_after(MESSAGE_TTL.saturating_sub(t.elapsed()));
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
