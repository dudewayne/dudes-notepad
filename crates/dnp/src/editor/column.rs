//! Column (rectangular) selection and editing, as in Notepad++.
//!
//! A [`Block`] spans whole lines and a range of display columns (tabs
//! expanded). Columns may lie past the end of short lines; edits then
//! apply at the line end (no padding with spaces). Every edit to a block
//! is applied to all its lines at once, as one undo step.

use std::ops::{Range, RangeInclusive};
use std::sync::Mutex;

use dnp_core::Document;
use dnp_core::search::ReplacePlan;
use eframe::egui::{Event, Key, Modifiers, Ui};

use super::{EditorState, MAX_COPY_BYTES, MAX_LINE_BYTES, TAB_WIDTH, normalize_newlines, refuse};

/// A rectangular selection: `(line, display column)` corners.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Block {
    pub anchor: (usize, usize),
    /// The corner that moves (mouse, Alt+Shift+arrows).
    pub active: (usize, usize),
}

impl Block {
    pub fn at(line: usize, col: usize) -> Self {
        Self {
            anchor: (line, col),
            active: (line, col),
        }
    }

    pub fn lines(&self) -> RangeInclusive<usize> {
        self.anchor.0.min(self.active.0)..=self.anchor.0.max(self.active.0)
    }

    pub fn cols(&self) -> Range<usize> {
        self.anchor.1.min(self.active.1)..self.anchor.1.max(self.active.1)
    }

    /// `(lines, columns)`.
    pub fn size(&self) -> (usize, usize) {
        (self.lines().count(), self.cols().len())
    }

    /// The same lines, collapsed to a caret at column `col`.
    fn with_col(self, col: usize) -> Self {
        Self {
            anchor: (self.anchor.0, col),
            active: (self.active.0, col),
        }
    }
}

/// The text of the last block copied, so pasting it inserts columns again.
static LAST_BLOCK: Mutex<Option<String>> = Mutex::new(None);

/// Byte offset of display column `col` in `line`: the line end if the line
/// is shorter, the start of a tab the column falls inside. The flag says
/// whether the line has a character boundary exactly at `col`.
pub fn pos_of_col(doc: &Document, line: usize, col: usize) -> (usize, bool) {
    let Some(r) = doc.line_content(line) else {
        return (doc.len(), false);
    };
    let bytes = doc.slice(r.start..r.end.min(r.start + MAX_LINE_BYTES));
    let mut c = 0;
    for (off, ch) in dnp_core::text::decode(&bytes) {
        if c == col {
            return (r.start + off, true);
        }
        c += if ch == '\t' {
            TAB_WIDTH - c % TAB_WIDTH
        } else {
            1
        };
        if c > col {
            return (r.start + off, false);
        }
    }
    (r.start + bytes.len(), c == col)
}

/// Display column (0-based) of `pos`.
pub fn col_of_pos(doc: &Document, pos: usize) -> usize {
    super::display_column(doc, pos) - 1
}

/// Columns `text` takes when typed at column `col`.
fn width(text: &str, col: usize) -> usize {
    text.chars().fold(col, |c, ch| {
        c + if ch == '\t' {
            TAB_WIDTH - c % TAB_WIDTH
        } else {
            1
        }
    }) - col
}

/// Whether `key` with `mods` moves a block corner, and by how much.
pub fn block_arrow(key: Key, mods: Modifiers, column_mode: bool) -> Option<(i64, i64)> {
    let wanted = mods.shift && !mods.command && (mods.alt || column_mode);
    if !wanted {
        return None;
    }
    match key {
        Key::ArrowUp => Some((-1, 0)),
        Key::ArrowDown => Some((1, 0)),
        Key::ArrowLeft => Some((0, -1)),
        Key::ArrowRight => Some((0, 1)),
        _ => None,
    }
}

/// Moves the active corner, starting a block at the cursor if needed.
pub fn extend(doc: &mut Document, st: &mut EditorState, (dl, dc): (i64, i64)) {
    doc.break_undo_group();
    let start = || Block::at(doc.line_of_offset(st.cursor), col_of_pos(doc, st.cursor));
    let b = st.block.get_or_insert_with(start);
    let last = doc.line_count().saturating_sub(1) as i64;
    b.active.0 = (b.active.0 as i64 + dl).clamp(0, last) as usize;
    b.active.1 = (b.active.1 as i64 + dc).max(0) as usize;
    sync_cursor(doc, st);
}

