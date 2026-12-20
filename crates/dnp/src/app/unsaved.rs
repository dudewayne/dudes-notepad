//! Keeping unsaved text across restarts (see `backup.rs`): tabs with
//! unsaved changes are backed up every few seconds and on exit, and the
//! next start brings them back still unsaved, with Undo leading back to
//! the file as it is on disk.

use crate::i18n::tr;
use std::path::Path;
use std::time::{Duration, Instant};

use dnp_core::{Document, LineEnding, Source, StateId, TextEncoding};

use super::{DnpApp, Tab};
use crate::backup::{self, Meta, Store};

/// What a backup was written for; a different value means it is stale.
pub(super) type BackupKey = (StateId, TextEncoding, LineEnding);

/// Text from a backup, applied once the document is ready for editing.
pub(super) struct Pending {
    meta: Meta,
    text: Vec<u8>,
}

fn key(doc: &Document) -> BackupKey {
    (doc.state(), doc.encoding, doc.line_ending)
}

impl DnpApp {
    pub(super) fn open_backups() -> Option<Store> {
        let dir = eframe::storage_dir("dnp")?;
        match Store::open(&dir) {
            Ok(s) => Some(s),
            Err(e) => {
                eprintln!("dnp: cannot keep unsaved text in {}: {e}", dir.display());
                None
            }
        }
    }

    fn keeps_unsaved(&self) -> bool {
        self.backups.is_some() && !self.settings.ask_to_save_on_exit && !self.no_session
    }

    /// Whether tab `t` should have an up-to-date backup.
    fn wants_backup(&self, t: &Tab) -> bool {
        self.keeps_unsaved()
            && t.doc.is_modified()
            && t.doc.is_ready()
            && t.doc.len() <= backup::MAX_SIZE
    }

    /// The tab's unsaved text is safely backed up, so exit need not ask.
    pub(super) fn is_kept(&self, t: &Tab) -> bool {
        let Some(store) = &self.backups else {
            return false;
        };
        self.wants_backup(t)
            && t.backed_up == Some(key(&t.doc))
            && t.backup.as_deref().is_some_and(|n| !store.has_failed(n))
    }

    /// Reopens a tab from backup `name` if no running dnp owns it.
    pub(super) fn restore_backup(&mut self, name: &str) -> bool {
        let Some(store) = &mut self.backups else {
            return false;
        };
        let Some(name) = store.adopt(name) else {
            return false;
        };
        let Some((meta, text)) = store.load(&name) else {
            return false;
        };
        let pending = Pending { meta, text };
        // The file may already be open (a session saved before a crash).
        // A relative path (older versions) could name another file now:
        // such text comes back as a new, unnamed tab.
        let path = pending.meta.path.clone().filter(|p| p.is_absolute());
        if let Some(i) = self.tabs.iter().position(|t| {
            path.is_some()
                && t.doc.path() == path.as_deref()
                && t.backup.is_none()
                && !t.doc.is_modified()
        }) {
            self.tabs[i].pending = Some(pending);
            self.tabs[i].backup = Some(name);
            self.active = i;
            return true;
        }
        let repaint = self.repaint_fn();
        let doc = match &path {
            Some(p) if p.is_file() => Document::open_with_notify(p, repaint)
                .unwrap_or_else(|_| Document::from_source(Some(p.clone()), Source::Empty, || {})),
            // Deleted since: saving creates it again.
            Some(p) => Document::from_source(Some(p.clone()), Source::Empty, repaint),
            None => Document::new_empty(),
        };
        self.drop_blank_tab();
        self.push_tab(doc);
        let tab = self.tab();
        tab.pending = Some(pending);
        tab.backup = Some(name);
        true
    }

    /// Restores backups that a crashed dnp left behind.
    pub(super) fn restore_orphans(&mut self) {
        let Some(store) = &self.backups else { return };
        let orphans = store.orphans();
        let restored = orphans.iter().filter(|n| self.restore_backup(n)).count();
        if let Some(store) = &self.backups {
            store.clean_locks();
        }
        if restored > 0 {
            self.notify(tr!(
                "Restored unsaved text of {restored} tab(s) from a run that did not exit cleanly",
                restored = restored
            ));
        }
    }

