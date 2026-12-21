//! Find / Replace / Find in Files / Go To Line: the dialog window, the
//! results panel, and running searches as background jobs.
//!
//! Every search runs on a snapshot of the document on its own thread. When
//! it finishes, its result is only applied if the document is still in the
//! state the search saw (compared by [`StateId`]).

use crate::i18n::tr;
use std::ops::Range;
use std::path::PathBuf;

use dnp_core::StateId;
use dnp_core::search::{
    self, FilesQuery, FilesResult, FindAll, Job, JobStatus, MAX_MATCH, Mode, Query, Regex,
    ReplacePlan,
};
use eframe::egui::{self, Key, RichText, TextEdit};

use super::{DialogReply, DnpApp, TabId};

/// Most hits kept for the results panel (all are still counted).
const MAX_RESULTS: usize = 100_000;
/// Longest selection used to pre-fill the Find field.
const MAX_PREFILL: usize = 500;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SearchPanel {
    Find,
    Replace,
    Files,
    Mark,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    FindNext,
    FindPrev,
    Count,
    FindAll,
    Replace,
    ReplaceAll,
    FindInFiles,
    MarkAll,
    ClearMarks,
    PickFolder,
    Stop,
}

pub struct SearchUi {
    open: bool,
    panel: SearchPanel,
    focus_query: bool,
    query: Query,
    replace: String,
    wrap: bool,
    dir: String,
    filters: String,
    hidden: bool,
    /// Mark All also bookmarks the lines with a match.
    mark_bookmark: bool,
    /// Last outcome shown in the dialog; `true` marks an error.
    status: Option<(String, bool)>,
    compiled: Option<(Query, Result<Regex, String>)>,
    running: Option<Running>,
    results: Option<Results>,
    /// Text of the Go To Line dialog while it is open.
    goto: Option<String>,
}

impl Default for SearchUi {
    fn default() -> Self {
        Self {
            open: false,
            panel: SearchPanel::Find,
            focus_query: false,
            query: Query::default(),
            replace: String::new(),
            wrap: true,
            dir: String::new(),
            filters: String::new(),
            hidden: false,
            mark_bookmark: false,
            status: None,
            compiled: None,
            running: None,
            results: None,
            goto: None,
        }
    }
}

enum Running {
    Find {
        tab: TabId,
        state: StateId,
        job: Job<Option<Range<usize>>>,
    },
    Count {
        job: Job<FindAll>,
    },
    FindAll {
        tab: TabId,
        job: Job<FindAll>,
    },
    ReplaceAll {
        tab: TabId,
        state: StateId,
        job: Job<Option<ReplacePlan>>,
    },
    Files {
        dir: PathBuf,
        job: Job<FilesResult>,
    },
    /// Mark All: counts the matches, and lists them to bookmark their lines.
    Mark {
        tab: TabId,
        state: StateId,
        bookmark: bool,
        job: Job<FindAll>,
    },
}

impl Running {
    fn cancel(&self) {
        match self {
            Running::Find { job, .. } => job.cancel(),
            Running::Count { job } | Running::FindAll { job, .. } | Running::Mark { job, .. } => {
                job.cancel()
            }
            Running::ReplaceAll { job, .. } => job.cancel(),
            Running::Files { job, .. } => job.cancel(),
        }
    }

    fn progress_text(&self) -> String {
        let frac = match self {
            Running::Find { job, .. } => job.fraction(),
            Running::Count { job } | Running::FindAll { job, .. } | Running::Mark { job, .. } => {
                job.fraction()
            }
            Running::ReplaceAll { job, .. } => job.fraction(),
            Running::Files { job, .. } => {
                return tr!("{n} files searched…", n = job.units());
            }
        };
        tr!(
            "Searching… {percent}%",
            percent = format!("{:.0}", frac.unwrap_or(0.0).min(1.0) * 100.0)
        )
    }
}

struct Results {
    title: String,
    /// Folder of a Find in Files search, to shorten paths.
    base: Option<PathBuf>,
    hits: Vec<Hit>,
    selected: Option<usize>,
    /// For Find All in a document: the text state the offsets belong to.
    state: Option<(TabId, StateId)>,
}