/// Puts the plain cursor on the active corner (status bar, scrolling).
pub fn sync_cursor(doc: &Document, st: &mut EditorState) {
    if let Some(b) = st.block {
        let (pos, _) = pos_of_col(doc, b.active.0, b.active.1);
        st.cursor = pos;
        st.anchor = pos;
    }
}

/// Leaves block mode with the cursor at the active corner.
pub fn exit(doc: &Document, st: &mut EditorState) {
    sync_cursor(doc, st);
    st.block = None;
}

/// Handles `ev` while a block is active. `None` means the event ends
/// block mode and should be handled as usual.
pub fn handle_event(ui: &Ui, doc: &mut Document, st: &mut EditorState, ev: &Event) -> Option<bool> {
    let b = st.block?;
    let handled = match ev {
        Event::Text(t) => type_each(doc, st, b, |_| t.clone()),
        Event::Paste(t) => return paste(doc, st, b, t),
        Event::Copy => {
            copy(ui, doc, st, b);
            false
        }
        Event::Cut => {
            if copy(ui, doc, st, b) {
                delete_cols(doc, st, b);
            }
            true
        }
        Event::Key {
            key,
            pressed: true,
            modifiers,
            ..
        } => {
            if let Some(d) = block_arrow(*key, *modifiers, st.column_mode) {
                extend(doc, st, d);
                return Some(true);
            }
            match key {
                Key::Backspace if !modifiers.command => backspace(doc, st, b),
                Key::Delete if !modifiers.command => delete(doc, st, b),
                Key::Tab if !modifiers.command => type_each(doc, st, b, |_| "\t".to_owned()),
                Key::C | Key::X | Key::V if modifiers.command => false,
                // Moving, Enter, Escape and other shortcuts end the block.
                Key::ArrowUp
                | Key::ArrowDown
                | Key::ArrowLeft
                | Key::ArrowRight
                | Key::Home
                | Key::End
                | Key::PageUp
                | Key::PageDown
                | Key::Enter
                | Key::Escape => {
                    exit(doc, st);
                    return None;
                }
                _ if modifiers.command => {
                    exit(doc, st);
                    return None;
                }
                // Keys that type text arrive again as Event::Text.
                _ => false,
            }
        }
        _ => false,
    };
    Some(handled)
}

/// Replaces the block's columns on each line with `text(i)` (i-th line of
/// the block) in one undo step, leaving a caret after the new text.
fn type_each(
    doc: &mut Document,
    st: &mut EditorState,
    b: Block,
    text: impl Fn(usize) -> String,
) -> bool {
    let cols = b.cols();
    let first = *b.lines().start();
    let mut edits = Vec::new();
    for line in b.lines() {
        let (s, _) = pos_of_col(doc, line, cols.start);
        let (e, _) = pos_of_col(doc, line, cols.end);
        edits.push((s..e, text(line - first).into_bytes()));
    }
    let active = text(b.active.0 - first);
    apply(
        doc,
        st,
        b.with_col(cols.start + width(&active, cols.start)),
        edits,
    )
}

fn delete_cols(doc: &mut Document, st: &mut EditorState, b: Block) -> bool {
    type_each(doc, st, b, |_| String::new())
}

fn backspace(doc: &mut Document, st: &mut EditorState, b: Block) -> bool {
    let cols = b.cols();
    if !cols.is_empty() {
        return delete_cols(doc, st, b);
    }
    if cols.start == 0 {
        return true;
    }
    // Delete the character before the caret on every line that reaches it.
    let mut new_col = cols.start - 1;
    let mut edits = Vec::new();
    for line in b.lines() {
        let (pos, exact) = pos_of_col(doc, line, cols.start);
        if exact {
            let from = doc.prev_char(pos);
            if line == b.active.0 || edits.is_empty() {
                new_col = col_of_pos(doc, from);
            }
            edits.push((from..pos, Vec::new()));
        }
    }
    apply(doc, st, b.with_col(new_col), edits)
}

