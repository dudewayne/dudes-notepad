//! The egui application shell: menu, tabs, editor, status bar, dialogs.
//!
//! Nothing slow runs on the UI thread: files are indexed and saved on
//! worker threads, and file dialogs run on their own thread too. Their
//! results come back through channels and are picked up each frame.

use crate::i18n::tr;
use std::path::PathBuf;
use std::sync::mpsc;
use std::time::{Duration, Instant};

use dnp_core::lines::LineOp;
use dnp_core::{Document, SaveOutcome, Source};
use eframe::egui::{self, Color32, Key, KeyboardShortcut, Modifiers, RichText};

use crate::editor::{self, EditorState, FoldOp};
use crate::settings::{SessionFile, Settings, ThemeChoice, ZOOM_DEFAULT, ZOOM_MAX, ZOOM_MIN};
use dnp_core::folds::IndentFolds;
use dnp_syntax::{Lang, Syntax};

mod about;
mod disk;
mod encoding;
mod macros;
mod prefs;
mod quick;
mod report;
mod search;
mod toolbar;
mod unsaved;
mod words;
use search::{Action, SearchPanel, SearchUi};

/// How long status-bar messages stay visible.
const MESSAGE_TTL: Duration = Duration::from_secs(6);
/// Repaint rate while background work (indexing, saving) is running.
const PROGRESS_TICK: Duration = Duration::from_millis(100);

/// Stable tab identity; indices shift when tabs close.
type TabId = u64;

struct Tab {
    id: TabId,
    doc: Document,
    view: EditorState,
    /// Close this tab once its running save succeeds.
    close_after_save: bool,
    lang: LangChoice,
    /// The N of "new N" this tab was given (kept after a Save As, which
    /// then frees the number).
    untitled: Option<u32>,
    syntax: Option<Syntax>,
    /// The file changed or vanished on disk; waiting for the user.
    disk_notice: Option<dnp_core::DiskState>,
    /// The bar already said that text was lost to a truncated file.
    lost_warned: bool,
    /// Name of the backup holding this tab's unsaved text.
    backup: Option<String>,
    /// What the backup was last written for.
    backed_up: Option<unsaved::BackupKey>,
    /// Restored text waiting for the document to become editable.
    pending: Option<unsaved::Pending>,
    /// Fold regions by indentation (for text without a syntax tree).
    indent_folds: IndentFolds,
    /// In the right-hand view of a split window.
    right: bool,
    /// A clone in the other view, showing the same document.
    twin: Option<TabId>,
    /// The document is with the twin (this tab holds an empty stand-in).
    away: bool,
}

/// The language the user picked for a tab.
#[derive(Clone, Copy, PartialEq)]
enum LangChoice {
    Auto,
    Plain,
    Fixed(&'static Lang),
}

impl LangChoice {
    const PLAIN: &str = "Plain text";

    fn from_name(name: &str) -> Option<Self> {
        if name == Self::PLAIN {
            return Some(Self::Plain);
        }
        dnp_syntax::by_name(name).map(Self::Fixed)
    }

    /// The name stored in the settings; `None` for detection.
    fn name(self) -> Option<&'static str> {
        match self {
            Self::Auto => None,
            Self::Plain => Some(Self::PLAIN),
            Self::Fixed(l) => Some(l.name),
        }
    }
}

impl Tab {
    /// The language picked or detected, whatever the file size.
    fn wanted_lang(&self) -> Option<&'static Lang> {
        match self.lang {
            LangChoice::Plain => None,
            LangChoice::Fixed(l) => Some(l),
            LangChoice::Auto => {
                let head = self.doc.slice(0..self.doc.len().min(256));
                let first = head.split(|&b| b == b'\n').next().unwrap_or_default();
                dnp_syntax::detect(self.doc.path(), first)
            }
        }
    }

    /// Creates, replaces or drops the highlighter to match the language
    /// choice, file name and size. Cheap; called every frame.
    fn refresh_syntax(&mut self) {
        let len = self.doc.len();
        let want = self.wanted_lang().filter(|l| len <= l.max_size());
        if want != self.syntax.as_ref().map(Syntax::lang) {
            self.syntax = want.map(|l| Syntax::new(l, &mut self.doc));
            if self.syntax.is_none() {
                self.doc.track_changes(false);
            }
        }
    }

    fn lang_label(&self) -> (String, Option<String>) {
        match &self.syntax {
            Some(s) => match s.error() {
                Some(e) => (
                    s.lang().name.to_owned(),
                    Some(tr!("Highlighting failed: {e}", e = e)),
                ),
                None => (s.lang().name.to_owned(), None),
            },
            None => match self.wanted_lang() {
                Some(l) => (
                    tr!("Plain text").to_owned(),
                    Some(tr!(
                        "Not highlighted: {lang} files are highlighted up to {size}",
                        lang = l.name,
                        size = human_size(l.max_size())
                    )),
                ),
                None => (tr!("Plain text").to_owned(), None),
            },
        }
    }

    fn label(&self) -> String {
        let star = if self.doc.is_modified() { "*" } else { "" };
        format!("{}{star}", self.doc.display_name())
    }
}

/// Answers from a file dialog running on its own thread.
enum DialogReply {
    Open(Vec<PathBuf>),
    SaveAs {
        tab: TabId,
        then_close: bool,
        path: Option<PathBuf>,
    },
    /// Folder for Find in Files.
    Folder(Option<PathBuf>),
    /// How printing ended.
    Printed(String),
}

pub struct DnpApp {
    ctx: egui::Context,
    tabs: Vec<Tab>,
    next_id: TabId,
    active: usize,
    message: Option<(String, Instant)>,
    /// Last title sent to the window; resending every frame forces repaints.
    title: String,
    /// Tab whose unsaved changes we are asking about.
    prompt: Option<TabId>,
    /// Working through unsaved tabs before quitting.
    exiting: bool,
    /// Tabs that Close All (or Close Others / to the Right) still has to
    /// close; unsaved ones are asked about one by one.
    to_close: Vec<TabId>,
    /// The window Esc closes: the one last opened or clicked into.
    esc_window: Option<ToolWindow>,
    /// Where the Find and Preferences windows were drawn (last frame).
    find_layer: Option<egui::LayerId>,
    prefs_layer: Option<egui::LayerId>,
    /// `dnp --no-session`: the last session is neither reopened nor
    /// replaced, and unsaved text is not kept (exit asks instead).
    no_session: bool,
    /// A private window: nothing about it is written to dnp's data folder.
    private: bool,
    /// The look applied (see `apply_theme`).
    shade: crate::appearance::Shade,
    /// The tab bars' scroll positions as last shown (left, right view).
    tab_scroll: [TabScroll; 2],
    /// An offset for a tab bar to scroll to (its arrow buttons).
    tab_scroll_to: [Option<f32>; 2],
    /// The tab each tab bar last scrolled into view.
    tab_shown: [Option<TabId>; 2],
    /// With the window split: the tab shown in the view without the focus.
    other: Option<TabId>,
    /// The active tab when the views were last settled.
    settled: Option<TabId>,
    /// File → Save All is asking for names of new files, one by one.
    saving_all: bool,
    allow_close: bool,
    /// The file dialog currently open, if any.
    dialog: Option<mpsc::Receiver<DialogReply>>,
    settings: Settings,
    search: SearchUi,
    quick: quick::QuickSearch,
    /// Words for completion.
    words: words::Words,
    macros: macros::Macros,
    /// Files dropped under Wayland (winit only reports them on X11).
    wayland_drops: Option<crate::wayland_dnd::Drops>,
    last_disk_check: std::time::Instant,
    /// Where unsaved text is kept between runs; `None` if unavailable.
    backups: Option<crate::backup::Store>,
    last_backup: Instant,
    /// The desktop's light/dark preference, for ThemeChoice::System.
    system_theme: crate::appearance::SystemTheme,
    /// Edit → Preferences is showing.
    prefs_open: bool,
    /// The page Preferences shows (kept while dnp runs).
    prefs_page: prefs::Page,
    /// Help → About is showing.
    about_open: bool,
    /// Help → Report a Bug is showing.
    report: Option<report::ReportForm>,
    /// The graphics adapter and driver, for bug reports.
    renderer: Option<String>,
    /// Files handed over by dnp processes started later.
    instance: Option<crate::instance::Listener>,
    /// The app icon for the About dialog, loaded when first shown.
    about_icon: Option<Option<egui::TextureHandle>>,
}