    /// Puts restored text into documents that have become ready.
    pub(super) fn apply_pending(&mut self) {
        let mut changed_on_disk = Vec::new();
        for tab in &mut self.tabs {
            if tab.pending.is_none() || !tab.doc.is_ready() {
                continue;
            }
            let Pending { meta, text } = tab.pending.take().expect("checked");
            let doc = &mut tab.doc;
            let len = doc.len();
            if len != text.len() || doc.slice(0..len) != text {
                // One undo step: Undo shows the file as it is on disk. The
                // session's bookmarks belong to the restored text as is.
                let marks = doc.bookmarks().clone();
                doc.replace(0..len, &text);
                doc.set_bookmarks(marks);
                doc.break_undo_group();
            }
            if let Some(e) = meta.encoding() {
                doc.encoding = e;
            }
            doc.line_ending = meta.line_ending();
            tab.view.restore(meta.cursor.min(doc.len()), meta.top_line);
            tab.backed_up = Some(key(doc));
            if doc.path().is_some_and(Path::is_file) && meta.disk_changed() {
                changed_on_disk.push(doc.display_name());
            }
        }
        if !changed_on_disk.is_empty() {
            self.notify(tr!(
                "{names} changed on disk since its unsaved text was kept; Undo shows the disk version",
                names = changed_on_disk.join(", ")
            ));
        }
    }

    /// Deletes backups no longer needed (saved, undone, setting off).
    pub(super) fn drop_stale_backups(&mut self) {
        let Some(store) = &self.backups else { return };
        for i in 0..self.tabs.len() {
            let t = &self.tabs[i];
            if t.backup.is_none() || t.pending.is_some() || self.wants_backup(t) {
                continue;
            }
            if let Some(n) = self.tabs[i].backup.take() {
                store.remove(&n);
            }
            self.tabs[i].backed_up = None;
        }
    }

    /// Backs up tabs whose text changed since their last backup (every
    /// tab when `force`, to record cursor positions on exit).
    pub(super) fn back_up(&mut self, force: bool) {
        self.last_backup = Instant::now();
        self.drop_stale_backups();
        for i in 0..self.tabs.len() {
            let t = &self.tabs[i];
            if t.pending.is_some() || !self.wants_backup(t) {
                continue;
            }
            let Some(store) = &mut self.backups else {
                return;
            };
            let fresh = t.backed_up == Some(key(&t.doc))
                && t.backup.as_deref().is_some_and(|n| !store.has_failed(n));
            if fresh && !force {
                continue;
            }
            let t = &mut self.tabs[i];
            let name = t.backup.get_or_insert_with(|| store.new_name()).clone();
            let meta = Meta::new(
                t.doc.path(),
                t.doc.encoding,
                t.doc.line_ending,
                t.view.cursor,
                t.view.top_line(),
            );
            store.write(&name, meta, t.doc.snapshot());
            t.backed_up = Some(key(&t.doc));
        }
    }

    /// Time until the next backup is due, if a tab needs one.
    pub(super) fn backup_due(&self) -> Option<Duration> {
        self.tabs
            .iter()
            .any(|t| self.wants_backup(t) && t.backed_up != Some(key(&t.doc)))
            .then(|| backup::INTERVAL.saturating_sub(self.last_backup.elapsed()))
    }

    /// Backs up everything and waits for the writes (before quitting).
    pub(super) fn back_up_now(&mut self) {
        if self.keeps_unsaved() {
            self.back_up(true);
        }
        if let Some(store) = &self.backups {
            store.flush();
        }
    }

    pub(super) fn forget_backup(&mut self, i: usize) {
        if let (Some(store), Some(n)) = (&self.backups, self.tabs[i].backup.take()) {
            store.remove(&n);
        }
    }
}