enum Target {
    Tab(TabId),
    File(PathBuf),
}

struct Hit {
    target: Target,
    range: Range<usize>,
    /// For file hits (open documents compute theirs live).
    line: usize,
    preview: String,
}

impl SearchUi {
    /// The compiled query, cached until the query changes.
    fn regex(&mut self) -> Result<Regex, String> {
        if self.compiled.as_ref().map(|(q, _)| q) != Some(&self.query) {
            self.compiled = Some((self.query.clone(), self.query.compile()));
        }
        self.compiled
            .as_ref()
            .map(|(_, r)| r.clone())
            .expect("just compiled")
    }

    /// What to highlight in the editor while the dialog or results are shown.
    pub fn highlight(&mut self) -> Option<Regex> {
        // On the Mark tab the marks themselves show the matches.
        let marking = self.open && self.panel == SearchPanel::Mark;
        if (!self.open && self.results.is_none()) || marking || self.query.text.is_empty() {
            return None;
        }
        self.regex().ok()
    }

    pub fn is_busy(&self) -> bool {
        self.running.is_some()
    }

    pub fn is_open(&self) -> bool {
        self.open
    }

    pub fn close(&mut self) {
        self.open = false;
    }

    pub fn open_goto(&mut self) {
        self.goto = Some(String::new());
    }
}

/// Selects everything in a text field and gives it the focus, so typing
/// replaces the last term.
pub(super) fn select_all_text(ctx: &egui::Context, mut out: egui::text_edit::TextEditOutput) {
    out.state
        .cursor
        .set_char_range(Some(egui::text_selection::CCursorRange::select_all(
            &out.galley,
        )));
    out.state.store(ctx, out.response.id);
    out.response.request_focus();
}

impl DnpApp {
    fn search_status(&mut self, msg: impl Into<String>, error: bool) {
        let msg = msg.into();
        if !self.search.open {
            self.notify(msg.clone());
        }
        self.search.status = Some((msg, error));
    }

    /// Opens the dialog on `panel`, pre-filled with a short selection.
    pub(super) fn open_search(&mut self, panel: SearchPanel) {
        let tab = &self.tabs[self.active];
        let sel = tab.view.selection();
        if !sel.is_empty() && sel.len() <= MAX_PREFILL {
            let bytes = tab.doc.slice(sel);
            if !bytes.contains(&b'\n') {
                self.search.query.text = String::from_utf8_lossy(&bytes).into_owned();
            }
        }
        if panel == SearchPanel::Files && self.search.dir.is_empty() {
            let dir = tab
                .doc
                .path()
                .and_then(|p| p.parent())
                .map(ToOwned::to_owned);
            let dir = dir.or_else(|| std::env::current_dir().ok());
            self.search.dir = dir.map(|d| d.display().to_string()).unwrap_or_default();
        }
        self.search.open = true;
        self.search.panel = panel;
        self.search.focus_query = true;
        self.esc_window = Some(super::ToolWindow::Find);
    }

