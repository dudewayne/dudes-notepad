//! State kept between runs (stored by eframe in ~/.local/share/dnp/).

use crate::i18n::tr;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

const MAX_RECENT: usize = 15;
const MAX_LANGUAGES: usize = 500;

/// Editor text zoom, in percent: Ctrl+wheel and Ctrl+Plus/Minus step it.
pub const ZOOM_DEFAULT: u16 = 100;
pub const ZOOM_MIN: u16 = 30;
pub const ZOOM_MAX: u16 = 400;
const ZOOM_STEP: u16 = 10;

#[derive(Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    /// Most recent first; stays empty unless `remember_recent`.
    pub recent: Vec<PathBuf>,
    /// Keep the list of recently opened files.
    pub remember_recent: bool,
    /// Files open at the last exit, reopened on start.
    pub session: Vec<SessionFile>,
    pub session_active: usize,
    /// Reopen the files of the last session on start. Off: only tabs with
    /// kept unsaved text are in `session`.
    pub reopen_session: bool,
    /// Reload files changed on disk without asking, unless modified.
    pub auto_reload: bool,
    /// Plain drags and Shift+arrows select columns.
    pub column_mode: bool,
    /// Show the toolbar under the menu.
    pub show_toolbar: bool,
    /// Show the quick search bar under the editor (View → Quick Search Bar).
    pub show_quick_search: bool,
    /// Long lines wrap at the window edge.
    pub word_wrap: bool,
    /// Spaces and tabs shown as faint dots and arrows (View → Show Symbol).
    pub show_whitespace: bool,
    /// Line endings shown as CR / LF marks (View → Show Symbol).
    pub show_eol: bool,
    /// Selecting a whole word highlights its other occurrences.
    pub smart_highlight: bool,
    /// Typing a word shows words to complete it with.
    pub auto_complete: bool,
    /// The interface language ("de"); empty: the desktop's.
    pub ui_language: String,
    /// The last recorded macro, as RON text: should a newer egui change its
    /// event format, only the macro is lost, not the other settings.
    pub last_macro: String,
    /// Language picked by hand for a file, most recent first.
    pub languages: Vec<(PathBuf, String)>,
    /// Ask to save every unsaved tab on exit instead of keeping the
    /// unsaved text for the next start (off: dnp keeps it, like Notepad++).
    pub ask_to_save_on_exit: bool,
    /// Size of the editor text in percent (menus are not affected).
    pub zoom: u16,
    pub theme: ThemeChoice,
    /// Every `dnp` start opens its own window instead of handing its files
    /// to the running one.
    pub allow_multiple_instances: bool,
    /// Editor colours chosen in Preferences, for the dark theme.
    pub colors_dark: ColorOverrides,
    /// Editor colours chosen in Preferences, for the light theme.
    pub colors_light: ColorOverrides,
    /// Editor colours chosen in Preferences, for the Dark Light theme.
    pub colors_dark_light: ColorOverrides,
    /// Keyboard shortcuts chosen in Preferences.
    pub shortcuts: crate::shortcuts::Shortcuts,
}

/// Editor colours that differ from the theme's, as unmultiplied RGBA by
/// [`ColorItem::key`]. Keys rather than an enum: a name this version does
/// not know (from a newer dnp) is ignored instead of losing the settings.
pub type ColorOverrides = BTreeMap<String, [u8; 4]>;

/// An editor colour that can be changed in Preferences.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ColorItem {
    Text,
    SelectedText,
    Background,
    Selection,
    CurrentLine,
    SearchMatch,
    Mark,
    WordMatch,
    BraceMatch,
    BadBrace,
    LineNumber,
    Cursor,
    Bookmark,
    Symbols,
}

impl ColorItem {
    pub const ALL: [Self; 14] = [
        Self::Text,
        Self::SelectedText,
        Self::Background,
        Self::Selection,
        Self::CurrentLine,
        Self::SearchMatch,
        Self::Mark,
        Self::WordMatch,
        Self::BraceMatch,
        Self::BadBrace,
        Self::LineNumber,
        Self::Cursor,
        Self::Bookmark,
        Self::Symbols,
    ];

