//! State kept between runs (stored by eframe in ~/.local/share/dnp/).

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

const MAX_RECENT: usize = 15;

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
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SessionFile {
    pub path: PathBuf,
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
    fn old_settings_files_still_load() {
        let s: Settings = ron::from_str("(recent: [\"/a\"])").unwrap();
        assert_eq!(s.recent, vec![PathBuf::from("/a")]);
        assert!(s.session.is_empty());
    }
}