    pub(super) fn search_action(&mut self, action: Action) {
        match action {
            Action::Stop => {
                if let Some(r) = &self.search.running {
                    r.cancel();
                }
                return;
            }
            Action::ClearMarks => {
                self.tab().view.mark = None;
                return self.search_status(tr!("Marks cleared"), false);
            }
            Action::PickFolder => {
                let dir = self.search.dir.clone();
                self.spawn_dialog(move || {
                    let mut d = rfd::FileDialog::new();
                    if !dir.is_empty() {
                        d = d.set_directory(dir);
                    }
                    DialogReply::Folder(d.pick_folder())
                });
                return;
            }
            _ => {}
        }
        let re = match self.search.regex() {
            Ok(re) => re,
            Err(e) => return self.search_status(e, true),
        };
        if action == Action::Replace {
            self.replace_selection(&re);
            return self.search_action(Action::FindNext);
        }
        if let Some(r) = self.search.running.take() {
            r.cancel();
        }
        let tab = &self.tabs[self.active];
        let (id, state, len, sel) = (tab.id, tab.doc.state(), tab.doc.len(), tab.view.selection());
        if action == Action::ReplaceAll && !tab.doc.is_editable() {
            return self.search_status(tr!("This document is read-only"), true);
        }
        let snap = tab.doc.snapshot();
        let wrap = self.search.wrap;
        let done = self.repaint_fn();
        let running = match action {
            Action::FindNext => Running::Find {
                tab: id,
                state,
                job: Job::spawn(len, done, move |c, p| {
                    search::find_next(&snap, &re, sel.end, wrap, c, p)
                }),
            },
            Action::FindPrev => Running::Find {
                tab: id,
                state,
                job: Job::spawn(len, done, move |c, p| {
                    search::find_prev(&snap, &re, sel.start, wrap, c, p)
                }),
            },
            Action::Count => Running::Count {
                job: Job::spawn(len, done, move |c, p| search::find_all(&snap, &re, 0, c, p)),
            },
            Action::FindAll => Running::FindAll {
                tab: id,
                job: Job::spawn(len, done, move |c, p| {
                    search::find_all(&snap, &re, MAX_RESULTS, c, p)
                }),
            },
            Action::ReplaceAll => {
                let template = self.search.query.template(&self.search.replace);
                Running::ReplaceAll {
                    tab: id,
                    state,
                    job: Job::spawn(len, done, move |c, p| {
                        search::plan_replace_all(&snap, &re, &template, c, p)
                    }),
                }
            }
            Action::FindInFiles => {
                let dir = PathBuf::from(self.search.dir.trim());
                if !dir.is_dir() {
                    return self.search_status(tr!("Directory not found"), true);
                }
                let fq = FilesQuery {
                    dir: dir.clone(),
                    filters: self.search.filters.clone(),
                    hidden: self.search.hidden,
                };
                Running::Files {
                    dir,
                    job: Job::spawn(0, done, move |c, p| {
                        search::find_in_files(&fq, &re, MAX_RESULTS, c, p)
                    }),
                }
            }
            Action::MarkAll => {
                let bookmark = self.search.mark_bookmark;
                self.tabs[self.active].view.mark = Some(re.clone());
                // Lines to bookmark come from the hits; a count needs none.
                let limit = if bookmark { MAX_RESULTS } else { 0 };
                Running::Mark {
                    tab: id,
                    state,
                    bookmark,
                    job: Job::spawn(len, done, move |c, p| {
                        search::find_all(&snap, &re, limit, c, p)
                    }),
                }
            }
            Action::Replace | Action::ClearMarks | Action::PickFolder | Action::Stop => {
                unreachable!("handled above")
            }
        };
        self.search.running = Some(running);
        self.search.status = None;
    }

    /// Replaces the selection if it is exactly one match of `re`.
    fn replace_selection(&mut self, re: &Regex) {
        let template = self.search.query.template(&self.search.replace);
        let tab = &mut self.tabs[self.active];
        let sel = tab.view.selection();
        if sel.len() > MAX_MATCH {
            return;
        }
        let bytes = tab.doc.slice(sel.clone());
        let Some(caps) = re.captures(&bytes) else {
            return;
        };
        if caps.get(0).map(|m| m.range()) != Some(0..bytes.len()) {
            return;
        }
        let mut out = Vec::new();
        template.apply(&caps, &mut out);
        match tab.doc.replace(sel, &out) {
            Some(end) => {
                tab.view.cursor = end;
                tab.view.anchor = end;
            }
            None => self.search_status(tr!("This document is read-only"), true),
        }
    }

