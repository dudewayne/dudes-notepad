//! The quick search bar (View → Quick Search Bar, or Search → Quick Search
//! and Ctrl+Alt+I): a bar under the editor that finds as you type, like
//! Notepad++'s incremental search. It stays until turned off. Its searches
//! run as background jobs like the Find window's, so multi-GB files stay
//! responsive; a newer keystroke cancels the search still running.

use crate::i18n::tr;
use std::ops::Range;

use dnp_core::StateId;
use dnp_core::search::{self, FindAll, Job, JobStatus, Mode, Query, Regex};
use eframe::egui::{self, Key, RichText, TextEdit};

use super::{DnpApp, TabId};

/// A search for one match, for the document state it ran on.
type FindJob = Job<Option<Range<usize>>>;

#[derive(Default)]
pub struct QuickSearch {
    /// Shown this frame (the app copies `Settings::show_quick_search`).
    pub open: bool,
    text: String,
    match_case: bool,
    /// Highlight every match while the bar is open.
    highlight_all: bool,
    focus: bool,
    /// The query a search was last started for, to notice typing.
    searched: Option<(String, bool)>,
    find: Option<(TabId, StateId, FindJob)>,
    /// What the count shown belongs to: query, tab and text state.
    counted: Option<(String, bool, TabId, StateId)>,
    count: Option<Job<FindAll>>,
    /// The count to show; `None` while counting.
    total: Option<usize>,
    not_found: bool,
    error: Option<String>,
}

impl QuickSearch {
    fn query(&self) -> Query {
        Query {
            text: self.text.clone(),
            mode: Mode::Normal,
            match_case: self.match_case,
            whole_word: false,
        }
    }

    /// What to highlight in the editor: every match, if asked for.
    pub fn highlight(&self) -> Option<Regex> {
        (self.open && self.highlight_all && !self.text.is_empty())
            .then(|| self.query().compile().ok())
            .flatten()
    }

    fn cancel(&mut self) {
        if let Some((_, _, job)) = self.find.take() {
            job.cancel();
        }
        if let Some(job) = self.count.take() {
            job.cancel();
        }
    }
}

/// Which way to search.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Step {
    /// From the start of the selection: typing extends the match in place.
    Here,
    Next,
    Prev,
}

impl DnpApp {
    /// Shows the bar (or focuses it), filled with a short selection.
    pub(super) fn open_quick_search(&mut self) {
        self.settings.show_quick_search = true;
        let tab = &self.tabs[self.active];
        let sel = tab.view.selection();
        if !sel.is_empty() && sel.len() <= 200 {
            let bytes = tab.doc.slice(sel);
            if !bytes.contains(&b'\n') {
                self.quick.text = String::from_utf8_lossy(&bytes).into_owned();
                // The selection is that text already: don't jump past it.
                self.quick.searched = Some((self.quick.text.clone(), self.quick.match_case));
            }
        }
        self.quick.focus = true;
    }

    fn quick_find(&mut self, step: Step) {
        let q = &mut self.quick;
        if let Some((_, _, job)) = q.find.take() {
            job.cancel();
        }
        q.searched = Some((q.text.clone(), q.match_case));
        q.not_found = false;
        if q.text.is_empty() {
            q.error = None;
            return;
        }
        let re = match q.query().compile() {
            Ok(re) => re,
            Err(e) => {
                q.error = Some(e);
                return;
            }
        };
        q.error = None;
        let tab = &self.tabs[self.active];
        let sel = tab.view.selection();
        let snap = tab.doc.snapshot();
        let done = self.repaint_fn();
        let job = Job::spawn(tab.doc.len(), done, move |c, p| match step {
            Step::Here => search::find_next(&snap, &re, sel.start, true, c, p),
            Step::Next => search::find_next(&snap, &re, sel.end, true, c, p),
            Step::Prev => search::find_prev(&snap, &re, sel.start, true, c, p),
        });
        self.quick.find = Some((tab.id, tab.doc.state(), job));
    }

