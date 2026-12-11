//! Undo/redo history. Each edit stores the removed and inserted text as
//! piece-table fragments (references, not copies).
//!
//! Every text state is named by the id of the newest applied edit (0 for
//! the original), which lets a background save mark exactly the state it
//! wrote, even if the user kept typing meanwhile.

use crate::piece_table::Fragment;

/// Identifies one state of the text.
pub type StateId = u64;

#[derive(Debug)]
pub(crate) struct Edit {
    id: StateId,
    pub pos: usize,
    pub removed: Fragment,
    pub inserted: Fragment,
}

impl Edit {
    pub fn new(pos: usize, removed: Fragment, inserted: Fragment) -> Self {
        Self {
            id: 0,
            pos,
            removed,
            inserted,
        }
    }
}

#[derive(Debug, Default)]
pub(crate) struct History {
    undo: Vec<Edit>,
    redo: Vec<Edit>,
    /// Whether the next edit may merge into the last one (typing runs).
    group_open: bool,
    last_id: StateId,
    saved: StateId,
}

impl History {
    pub fn new() -> Self {
        Self::default()
    }

    /// The current text state.
    pub fn state(&self) -> StateId {
        self.undo.last().map_or(0, |e| e.id)
    }

    pub fn is_modified(&self) -> bool {
        self.state() != self.saved
    }

    /// No state is on disk (text that never came from a file): modified
    /// until saved. Edit ids count up from 1 and never reach `MAX`.
    pub fn mark_unsaved(&mut self) {
        self.saved = StateId::MAX;
    }

    /// Records that `state` is what is on disk now.
    pub fn mark_saved(&mut self, state: StateId) {
        self.saved = state;
    }

    /// Stops the next edit from merging into the previous one.
    pub fn break_group(&mut self) {
        self.group_open = false;
    }

    pub fn record(&mut self, mut edit: Edit, mergeable: bool) {
        self.redo.clear();
        self.last_id += 1;
        let id = self.last_id;
        // Never merge into the saved state: undo must be able to return to it.
        let protected = self.state() == self.saved;
        if mergeable
            && self.group_open
            && !protected
            && let Some(last) = self.undo.last_mut()
        {
            match merge(last, edit) {
                None => last.id = id,
                Some(mut unmerged) => {
                    unmerged.id = id;
                    self.undo.push(unmerged);
                }
            }
            return;
        }
        edit.id = id;
        self.undo.push(edit);
        self.group_open = mergeable;
    }

    pub fn can_undo(&self) -> bool {
        !self.undo.is_empty()
    }

    pub fn can_redo(&self) -> bool {
        !self.redo.is_empty()
    }

    pub fn pop_undo(&mut self) -> Option<&Edit> {
        self.group_open = false;
        let e = self.undo.pop()?;
        self.redo.push(e);
        self.redo.last()
    }

    pub fn pop_redo(&mut self) -> Option<&Edit> {
        self.group_open = false;
        let e = self.redo.pop()?;
        self.undo.push(e);
        self.undo.last()
    }
}

/// Merges `next` into `last` if it continues a typing or deleting run.
/// Returns `next` back if it does not.
fn merge(last: &mut Edit, next: Edit) -> Option<Edit> {
    let typing = last.removed.is_empty() && next.removed.is_empty();
    let deleting = last.inserted.is_empty() && next.inserted.is_empty();
    if typing && next.pos == last.pos + last.inserted.len() {
        last.inserted.append(next.inserted);
    } else if deleting && next.pos + next.removed.len() == last.pos {
        // Backspace run.
        last.removed.prepend(next.removed);
        last.pos = next.pos;
    } else if deleting && next.pos == last.pos {
        // Delete-key run.
        last.removed.append(next.removed);
    } else {
        return Some(next);
    }
    None
}