fn delete(doc: &mut Document, st: &mut EditorState, b: Block) -> bool {
    let cols = b.cols();
    if !cols.is_empty() {
        return delete_cols(doc, st, b);
    }
    let mut edits = Vec::new();
    for line in b.lines() {
        let (pos, exact) = pos_of_col(doc, line, cols.start);
        let end = doc.line_content(line).map_or(pos, |r| r.end);
        if exact && pos < end {
            edits.push((pos..doc.next_char(pos), Vec::new()));
        }
    }
    apply(doc, st, b, edits)
}

/// Applies per-line edits (ascending, one per line) as one undo step.
fn apply(
    doc: &mut Document,
    st: &mut EditorState,
    after: Block,
    edits: Vec<(Range<usize>, Vec<u8>)>,
) -> bool {
    let mut plan = ReplacePlan::default();
    for (range, text) in edits {
        if range.is_empty() && text.is_empty() {
            continue;
        }
        let at = plan.repl.len();
        plan.repl.extend(text);
        plan.edits.push((range, at..plan.repl.len()));
    }
    if !plan.edits.is_empty() && doc.replace_ranges(doc.state(), &plan).is_none() {
        refuse(doc, st);
        return true;
    }
    st.block = Some(after);
    sync_cursor(doc, st);
    true
}

fn copy(ui: &Ui, doc: &Document, st: &mut EditorState, b: Block) -> bool {
    let cols = b.cols();
    let mut out = Vec::new();
    for line in b.lines() {
        if line > *b.lines().start() {
            out.extend_from_slice(doc.line_ending.as_str().as_bytes());
        }
        let (s, _) = pos_of_col(doc, line, cols.start);
        let (e, _) = pos_of_col(doc, line, cols.end);
        out.extend(doc.slice(s..e));
        if out.len() > MAX_COPY_BYTES {
            st.notice = Some(format!(
                "Selection too large to copy (limit {} MiB)",
                MAX_COPY_BYTES >> 20
            ));
            return false;
        }
    }
    let text = String::from_utf8_lossy(&out).into_owned();
    *LAST_BLOCK.lock().unwrap_or_else(|e| e.into_inner()) = Some(normalize_newlines(&text, "\n"));
    ui.ctx().copy_text(text);
    true
}

/// The pasted text split into lines, if it is the last block copied.
pub fn as_copied_block(text: &str) -> Option<Vec<String>> {
    let text = normalize_newlines(text, "\n");
    let last = LAST_BLOCK.lock().unwrap_or_else(|e| e.into_inner());
    (last.as_deref() == Some(text.as_str())).then(|| text.split('\n').map(str::to_owned).collect())
}

/// Paste into a block: one line goes into every line; as many lines as
/// the block has go one per line. Anything else is pasted normally.
fn paste(doc: &mut Document, st: &mut EditorState, b: Block, text: &str) -> Option<bool> {
    let text = normalize_newlines(text, "\n");
    let mut parts: Vec<&str> = text.split('\n').collect();
    if parts.len() > 1 && parts.last() == Some(&"") {
        parts.pop();
    }
    let n = b.lines().count();
    if parts.len() == 1 {
        let p = parts[0].to_owned();
        Some(type_each(doc, st, b, |_| p.clone()))
    } else if parts.len() == n {
        let parts: Vec<String> = parts.into_iter().map(str::to_owned).collect();
        Some(type_each(doc, st, b, |i| parts[i].clone()))
    } else {
        exit(doc, st);
        None
    }
}

/// Pastes copied block `lines` as columns starting at the cursor; lines
/// past the end of the document are added.
pub fn paste_block_at_cursor(doc: &mut Document, st: &mut EditorState, lines: &[String]) -> bool {
    let line0 = doc.line_of_offset(st.cursor);
    let col = col_of_pos(doc, st.cursor);
    let last = doc.line_count().saturating_sub(1);
    let mut edits = Vec::new();
    let mut tail = String::new();
    for (i, text) in lines.iter().enumerate() {
        let line = line0 + i;
        if line <= last {
            // Short lines are padded so the pasted columns line up.
            let (pos, _) = pos_of_col(doc, line, col);
            let pad = col.saturating_sub(col_of_pos(doc, pos));
            edits.push((pos..pos, format!("{}{text}", " ".repeat(pad)).into_bytes()));
        } else {
            tail.push_str(doc.line_ending.as_str());
            tail.push_str(&" ".repeat(col));
            tail.push_str(text);
        }
    }
    if !tail.is_empty() {
        let end = doc.len();
        // Lines beyond the end may share the end offset with the last line's edit.
        match edits.last_mut() {
            Some((r, t)) if r.start == end => t.extend(tail.into_bytes()),
            _ => edits.push((end..end, tail.into_bytes())),
        }
    }
    let width = lines.first().map_or(0, |t| width(t, col));
    let after = Block::at(line0, col + width);
    let ok = apply(doc, st, after, edits);
    exit(doc, st);
    ok
}

