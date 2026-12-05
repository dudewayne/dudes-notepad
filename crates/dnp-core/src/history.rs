//! Undo/redo history. Each edit stores the removed and inserted text as
//! piece-table fragments (references, not copies).

use crate::piece_table::Fragment;

#[derive(Debug)]
pub(crate) struct Edit {
    pub pos: usize,
    pub removed: Fragment,
    pub inserted: Fragment,
}

#[derive(Debug, Default)]
pub(crate) struct History {
    undo: Vec<Edit>,
    redo: Vec<Edit>,
    /// Whether the next edit may merge into the last one (typing runs).
    group_open: bool,
    /// `undo.len()` at the last save; `None` once that state is unreachable.
    saved_at: Option<usize>,
}

impl History {
    pub fn new() -> Self {
        Self {
            saved_at: Some(0),
            ..Default::default()
        }
    }

    pub fn is_modified(&self) -> bool {
        self.saved_at != Some(self.undo.len())
    }

    pub fn mark_saved(&mut self) {
        self.saved_at = Some(self.undo.len());
        self.group_open = false;
    }

    /// Stops the next edit from merging into the previous one.
    pub fn break_group(&mut self) {
        self.group_open = false;
    }

    pub fn record(&mut self, edit: Edit, mergeable: bool) {
        self.redo.clear();
        if self.saved_at.is_some_and(|s| s > self.undo.len()) {
            self.saved_at = None;
        }
        let at_save_point = self.saved_at == Some(self.undo.len());
        if mergeable
            && self.group_open
            && !at_save_point
            && let Some(last) = self.undo.last_mut()
        {
            if let Some(edit) = merge(last, edit) {
                self.undo.push(edit);
            }
            return;
        }
        self.undo.push(edit);
        self.group_open = mergeable;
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
