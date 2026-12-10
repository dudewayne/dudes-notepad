//! State kept between runs (stored by eframe in ~/.local/share/dnp/).

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

const MAX_RECENT: usize = 15;
const MAX_LANGUAGES: usize = 500;

#[derive(Debug, Default, Serialize, Deserialize)]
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
    /// The last recorded macro, as RON text: should a newer egui change its
    /// event format, only the macro is lost, not the other settings.
    pub last_macro: String,
    /// Language picked by hand for a file, most recent first.
    pub languages: Vec<(PathBuf, String)>,
    /// Ask to save every unsaved tab on exit instead of keeping the
    /// unsaved text for the next start (off: dnp keeps it, like Notepad++).
    pub ask_to_save_on_exit: bool,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct SessionFile {
    /// Empty for a new file that was never saved.
    pub path: PathBuf,
    /// Backup holding the tab's unsaved text (see `backup.rs`).
    pub backup: Option<String>,
    pub cursor: usize,
    pub top_line: usize,
}

impl Settings {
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