#[cfg(test)]
mod tests {
    use super::*;
    use dnp_core::source::Source;

    fn doc(text: &str) -> Document {
        let mut d =
            Document::from_source(None, Source::from_bytes(text.as_bytes().to_vec()), || {});
        while !d.is_ready() {
            d.poll();
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
        d
    }

    fn text(d: &Document) -> String {
        String::from_utf8(d.slice(0..d.len())).unwrap()
    }

    fn block(st: &mut EditorState, a: (usize, usize), b: (usize, usize)) -> Block {
        let blk = Block {
            anchor: a,
            active: b,
        };
        st.block = Some(blk);
        blk
    }

    #[test]
    fn columns_and_tabs() {
        let d = doc("a\tb\nxy\n");
        assert_eq!(pos_of_col(&d, 0, 0), (0, true));
        assert_eq!(pos_of_col(&d, 0, 1), (1, true));
        assert_eq!(pos_of_col(&d, 0, 2), (1, false)); // inside the tab
        assert_eq!(pos_of_col(&d, 0, 4), (2, true));
        assert_eq!(pos_of_col(&d, 1, 5), (6, false)); // past the end
        assert_eq!(col_of_pos(&d, 2), 4);
        assert_eq!(width("a\tb", 1), 4);
    }

    #[test]
    fn typing_and_deleting_in_a_block() {
        let mut d = doc("abcd\nefgh\nij\n");
        let mut st = EditorState::default();
        // Select columns 1..3 on all three lines and type over them.
        let b = block(&mut st, (0, 1), (2, 3));
        assert!(type_each(&mut d, &mut st, b, |_| "-".into()));
        assert_eq!(text(&d), "a-d\ne-h\ni-\n");
        assert_eq!(
            st.block,
            Some(Block {
                anchor: (0, 2),
                active: (2, 2)
            })
        );
        // Backspace removes the char before the caret on every line.
        let b = st.block.unwrap();
        backspace(&mut d, &mut st, b);
        assert_eq!(text(&d), "ad\neh\ni\n");
        // Delete removes the char after it where there is one.
        let b = st.block.unwrap();
        delete(&mut d, &mut st, b);
        assert_eq!(text(&d), "a\ne\ni\n");
        // Each was one undo step.
        d.undo();
        d.undo();
        d.undo();
        assert_eq!(text(&d), "abcd\nefgh\nij\n");
    }

    #[test]
    fn pasting_lines_into_a_block() {
        let mut d = doc("a\nb\n");
        let mut st = EditorState::default();
        let b = block(&mut st, (0, 1), (1, 1));
        paste(&mut d, &mut st, b, "X\r\nY\r\n");
        assert_eq!(text(&d), "aX\nbY\n");
        let b = st.block.unwrap();
        paste(&mut d, &mut st, b, "=");
        assert_eq!(text(&d), "aX=\nbY=\n");
    }

    #[test]
    fn pasting_a_copied_block_at_the_cursor() {
        let mut d = doc("12\n\n34");
        let mut st = EditorState {
            cursor: 2,
            ..Default::default()
        };
        paste_block_at_cursor(&mut d, &mut st, &["a".to_owned(), "b".to_owned()]);
        assert_eq!(text(&d), "12a\n  b\n34");
        let mut d = doc("12\n34");
        let mut st = EditorState {
            cursor: 1,
            ..Default::default()
        };
        let lines = vec!["a".to_owned(), "b".to_owned(), "c".to_owned()];
        paste_block_at_cursor(&mut d, &mut st, &lines);
        assert_eq!(text(&d), "1a2\n3b4\n c");
        assert!(st.block.is_none());
    }
}