    pub fn key(self) -> &'static str {
        match self {
            Self::Text => "text",
            Self::SelectedText => "selected_text",
            Self::Background => "background",
            Self::Selection => "selection",
            Self::CurrentLine => "current_line",
            Self::SearchMatch => "search_match",
            Self::Mark => "mark",
            Self::WordMatch => "word_match",
            Self::BraceMatch => "brace_match",
            Self::BadBrace => "bad_brace",
            Self::LineNumber => "line_number",
            Self::Cursor => "cursor",
            Self::Bookmark => "bookmark",
            Self::Symbols => "symbols",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Text => tr!("Text"),
            Self::SelectedText => tr!("Selected text"),
            Self::Background => tr!("Background"),
            Self::Selection => tr!("Selection"),
            Self::CurrentLine => tr!("Current line"),
            Self::SearchMatch => tr!("Search matches"),
            Self::Mark => tr!("Marked text"),
            Self::WordMatch => tr!("Highlighted word"),
            Self::BraceMatch => tr!("Matching brackets"),
            Self::BadBrace => tr!("Unmatched bracket"),
            Self::LineNumber => tr!("Line numbers"),
            Self::Cursor => tr!("Cursor"),
            Self::Bookmark => tr!("Bookmarks"),
            Self::Symbols => tr!("Whitespace symbols"),
        }
    }

    pub fn help(self) -> &'static str {
        match self {
            Self::Text => tr!("Plain text; highlighted code keeps its language colours"),
            Self::SelectedText => {
                tr!("Text inside the selection (by default it keeps its own colour)")
            }
            Self::Background => tr!("Behind the text; the line number gutter follows it"),
            Self::Selection => tr!("Behind selected text"),
            Self::CurrentLine => tr!("Behind the line with the cursor"),
            Self::SearchMatch => tr!("Behind matches of the Find window's search"),
            Self::Mark => tr!("Behind text marked with Search → Mark (Mark All)"),
            Self::WordMatch => tr!("Behind other occurrences of a selected word"),
            Self::BraceMatch => tr!("Behind the bracket at the cursor and the one it pairs with"),
            Self::BadBrace => tr!("Behind a bracket at the cursor that has no partner"),
            Self::LineNumber => {
                tr!("Numbers in the gutter (the cursor's line uses the text colour)")
            }
            Self::Cursor => tr!("The text cursor"),
            Self::Bookmark => tr!("Bookmark marks in the margin"),
            Self::Symbols => tr!("Space dots, tab arrows and line endings (View → Show Symbol)"),
        }
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum ThemeChoice {
    /// Light or dark as the desktop prefers.
    #[default]
    System,
    Light,
    Dark,
    /// Dark with lighter greys: dark grey rather than black.
    DarkLight,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            recent: Vec::new(),
            remember_recent: true,
            reopen_session: true,
            session: Vec::new(),
            session_active: 0,
            auto_reload: false,
            column_mode: false,
            show_toolbar: true,
            show_quick_search: false,
            word_wrap: false,
            show_whitespace: false,
            show_eol: false,
            smart_highlight: true,
            auto_complete: true,
            ui_language: String::new(),
            last_macro: String::new(),
            languages: Vec::new(),
            ask_to_save_on_exit: false,
            zoom: ZOOM_DEFAULT,
            theme: ThemeChoice::System,
            allow_multiple_instances: false,
            colors_dark: ColorOverrides::new(),
            colors_light: ColorOverrides::new(),
            colors_dark_light: ColorOverrides::new(),
            shortcuts: Default::default(),
        }
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct SessionFile {
    /// Empty for a new file that was never saved.
    pub path: PathBuf,
    /// Backup holding the tab's unsaved text (see `backup.rs`).
    pub backup: Option<String>,
    /// Bookmarked lines (0-based).
    pub bookmarks: Vec<usize>,
    /// The N of "new N", for a file never saved.
    pub untitled: Option<u32>,
    pub cursor: usize,
    pub top_line: usize,
}