    /// Picks up a finished search job.
    pub(super) fn poll_search(&mut self) {
        let Some(run) = self.search.running.take() else {
            return;
        };
        let text = self.search.query.text.clone();
        match run {
            Running::Find { tab, state, job } => match job.poll() {
                JobStatus::Running => self.search.running = Some(Running::Find { tab, state, job }),
                JobStatus::Died => self.search_status(tr!("Search failed"), true),
                JobStatus::Done(None) => {
                    self.search_status(tr!("Can't find \"{text}\"", text = text), true)
                }
                JobStatus::Done(Some(range)) => match self.index_of(tab) {
                    Some(i) if self.tabs[i].doc.state() == state => {
                        self.active = i;
                        self.tabs[i].view.select(range);
                        self.search.status = None;
                    }
                    Some(_) => self.search_status(
                        tr!("The document changed while searching; search again"),
                        true,
                    ),
                    None => {}
                },
            },
            Running::Count { job } => match job.poll() {
                JobStatus::Running => self.search.running = Some(Running::Count { job }),
                JobStatus::Died => self.search_status(tr!("Search failed"), true),
                JobStatus::Done(r) => {
                    let msg = if r.complete {
                        tr!("Count: {n} matches", n = r.total)
                    } else {
                        tr!("Count: {n} matches (stopped)", n = r.total)
                    };
                    self.search_status(msg, false);
                }
            },
            Running::FindAll { tab, job } => match job.poll() {
                JobStatus::Running => self.search.running = Some(Running::FindAll { tab, job }),
                JobStatus::Died => self.search_status(tr!("Search failed"), true),
                JobStatus::Done(r) => {
                    let state = self.index_of(tab).map(|i| (tab, self.tabs[i].doc.state()));
                    let name = self
                        .index_of(tab)
                        .map(|i| self.tabs[i].doc.display_name())
                        .unwrap_or_default();
                    let (title, msg) = if r.complete {
                        (
                            tr!(
                                "Search \"{text}\" in {name}: {n} hits",
                                text = text,
                                name = name,
                                n = r.total
                            ),
                            tr!("{n} matches", n = r.total),
                        )
                    } else {
                        (
                            tr!(
                                "Search \"{text}\" in {name}: {n} hits, stopped",
                                text = text,
                                name = name,
                                n = r.total
                            ),
                            tr!("{n} matches, stopped", n = r.total),
                        )
                    };
                    self.search_status(msg, false);
                    let hits = r
                        .hits
                        .into_iter()
                        .map(|range| Hit {
                            target: Target::Tab(tab),
                            range,
                            line: 0,
                            preview: String::new(),
                        })
                        .collect();
                    self.search.results = Some(Results {
                        title,
                        base: None,
                        hits,
                        selected: None,
                        state,
                    });
                }
            },
            Running::ReplaceAll { tab, state, job } => match job.poll() {
                JobStatus::Running => {
                    self.search.running = Some(Running::ReplaceAll { tab, state, job })
                }
                JobStatus::Died => self.search_status(tr!("Replace All failed"), true),
                JobStatus::Done(None) => {
                    self.search_status(tr!("Replace All stopped; nothing was replaced"), true)
                }
                JobStatus::Done(Some(plan)) => {
                    let Some(i) = self.index_of(tab) else { return };
                    match self.tabs[i].doc.replace_ranges(state, &plan) {
                        Some(n) => {
                            self.search_status(tr!("Replaced {n} occurrences", n = n), false)
                        }
                        None => self.search_status(
                            tr!("The document changed during Replace All; nothing was replaced"),
                            true,
                        ),
                    }
                }
            },
            Running::Mark {
                tab,
                state,
                bookmark,
                job,
            } => match job.poll() {
                JobStatus::Running => {
                    self.search.running = Some(Running::Mark {
                        tab,
                        state,
                        bookmark,
                        job,
                    })
                }
                JobStatus::Died => self.search_status(tr!("Mark All failed"), true),
                JobStatus::Done(r) => {
                    let n = r.total;
                    let mut msg = match (n, r.complete) {
                        (1, true) => tr!("Marked 1 match").to_owned(),
                        (_, true) => tr!("Marked {n} matches", n = n),
                        (_, false) => tr!("Marked {n} matches (stopped)", n = n),
                    };
                    if bookmark && let Some(i) = self.index_of(tab) {
                        let doc = &mut self.tabs[i].doc;
                        if doc.state() == state {
                            let mut lines = doc.bookmarks().clone();
                            lines.extend(r.hits.iter().map(|h| doc.line_of_offset(h.start)));
                            doc.set_bookmarks(lines);
                            if r.hits.len() < n {
                                msg += &tr!(
                                    "; bookmarked the lines of the first {n}",
                                    n = r.hits.len()
                                );
                            }
                        } else {
                            msg += tr!("; the document changed, so no lines were bookmarked");
                        }
                    }
                    self.search_status(msg, false);
                }
            },
            Running::Files { dir, job } => match job.poll() {
                JobStatus::Running => self.search.running = Some(Running::Files { dir, job }),
                JobStatus::Died => self.search_status(tr!("Find in Files failed"), true),
                JobStatus::Done(r) => {
                    let summary = if r.complete {
                        tr!(
                            "{n} hits in {files} files ({searched} searched)",
                            n = r.total,
                            files = r.files_matched,
                            searched = r.files_searched
                        )
                    } else {
                        tr!(
                            "{n} hits in {files} files ({searched} searched, stopped)",
                            n = r.total,
                            files = r.files_matched,
                            searched = r.files_searched
                        )
                    };
                    self.search_status(summary.clone(), false);
                    let hits = r
                        .hits
                        .into_iter()
                        .map(|h| Hit {
                            target: Target::File(h.path),
                            range: h.range,
                            line: h.line,
                            preview: h.preview,
                        })
                        .collect();
                    let title = tr!(
                        "Find \"{text}\" in {dir}: {summary}",
                        text = text,
                        dir = dir.display(),
                        summary = summary
                    );
                    self.search.results = Some(Results {
                        title,
                        base: Some(dir),
                        hits,
                        selected: None,
                        state: None,
                    });
                }
            },
        }
    }