impl DnpApp {
    pub fn new(
        cc: &eframe::CreationContext<'_>,
        open: crate::cli::OpenRequest,
        no_session: bool,
        private: bool,
        socket: Option<PathBuf>,
    ) -> Self {
        let mut settings: Settings = cc
            .storage
            .and_then(|s| eframe::get_value(s, eframe::APP_KEY))
            .unwrap_or_default();
        if private {
            settings.make_private();
        }
        crate::i18n::set(
            crate::i18n::UiLang::from_code(&settings.ui_language)
                .unwrap_or_else(crate::i18n::UiLang::of_system),
        );
        let mut app = Self {
            ctx: cc.egui_ctx.clone(),
            tabs: Vec::new(),
            next_id: 0,
            active: 0,
            message: None,
            title: String::new(),
            prompt: None,
            exiting: false,
            to_close: Vec::new(),
            esc_window: None,
            find_layer: None,
            prefs_layer: None,
            no_session,
            private,
            // Not a real shade yet: `apply_theme` sets the visuals first time.
            shade: crate::appearance::Shade::Light,
            tab_scroll: Default::default(),
            tab_scroll_to: [None; 2],
            tab_shown: [None; 2],
            other: None,
            settled: None,
            saving_all: false,
            allow_close: false,
            dialog: None,
            settings,
            search: SearchUi::default(),
            quick: quick::QuickSearch::default(),
            words: words::Words::default(),
            macros: macros::Macros::default(),
            wayland_drops: wayland_drops(cc),
            last_disk_check: std::time::Instant::now(),
            backups: if private { None } else { Self::open_backups() },
            last_backup: Instant::now(),
            system_theme: crate::appearance::SystemTheme::watch(cc.egui_ctx.clone()),
            prefs_open: false,
            prefs_page: prefs::Page::default(),
            about_open: false,
            report: None,
            renderer: cc.wgpu_render_state.as_ref().map(|s| {
                let i = s.adapter.get_info();
                format!(
                    "{} ({:?}, {} {})",
                    i.name, i.backend, i.driver, i.driver_info
                )
                .replace(" )", ")")
            }),
            about_icon: None,
            instance: socket.and_then(|s| crate::instance::Listener::start(s, cc.egui_ctx.clone())),
        };
        app.macros = macros::Macros::from_saved(&app.settings.last_macro);
        app.apply_theme(&cc.egui_ctx);
        // Ctrl+Plus/Minus/0 zoom the editor text (below), not the whole UI.
        cc.egui_ctx.options_mut(|o| o.zoom_with_keyboard = false);
        // egui quits on Ctrl+Q by default; here Ctrl+Q toggles comments.
        cc.egui_ctx.options_mut(|o| o.quit_shortcuts.clear());
        app.push_tab(Document::new_empty());

        // Reopen the last session, then the files from the command line.
        // With --no-session the saved session stays as it is, for next time.
        let session = if no_session {
            Vec::new()
        } else {
            std::mem::take(&mut app.settings.session)
        };
        let mut session_active = None;
        let reopen = app.settings.reopen_session;
        for (i, f) in session.iter().enumerate() {
            // A tab with unsaved text comes back from its backup.
            let restored = f.backup.as_deref().is_some_and(|b| app.restore_backup(b))
                // Older versions could save a relative path: it would name
                // another file when dnp starts in another folder.
                || (reopen && f.path.is_absolute() && f.path.is_file() && app.open(f.path.clone()) && {
                    app.tab().view.restore(f.cursor, f.top_line);
                    true
                });
            if restored {
                app.tab().doc.set_bookmarks(f.bookmarks.iter().copied());
                if let Some(n) = f.untitled {
                    app.set_untitled_number(n);
                }
            }
            if restored && i == app.settings.session_active {
                session_active = Some(app.active);
            }
        }
        if !no_session {
            app.restore_orphans();
        }
        // Told once; Report a Bug still offers the error until it is sent.
        if let Some(crash) = crate::crash::last().filter(|c| !c.seen && !private) {
            app.notify(tr!(
                "dnp stopped because of an error last time. Help → Report a Bug can send it to the developer."
            ));
            crate::crash::mark_seen(&crash);
        }
        if let Some(a) = session_active {
            app.active = a;
        }
        app.open_request(open);
        app
    }

    /// Opens what the command line asked for (here or in a later `dnp`):
    /// files, standard input, and where to put the cursor in them.
    fn open_request(&mut self, req: crate::cli::OpenRequest) {
        let lang = req.lang.as_deref().map(|n| {
            if crate::cli::is_plain(n) {
                LangChoice::Plain
            } else {
                dnp_syntax::lookup(n).map_or(LangChoice::Auto, LangChoice::Fixed)
            }
        });
        let mut opened = Vec::new();
        for f in req.files {
            if self.open(f) {
                opened.push(self.tab().id);
            }
        }
        if let Some(text) = req.stdin {
            let mut doc = Document::from_source(None, Source::from_bytes(text), self.repaint_fn());
            // It exists nowhere on disk: keep it or ask about it on exit.
            doc.mark_unsaved();
            self.drop_blank_tab();
            self.push_tab(doc);
            opened.push(self.tab().id);
        }
        // A column alone means that column of the first line.
        let goto = req
            .line
            .or(req.column.map(|_| 1))
            .map(|l| (l, req.column.unwrap_or(1)));
        for id in opened {
            let Some(i) = self.index_of(id) else { continue };
            let tab = &mut self.tabs[i];
            if let Some(l) = lang {
                tab.lang = l;
            }
            if let Some((line, column)) = goto {
                tab.view.go_to(line, column);
            }
        }
    }

    /// Switches egui between light and dark as the setting (or the
    /// desktop) asks, with Dark Light's greys in place of dark's.
    fn apply_theme(&mut self, ctx: &egui::Context) {
        let wanted = match self.settings.theme {
            ThemeChoice::Light => egui::Theme::Light,
            ThemeChoice::Dark | ThemeChoice::DarkLight => egui::Theme::Dark,
            ThemeChoice::System => self
                .system_theme
                .get()
                .or_else(|| ctx.system_theme())
                .unwrap_or(egui::Theme::Dark),
        };
        let shade = crate::appearance::Shade::of(self.settings.theme, wanted == egui::Theme::Dark);
        if shade != self.shade {
            self.shade = shade;
            ctx.set_visuals_of(wanted, shade.visuals());
        }
        if ctx.theme() != wanted {
            ctx.set_theme(wanted);
        }
    }

    /// Bookmarks the cursor's line, or removes its bookmark.
    fn toggle_bookmark(&mut self) {
        let tab = self.tab();
        let line = tab.doc.line_of_offset(tab.view.cursor);
        tab.doc.toggle_bookmark(line);
    }

    /// Moves the cursor to the next (or previous) bookmarked line.
    fn jump_to_bookmark(&mut self, forward: bool) {
        let tab = self.tab();
        let line = tab.doc.line_of_offset(tab.view.cursor);
        match tab.doc.next_bookmark(line, forward) {
            Some(l) => {
                let pos = tab.doc.line_range(l).map_or(0, |r| r.start);
                tab.view.select(pos..pos);
                tab.view.focus();
            }
            None => self.notify(tr!(
                "No bookmarks in this file (Ctrl+F2 or click next to a line number)"
            )),
        }
    }

    fn tab(&mut self) -> &mut Tab {
        &mut self.tabs[self.active]
    }

    fn index_of(&self, id: TabId) -> Option<usize> {
        self.tabs.iter().position(|t| t.id == id)
    }

    fn notify(&mut self, msg: impl Into<String>) {
        self.message = Some((msg.into(), Instant::now()));
    }