impl Settings {
    /// The editor colours chosen for `shade`.
    pub fn colors_of(&self, shade: crate::appearance::Shade) -> &ColorOverrides {
        use crate::appearance::Shade;
        match shade {
            Shade::Light => &self.colors_light,
            Shade::Dark => &self.colors_dark,
            Shade::DarkLight => &self.colors_dark_light,
        }
    }

    pub fn colors_of_mut(&mut self, shade: crate::appearance::Shade) -> &mut ColorOverrides {
        use crate::appearance::Shade;
        match shade {
            Shade::Light => &mut self.colors_light,
            Shade::Dark => &mut self.colors_dark,
            Shade::DarkLight => &mut self.colors_dark_light,
        }
    }

    /// Zooms the editor text `steps` steps of 10% in (or out if negative).
    pub fn zoom_by(&mut self, steps: i32) {
        let z = i32::from(self.zoom) + steps * i32::from(ZOOM_STEP);
        // Off-grid values (typed in) land on the grid first.
        let z = if steps > 0 {
            z - z.rem_euclid(i32::from(ZOOM_STEP))
        } else {
            z + (-z).rem_euclid(i32::from(ZOOM_STEP))
        };
        self.set_zoom(z);
    }

    pub fn set_zoom(&mut self, percent: i32) {
        self.zoom = percent.clamp(ZOOM_MIN.into(), ZOOM_MAX.into()) as u16;
    }

    /// Turns the list of recent files on or off; off also forgets it.
    pub fn set_remember_recent(&mut self, on: bool) {
        self.remember_recent = on;
        if !on {
            self.recent.clear();
        }
    }

    /// Turns reopening the last session on or off; off also forgets the
    /// saved one, except tabs whose unsaved text is backed up.
    pub fn set_reopen_session(&mut self, on: bool) {
        self.reopen_session = on;
        if !on {
            self.session.retain(|f| f.backup.is_some());
            self.session_active = 0;
        }
    }

    /// The settings a private window runs with: nothing is remembered. (It
    /// never saves its settings, so this does not change the user's.)
    pub fn make_private(&mut self) {
        self.set_remember_recent(false);
        self.reopen_session = false;
        self.session.clear();
        self.ask_to_save_on_exit = true;
    }

    pub fn add_recent(&mut self, path: &Path) {
        if !self.remember_recent {
            return;
        }
        let path = std::path::absolute(path).unwrap_or_else(|_| path.to_owned());
        self.recent.retain(|p| *p != path);
        self.recent.insert(0, path);
        self.recent.truncate(MAX_RECENT);
    }

    pub fn remove_recent(&mut self, path: &Path) {
        self.recent.retain(|p| p != path);
    }

    /// The language picked for `path`, if any.
    pub fn language_of(&self, path: &Path) -> Option<&str> {
        let path = std::path::absolute(path).ok()?;
        self.languages
            .iter()
            .find(|(p, _)| *p == path)
            .map(|(_, l)| l.as_str())
    }