    pub(super) fn set_search_dir(&mut self, dir: PathBuf) {
        self.search.dir = dir.display().to_string();
    }

    fn goto_hit(&mut self, i: usize) {
        let Some(res) = &mut self.search.results else {
            return;
        };
        res.selected = Some(i);
        let hit = &res.hits[i];
        let range = hit.range.clone();
        let target = match &hit.target {
            Target::Tab(id) => Target::Tab(*id),
            Target::File(p) => Target::File(p.clone()),
        };
        match target {
            Target::Tab(id) => match self.index_of(id) {
                Some(t) => {
                    self.active = t;
                    let len = self.tabs[t].doc.len();
                    self.tabs[t]
                        .view
                        .select(range.start.min(len)..range.end.min(len));
                }
                None => self.notify(tr!("That document was closed")),
            },
            Target::File(path) => {
                if self.open(path) {
                    self.tab().view.select(range);
                }
            }
        }
    }

    // ----- UI ----------------------------------------------------------------

    pub(super) fn search_window(&mut self, ctx: &egui::Context) {
        if !self.search.open {
            return;
        }
        let mut open = true;
        let mut action = None;
        let s = &mut self.search;
        let shown = egui::Window::new(tr!("Find"))
            .id(egui::Id::unique("find-window"))
            .open(&mut open)
            .collapsible(false)
            .resizable(false)
            .default_pos([380.0, 120.0])
            .show(ctx, |ui| {
                ui.horizontal(|ui| {
                    ui.selectable_value(&mut s.panel, SearchPanel::Find, tr!("Find"));
                    ui.selectable_value(&mut s.panel, SearchPanel::Replace, tr!("Replace"));
                    ui.selectable_value(&mut s.panel, SearchPanel::Files, tr!("Find in Files"));
                    ui.selectable_value(&mut s.panel, SearchPanel::Mark, tr!("Mark"));
                });
                ui.separator();
                // A single-line field gives up the focus on Enter: take it
                // back, so Enter can be pressed again for the next match.
                let enter = |r: &egui::Response| {
                    let hit = r.lost_focus() && r.ctx.input(|i| i.key_pressed(Key::Enter));
                    if hit {
                        r.request_focus();
                    }
                    hit
                };
                let default_action = match s.panel {
                    SearchPanel::Files => Action::FindInFiles,
                    SearchPanel::Mark => Action::MarkAll,
                    SearchPanel::Find | SearchPanel::Replace => Action::FindNext,
                };
                egui::Grid::new("search-fields")
                    .num_columns(2)
                    .spacing([8.0, 6.0])
                    .show(ui, |ui| {
                        ui.label(tr!("Find what:"));
                        let out = TextEdit::singleline(&mut s.query.text)
                            .desired_width(340.0)
                            .show(ui);
                        let entered = enter(&out.response);
                        if entered {
                            action = Some(default_action);
                        }
                        // On opening and after each search.
                        if std::mem::take(&mut s.focus_query) || entered {
                            select_all_text(ui.ctx(), out);
                        }
                        ui.end_row();
                        if s.panel == SearchPanel::Replace {
                            ui.label(tr!("Replace with:"));
                            let r =
                                ui.add(TextEdit::singleline(&mut s.replace).desired_width(340.0));
                            if enter(&r) {
                                action = Some(default_action);
                            }
                            ui.end_row();
                        }
                        if s.panel == SearchPanel::Files {
                            ui.label(tr!("Filters:"));
                            let r = ui.add(
                                TextEdit::singleline(&mut s.filters)
                                    .hint_text(tr!("*.rs *.txt !*.lock"))
                                    .desired_width(340.0),
                            );
                            if enter(&r) {
                                action = Some(Action::FindInFiles);
                            }
                            ui.end_row();
                            ui.label(tr!("Directory:"));
                            ui.horizontal(|ui| {
                                ui.add(TextEdit::singleline(&mut s.dir).desired_width(306.0));
                                if ui.button("…").on_hover_text(tr!("Choose folder")).clicked() {
                                    action = Some(Action::PickFolder);
                                }
                            });
                            ui.end_row();
                        }
                    });
                ui.add_space(4.0);
                ui.horizontal(|ui| {
                    ui.checkbox(&mut s.query.match_case, tr!("Match case"));
                    ui.checkbox(&mut s.query.whole_word, tr!("Whole word"));
                    match s.panel {
                        SearchPanel::Files => {
                            ui.checkbox(&mut s.hidden, tr!("In hidden folders"));
                        }
                        SearchPanel::Mark => {
                            ui.checkbox(&mut s.mark_bookmark, tr!("Bookmark line"))
                                .on_hover_text(tr!("Also bookmark every line with a match"));
                        }
                        SearchPanel::Find | SearchPanel::Replace => {
                            ui.checkbox(&mut s.wrap, tr!("Wrap around"));
                        }
                    }
                });
                ui.horizontal(|ui| {
                    ui.label(tr!("Mode:"));
                    ui.radio_value(&mut s.query.mode, Mode::Normal, tr!("Normal"));
                    ui.radio_value(&mut s.query.mode, Mode::Extended, tr!("Extended"))
                        .on_hover_text(r"\n \r \t \0 \\ \xHH");
                    ui.radio_value(&mut s.query.mode, Mode::Regex, tr!("Regular expression"))
                        .on_hover_text(format!(
                            "{} $1, \\1, \\n, \\t",
                            tr!("Rust regex syntax; in the replacement:")
                        ));
                });
                ui.separator();
                ui.horizontal(|ui| {
                    let mut button = |ui: &mut egui::Ui, label: &str, a: Action| {
                        if ui.button(label).clicked() {
                            action = Some(a);
                        }
                    };
                    match s.panel {
                        SearchPanel::Find => {
                            button(ui, tr!("Find Next"), Action::FindNext);
                            button(ui, tr!("Find Previous"), Action::FindPrev);
                            button(ui, tr!("Count"), Action::Count);
                            button(ui, tr!("Find All"), Action::FindAll);
                        }
                        SearchPanel::Replace => {
                            button(ui, tr!("Find Next"), Action::FindNext);
                            button(ui, tr!("Replace"), Action::Replace);
                            button(ui, tr!("Replace All"), Action::ReplaceAll);
                        }
                        SearchPanel::Files => button(ui, tr!("Find All"), Action::FindInFiles),
                        SearchPanel::Mark => {
                            button(ui, tr!("Mark All"), Action::MarkAll);
                            button(ui, tr!("Clear All Marks"), Action::ClearMarks);
                        }
                    }
                });
                if let Some(run) = &s.running {
                    ui.horizontal(|ui| {
                        ui.spinner();
                        ui.label(run.progress_text());
                        if ui.button(tr!("Stop")).clicked() {
                            action = Some(Action::Stop);
                        }
                    });
                } else if let Some((msg, error)) = &s.status {
                    let color = if *error {
                        super::error_color(ui.visuals())
                    } else {
                        ui.visuals().text_color()
                    };
                    ui.label(RichText::new(msg).color(color));
                }
            });
        self.find_layer = shown.map(|r| r.response.layer_id);
        if !open {
            self.search.open = false;
        }
        if let Some(a) = action {
            self.search_action(a);
        }
    }