    /// Picks up finished searches, and recounts when the query, the tab or
    /// its text changed.
    fn poll_quick(&mut self) {
        if let Some((tab, state, job)) = self.quick.find.take() {
            match job.poll() {
                JobStatus::Running => self.quick.find = Some((tab, state, job)),
                JobStatus::Died => self.quick.error = Some(tr!("Search failed").into()),
                JobStatus::Done(None) => self.quick.not_found = true,
                JobStatus::Done(Some(range)) => {
                    if let Some(i) = self.index_of(tab)
                        && self.tabs[i].doc.state() == state
                    {
                        self.tabs[i].view.select(range);
                    }
                }
            }
        }
        if let Some(job) = self.quick.count.take() {
            match job.poll() {
                JobStatus::Running => self.quick.count = Some(job),
                JobStatus::Died => self.quick.counted = None,
                JobStatus::Done(r) => self.quick.total = r.complete.then_some(r.total),
            }
        }
        let tab = &self.tabs[self.active];
        let key = (
            self.quick.text.clone(),
            self.quick.match_case,
            tab.id,
            tab.doc.state(),
        );
        if self.quick.counted.as_ref() != Some(&key) {
            if let Some(job) = self.quick.count.take() {
                job.cancel();
            }
            self.quick.total = None;
            if let Ok(re) = self.quick.query().compile() {
                let snap = tab.doc.snapshot();
                let done = self.repaint_fn();
                self.quick.count = Some(Job::spawn(tab.doc.len(), done, move |c, p| {
                    search::find_all(&snap, &re, 0, c, p)
                }));
            }
            self.quick.counted = Some(key);
        }
    }

    /// The bar itself, under the editor.
    pub(super) fn quick_search_bar(&mut self, ui: &mut egui::Ui) {
        self.quick.open = self.settings.show_quick_search;
        if !self.quick.open {
            // Turned off (View menu): stop searches still running.
            self.quick.cancel();
            return;
        }
        self.poll_quick();
        let mut step = None;
        let mut close = false;
        let mut to_editor = false;
        egui::Panel::bottom("quick-search").show(ui, |ui| {
            ui.horizontal(|ui| {
                let q = &mut self.quick;
                ui.label(tr!("Find:"));
                let mut field = TextEdit::singleline(&mut q.text)
                    .desired_width(260.0)
                    .hint_text(tr!("Type to search"));
                if q.not_found || q.error.is_some() {
                    field = field.text_color(super::error_color(ui.visuals()));
                }
                let out = field.show(ui);
                let r = out.response.clone();
                if std::mem::take(&mut q.focus) {
                    r.request_focus();
                }
                // Enter: next match; Shift+Enter: previous. The field keeps
                // the keyboard, as Enter would otherwise take it away, and
                // its text is selected: typing starts another search.
                if r.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter)) {
                    step = Some(if ui.input(|i| i.modifiers.shift) {
                        Step::Prev
                    } else {
                        Step::Next
                    });
                    super::search::select_all_text(ui.ctx(), out);
                }
                // Esc: back to the text; the bar stays. (egui's field gives
                // up focus on Esc itself, before this check.)
                if (r.has_focus() || r.lost_focus()) && ui.input(|i| i.key_pressed(Key::Escape)) {
                    to_editor = true;
                }
                if ui
                    .add_enabled(!q.text.is_empty(), egui::Button::new("◀").small())
                    .on_hover_text(tr!("Previous match (Shift+Enter)"))
                    .clicked()
                {
                    step = Some(Step::Prev);
                }
                if ui
                    .add_enabled(!q.text.is_empty(), egui::Button::new("▶").small())
                    .on_hover_text(tr!("Next match (Enter)"))
                    .clicked()
                {
                    step = Some(Step::Next);
                }
                ui.checkbox(&mut q.match_case, tr!("Match case"));
                ui.checkbox(&mut q.highlight_all, tr!("Highlight all"));
                let weak = ui.visuals().weak_text_color();
                let (msg, color) = match (&q.error, q.not_found, q.total) {
                    (Some(e), _, _) => (e.clone(), super::error_color(ui.visuals())),
                    _ if q.text.is_empty() => (String::new(), weak),
                    (None, true, _) | (None, _, Some(0)) => {
                        (tr!("Not found").into(), super::error_color(ui.visuals()))
                    }
                    (None, false, Some(1)) => (tr!("1 match").into(), weak),
                    (None, false, Some(n)) => (tr!("{n} matches", n = n), weak),
                    (None, false, None) => (tr!("Counting…").into(), weak),
                };
                ui.label(RichText::new(msg).color(color));
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui
                        .small_button("×")
                        .on_hover_text(tr!("Hide the bar (View → Quick Search Bar)"))
                        .clicked()
                    {
                        close = true;
                    }
                });
            });
        });
        // Typing searches again from where the current match starts.
        if step.is_none()
            && self.quick.searched.as_ref()
                != Some(&(self.quick.text.clone(), self.quick.match_case))
        {
            step = Some(Step::Here);
        }
        if let Some(s) = step {
            self.quick_find(s);
        }
        if close {
            self.quick.cancel();
            self.quick.open = false;
            self.settings.show_quick_search = false;
        }
        if close || to_editor {
            self.tab().view.focus();
        }
    }
}
