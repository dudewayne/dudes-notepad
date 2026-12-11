//! The words offered for completion: those of every open document, and the
//! keywords of their languages, gathered on a worker thread.

use std::collections::HashSet;
use std::sync::Arc;
use std::time::{Duration, Instant};

use dnp_core::StateId;
use dnp_core::job::{Job, JobStatus};
use dnp_core::words::{self, WordList};

use super::{DnpApp, TabId};

/// After an edit, the words are gathered again at most this often.
const REFRESH: Duration = Duration::from_millis(1500);

#[derive(Default)]
pub(super) struct Words {
    pub(super) list: Arc<WordList>,
    job: Option<Job<Option<WordList>>>,
    /// The documents (tab, text state) the list was last gathered from.
    gathered: Vec<(TabId, StateId)>,
    started: Option<Instant>,
}

impl DnpApp {
    /// Keeps the word list up to date with the open documents.
    pub(super) fn update_words(&mut self) {
        if !self.settings.auto_complete {
            return;
        }
        let w = &mut self.words;
        if let Some(job) = &w.job {
            match job.poll() {
                JobStatus::Running => return,
                JobStatus::Done(list) => {
                    if let Some(list) = list {
                        w.list = Arc::new(list);
                    }
                }
                JobStatus::Died => {}
            }
            w.job = None;
        }
        let now: Vec<(TabId, StateId)> = self
            .tabs
            .iter()
            .filter(|t| !t.away && t.doc.is_ready())
            .map(|t| (t.id, t.doc.state()))
            .collect();
        if now == w.gathered {
            return;
        }
        if let Some(wait) = w
            .started
            .map(|t| REFRESH.saturating_sub(t.elapsed()))
            .filter(|d| !d.is_zero())
        {
            self.ctx.request_repaint_after(wait);
            return;
        }
        let snaps: Vec<_> = self
            .tabs
            .iter()
            .filter(|t| !t.away && t.doc.is_ready())
            .map(|t| t.doc.snapshot())
            .collect();
        let mut keywords: Vec<&'static str> = Vec::new();
        for t in &self.tabs {
            if let Some(lang) = t.wanted_lang() {
                keywords.extend(lang.keywords());
            }
        }
        let ctx = self.ctx.clone();
        let w = &mut self.words;
        w.gathered = now;
        w.started = Some(Instant::now());
        w.job = Some(Job::spawn(
            0,
            move || ctx.request_repaint(),
            move |cancel, _| {
                let mut set: HashSet<Box<str>> = keywords.into_iter().map(Box::from).collect();
                for s in &snaps {
                    if !words::collect(s, &mut set, cancel) {
                        return None;
                    }
                }
                Some(WordList::new(set))
            },
        ));
    }
}