    fn repaint_fn(&self) -> impl FnOnce() + Send + 'static {
        let ctx = self.ctx.clone();
        move || ctx.request_repaint()
    }

    /// The lowest N no open new file uses, for "new N" (as Notepad++).
    /// A number is also taken when an open tab shows that name already,
    /// such as a file saved as "new 2".
    fn free_untitled_number(&self) -> u32 {
        let used: Vec<u32> = self
            .tabs
            .iter()
            .filter(|t| t.doc.path().is_none())
            .filter_map(|t| t.untitled)
            .collect();
        let names: Vec<String> = self.tabs.iter().map(|t| t.doc.display_name()).collect();
        lowest_unused(&used, |n| names.contains(&tr!("new {n}", n = n)))
    }

    /// Names the active tab "new `n`" (a number kept in the session).
    fn set_untitled_number(&mut self, n: u32) {
        let tab = self.tab();
        if tab.doc.path().is_none() {
            tab.untitled = Some(n);
            tab.doc.set_untitled_name(tr!("new {n}", n = n));
        }
    }

    fn push_tab(&mut self, mut doc: Document) {
        let untitled = doc.path().is_none().then(|| self.free_untitled_number());
        if let Some(n) = untitled {
            doc.set_untitled_name(tr!("new {n}", n = n));
        }
        self.next_id += 1;
        let lang = doc
            .path()
            .and_then(|p| self.settings.language_of(p))
            .and_then(LangChoice::from_name)
            .unwrap_or(LangChoice::Auto);
        self.tabs.push(Tab {
            id: self.next_id,
            doc,
            view: EditorState::default(),
            close_after_save: false,
            lang,
            untitled,
            syntax: None,
            disk_notice: None,
            lost_warned: false,
            backup: None,
            backed_up: None,
            pending: None,
            indent_folds: IndentFolds::default(),
            right: self.tabs.get(self.active).is_some_and(|t| t.right),
            twin: None,
            away: false,
        });
        self.active = self.tabs.len() - 1;
    }

    /// Shows `text`, built into dnp, as a read-only Markdown tab named
    /// `name`; if that tab is open already, switches to it.
    fn open_builtin(&mut self, name: &str, text: &'static str) {
        let open = self.tabs.iter().position(|t| {
            !t.away
                && t.doc.is_read_only()
                && t.doc.path().is_none()
                && t.doc.display_name() == name
        });
        if let Some(i) = open {
            self.select(i);
            return;
        }
        let mut doc = Document::from_source(
            None,
            Source::from_bytes(text.as_bytes().to_vec()),
            self.repaint_fn(),
        );
        doc.set_read_only(true);
        self.drop_blank_tab();
        self.push_tab(doc);
        let tab = self.tab();
        tab.untitled = None;
        tab.doc.set_untitled_name(name);
        tab.lang = LangChoice::from_name("Markdown").unwrap_or(LangChoice::Auto);
    }

    /// Opens `path` (or switches to it if already open). Returns success.
    fn open(&mut self, path: PathBuf) -> bool {
        // Absolute, so the session and backups find the same file again
        // when dnp starts in another folder.
        let path = std::path::absolute(&path).unwrap_or(path);
        if let Some(i) = self
            .tabs
            .iter()
            .position(|t| t.doc.path() == Some(path.as_path()))
        {
            self.active = i;
            return true;
        }
        match Document::open_with_notify(&path, self.repaint_fn()) {
            Ok(doc) => {
                self.drop_blank_tab();
                self.push_tab(doc);
                self.settings.add_recent(&path);
                self.report_decoding(self.active);
                true
            }
            Err(e) => {
                self.notify(e.to_string());
                false
            }
        }
    }

    /// Removes the active tab if it is an untouched new one, like
    /// Notepad++ does when a file opens.
    fn drop_blank_tab(&mut self) {
        let t = &self.tabs[self.active];
        if t.doc.path().is_none() && t.doc.is_empty() && !t.doc.is_modified() && t.pending.is_none()
        {
            self.tabs.remove(self.active);
            self.active = self.active.min(self.tabs.len().saturating_sub(1));
        }
    }

    // ----- dialogs ---------------------------------------------------------

    /// Runs a portal file dialog on its own thread so the UI stays live.
    fn spawn_dialog(&mut self, job: impl FnOnce() -> DialogReply + Send + 'static) -> bool {
        if self.dialog.is_some() {
            self.notify(tr!("A file dialog is already open"));
            return false;
        }
        let (tx, rx) = mpsc::channel();
        let repaint = self.repaint_fn();
        std::thread::spawn(move || {
            let _ = tx.send(job());
            repaint();
        });
        self.dialog = Some(rx);
        true
    }

    fn open_dialog(&mut self) {
        let dir = self.tabs[self.active]
            .doc
            .path()
            .and_then(|p| p.parent())
            .map(ToOwned::to_owned);
        self.spawn_dialog(move || {
            let mut d = rfd::FileDialog::new();
            if let Some(dir) = dir {
                d = d.set_directory(dir);
            }
            DialogReply::Open(d.pick_files().unwrap_or_default())
        });
    }

    fn poll_dialog(&mut self) {
        let Some(rx) = &self.dialog else { return };
        let reply = match rx.try_recv() {
            Ok(r) => r,
            Err(mpsc::TryRecvError::Empty) => return,
            Err(mpsc::TryRecvError::Disconnected) => {
                self.dialog = None;
                self.cancel_closing();
                return;
            }
        };
        self.dialog = None;
        match reply {
            DialogReply::Folder(dir) => {
                if let Some(dir) = dir {
                    self.set_search_dir(dir);
                }
            }
            DialogReply::Open(paths) => {
                for p in paths {
                    self.open(p);
                }
            }
            DialogReply::Printed(msg) => self.notify(msg),
            DialogReply::SaveAs {
                tab,
                then_close,
                path,
            } => match (self.index_of(tab), path) {
                (Some(i), Some(path)) => self.start_save(i, path, then_close),
                // Cancelled: also cancels a close or exit that wanted this save.
                _ => self.cancel_closing(),
            },
        }
    }

    // ----- saving ----------------------------------------------------------

    /// Prints the active tab: the desktop's print dialog, then the printer.
    fn print(&mut self) {
        let doc = &self.tabs[self.active].doc;
        if !doc.is_ready() {
            self.notify(tr!("Wait until the file has loaded to print it"));
            return;
        }
        if doc.len() > crate::print::MAX_BYTES {
            self.notify(tr!(
                "Too large to print (over {size})",
                size = human_size(crate::print::MAX_BYTES)
            ));
            return;
        }
        let snap = doc.snapshot();
        let title = doc.display_name();
        if self.spawn_dialog(move || DialogReply::Printed(crate::print::print(snap, &title))) {
            self.notify(tr!("Preparing to print…"));
        }
    }

    fn save(&mut self, i: usize, then_close: bool) {
        let i = self.holder(i);
        match self.tabs[i].doc.path() {
            Some(p) => self.start_save(i, p.to_owned(), then_close),
            None => self.save_as(i, then_close),
        }
    }

    fn save_as(&mut self, i: usize, then_close: bool) {
        let i = self.holder(i);
        let tab = self.tabs[i].id;
        let doc = &self.tabs[i].doc;
        let name = doc.display_name();
        let dir = doc.path().and_then(|p| p.parent()).map(ToOwned::to_owned);
        self.spawn_dialog(move || {
            let mut d = rfd::FileDialog::new().set_file_name(name);
            if let Some(dir) = dir {
                d = d.set_directory(dir);
            }
            DialogReply::SaveAs {
                tab,
                then_close,
                path: d.save_file(),
            }
        });
    }

    fn start_save(&mut self, i: usize, path: PathBuf, then_close: bool) {
        let i = self.holder(i);
        let repaint = self.repaint_fn();
        match self.tabs[i].doc.start_save(path, repaint) {
            Ok(()) => self.tabs[i].close_after_save |= then_close,
            Err(e) => {
                self.cancel_closing();
                self.notify(e.to_string());
            }
        }
    }

    /// Picks up finished indexing and saves; closes tabs waiting on a save.
    fn poll_tabs(&mut self) {
        let mut to_close = Vec::new();
        let mut events = Vec::new();
        for tab in &mut self.tabs {
            match tab.doc.poll() {
                Some(SaveOutcome::Saved(path)) => {
                    // Typing during the save leaves it modified: keep it open.
                    if tab.close_after_save && !tab.doc.is_modified() {
                        to_close.push(tab.id);
                    }
                    tab.close_after_save = false;
                    events.push(Ok(path));
                }
                Some(SaveOutcome::Failed(e)) => {
                    tab.close_after_save = false;
                    events.push(Err(e));
                }
                None => {}
            }
        }
        for ev in events {
            match ev {
                Ok(path) => {
                    let name = path
                        .file_name()
                        .map(|n| n.to_string_lossy().into_owned())
                        .unwrap_or_default();
                    self.settings.add_recent(&path);
                    self.notify(tr!("Saved {name}", name = name));
                }
                Err(e) => {
                    self.cancel_closing();
                    self.notify(e.to_string());
                }
            }
        }
        for id in to_close {
            if let Some(i) = self.index_of(id) {
                self.close(i);
            }
        }
    }

    // ----- closing ---------------------------------------------------------

    /// Closes tab `i`, asking first if it has unsaved changes.
    fn request_close(&mut self, i: usize) {
        if self.tabs[i].twin.is_some() && !self.tabs[self.holder(i)].doc.is_saving() {
            // The document stays open in the other view.
            self.close(i);
            return;
        }
        let i = self.holder(i);
        let tab = &mut self.tabs[i];
        if tab.doc.is_saving() {
            tab.close_after_save = true;
        } else if tab.doc.is_modified() {
            self.active = i;
            self.prompt = Some(tab.id);
        } else {
            self.close(i);
        }
    }

    fn close(&mut self, i: usize) {
        // A clone closes alone: its twin keeps the document.
        if let Some(j) = self.tabs[i].twin.and_then(|t| self.index_of(t)) {
            if !self.tabs[i].away {
                self.swap_doc(j, i);
            }
            self.tabs[j].twin = None;
        }
        self.forget_backup(i);
        let closed = self.tabs.remove(i);
        if self.tabs.is_empty() {
            self.push_tab(Document::new_empty());
        }
        let was_active = self.active == i;
        if self.active > i {
            self.active -= 1;
        }
        self.active = self.active.min(self.tabs.len() - 1);
        if was_active {
            // The neighbour in the same view; with none left there, the
            // other view's tab (the split closes).
            let side = (0..self.tabs.len())
                .filter(|&k| self.tabs[k].right == closed.right)
                .min_by_key(|&k| (k < i, k.abs_diff(i)));
            let other = self.other.and_then(|id| self.index_of(id));
            if let Some(k) = side.or(other) {
                self.active = k;
            }
        }
        self.settle_views();
        self.tab().view.focus();
    }

    /// Stops an exit, Close All or Save All (a save was cancelled or failed).
    fn cancel_closing(&mut self) {
        self.exiting = false;
        self.to_close.clear();
        self.saving_all = false;
    }

    /// Saves every modified tab. Files with a name are saved at once; new
    /// files then get a Save As dialog each, one after another.
    fn save_all(&mut self) {
        for i in 0..self.tabs.len() {
            let doc = &self.tabs[i].doc;
            if doc.is_modified() && !doc.is_saving() && doc.path().is_some() {
                self.save(i, false);
            }
        }
        self.saving_all = true;
    }

    /// Closes every tab, asking about unsaved ones one by one as on exit.
    fn close_all(&mut self) {
        self.to_close = self.tabs.iter().map(|t| t.id).collect();
    }

    /// Closes every tab but tab `keep` in its view.
    fn close_others(&mut self, keep: usize) {
        let (keep, side) = (self.tabs[keep].id, self.tabs[keep].right);
        self.to_close = self
            .tabs
            .iter()
            .filter(|t| t.right == side && t.id != keep)
            .map(|t| t.id)
            .collect();
    }

    /// Closes the tabs to the right of tab `i` in its view.
    fn close_to_the_right(&mut self, i: usize) {
        let side = self.tabs[i].right;
        self.to_close = self.tabs[i + 1..]
            .iter()
            .filter(|t| t.right == side)
            .map(|t| t.id)
            .collect();
    }

    // ----- split view ------------------------------------------------------

    /// Whether the window is split: there are tabs in both views.
    fn split(&self) -> bool {
        self.tabs.iter().any(|t| t.right) && self.tabs.iter().any(|t| !t.right)
    }

    /// The tab holding tab `i`'s document: `i`, or its clone.
    fn holder(&self, i: usize) -> usize {
        match self.tabs[i].twin.and_then(|t| self.index_of(t)) {
            Some(j) if self.tabs[i].away => j,
            _ => i,
        }
    }

    /// Gives the document of tabs `from` and `to` (clones) to `to`: what
    /// belongs to the document goes along; each keeps its own view.
    fn swap_doc(&mut self, from: usize, to: usize) {
        let (a, b) = if from < to {
            let (x, y) = self.tabs.split_at_mut(to);
            (&mut x[from], &mut y[0])
        } else {
            let (x, y) = self.tabs.split_at_mut(from);
            (&mut y[0], &mut x[to])
        };
        std::mem::swap(a, b);
        std::mem::swap(&mut a.id, &mut b.id);
        std::mem::swap(&mut a.view, &mut b.view);
        std::mem::swap(&mut a.right, &mut b.right);
        std::mem::swap(&mut a.twin, &mut b.twin);
        (a.away, b.away) = (true, false);
    }

    /// Brings tab `i`'s document to it from its clone.
    fn hold_doc(&mut self, i: usize) {
        let h = self.holder(i);
        if h != i {
            self.swap_doc(h, i);
        }
    }

    /// Keeps the views consistent after the active tab changed: one view
    /// left means no split; going to the other view makes the tab left
    /// there its shown tab; the active tab holds its document.
    fn settle_views(&mut self) {
        if !self.split() {
            for t in &mut self.tabs {
                t.right = false;
            }
            self.other = None;
        } else {
            let side = self.tabs[self.active].right;
            if let Some(prev) = self.settled.and_then(|id| self.index_of(id))
                && self.tabs[prev].right != side
            {
                self.other = Some(self.tabs[prev].id);
            }
            let ok = self
                .other
                .and_then(|id| self.index_of(id))
                .is_some_and(|k| self.tabs[k].right != side);
            if !ok {
                self.other = self.tabs.iter().find(|t| t.right != side).map(|t| t.id);
            }
        }
        self.hold_doc(self.active);
        self.settled = Some(self.tabs[self.active].id);
    }

    /// Makes tab `i` the active one (in its view) and gives it the focus.
    fn select(&mut self, i: usize) {
        self.active = i;
        self.settle_views();
        self.tab().view.focus();
    }

    /// Moves tab `i` to the other view, where it becomes active.
    fn move_to_other_view(&mut self, i: usize) {
        let from = self.tabs[i].right;
        let stays = (0..self.tabs.len())
            .filter(|&k| k != i && self.tabs[k].right == from)
            .min_by_key(|&k| k.abs_diff(i));
        self.tabs[i].right = !from;
        self.active = i;
        self.settled = Some(self.tabs[i].id);
        self.other = stays.map(|k| self.tabs[k].id);
        self.settle_views();
        self.tab().view.focus();
    }

    /// Opens tab `i`'s document in the other view too.
    fn clone_to_other_view(&mut self, i: usize) {
        let i = self.holder(i);
        if self.tabs[i].twin.is_some() {
            return;
        }
        self.next_id += 1;
        let src = &self.tabs[i];
        let mut view = EditorState::default();
        view.restore(src.view.cursor, src.view.top_line());
        let clone = Tab {
            id: self.next_id,
            doc: Document::new_empty(),
            view,
            close_after_save: false,
            lang: src.lang,
            untitled: None,
            syntax: None,
            disk_notice: None,
            lost_warned: false,
            backup: None,
            backed_up: None,
            pending: None,
            indent_folds: IndentFolds::default(),
            right: !src.right,
            twin: Some(src.id),
            away: true,
        };
        let id = src.id;
        self.tabs[i].twin = Some(clone.id);
        self.tabs.push(clone);
        self.active = self.tabs.len() - 1;
        self.settled = Some(self.tabs[self.active].id);
        self.other = Some(id);
        self.settle_views();
        self.tab().view.focus();
    }

    /// The label and file of tab `i` (a clone's come from its twin).
    fn tab_label(&self, i: usize) -> (String, Option<PathBuf>) {
        let t = &self.tabs[self.holder(i)];
        (t.label(), t.doc.path().map(ToOwned::to_owned))
    }

    /// Moves tab `from` to position `to`; the active tab stays active.
    fn move_tab(&mut self, from: usize, to: usize) {
        let active = self.tabs[self.active].id;
        let tab = self.tabs.remove(from);
        self.tabs.insert(to, tab);
        self.active = self.index_of(active).unwrap_or(0);
    }

    /// Moves Save All and Close All on, a step per frame, while no dialog
    /// or question is open.
    fn step_bulk_actions(&mut self) {
        if self.prompt.is_some() || self.dialog.is_some() {
            return;
        }
        if self.saving_all {
            let unnamed = self
                .tabs
                .iter()
                .position(|t| t.doc.is_modified() && !t.doc.is_saving() && t.doc.path().is_none());
            match unnamed {
                Some(i) => {
                    self.active = i;
                    self.save_as(i, false);
                }
                None => self.saving_all = false,
            }
            return;
        }
        // Tabs closed meanwhile (a Don't Save answer) drop out of the list.
        let ids: Vec<TabId> = self.tabs.iter().map(|t| t.id).collect();
        self.to_close.retain(|id| ids.contains(id));
        let listed = |t: &Tab| self.to_close.contains(&t.id);
        if self.to_close.is_empty() || self.tabs.iter().any(|t| listed(t) && t.doc.is_saving()) {
            return;
        }
        match self
            .tabs
            .iter()
            .position(|t| listed(t) && t.doc.is_modified())
        {
            Some(i) => {
                self.active = i;
                self.prompt = Some(self.tabs[i].id);
            }
            None => {
                for id in std::mem::take(&mut self.to_close) {
                    if let Some(i) = self.index_of(id) {
                        self.close(i);
                    }
                }
            }
        }
    }

    /// Intercepts window close and works through unsaved tabs one by one.
    fn handle_exit(&mut self, ui: &mut egui::Ui) {
        if ui.input(|i| i.viewport().close_requested()) && !self.allow_close {
            ui.ctx()
                .send_viewport_cmd(egui::ViewportCommand::CancelClose);
            if !self.exiting {
                // Keep unsaved text, then remember the session before tabs
                // start closing.
                self.back_up_now();
                self.record_session();
                self.exiting = true;
            }
        }
        if !self.exiting || self.prompt.is_some() || self.dialog.is_some() {
            return;
        }
        if self.tabs.iter().any(|t| t.doc.is_saving()) {
            return; // poll_tabs moves on when the saves finish
        }
        // Only what could not be kept is asked about.
        match self
            .tabs
            .iter()
            .position(|t| t.doc.is_modified() && !self.is_kept(t))
        {
            Some(i) => {
                self.active = i;
                self.prompt = Some(self.tabs[i].id);
            }
            None => {
                self.allow_close = true;
                ui.ctx().send_viewport_cmd(egui::ViewportCommand::Close);
            }
        }
    }

    fn record_session(&mut self) {
        if self.no_session {
            return;
        }
        let reopen = self.settings.reopen_session;
        let in_session =
            |t: &&Tab| !t.away && (t.backup.is_some() || (reopen && t.doc.path().is_some()));
        self.settings.session = self
            .tabs
            .iter()
            .filter(in_session)
            .map(|t| SessionFile {
                path: t.doc.path().map(ToOwned::to_owned).unwrap_or_default(),
                backup: t.backup.clone(),
                bookmarks: t.doc.bookmarks().iter().copied().collect(),
                untitled: t.untitled.filter(|_| t.doc.path().is_none()),
                cursor: t.view.cursor,
                top_line: t.view.top_line(),
            })
            .collect();
        let before_active = self.tabs[..self.active].iter().filter(in_session).count();
        self.settings.session_active = before_active;
    }

    // ----- UI ----------------------------------------------------------------

    /// Esc closes the Find or Preferences window you are in: the one last
    /// opened or clicked into. Clicking elsewhere (the text) leaves Esc to
    /// the editor. Popup dialogs (Go To, Save changes?…) close on Esc
    /// themselves, so a dialog on top takes it first.
    fn esc_closes_window(&mut self, ui: &mut egui::Ui) {
        let ctx = ui.ctx().clone();
        let pressed_at = ctx.input(|i| {
            i.pointer
                .any_pressed()
                .then(|| i.pointer.interact_pos())
                .flatten()
        });
        if let Some(pos) = pressed_at {
            let layer = ctx.layer_id_at(pos);
            self.esc_window = [
                (ToolWindow::Find, self.find_layer),
                (ToolWindow::Prefs, self.prefs_layer),
            ]
            .into_iter()
            .find(|&(_, l)| l.is_some() && l == layer)
            .map(|(w, _)| w);
        }
        if ctx.memory(|m| m.top_modal_layer()).is_some() {
            return;
        }
        let open = match self.esc_window {
            Some(ToolWindow::Find) => self.search.is_open(),
            Some(ToolWindow::Prefs) => self.prefs_open,
            None => return,
        };
        if !open {
            self.esc_window = None;
            return;
        }
        if !ui.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Escape)) {
            return;
        }
        match self.esc_window.take() {
            Some(ToolWindow::Find) => self.search.close(),
            Some(ToolWindow::Prefs) => self.prefs_open = false,
            None => {}
        }
        self.tab().view.focus();
    }

    fn handle_shortcuts(&mut self, ui: &mut egui::Ui) {
        let cmd = |key| KeyboardShortcut::new(Modifiers::COMMAND, key);
        let cmd_shift = |key| KeyboardShortcut::new(Modifiers::COMMAND | Modifiers::SHIFT, key);
        let pressed = |s: KeyboardShortcut| ui.input_mut(|i| i.consume_shortcut(&s));

        if pressed(cmd_shift(Key::S)) {
            self.save_as(self.active, false);
        }
        if pressed(cmd(Key::S)) {
            self.save(self.active, false);
        }
        // Before Ctrl+N, which egui would match with Shift held too.
        if pressed(cmd_shift(Key::N)) {
            self.open_private_window();
        }
        if pressed(cmd(Key::N)) {
            self.push_tab(Document::new_empty());
        }
        if pressed(cmd(Key::Comma)) {
            self.open_preferences();
        }
        // With Alt, Ctrl+F folds (in the editor): egui would match it here.
        let alt = ui.input(|i| i.modifiers.alt);
        if !alt && pressed(cmd_shift(Key::F)) {
            self.open_search(SearchPanel::Files);
        }
        if !alt && pressed(cmd(Key::F)) {
            self.open_search(SearchPanel::Find);
        }
        if pressed(cmd(Key::H)) {
            self.open_search(SearchPanel::Replace);
        }
        if pressed(cmd(Key::M)) {
            self.open_search(SearchPanel::Mark);
        }
        if pressed(KeyboardShortcut::new(
            Modifiers::COMMAND | Modifiers::ALT,
            Key::I,
        )) {
            self.open_quick_search();
            // Keep a stray "i" out of the file.
            ui.input_mut(|i| {
                i.events
                    .retain(|e| !matches!(e, egui::Event::Text(t) if t.eq_ignore_ascii_case("i")))
            });
        }
        if pressed(cmd(Key::G)) {
            self.search.open_goto();
        }
        if pressed(KeyboardShortcut::new(Modifiers::SHIFT, Key::F3)) {
            self.search_action(Action::FindPrev);
        }
        if pressed(KeyboardShortcut::new(Modifiers::NONE, Key::F3)) {
            self.search_action(Action::FindNext);
        }
        if pressed(cmd_shift(Key::R)) {
            self.toggle_recording();
        }
        if pressed(cmd_shift(Key::P)) {
            self.play_macro(ui, Some(1));
        }
        if pressed(cmd(Key::P)) {
            self.print();
        }
        if pressed(cmd(Key::O)) {
            self.open_dialog();
        }
        if pressed(cmd(Key::W)) {
            self.request_close(self.active);
        }
        if pressed(cmd(Key::Plus)) || pressed(cmd(Key::Equals)) {
            self.settings.zoom_by(1);
        }
        if pressed(cmd(Key::Minus)) {
            self.settings.zoom_by(-1);
        }
        if pressed(cmd(Key::Num0)) {
            self.settings.zoom = ZOOM_DEFAULT;
        }
        if pressed(KeyboardShortcut::new(Modifiers::ALT, Key::Z)) {
            self.settings.word_wrap = !self.settings.word_wrap;
            // The key also arrives as typed text: keep it out of the file.
            ui.input_mut(|i| {
                i.events
                    .retain(|e| !matches!(e, egui::Event::Text(t) if t.eq_ignore_ascii_case("z")))
            });
        }
        if pressed(cmd(Key::F2)) {
            self.toggle_bookmark();
        }
        if pressed(KeyboardShortcut::new(Modifiers::SHIFT, Key::F2)) {
            self.jump_to_bookmark(false);
        }
        if pressed(KeyboardShortcut::new(Modifiers::NONE, Key::F2)) {
            self.jump_to_bookmark(true);
        }
        // Ctrl+Tab goes through the tabs of the view with the focus.
        let side = self.tabs[self.active].right;
        let ring: Vec<usize> = (0..self.tabs.len())
            .filter(|&i| self.tabs[i].right == side)
            .collect();
        let at = ring.iter().position(|&i| i == self.active).unwrap_or(0);
        if pressed(cmd_shift(Key::Tab)) {
            self.active = ring[(at + ring.len() - 1) % ring.len()];
        }
        if pressed(cmd(Key::Tab)) {
            self.active = ring[(at + 1) % ring.len()];
        }
    }

    fn menu_bar(&mut self, ui: &mut egui::Ui) {
        let item = |ui: &mut egui::Ui, label: &str, keys: &str| {
            ui.add(egui::Button::new(label).shortcut_text(crate::i18n::keys(keys)))
                .clicked()
        };
        egui::MenuBar::new().ui(ui, |ui| {
            ui.menu_button(tr!("File"), |ui| {
                if item(ui, tr!("New"), "Ctrl+N") {
                    self.push_tab(Document::new_empty());
                }
                if ui
                    .add(
                        egui::Button::new(tr!("New Private Window"))
                            .shortcut_text(crate::i18n::keys("Ctrl+Shift+N")),
                    )
                    .on_hover_text(tr!(
                        "Saves no recent files, session, backups or settings"
                    ))
                    .clicked()
                {
                    self.open_private_window();
                }
                if item(ui, tr!("Open…"), "Ctrl+O") {
                    self.open_dialog();
                }
                ui.menu_button(tr!("Recent Files"), |ui| self.recent_menu(ui));
                ui.separator();
                if item(ui, tr!("Save"), "Ctrl+S") {
                    self.save(self.active, false);
                }
                if item(ui, tr!("Save As…"), "Ctrl+Shift+S") {
                    self.save_as(self.active, false);
                }
                if ui.button(tr!("Save All")).clicked() {
                    self.save_all();
                }
                ui.separator();
                if item(ui, tr!("Print…"), "Ctrl+P") {
                    self.print();
                }
                ui.separator();
                if item(ui, tr!("Close"), "Ctrl+W") {
                    self.request_close(self.active);
                }
                if ui.button(tr!("Close All")).clicked() {
                    self.close_all();
                }
                let mut keep = !self.settings.ask_to_save_on_exit;
                if ui
                    .add_enabled(
                        !self.private,
                        egui::Checkbox::new(&mut keep, tr!("Keep Unsaved Changes on Exit")),
                    )
                    .on_hover_text(
                        tr!("Exit without asking to save: unsaved tabs come back unsaved on the next start"),
                    )
                    .changed()
                {
                    self.settings.ask_to_save_on_exit = !keep;
                }
                if ui.button(tr!("Exit")).clicked() {
                    ui.ctx().send_viewport_cmd(egui::ViewportCommand::Close);
                }
            });
            ui.menu_button(tr!("Edit"), |ui| {
                let tab = &mut self.tabs[self.active];
                if item(ui, tr!("Undo"), "Ctrl+Z") {
                    editor::undo(&mut tab.doc, &mut tab.view);
                }
                if item(ui, tr!("Redo"), "Ctrl+Y") {
                    editor::redo(&mut tab.doc, &mut tab.view);
                }
                ui.separator();
                if item(ui, tr!("Select All"), "Ctrl+A") {
                    tab.view.block = None;
                    tab.view.anchor = 0;
                    tab.view.cursor = tab.doc.len();
                }
                ui.checkbox(&mut self.settings.column_mode, tr!("Column Selection Mode"))
                    .on_hover_text(tr!("Drag and Shift+arrows select columns (otherwise: Alt+drag, Alt+Shift+arrows)"));
                ui.separator();
                let comment = tab.view.comment;
                let mut line = |ui: &mut egui::Ui, label: &str, keys: &str, op: LineOp| {
                    if item(ui, label, keys) {
                        tab.view.queue_line_command(op);
                    }
                };
                line(ui, tr!("Move Line Up"), "Ctrl+Shift+↑", LineOp::MoveUp);
                line(ui, tr!("Move Line Down"), "Ctrl+Shift+↓", LineOp::MoveDown);
                line(ui, tr!("Delete Line"), "Ctrl+Shift+L", LineOp::Delete);
                match comment {
                    Some(c) => line(ui, tr!("Toggle Comment"), "Ctrl+Q", LineOp::ToggleComment(c)),
                    None => {
                        ui.add_enabled(
                            false,
                            egui::Button::new(tr!("Toggle Comment")).shortcut_text(crate::i18n::keys("Ctrl+Q")),
                        )
                        .on_disabled_hover_text(tr!("This language has no comment syntax"));
                    }
                }
                line(ui, tr!("Sort Lines Ascending"), "", LineOp::SortAscending);
                line(ui, tr!("Sort Lines Descending"), "", LineOp::SortDescending);
                line(ui, tr!("Trim Trailing Spaces"), "", LineOp::TrimTrailing);
                ui.separator();
                ui.label(RichText::new(tr!("Cut / Copy / Paste: Ctrl+X / C / V")).weak());
                ui.label(RichText::new(tr!("Duplicate line: Ctrl+D")).weak());
                ui.label(RichText::new(tr!("Column selection: Alt+drag, Alt+Shift+arrows")).weak());
                ui.separator();
                if item(ui, tr!("Preferences…"), "Ctrl+,") {
                    self.open_preferences();
                }
            });
            ui.menu_button(tr!("Search"), |ui| {
                if item(ui, tr!("Find…"), "Ctrl+F") {
                    self.open_search(SearchPanel::Find);
                }
                if item(ui, tr!("Find Next"), "F3") {
                    self.search_action(Action::FindNext);
                }
                if item(ui, tr!("Find Previous"), "Shift+F3") {
                    self.search_action(Action::FindPrev);
                }
                if item(ui, tr!("Replace…"), "Ctrl+H") {
                    self.open_search(SearchPanel::Replace);
                }
                if item(ui, tr!("Find in Files…"), "Ctrl+Shift+F") {
                    self.open_search(SearchPanel::Files);
                }
                if item(ui, tr!("Quick Search"), "Ctrl+Alt+I") {
                    self.open_quick_search();
                }
                ui.separator();
                if item(ui, tr!("Mark…"), "Ctrl+M") {
                    self.open_search(SearchPanel::Mark);
                }
                if item(ui, tr!("Clear All Marks"), "") {
                    self.search_action(Action::ClearMarks);
                }
                ui.separator();
                if item(ui, tr!("Go To…"), "Ctrl+G") {
                    self.search.open_goto();
                }
                ui.separator();
                ui.menu_button(tr!("Bookmarks"), |ui| {
                    if item(ui, tr!("Toggle Bookmark"), "Ctrl+F2") {
                        self.toggle_bookmark();
                    }
                    if item(ui, tr!("Next Bookmark"), "F2") {
                        self.jump_to_bookmark(true);
                    }
                    if item(ui, tr!("Previous Bookmark"), "Shift+F2") {
                        self.jump_to_bookmark(false);
                    }
                    if ui.button(tr!("Clear All Bookmarks")).clicked() {
                        self.tab().doc.clear_bookmarks();
                    }
                    ui.label(RichText::new(tr!("Or click next to a line number")).weak());
                });
            });
            ui.menu_button(tr!("View"), |ui| {
                ui.checkbox(&mut self.settings.show_toolbar, tr!("Toolbar"));
                ui.checkbox(&mut self.settings.show_quick_search, tr!("Quick Search Bar"))
                    .on_hover_text(tr!("A bar under the text that finds as you type (Ctrl+Alt+I)"));
                ui.checkbox(&mut self.settings.word_wrap, tr!("Word Wrap   Alt+Z"))
                    .on_hover_text(tr!("Wrap long lines at the window edge"));
                ui.menu_button(tr!("Folding"), |ui| {
                    let view = &mut self.tabs[self.active].view;
                    let mut fold = |ui: &mut egui::Ui, label: &str, keys: &str, op| {
                        if item(ui, label, keys) {
                            view.queue_fold_command(op);
                        }
                    };
                    fold(ui, tr!("Fold All"), "Alt+0", FoldOp::FoldAll);
                    fold(ui, tr!("Unfold All"), "Alt+Shift+0", FoldOp::UnfoldAll);
                    fold(ui, tr!("Fold Current Block"), "Ctrl+Alt+F", FoldOp::Fold);
                    fold(ui, tr!("Unfold Current Block"), "Ctrl+Alt+Shift+F", FoldOp::Unfold);
                });
                ui.menu_button(tr!("Show Symbol"), |ui| {
                    let s = &mut self.settings;
                    ui.checkbox(&mut s.show_whitespace, tr!("Show Whitespace and Tab"))
                        .on_hover_text(tr!("Spaces as dots, tabs as arrows"));
                    ui.checkbox(&mut s.show_eol, tr!("Show End of Line"))
                        .on_hover_text(tr!("Line endings as CR and LF marks"));
                    let mut all = s.show_whitespace && s.show_eol;
                    if ui.checkbox(&mut all, tr!("Show All Characters")).changed() {
                        s.show_whitespace = all;
                        s.show_eol = all;
                    }
                });
                ui.separator();
                if item(ui, tr!("Zoom In"), "Ctrl++ / Ctrl+Wheel Up") {
                    self.settings.zoom_by(1);
                }
                if item(ui, tr!("Zoom Out"), "Ctrl+- / Ctrl+Wheel Down") {
                    self.settings.zoom_by(-1);
                }
                if item(ui, tr!("Restore Default Zoom"), "Ctrl+0") {
                    self.settings.zoom = ZOOM_DEFAULT;
                }
                ui.separator();
                ui.horizontal(|ui| {
                    ui.label(tr!("Zoom:"));
                    let mut z = self.settings.zoom;
                    let r = ui.add(
                        egui::Slider::new(&mut z, ZOOM_MIN..=ZOOM_MAX)
                            .suffix("%")
                            .step_by(1.0),
                    );
                    if r.changed() {
                        self.settings.set_zoom(z.into());
                    }
                });
                ui.separator();
                ui.menu_button(tr!("Theme"), |ui| {
                    let t = &mut self.settings.theme;
                    ui.radio_value(t, ThemeChoice::System, tr!("Follow Desktop"))
                        .on_hover_text(tr!("Light or dark as the desktop prefers"));
                    ui.radio_value(t, ThemeChoice::Light, tr!("Light"));
                    ui.radio_value(t, ThemeChoice::Dark, tr!("Dark"));
                    ui.radio_value(t, ThemeChoice::DarkLight, tr!("Dark Light"))
                        .on_hover_text(tr!("Dark with lighter greys"));
                });
            });
            ui.menu_button(tr!("Macro"), |ui| {
                let label = if self.macros.is_recording() {
                    tr!("Stop Recording")
                } else {
                    tr!("Start Recording")
                };
                if item(ui, label, "Ctrl+Shift+R") {
                    self.toggle_recording();
                }
                let can_play = self.macros.has_macro() || self.macros.is_recording();
                if ui.add_enabled(can_play, egui::Button::new(tr!("Playback")).shortcut_text(crate::i18n::keys("Ctrl+Shift+P"))).clicked() {
                    self.play_macro(ui, Some(1));
                }
                if ui.add_enabled(can_play, egui::Button::new(tr!("Run a Macro Multiple Times…"))).clicked() {
                    if self.macros.is_recording() {
                        self.toggle_recording();
                    }
                    self.open_run_dialog();
                }
            });
            ui.menu_button(tr!("Encoding"), |ui| self.encoding_menu(ui));
            ui.menu_button(tr!("Language"), |ui| {
                let tab = &mut self.tabs[self.active];
                let settings = &mut self.settings;
                let mut pick = |ui: &mut egui::Ui, choice: LangChoice, label: &str| {
                    if ui.selectable_label(tab.lang == choice, label).clicked() {
                        tab.lang = choice;
                        if let Some(path) = tab.doc.path() {
                            settings.set_language(path, choice.name());
                        }
                        ui.close();
                    }
                };
                pick(ui, LangChoice::Auto, tr!("Auto-detect"));
                pick(ui, LangChoice::Plain, tr!("Plain text"));
                ui.separator();
                for l in &dnp_syntax::LANGS {
                    pick(ui, LangChoice::Fixed(l), l.name);
                }
            });
            ui.menu_button(tr!("Help"), |ui| {
                if ui.button(tr!("Read Me")).clicked() {
                    self.open_builtin("README.md", README);
                }
                if ui.button(tr!("Changelog")).clicked() {
                    self.open_builtin("CHANGELOG.md", CHANGELOG);
                }
                ui.separator();
                if ui.button(tr!("Report a Bug…")).clicked() {
                    self.report = Some(report::ReportForm::new(self.report_facts()));
                }
                ui.separator();
                if ui.button(tr!("About dnp…")).clicked() {
                    self.about_open = true;
                }
            });
        });
    }

    fn open_private_window(&mut self) {
        if let Err(e) = crate::desktop::open_private_window() {
            self.notify(tr!("Cannot open a private window: {error}", error = e));
        }
    }

    fn recent_menu(&mut self, ui: &mut egui::Ui) {
        if self.settings.recent.is_empty() {
            let text = if self.settings.remember_recent {
                tr!("No recent files")
            } else {
                tr!("Recent files are not remembered")
            };
            ui.label(RichText::new(text).weak());
            return;
        }
        let mut chosen = None;
        for (i, p) in self.settings.recent.iter().enumerate() {
            if ui.button(format!("{}: {}", i + 1, p.display())).clicked() {
                chosen = Some(p.clone());
            }
        }
        ui.separator();
        if ui.button(tr!("Clear Recent Files")).clicked() {
            self.settings.recent.clear();
        }
        if let Some(p) = chosen
            && !self.open(p.clone())
        {
            self.settings.remove_recent(&p);
        }
    }

    /// The tab bar of the left view (`right` false; the only one unless
    /// split) or the right one.
    fn tab_bar(&mut self, ui: &mut egui::Ui, right: bool) {
        let v = usize::from(right);
        // This view's tabs (indices into `tabs`), and the one it shows.
        let ids: Vec<usize> = (0..self.tabs.len())
            .filter(|&i| self.tabs[i].right == right)
            .collect();
        let shown = if self.tabs[self.active].right == right {
            Some(self.active)
        } else {
            self.other.and_then(|id| self.index_of(id))
        };
        let split = self.split();
        let labels: Vec<_> = ids.iter().map(|&i| self.tab_label(i)).collect();
        let mut close = None;
        let mut select = None;
        let mut command = None;
        let mut moved = None;
        // Registered before the tabs, so it only gets clicks on empty
        // space: a double-click there opens a new tab, as in Notepad++.
        let background = ui.interact(
            ui.max_rect(),
            ui.scope_id().with("tab-bar-background"),
            egui::Sense::click(),
        );
        // Tabs that do not fit scroll with the mouse wheel or the arrow
        // buttons at the right end; there is no scroll bar.
        let mut step = None;
        let scroll = self.tab_scroll[v];
        let reveal = shown.map(|i| self.tabs[i].id);
        let reveal = (reveal != self.tab_shown[v]).then_some(reveal).flatten();
        let layout = egui::Layout::right_to_left(egui::Align::Center);
        let out = ui
            .with_layout(layout, |ui| {
                if scroll.overflows() {
                    let arrow = |ui: &mut egui::Ui, text, on, tip| {
                        ui.add_enabled(on, egui::Button::new(text).small())
                            .on_hover_text(tip)
                            .clicked()
                    };
                    if arrow(ui, "▶", scroll.can_right(), tr!("Scroll tabs right")) {
                        step = Some(1.0);
                    }
                    if arrow(ui, "◀", scroll.can_left(), tr!("Scroll tabs left")) {
                        step = Some(-1.0);
                    }
                }
                let layout = egui::Layout::left_to_right(egui::Align::Center);
                ui.with_layout(layout, |ui| {
                    // The plain (vertical) wheel scrolls the tabs sideways.
                    ui.style_mut().always_scroll_the_only_direction = true;
                    let mut area = egui::ScrollArea::horizontal()
                        .scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::AlwaysHidden)
                        // Dragging moves tabs, never the bar (on touch screens too).
                        .scroll_source(egui::scroll_area::ScrollSource {
                            drag: egui::scroll_area::DragScroll::Never,
                            ..egui::scroll_area::ScrollSource::ALL
                        });
                    if let Some(x) = self.tab_scroll_to[v].take() {
                        area = area.horizontal_scroll_offset(x);
                    }
                    area.show(ui, |ui| {
                        ui.horizontal(|ui| {
                            ui.spacing_mut().item_spacing.x = TAB_GAP;
                            // Each tab's area (label and close button), for dropping.
                            let mut spots = Vec::with_capacity(ids.len());
                            let mut dragging = None;
                            let last = ids.len() - 1;
                            let shown_k = ids.iter().position(|&i| Some(i) == shown);
                            for (k, &i) in ids.iter().enumerate() {
                                let tab = &self.tabs[i];
                                let (label, file) = &labels[k];
                                let (r, x) = tab_button(ui, label, Some(i) == shown);
                                spots.push(r.rect);
                                if Some(tab.id) == reveal {
                                    ui.scroll_to_rect(r.rect, None);
                                }
                                if r.dragged() || r.drag_stopped() {
                                    dragging = Some((k, r.drag_stopped()));
                                }
                                r.context_menu(|ui| {
                                    let path = file.is_some();
                                    let mut entry = |ui: &mut egui::Ui, label, cmd, on: bool| {
                                        if ui.add_enabled(on, egui::Button::new(label)).clicked() {
                                            command = Some((cmd, i));
                                        }
                                    };
                                    entry(ui, tr!("Close"), TabCommand::Close, true);
                                    entry(
                                        ui,
                                        tr!("Close Others"),
                                        TabCommand::CloseOthers,
                                        last > 0,
                                    );
                                    entry(
                                        ui,
                                        tr!("Close to the Right"),
                                        TabCommand::CloseRight,
                                        k < last,
                                    );
                                    ui.separator();
                                    // Moving the only tab of an unsplit window
                                    // would leave this view empty.
                                    entry(
                                        ui,
                                        tr!("Move to Other View"),
                                        TabCommand::MoveOther,
                                        split || last > 0,
                                    );
                                    entry(
                                        ui,
                                        tr!("Clone to Other View"),
                                        TabCommand::CloneOther,
                                        tab.twin.is_none(),
                                    );
                                    ui.separator();
                                    entry(ui, tr!("Copy Path"), TabCommand::CopyPath, path);
                                    entry(
                                        ui,
                                        tr!("Open Containing Folder"),
                                        TabCommand::OpenFolder,
                                        path,
                                    );
                                });
                                let r = match file {
                                    Some(p) => r.on_hover_text(p.display().to_string()),
                                    None => r,
                                };
                                if r.clicked() {
                                    select = Some(i);
                                }
                                if r.middle_clicked() || x.clicked() {
                                    close = Some(i);
                                }
                                // A thin divider, left out next to the active tab.
                                if k < last && Some(k) != shown_k && Some(k + 1) != shown_k {
                                    let rect =
                                        r.rect.shrink2(egui::vec2(0.0, r.rect.height() * 0.2));
                                    ui.painter().vline(
                                        rect.right() + TAB_GAP / 2.0,
                                        rect.y_range(),
                                        ui.visuals().widgets.noninteractive.bg_stroke,
                                    );
                                }
                            }
                            // Dragging a tab: a marker where it would land, and the
                            // move when it is dropped.
                            if let Some((from, dropped)) = dragging
                                && let Some(p) = ui.ctx().pointer_latest_pos()
                            {
                                ui.ctx().set_cursor_icon(egui::CursorIcon::Grabbing);
                                let slot = drop_slot(&spots, p.x);
                                if slot != from && slot != from + 1 {
                                    let x = match spots.get(slot) {
                                        Some(r) => r.left() - 4.0,
                                        None => spots[last].right() + 4.0,
                                    };
                                    let y = spots[from].y_range();
                                    ui.painter().vline(
                                        x,
                                        y,
                                        egui::Stroke::new(2.0, ui.visuals().selection.bg_fill),
                                    );
                                    if dropped {
                                        // Before tab `slot` of this view, or after its last.
                                        let to = ids.get(slot).copied().unwrap_or(ids[last] + 1);
                                        let from = ids[from];
                                        moved = Some((from, if to > from { to - 1 } else { to }));
                                    }
                                }
                            }
                        });
                    })
                })
                .inner
            })
            .inner;
        self.tab_shown[v] = reveal.or(self.tab_shown[v]);
        let now = TabScroll {
            offset: out.state.clamped_offset().x,
            max: (out.content_size.x - out.inner_rect.width()).max(0.0),
            width: out.inner_rect.width(),
        };
        // The arrows take room when they appear: lay out again, and show
        // the active tab again in the narrower bar.
        if now.overflows() != scroll.overflows() {
            self.tab_shown[v] = None;
            ui.ctx().request_repaint();
        }
        self.tab_scroll[v] = now;
        if let Some(dir) = step {
            self.tab_scroll_to[v] = Some((now.offset + dir * now.width * 0.6).clamp(0.0, now.max));
            ui.ctx().request_repaint();
        }
        if let Some(i) = select {
            self.select(i);
        }
        if let Some((from, to)) = moved {
            self.move_tab(from, to);
        }
        if let Some(i) = close {
            self.request_close(i);
        }
        if let Some((cmd, i)) = command {
            self.run_tab_command(ui, cmd, i);
        }
        if background.double_clicked() {
            // The new tab goes into this view.
            if let Some(&i) = ids.first() {
                self.select(i);
            }
            self.push_tab(Document::new_empty());
        }
    }

    /// Draws tab `i` (which holds its document) in `ui`.
    fn show_editor(
        &mut self,
        ui: &mut egui::Ui,
        i: usize,
        highlight: Option<&dnp_core::search::Regex>,
        recording: &mut Option<Vec<egui::Event>>,
    ) -> egui::Response {
        let repaint = self.repaint_fn();
        let repaint_folds = self.repaint_fn();
        let shade = crate::appearance::Shade::of(self.settings.theme, ui.visuals().dark_mode);
        let settings = &self.settings;
        let tab = &mut self.tabs[i];
        tab.view.pane = u8::from(tab.right);
        tab.view.column_mode = settings.column_mode;
        tab.view.smart_highlight = settings.smart_highlight;
        tab.view.auto_complete = settings.auto_complete;
        tab.view.words = std::sync::Arc::clone(&self.words.list);
        tab.view.word_wrap = settings.word_wrap;
        tab.view.show_whitespace = settings.show_whitespace;
        tab.view.show_eol = settings.show_eol;
        tab.view.comment = tab.wanted_lang().and_then(Lang::comment);
        tab.view.shade = shade;
        let colors = settings.colors_of(shade);
        if tab.view.colors != *colors {
            tab.view.colors = colors.clone();
        }
        tab.view.zoom = f32::from(settings.zoom) / 100.0;
        tab.refresh_syntax();
        if let Some(syntax) = &mut tab.syntax {
            syntax.update(&mut tab.doc, repaint);
        }
        // Folds follow the syntax tree once parsed, else indentation.
        tab.view.fold_regions = match tab.syntax.as_ref().and_then(|s| s.folds()) {
            Some(r) => r,
            None => tab.indent_folds.update(&tab.doc, repaint_folds),
        };
        tab.view.recorder = recording.take();
        let r = editor::show(
            ui,
            &mut tab.doc,
            &mut tab.view,
            highlight,
            tab.syntax.as_mut(),
        );
        *recording = tab.view.recorder.take();
        r
    }

    fn run_tab_command(&mut self, ui: &egui::Ui, cmd: TabCommand, i: usize) {
        let path = self.tab_label(i).1;
        match cmd {
            TabCommand::MoveOther => self.move_to_other_view(i),
            TabCommand::CloneOther => self.clone_to_other_view(i),
            TabCommand::Close => self.request_close(i),
            TabCommand::CloseOthers => self.close_others(i),
            TabCommand::CloseRight => self.close_to_the_right(i),
            TabCommand::CopyPath => {
                if let Some(p) = path {
                    ui.ctx().copy_text(p.display().to_string());
                    self.notify(tr!("Path copied"));
                }
            }
            TabCommand::OpenFolder => {
                if let Some(p) = path {
                    crate::desktop::show_in_folder(&p);
                }
            }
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
        let tab = &self.tabs[self.active];
        let Tab { doc, view, .. } = tab;
        let mut zoom_reset = false;
        ui.horizontal(|ui| {
            // The right-hand fields come first; the message or path gets
            // what is left and is cut short in narrow windows.
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if self.macros.is_recording() {
                    ui.label(RichText::new(tr!("● REC")).color(error_color(ui.visuals())))
                        .on_hover_text(tr!("Recording a macro (Ctrl+Shift+R to stop)"));
                    ui.separator();
                }
                if self.private {
                    ui.label(RichText::new(tr!("Private")).strong())
                        .on_hover_text(tr!("Saves no recent files, session, backups or settings"));
                    ui.separator();
                }
                ui.label(if doc.is_editable() {
                    tr!("INS")
                } else {
                    tr!("Read-only")
                });
                ui.separator();
                if self.settings.zoom != ZOOM_DEFAULT {
                    let r = ui
                        .add(
                            egui::Label::new(tr!("Zoom {percent}%", percent = self.settings.zoom))
                                .sense(egui::Sense::click()),
                        )
                        .on_hover_text(tr!("Click or press Ctrl+0 for 100%"));
                    if r.clicked() {
                        zoom_reset = true;
                    }
                    ui.separator();
                }
                ui.label(doc.encoding.label());
                ui.separator();
                let (lang, why) = tab.lang_label();
                let r = ui.label(lang);
                if let Some(why) = why {
                    r.on_hover_text(why);
                }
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
                    let sel_text = match view.block_size() {
                        Some((lines, cols)) => {
                            tr!("Sel {lines} × {cols} (column)", lines = lines, cols = cols)
                        }
                        None => tr!(
                            "Sel {size} | {lines}",
                            size = human_size(sel.len()),
                            lines = sel_lines
                        ),
                    };
                    ui.label(tr!(
                        "Ln {line}, Col {col}  {sel}",
                        line = line + 1,
                        col = editor::display_column(doc, view.cursor),
                        sel = sel_text,
                    ));
                    ui.separator();
                    ui.label(tr!("lines: {n}", n = doc.line_count()));
                } else {
                    ui.label(tr!(
                        "indexing… {percent}% ({n} lines)",
                        percent = format!("{:.0}", doc.index_progress() * 100.0),
                        n = doc.line_count()
                    ));
                }
                ui.separator();
                ui.label(tr!("length: {size}", size = human_size(doc.len())));
                ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                    if let Some(p) = doc.save_progress() {
                        ui.add(
                            egui::ProgressBar::new(p)
                                .desired_width(120.0)
                                .text(tr!("saving…")),
                        );
                    }
                    let text = match &self.message {
                        Some((msg, _)) => RichText::new(msg).color(warn_color(ui.visuals())),
                        None => RichText::new(
                            doc.path()
                                .map_or(tr!("unsaved").into(), |p| p.display().to_string()),
                        ),
                    };
                    ui.add(egui::Label::new(text).truncate());
                });
            });
        });
        if zoom_reset {
            self.settings.zoom = ZOOM_DEFAULT;
        }
    }

    fn unsaved_prompt(&mut self, ui: &mut egui::Ui) {
        let Some(id) = self.prompt else { return };
        let Some(i) = self.index_of(id) else {
            self.prompt = None;
            return;
        };
        let name = self.tabs[i].doc.display_name();
        enum Choice {
            Save,
            Discard,
            Cancel,
        }
        let mut choice = None;
        let modal = egui::Modal::new(egui::Id::unique("unsaved-prompt")).show(ui.ctx(), |ui| {
            ui.heading(tr!("Unsaved changes"));
            ui.label(tr!("Save changes to \"{name}\"?", name = name));
            ui.add_space(8.0);
            ui.horizontal(|ui| {
                if ui.button(tr!("Save")).clicked() {
                    choice = Some(Choice::Save);
                }
                if ui.button(tr!("Don't Save")).clicked() {
                    choice = Some(Choice::Discard);
                }
                if ui.button(tr!("Cancel")).clicked() {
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
                self.save(i, true);
            }
            Some(Choice::Discard) => {
                self.prompt = None;
                self.close(i);
            }
            Some(Choice::Cancel) => {
                self.prompt = None;
                self.cancel_closing();
            }
            None => {}
        }
    }
}

impl eframe::App for DnpApp {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        crate::i18n::set(
            crate::i18n::UiLang::from_code(&self.settings.ui_language)
                .unwrap_or_else(crate::i18n::UiLang::of_system),
        );
        self.apply_theme(ui.ctx());
        self.poll_tabs();
        self.apply_pending();
        self.drop_stale_backups();
        if self.last_backup.elapsed() >= crate::backup::INTERVAL {
            self.back_up(false);
        }
        self.poll_dialog();
        self.poll_search();
        self.update_words();
        self.check_disk(ui.ctx());
        let dropped: Vec<PathBuf> = ui.input(|i| {
            i.raw
                .dropped_files
                .iter()
                .map(|f| f.path().to_owned())
                .collect()
        });
        // A later `dnp FILE…` handed its files over: open them up front.
        if let Some(l) = &self.instance {
            l.set_accepting(!self.settings.allow_multiple_instances);
        }
        let handed = self.instance.as_ref().map(|l| l.take()).unwrap_or_default();
        for req in handed {
            self.open_request(req);
            ui.ctx()
                .send_viewport_cmd(egui::ViewportCommand::Minimized(false));
            ui.ctx().send_viewport_cmd(egui::ViewportCommand::Focus);
        }
        let wayland = self.wayland_drops.as_ref().map(|d| d.take());
        for p in dropped.into_iter().chain(wayland.into_iter().flatten()) {
            self.open(p);
        }

        self.settle_views();
        self.handle_exit(ui);
        self.step_bulk_actions();
        self.esc_closes_window(ui);
        if self.prompt.is_none() {
            self.handle_shortcuts(ui);
        }
        self.settle_views();

        let tab = &self.tabs[self.active];
        let star = if tab.doc.is_modified() { "*" } else { "" };
        let mut title = format!("{star}{} - {}", tab.doc.display_name(), crate::APP_TITLE);
        if self.private {
            title = format!("{title} ({})", tr!("Private"));
        }
        if title != self.title {
            ui.ctx()
                .send_viewport_cmd(egui::ViewportCommand::Title(title.clone()));
            self.title = title;
        }

        egui::Panel::top("menu").show(ui, |ui| self.menu_bar(ui));
        if self.settings.show_toolbar {
            egui::Panel::top("toolbar").show(ui, |ui| self.toolbar(ui));
        }
        let split = self.split();
        if !split {
            egui::Panel::top("tabs").show(ui, |ui| self.tab_bar(ui, false));
        }
        self.disk_bar(ui);
        egui::Panel::bottom("status").show(ui, |ui| self.status_bar(ui));
        self.quick_search_bar(ui);
        self.results_panel(ui);
        // Menus may have changed the active tab (or which view it is in).
        self.settle_views();
        let split = self.split();
        let highlight = self.search.highlight().or_else(|| self.quick.highlight());
        let mut recording = self.macros.recording.take();
        let mut focus_other = false;
        egui::CentralPanel::default()
            .frame(egui::Frame::NONE)
            .show(ui, |ui| {
                if !split {
                    self.show_editor(ui, self.active, highlight.as_ref(), &mut recording);
                    return;
                }
                // Two views side by side, each with its tab bar; the one
                // without the focus is drawn first, then gives the
                // document back if they show the same one.
                let full = ui.max_rect();
                let mid = (full.center().x).round();
                let halves = [full.with_max_x(mid - 2.0), full.with_min_x(mid + 2.0)];
                ui.painter().vline(
                    mid,
                    full.y_range(),
                    egui::Stroke::new(4.0, ui.visuals().widgets.noninteractive.bg_stroke.color),
                );
                let focused = self.tabs[self.active].right;
                for right in [!focused, focused] {
                    let rect = halves[usize::from(right)];
                    let mut pane = ui.new_child(egui::UiBuilder::new().max_rect(rect));
                    pane.set_clip_rect(rect);
                    egui::Panel::top(if right { "tabs-right" } else { "tabs-left" })
                        .show(&mut pane, |ui| self.tab_bar(ui, right));
                    // The tab bar may have changed the active tab.
                    if self.tabs[self.active].right != focused {
                        continue;
                    }
                    let i = if right == focused {
                        self.active
                    } else {
                        match self.other.and_then(|id| self.index_of(id)) {
                            Some(i) => i,
                            None => continue,
                        }
                    };
                    egui::CentralPanel::default()
                        .frame(egui::Frame::NONE)
                        .show(&mut pane, |ui| {
                            if right == focused {
                                self.show_editor(ui, i, highlight.as_ref(), &mut recording);
                            } else {
                                self.hold_doc(i);
                                self.tabs[i].view.no_focus();
                                let r = self.show_editor(ui, i, None, &mut None);
                                focus_other = r.clicked() || r.drag_started() || r.has_focus();
                                self.hold_doc(self.active);
                            }
                        });
                }
            });
        self.macros.recording = recording;
        if focus_other && let Some(i) = self.other.and_then(|id| self.index_of(id)) {
            self.select(i);
        }
        let steps = std::mem::take(&mut self.tab().view.zoom_request);
        if steps != 0 {
            self.settings.zoom_by(steps);
        }
        if let Some(n) = self.tab().view.notice.take() {
            self.notify(n);
        }
        self.unsaved_prompt(ui);
        self.search_window(ui.ctx());
        self.goto_dialog(ui.ctx());
        self.run_dialog(ui);
        self.preferences(ui.ctx());
        self.about_dialog(ui.ctx());
        self.report_dialog(ui.ctx());

        let busy = self.tabs.iter().any(|t| t.doc.is_saving())
            || !self.tabs[self.active].doc.is_ready()
            || self.search.is_busy();
        if busy {
            ui.ctx().request_repaint_after(PROGRESS_TICK);
        }
        if let Some(due) = self.backup_due() {
            ui.ctx().request_repaint_after(due);
        }
        if let Some((_, t)) = &self.message {
            ui.ctx()
                .request_repaint_after(MESSAGE_TTL.saturating_sub(t.elapsed()));
        }
    }

    fn on_exit(&mut self) {
        // Before winit closes the Wayland connection it shares.
        if let Some(d) = &mut self.wayland_drops {
            d.stop();
        }
        if let Some(store) = &self.backups {
            store.flush();
        }
    }

    fn persist_egui_memory(&self) -> bool {
        !self.private
    }

    fn save(&mut self, storage: &mut dyn eframe::Storage) {
        if self.private {
            return;
        }
        // While exiting, the session was recorded before tabs began closing.
        if !self.exiting && !self.allow_close {
            self.record_session();
        }
        eframe::set_value(storage, eframe::APP_KEY, &self.settings);
    }
}

/// Starts listening for dropped files when running on Wayland.
fn wayland_drops(cc: &eframe::CreationContext<'_>) -> Option<crate::wayland_dnd::Drops> {
    use raw_window_handle::{HasDisplayHandle, RawDisplayHandle};
    let RawDisplayHandle::Wayland(h) = cc.display_handle().ok()?.as_raw() else {
        return None;
    };
    let ctx = cc.egui_ctx.clone();
    // SAFETY: winit keeps the connection open until after `on_exit`, which
    // stops the listener (and so does dropping the app).
    unsafe { crate::wayland_dnd::Drops::start(h.display.as_ptr(), move || ctx.request_repaint()) }
}

/// Text colour for warnings, readable on light and dark backgrounds.
pub(crate) fn warn_color(v: &egui::Visuals) -> Color32 {
    if v.dark_mode {
        Color32::from_rgb(230, 160, 60)
    } else {
        Color32::from_rgb(170, 90, 0)
    }
}

/// Text colour for errors, readable on light and dark backgrounds.
pub(crate) fn error_color(v: &egui::Visuals) -> Color32 {
    if v.dark_mode {
        Color32::from_rgb(230, 110, 90)
    } else {
        Color32::from_rgb(190, 40, 30)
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

/// dnp's README and changelog, for the Help menu.
const README: &str = include_str!("../../../README.md");
const CHANGELOG: &str = include_str!("../../../CHANGELOG.md");

/// The lowest number from 1 up that is not in `used` and not `taken`.
fn lowest_unused(used: &[u32], taken: impl Fn(u32) -> bool) -> u32 {
    (1..)
        .find(|&n| !used.contains(&n) && !taken(n))
        .expect("a free number")
}

#[cfg(test)]
mod tests {
    use super::lowest_unused;

    #[test]
    fn dropped_tabs_land_between_the_tabs_around_the_pointer() {
        use eframe::egui::{Rect, pos2};
        // Three tabs, 0..100, 110..200, 210..300.
        let spots = [(0.0, 100.0), (110.0, 200.0), (210.0, 300.0)]
            .map(|(a, b)| Rect::from_min_max(pos2(a, 0.0), pos2(b, 20.0)));
        assert_eq!(super::drop_slot(&spots, -5.0), 0);
        assert_eq!(super::drop_slot(&spots, 40.0), 0);
        assert_eq!(super::drop_slot(&spots, 60.0), 1);
        assert_eq!(super::drop_slot(&spots, 160.0), 2);
        assert_eq!(super::drop_slot(&spots, 290.0), 3);
        assert_eq!(super::drop_slot(&spots, 900.0), 3);
    }

    #[test]
    fn new_files_take_the_lowest_free_number() {
        let free = |_| false;
        assert_eq!(lowest_unused(&[], free), 1);
        assert_eq!(lowest_unused(&[1, 2, 3], free), 4);
        // Closing "new 2" frees its number for the next new file.
        assert_eq!(lowest_unused(&[1, 3], free), 2);
        assert_eq!(lowest_unused(&[3, 2], free), 1);
        // A file saved as "new 2" keeps that name from being used twice.
        assert_eq!(lowest_unused(&[1], |n| n == 2), 3);
    }
}

/// The right-click menu of a tab.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum TabCommand {
    MoveOther,
    CloneOther,
    Close,
    CloseOthers,
    CloseRight,
    CopyPath,
    OpenFolder,
}

/// Where a tab dropped at `x` goes: the number of tabs whose middle is
/// left of `x` (0 = first, `spots.len()` = last).
fn drop_slot(spots: &[egui::Rect], x: f32) -> usize {
    spots.iter().filter(|r| r.center().x < x).count()
}

/// How far the tab bar is scrolled, and how far it can be.
#[derive(Clone, Copy, Debug, Default)]
struct TabScroll {
    offset: f32,
    max: f32,
    /// The visible width.
    width: f32,
}

impl TabScroll {
    fn overflows(self) -> bool {
        self.max > 0.5
    }

    fn can_left(self) -> bool {
        self.offset > 0.5
    }

    fn can_right(self) -> bool {
        self.offset < self.max - 0.5
    }
}

/// The windows Esc can close (see `esc_closes_window`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ToolWindow {
    Find,
    Prefs,
}

/// Room between two tabs (a divider sits in the middle).
const TAB_GAP: f32 = 3.0;

/// One tab: its name and a small close cross in one compact button. Returns
/// the tab (click, drag, middle-click, right-click) and the cross.
fn tab_button(ui: &mut egui::Ui, label: &str, active: bool) -> (egui::Response, egui::Response) {
    const PAD: f32 = 6.0;
    const CROSS: f32 = 14.0;
    let font = egui::TextStyle::Button.resolve(ui.style());
    let visuals = ui.visuals().clone();
    let text_color = if active {
        visuals.selection.stroke.color
    } else {
        visuals.text_color()
    };
    let galley = ui
        .painter()
        .layout_no_wrap(label.to_owned(), font, text_color);
    let height = ui.spacing().interact_size.y;
    let width = PAD + galley.size().x + 3.0 + CROSS + 2.0;
    let (rect, r) =
        ui.allocate_exact_size(egui::vec2(width, height), egui::Sense::click_and_drag());
    let cross = egui::Rect::from_center_size(
        egui::pos2(rect.right() - 2.0 - CROSS / 2.0, rect.center().y),
        egui::vec2(CROSS, CROSS),
    );
    // Registered after the tab, so it is on top of it.
    let x = ui
        .interact(cross, r.id.with("close"), egui::Sense::click())
        .on_hover_text(tr!("Close"));
    if ui.is_rect_visible(rect) {
        let painter = ui.painter();
        let radius = visuals.widgets.inactive.corner_radius;
        if active {
            painter.rect_filled(rect, radius, visuals.selection.bg_fill);
        } else if r.hovered() || x.hovered() {
            painter.rect_filled(rect, radius, visuals.widgets.hovered.weak_bg_fill);
        }
        let text_pos = egui::pos2(rect.left() + PAD, rect.center().y - galley.size().y / 2.0);
        painter.galley(text_pos, galley, text_color);
        // The cross: faint until the pointer is on it.
        let color = if x.hovered() {
            painter.circle_filled(cross.center(), CROSS / 2.0, visuals.widgets.hovered.bg_fill);
            visuals.widgets.hovered.fg_stroke.color
        } else if active {
            text_color.gamma_multiply(0.8)
        } else {
            visuals.weak_text_color()
        };
        let arm = 3.0;
        let c = cross.center();
        let stroke = egui::Stroke::new(1.3, color);
        painter.line_segment(
            [c + egui::vec2(-arm, -arm), c + egui::vec2(arm, arm)],
            stroke,
        );
        painter.line_segment(
            [c + egui::vec2(-arm, arm), c + egui::vec2(arm, -arm)],
            stroke,
        );
    }
    (r, x)
}
