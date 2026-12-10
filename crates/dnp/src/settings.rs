//! State kept between runs (stored by eframe in ~/.local/share/dnp/).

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
    /// Most recent first.
    pub recent: Vec<PathBuf>,
    /// Files open at the last exit, reopened on start.
    pub session: Vec<SessionFile>,
    pub session_active: usize,
    /// Reload files changed on disk without asking, unless modified.
    pub auto_reload: bool,
    /// Plain drags and Shift+arrows select columns.
    pub column_mode: bool,
    /// Long lines wrap at the window edge.
    pub word_wrap: bool,
    /// Selecting a whole word highlights its other occurrences.
    pub smart_highlight: bool,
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
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum ThemeChoice {
    /// Light or dark as the desktop prefers.
    #[default]
    System,
    Light,
    Dark,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            recent: Vec::new(),
            session: Vec::new(),
            session_active: 0,
            auto_reload: false,
            column_mode: false,
            word_wrap: false,
            smart_highlight: true,
            last_macro: String::new(),
            languages: Vec::new(),
            ask_to_save_on_exit: false,
            zoom: ZOOM_DEFAULT,
            theme: ThemeChoice::System,
            allow_multiple_instances: false,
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
    pub cursor: usize,
    pub top_line: usize,
}

impl Settings {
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

    pub fn add_recent(&mut self, path: &Path) {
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