    /// Remembers the language for `path`; `None` goes back to detection.
    pub fn set_language(&mut self, path: &Path, lang: Option<&str>) {
        let Ok(path) = std::path::absolute(path) else {
            return;
        };
        self.languages.retain(|(p, _)| *p != path);
        if let Some(lang) = lang {
            self.languages.insert(0, (path, lang.to_owned()));
            self.languages.truncate(MAX_LANGUAGES);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn colors_are_saved_per_theme() {
        let mut s = Settings::default();
        s.colors_dark
            .insert(ColorItem::Text.key().into(), [10, 20, 30, 255]);
        s.colors_light
            .insert(ColorItem::Selection.key().into(), [1, 2, 3, 128]);
        let text = ron::to_string(&s).unwrap();
        let back: Settings = ron::from_str(&text).unwrap();
        assert_eq!(back.colors_dark, s.colors_dark);
        assert_eq!(back.colors_light, s.colors_light);
        // Settings saved before colours existed still load.
        let old: Settings = ron::from_str("(zoom: 120)").unwrap();
        assert!(old.colors_dark.is_empty() && old.zoom == 120);
    }

    #[test]
    fn zoom_steps() {
        let mut s = Settings::default();
        assert_eq!(s.zoom, 100);
        s.zoom_by(2);
        assert_eq!(s.zoom, 120);
        s.zoom_by(-3);
        assert_eq!(s.zoom, 90);
        // A level picked on the slider steps to the next multiple of 10.
        s.set_zoom(137);
        s.zoom_by(1);
        assert_eq!(s.zoom, 140);
        s.set_zoom(137);
        s.zoom_by(-1);
        assert_eq!(s.zoom, 130);
        s.zoom_by(-100);
        assert_eq!(s.zoom, ZOOM_MIN);
        s.zoom_by(100);
        assert_eq!(s.zoom, ZOOM_MAX);
        // Settings saved before zoom existed load at 100%.
        let old: Settings = ron::from_str("(recent: [])").unwrap();
        assert_eq!(old.zoom, 100);
    }

    #[test]
    fn recent_is_deduplicated_and_capped() {
        let mut s = Settings::default();
        for i in 0..20 {
            s.add_recent(Path::new(&format!("/tmp/f{i}")));
        }
        s.add_recent(Path::new("/tmp/f10"));
        assert_eq!(s.recent.len(), MAX_RECENT);
        assert_eq!(s.recent[0], Path::new("/tmp/f10"));
        assert_eq!(s.recent.iter().filter(|p| p.ends_with("f10")).count(), 1);
    }

    #[test]
    fn recent_files_can_be_turned_off() {
        let mut s = Settings::default();
        s.add_recent(Path::new("/tmp/secret"));
        s.set_remember_recent(false);
        s.add_recent(Path::new("/tmp/secret2"));
        assert!(s.recent.is_empty());
        // The choice is saved, and no path with it.
        let text = ron::to_string(&s).unwrap();
        assert!(!text.contains("secret"), "{text}");
        let mut back: Settings = ron::from_str(&text).unwrap();
        assert!(!back.remember_recent);
        back.set_remember_recent(true);
        back.add_recent(Path::new("/tmp/a"));
        assert_eq!(back.recent.len(), 1);
        // Settings saved before the option existed keep the list.
        let old: Settings = ron::from_str("(recent: [\"/a\"])").unwrap();
        assert!(old.remember_recent && old.recent.len() == 1);
    }

    #[test]
    fn session_can_be_turned_off() {
        let file = |path: &str, backup: Option<&str>| SessionFile {
            path: path.into(),
            backup: backup.map(ToOwned::to_owned),
            ..SessionFile::default()
        };
        let mut s = Settings {
            session: vec![file("/tmp/a", None), file("/tmp/b", Some("1-1"))],
            session_active: 1,
            ..Settings::default()
        };
        s.set_reopen_session(false);
        // Unsaved text is never dropped, only the plain files are.
        assert_eq!(s.session.len(), 1);
        assert_eq!(s.session[0].path, Path::new("/tmp/b"));
        assert_eq!(s.session_active, 0);
        // Settings saved before the option existed reopen the session.
        let old: Settings = ron::from_str("(zoom: 120)").unwrap();
        assert!(old.reopen_session);
    }

    #[test]
    fn languages_per_file() {
        let mut s = Settings::default();
        s.set_language(Path::new("/tmp/a.txt"), Some("Rust"));
        s.set_language(Path::new("/tmp/b.txt"), Some("Plain text"));
        assert_eq!(s.language_of(Path::new("/tmp/a.txt")), Some("Rust"));
        s.set_language(Path::new("/tmp/a.txt"), None);
        assert_eq!(s.language_of(Path::new("/tmp/a.txt")), None);
        assert_eq!(s.languages.len(), 1);
    }

    #[test]
    fn old_settings_files_still_load() {
        let s: Settings = ron::from_str("(recent: [\"/a\"])").unwrap();
        assert_eq!(s.recent, vec![PathBuf::from("/a")]);
        assert!(s.session.is_empty());
    }
}