    /// The bottom panel listing Find All / Find in Files hits.
    pub(super) fn results_panel(&mut self, ui: &mut egui::Ui) {
        if self.search.results.is_none() {
            return;
        }
        let mut close = false;
        let mut go = None;
        egui::Panel::bottom("results")
            .resizable(true)
            .default_size(180.0)
            .min_size(60.0)
            .show(ui, |ui| {
                let res = self.search.results.as_ref().expect("checked above");
                let outdated = res.state.is_some_and(|(id, st)| {
                    self.index_of(id)
                        .is_none_or(|t| self.tabs[t].doc.state() != st)
                });
                ui.horizontal(|ui| {
                    ui.label(RichText::new(&res.title).strong());
                    if outdated {
                        ui.label(
                            RichText::new(tr!("(document changed since; results may be off)"))
                                .weak(),
                        );
                    }
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if ui
                            .small_button("×")
                            .on_hover_text(tr!("Close results"))
                            .clicked()
                        {
                            close = true;
                        }
                    });
                });
                let row_h = ui.text_style_height(&egui::TextStyle::Monospace) + 4.0;
                egui::ScrollArea::both().auto_shrink(false).show_rows(
                    ui,
                    row_h,
                    res.hits.len(),
                    |ui, rows| {
                        for i in rows {
                            let hit = &res.hits[i];
                            let text = match &hit.target {
                                Target::File(path) => {
                                    let shown = res
                                        .base
                                        .as_deref()
                                        .and_then(|b| path.strip_prefix(b).ok())
                                        .unwrap_or(path);
                                    format!("{}:{}: {}", shown.display(), hit.line + 1, hit.preview)
                                }
                                Target::Tab(id) => match self.index_of(*id) {
                                    Some(t) => {
                                        let doc = &self.tabs[t].doc;
                                        let line = doc.line_of_offset(hit.range.start);
                                        let bytes = doc.line_bytes(line, 300).unwrap_or_default();
                                        let preview =
                                            String::from_utf8_lossy(&bytes).replace('\t', "    ");
                                        tr!("Line {n}: {preview}", n = line + 1, preview = preview)
                                    }
                                    None => tr!("(document closed)").to_owned(),
                                },
                            };
                            let r = ui.selectable_label(
                                res.selected == Some(i),
                                RichText::new(text).monospace(),
                            );
                            if r.clicked() {
                                go = Some(i);
                            }
                        }
                    },
                );
            });
        if close {
            self.search.results = None;
        } else if let Some(i) = go {
            self.goto_hit(i);
        }
    }

    pub(super) fn goto_dialog(&mut self, ctx: &egui::Context) {
        let Some(text) = &mut self.search.goto else {
            return;
        };
        let tab = &mut self.tabs[self.active];
        let lines = tab.doc.line_count();
        let mut go = false;
        let modal = egui::Modal::new(egui::Id::unique("goto-line")).show(ctx, |ui| {
            ui.heading(tr!("Go To Line"));
            ui.label(tr!("Line number (1 – {lines}):", lines = lines));
            let r = ui.add(TextEdit::singleline(text).desired_width(160.0));
            // A single-line field gives up focus on Enter.
            go = (r.lost_focus() || r.has_focus()) && ui.input(|i| i.key_pressed(Key::Enter));
            if !go {
                r.request_focus();
            }
            ui.horizontal(|ui| {
                go |= ui.button(tr!("Go")).clicked();
                if ui.button(tr!("Cancel")).clicked() {
                    ui.close();
                }
            });
        });
        if go {
            match text.trim().parse::<usize>() {
                Ok(n) if n >= 1 => {
                    let line = (n - 1).min(lines.saturating_sub(1));
                    let pos = tab.doc.line_range(line).map_or(0, |r| r.start);
                    tab.view.select(pos..pos);
                    tab.view.focus();
                    self.search.goto = None;
                }
                _ => text.clear(),
            }
        } else if modal.should_close() {
            self.search.goto = None;
        }
    }
}
